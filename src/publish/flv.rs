//! Split FFmpeg's FLV pipe into RTMP media messages. A reconnect is opt-in
//! for a stability run and resumes with codec headers and a fresh keyframe.
use super::{amf, connect, wire::int24, Code, Options, Rules, Session, Target, LOST};
use serde_json::{json, Value};
use std::{net::SocketAddr, time::Instant};
use tokio::{
    io::{AsyncRead, AsyncReadExt, BufReader},
    process::ChildStdout,
};
const INVALID: Code = "UNKNOWN";

struct Tag {
    kind: u8,
    time: u32,
    data: Vec<u8>,
}
impl Tag {
    fn frame(&self) -> bool {
        self.kind == 9 && self.data[1] == 1
    }
    fn keyframe(&self) -> bool {
        self.frame() && self.data[0] >> 4 == 1
    }
    fn header(&self) -> bool {
        self.kind == 18 || self.data[1] == 0
    }
}

async fn read_tag(io: &mut (impl AsyncRead + Unpin)) -> Result<Option<Tag>, Code> {
    let mut header = [0; 11];
    if io.read(&mut header[..1]).await.map_err(|_| INVALID)? == 0 {
        return Ok(None);
    }
    io.read_exact(&mut header[1..]).await.map_err(|_| INVALID)?;
    let kind = header[0];
    let len = int24(&header[1..]) as usize;
    if !matches!(kind, 8 | 9 | 18) || !(2..=4 * 1024 * 1024).contains(&len) {
        return Err(INVALID);
    }
    let time = int24(&header[4..]) | ((header[7] as u32) << 24);
    let mut data = vec![];
    if kind == 18 {
        amf::string(&mut data, "@setDataFrame")?;
    }
    let prefix = data.len();
    data.resize(prefix + len, 0);
    io.read_exact(&mut data[prefix..])
        .await
        .map_err(|_| INVALID)?;
    if io.read_u32().await.map_err(|_| INVALID)? != 11 + len as u32 {
        return Err(INVALID);
    }
    Ok(Some(Tag { kind, time, data }))
}

// Owned by the report so a timeout or disconnect cannot discard observations.
pub(crate) struct Stats {
    addr: SocketAddr,
    start: Instant,
    elapsed_ms: Option<u128>,
    pub transfer: Transfer,
    pub server: Option<Value>,
}

#[derive(Default)]
pub(crate) struct Transfer {
    bytes: u64,
    pub frames: u64,
    audio: u64,
    pub dropped: u64,
    reconnects: u8,
    max_write_ms: u128,
}

impl Stats {
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            start: Instant::now(),
            elapsed_ms: None,
            transfer: Transfer::default(),
            server: None,
        }
    }
    fn elapsed_ms(&self) -> u128 {
        self.elapsed_ms
            .unwrap_or_else(|| self.start.elapsed().as_millis())
    }
    pub fn stop(&mut self) {
        self.elapsed_ms = Some(self.elapsed_ms());
    }
    pub fn unstable(&self) -> bool {
        self.transfer.reconnects != 0
            || self.transfer.dropped != 0
            || self.transfer.max_write_ms > 1000
    }
    pub fn bitrate_kbps(&self) -> u128 {
        self.transfer.bytes as u128 * 8 / self.elapsed_ms().max(1)
    }
    pub fn evidence(&self, complete: bool) -> Value {
        json!({"stage":"D","type":"publish","target":self.addr,"status":"NetStream.Publish.Start",
            "frames":self.transfer.frames,"audio_packets":self.transfer.audio,"dropped_frames":self.transfer.dropped,
            "elapsed_ms":self.elapsed_ms(),"bytes":self.transfer.bytes,"bitrate_kbps":self.bitrate_kbps(),
            "max_write_ms":self.transfer.max_write_ms,"reconnects":self.transfer.reconnects,"complete":complete})
    }
}

async fn send(session: &mut Session, tag: &Tag, base: u32, rules: &Rules) -> Result<(), Code> {
    session
        .send_media(tag.kind, tag.time.saturating_sub(base), &tag.data, rules)
        .await
}

async fn pump(
    session: &mut Session,
    stdout: ChildStdout,
    t: &Target,
    o: &Options,
    rules: &Rules,
    stats: &mut Transfer,
    started: tokio::sync::oneshot::Sender<()>,
) -> Result<(), Code> {
    let mut input = BufReader::new(stdout);
    let mut header = [0; 13];
    input.read_exact(&mut header).await.map_err(|_| INVALID)?;
    if &header[..4] != b"FLV\x01" || header[5..] != [0, 0, 0, 9, 0, 0, 0, 0] {
        return Err(INVALID);
    }
    let mut headers: Vec<Tag> = Vec::new();
    let mut signal = Some(started);
    let mut resume = false;
    let mut base = 0;
    while let Some(tag) = read_tag(&mut input).await? {
        let is_header = tag.header();
        let before = Instant::now();
        let sent = if resume {
            Err(LOST)
        } else {
            send(session, &tag, base, rules).await
        };
        if let Err(code) = sent {
            if !resume {
                if code != LOST
                    || !o.reconnect
                    || !o.stability
                    || stats.reconnects != 0
                    || stats.frames == 0
                {
                    return Err(code);
                }
                *session = connect(t, o, session.addr, rules).await?;
                stats.reconnects += 1;
                resume = true;
            }
            if !tag.keyframe() {
                if tag.frame() {
                    stats.dropped += 1;
                }
                continue;
            }
            base = tag.time;
            for h in &headers {
                send(session, h, base, rules).await?;
            }
            send(session, &tag, base, rules).await?;
            resume = false;
        }
        stats.max_write_ms = stats.max_write_ms.max(before.elapsed().as_millis());
        if tag.frame() {
            stats.frames += 1;
            if let Some(tx) = signal.take() {
                let _ = tx.send(());
            }
        }
        if tag.kind == 8 && tag.data[1] == 1 {
            stats.audio += 1;
        }
        if tag.kind != 18 {
            stats.bytes += tag.data.len() as u64;
        }
        if is_header {
            headers.retain(|h| h.kind != tag.kind);
            headers.push(tag);
        }
    }
    if resume {
        return Err(LOST);
    }
    if stats.frames == 0 || stats.audio == 0 {
        return Err(INVALID);
    }
    session.check_status(rules)
}

pub(crate) async fn stream(
    session: &mut Session,
    stdout: ChildStdout,
    t: &Target,
    o: &Options,
    rules: &Rules,
    stats: &mut Stats,
) -> Result<(), Code> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let status = async {
        rx.await.ok()?;
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        crate::server_status(o, t).await
    };
    let result = {
        let upload = pump(session, stdout, t, o, rules, &mut stats.transfer, tx);
        tokio::pin!(upload);
        tokio::select! {
            result = &mut upload => result,
            sample = status => {stats.server = sample; upload.await}
        }
    };
    stats.stop();
    result?;
    session
        .finish(&t.publish.as_ref().ok_or("URL_INVALID")?.playpath, rules)
        .await
}

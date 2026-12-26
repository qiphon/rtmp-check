//! Publish FLV tags from a local encoder over one verified RTMP connection.
//! Keep credentials out of process arguments and bind the same destination as
//! the successful probe, even for custom DNS, IPv6 and authenticated retries.
mod amf;
mod auth;
mod flv;
mod wire;

use crate::{media::Rules, net, Code, Options, Target};
use amf::Reply;
pub(crate) use flv::{stream, Stats};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, BufReader},
    sync::{mpsc, Mutex},
    task::JoinHandle,
};
use wire::{Decoder, Writer, CHUNK, LOST};

const FAILED: Code = "RTMP_CONNECT_FAILED";
type Event = Result<(u32, Reply), Code>;

pub(crate) struct Session {
    writer: Writer,
    responses: mpsc::Receiver<Event>,
    reader: JoinHandle<()>,
    addr: SocketAddr,
    id: u32,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.reader.abort()
    }
}

// One continuous reader prevents a ping, ACK request or interleaved status
// from being lost while waiting for a frame from FFmpeg.
async fn receive(
    mut input: impl AsyncRead + Unpin,
    output: Writer,
    events: &mpsc::Sender<Event>,
) -> Result<(), Code> {
    let mut d = Decoder::new();
    let mut window = 0;
    let mut last_ack = 0;
    loop {
        let msg = d.read(&mut input).await?;
        if window != 0 && d.received.wrapping_sub(last_ack) >= window {
            output.send(3, 0, 0, &d.received.to_be_bytes()).await?;
            last_ack = d.received;
        }
        let Some(m) = msg else { continue };
        let u32_field = || {
            m.body
                .get(..4)
                .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
                .ok_or(FAILED)
        };
        match m.kind {
            1 => {
                let size = u32_field()?;
                if !(1..=0x7fffffff).contains(&size) {
                    return Err(FAILED);
                }
                d.chunk = size as usize;
            }
            2 => d.abort(u32_field()?),
            4 if m.body.starts_with(&[0, 6]) && m.body.len() == 6 => {
                let mut pong = m.body;
                pong[1] = 7;
                output.send(4, 0, 0, &pong).await?;
            }
            5 => window = u32_field()?,
            6 => output.send(5, 0, 0, &u32_field()?.to_be_bytes()).await?,
            17 | 20 => {
                let mut data = m.body.as_slice();
                if m.kind == 17 {
                    data = data.strip_prefix(&[0]).unwrap_or(data)
                }
                let r = amf::reply(data)?;
                if matches!(
                    r.name.as_str(),
                    "_result" | "_error" | "onStatus" | "onFCPublish"
                ) {
                    events.send(Ok((m.id, r))).await.map_err(|_| LOST)?;
                }
            }
            _ => (),
        }
    }
}

fn rejection(r: &Reply, rules: &Rules) -> Option<Code> {
    let bad = match r.code.as_str() {
        "NetStream.Publish.BadName" => return Some("PUBLISH_BAD_NAME"),
        "NetStream.Publish.Denied"
        | "NetStream.Publish.Rejected"
        | "NetStream.Publish.Failed"
        | "NetStream.Failed"
        | "NetStream.Publish.Stop"
        | "NetStream.Unpublish.Success" => "SERVER_REJECTED",
        "NetConnection.Connect.InvalidApp"
        | "NetConnection.Connect.Rejected"
        | "NetConnection.Connect.Failed"
        | "NetConnection.Connect.Closed" => FAILED,
        _ if r.name == "_error" || r.level == "error" => "SERVER_REJECTED",
        _ => return None,
    };
    let classified = rules.classify(&r.description);
    // Some servers return a late _error for the optional releaseStream
    // or FCPublish methods. Never suppress an explicit rejection.
    if r.name == "_error"
        && matches!(r.transaction, 2.0 | 3.0)
        && matches!(r.code.as_str(), "" | "NetConnection.Call.Failed")
        && classified == "UNKNOWN"
    {
        let desc = r.description.to_ascii_lowercase();
        if desc.is_empty()
            || [
                "not implemented",
                "unsupported",
                "method not found",
                "unknown method",
                "no such method",
            ]
            .iter()
            .any(|m| desc.contains(m))
        {
            return None;
        }
    }
    Some(if classified == "UNKNOWN" {
        bad
    } else {
        classified
    })
}

impl Session {
    async fn open(t: &Target, o: &Options, addr: SocketAddr) -> Result<Self, Code> {
        let socket = net::publish_socket(addr, t, o).await?;
        let (read, write) = tokio::io::split(socket);
        let writer = Writer(Arc::new(Mutex::new(write)));
        let (tx, responses) = mpsc::channel(8);
        let output = writer.clone();
        let reader = tokio::spawn(async move {
            if let Err(c) = receive(BufReader::new(read), output, &tx).await {
                let _ = tx.send(Err(c)).await;
            }
        });
        Ok(Self {
            writer,
            responses,
            reader,
            addr,
            id: 0,
        })
    }
    async fn next(&mut self) -> Result<(u32, Reply), Code> {
        self.responses.recv().await.unwrap_or(Err(LOST))
    }
    async fn start(&mut self, key: &str, rules: &Rules) -> Result<(), Code> {
        for (tx, name) in [(2, "releaseStream"), (3, "FCPublish"), (4, "createStream")] {
            let mut b = amf::command(name, tx)?;
            if tx != 4 {
                amf::string(&mut b, key)?;
            }
            self.writer.send(20, 0, 0, &b).await?;
        }
        loop {
            let (id, r) = self.next().await?;
            if let Some(c) = rejection(&r, rules) {
                return Err(c);
            }
            if r.name == "_result" && r.transaction == 4.0 && self.id == 0 {
                self.id = r.stream.ok_or(FAILED)?;
                let mut b = amf::command("publish", 5)?;
                amf::string(&mut b, key)?;
                amf::string(&mut b, "live")?;
                self.writer.send(20, self.id, 0, &b).await?;
            }
            if self.id != 0
                && (id == self.id || id == 0)
                && r.name == "onStatus"
                && r.code == "NetStream.Publish.Start"
            {
                return Ok(());
            }
        }
    }
    fn check_status(&mut self, rules: &Rules) -> Result<(), Code> {
        loop {
            match self.responses.try_recv() {
                Ok(Ok((_, r))) => {
                    if let Some(code) = rejection(&r, rules) {
                        return Err(code);
                    }
                }
                Ok(Err(code)) => return Err(code),
                Err(mpsc::error::TryRecvError::Disconnected) => return Err(LOST),
                Err(mpsc::error::TryRecvError::Empty) => return Ok(()),
            }
        }
    }
    async fn wait_failure(&mut self, rules: &Rules) -> Code {
        loop {
            match self.next().await {
                Ok((_, reply)) => {
                    if let Some(code) = rejection(&reply, rules) {
                        return code;
                    }
                }
                Err(code) => return code,
            }
        }
    }

    async fn final_status(&mut self, rules: &Rules) -> Result<(), Code> {
        match tokio::time::timeout(Duration::from_millis(100), self.wait_failure(rules)).await {
            Ok(code) => Err(code),
            Err(_) => Ok(()),
        }
    }

    async fn send_media(
        &mut self,
        kind: u8,
        time: u32,
        data: &[u8],
        rules: &Rules,
    ) -> Result<(), Code> {
        let writer = self.writer.clone();
        let id = self.id;
        // Keep a single write in flight across non-fatal notifications. Only
        // abandon a partial write when the session itself must be discarded.
        let sent = tokio::select! {
            biased;
            code = self.wait_failure(rules) => return Err(code),
            result = writer.send(kind, id, time, data) => result,
        };
        if sent == Err(LOST) {
            // The reader may still be decoding a rejection sent just before
            // the peer closed. Don't retry a rejected publish as a disconnect.
            self.final_status(rules).await?;
        }
        sent
    }

    async fn finish(&mut self, key: &str, rules: &Rules) -> Result<(), Code> {
        // Inspect late failures before FCUnpublish, after which a normal
        // NetStream.Unpublish.Success is expected.
        self.final_status(rules).await?;
        let mut b = amf::command("FCUnpublish", 6)?;
        amf::string(&mut b, key)?;
        self.writer.send(20, 0, 0, &b).await?;
        let mut b = amf::command("deleteStream", 7)?;
        amf::number(&mut b, self.id);
        self.writer.send(20, 0, 0, &b).await
    }
}

pub(crate) async fn connect(
    t: &Target,
    o: &Options,
    addr: SocketAddr,
    rules: &Rules,
) -> Result<Session, Code> {
    let p = t.publish.as_ref().ok_or("URL_INVALID")?;
    let mut token = String::new();
    for _ in 0..3 {
        let mut session = Session::open(t, o, addr).await?;
        session
            .writer
            .send(1, 0, 0, &(CHUNK as u32).to_be_bytes())
            .await?;
        session
            .writer
            .send(20, 0, 0, &amf::connect(p, &token)?)
            .await?;
        loop {
            let (_, r) = session.next().await?;
            if let Some(c) = rejection(&r, rules) {
                if !r.description.contains("authmod=") && token.is_empty() {
                    return Err(c);
                }
                token = auth::next(o, &p.app, &token, &r.description)?;
                break;
            }
            if r.name == "_result" && r.transaction == 1.0 {
                if !r.code.is_empty() && r.code != "NetConnection.Connect.Success" {
                    return Err(FAILED);
                }
                session.start(&p.playpath, rules).await?;
                return Ok(session);
            }
        }
    }
    Err("AUTH_FAILED")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_commands_do_not_hide_errors() {
        let rules = crate::builtin();
        let mut r = Reply {
            name: "_error".into(),
            transaction: 2.,
            ..Default::default()
        };
        assert_eq!(rejection(&r, &rules), None);
        r.description = "stream already publishing".into();
        assert_eq!(rejection(&r, &rules), Some("STREAM_NAME_CONFLICT"));
        r.description = "authentication failed".into();
        assert_eq!(rejection(&r, &rules), Some("AUTH_FAILED"));
        r.code = "NetStream.Publish.BadName".into();
        assert_eq!(rejection(&r, &rules), Some("PUBLISH_BAD_NAME"));
        r.code = "NetStream.Publish.Rejected".into();
        r.description.clear();
        assert_eq!(rejection(&r, &rules), Some("SERVER_REJECTED"));
    }
}

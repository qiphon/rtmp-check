use super::*;
use std::{path::Path, process::Stdio};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
};
#[derive(Deserialize)]
struct Rule {
    code: String,
    stage: String,
    severity: String,
    r#match: Vec<String>,
    regex: Vec<String>,
}
#[derive(Deserialize)]
struct File {
    schema_version: u32,
    rules_version: String,
    rules: Vec<Rule>,
}
pub struct Rules {
    pub version: String,
    pub raw: Value,
    entries: Vec<(Code, Vec<String>, Vec<regex::Regex>)>,
}
impl Rules {
    pub fn parse(data: &str) -> Option<Self> {
        if data.len() > 131072 {
            return None;
        }
        let f: File = serde_json::from_str(data).ok()?;
        if f.schema_version != 1 || f.rules_version.is_empty() || f.rules.len() > 32 {
            return None;
        }
        let mut out = Self {
            version: f.rules_version,
            raw: serde_json::from_str(data).ok()?,
            entries: vec![],
        };
        for rule in f.rules {
            let code = [
                "AUTH_FAILED",
                "STREAM_NAME_CONFLICT",
                "RTMP_CONNECT_FAILED",
                "SERVER_REJECTED",
            ]
            .into_iter()
            .find(|c| *c == rule.code)?;
            if rule.stage != "D"
                || rule.severity != "fatal"
                || rule.r#match.iter().any(|s| s.trim().is_empty())
                || rule.regex.len() > 8
            {
                return None;
            }
            let mut patterns = vec![];
            for s in rule.regex {
                let re = regex::RegexBuilder::new(&s)
                    .size_limit(500000)
                    .build()
                    .ok()?;
                if re.is_match("") {
                    return None;
                }
                patterns.push(re)
            }
            out.entries.push((
                code,
                rule.r#match.into_iter().map(|s| s.to_lowercase()).collect(),
                patterns,
            ));
        }
        for (s, want) in [
            ("404 denied", "UNKNOWN"),
            ("403", "UNKNOWN"),
            ("403 signature denied", "AUTH_FAILED"),
            ("stream already publishing", "STREAM_NAME_CONFLICT"),
            ("publish rejected", "SERVER_REJECTED"),
            ("connect rejected", "RTMP_CONNECT_FAILED"),
        ] {
            if out.classify(s) != want {
                return None;
            }
        }
        Some(out)
    }
    pub fn classify(&self, s: &str) -> Code {
        let lower = s.to_lowercase();
        for (code, words, patterns) in &self.entries {
            if words.iter().any(|w| lower.contains(w)) || patterns.iter().any(|re| re.is_match(s)) {
                return code;
            }
        }
        "UNKNOWN"
    }
}

// The CLI and desktop worker exit immediately after diagnosis. A cancelled
// future cannot rely on Tokio's background orphan reaper still running.
struct MediaProcess(Child);
impl Drop for MediaProcess {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(None)) {
            return;
        }
        let _ = self.0.start_kill();
        // Only on cancellation. Bound the synchronous cleanup even if the
        // operating system cannot terminate a stuck process immediately.
        let limit = std::time::Instant::now() + Duration::from_millis(200);
        while matches!(self.0.try_wait(), Ok(None)) && std::time::Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

async fn spawn(mut cmd: Command) -> Result<MediaProcess, ()> {
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    cmd.kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let mut attempts = 0;
    loop {
        match cmd.spawn() {
            Ok(child) => return Ok(MediaProcess(child)),
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 4 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(10 * attempts)).await;
            }
            Err(err) => {
                logbook::event("MEDIA_SPAWN_FAILED", err.raw_os_error().map(i64::from));
                return Err(());
            }
        }
    }
}
async fn process(bin: &Path, args: &[&str], limit: usize) -> Result<(i32, String), ()> {
    let mut cmd = Command::new(bin);
    cmd.args(args).stderr(Stdio::null());
    let mut process = spawn(cmd).await?;
    let child = &mut process.0;
    let mut pipe = child.stdout.take().ok_or(())?;
    let mut buf = [0; 8192];
    let mut data = std::collections::VecDeque::new();
    loop {
        let n = pipe.read(&mut buf).await.map_err(|_| ())?;
        if n == 0 {
            break;
        }
        data.extend(&buf[..n]);
        data.drain(..data.len().saturating_sub(limit));
    }
    let status = child.wait().await.map_err(|_| ())?;
    Ok((
        status.code().unwrap_or(-1),
        String::from_utf8_lossy(data.make_contiguous()).into_owned(),
    ))
}
async fn version(bin: &Path) -> Result<(), ()> {
    let (exit, ver) = process(bin, &["-version"], 8192).await?;
    let major = ver.split_whitespace().nth(2).and_then(|v| {
        v.trim_start_matches('n')
            .split('.')
            .next()?
            .parse::<u32>()
            .ok()
    });
    if exit != 0 || major.unwrap_or(0) < 4 {
        return Err(());
    }
    Ok(())
}
// Parse progress as it arrives. No raw stderr, URL or key is kept in the report.
// Even a zero-byte error log budget must not discard the final frame count.
#[derive(Default)]
struct Progress {
    frames: u64,
    elapsed_ms: u64,
    flv_bytes: u64,
    ended: bool,
    error: Option<&'static str>,
}

impl Progress {
    fn line(&mut self, bytes: &[u8], log_limit: usize) {
        let Ok(line) = std::str::from_utf8(bytes) else {
            return;
        };
        let number = |prefix: &str| line.strip_prefix(prefix)?.trim().parse::<u64>().ok();
        if let Some(n) = number("frame=") {
            self.frames = n;
        } else if let Some(n) = number("out_time_us=").or_else(|| number("out_time_ms=")) {
            // Both FFmpeg keys use microseconds.
            self.elapsed_ms = n / 1000;
        } else if let Some(n) = number("total_size=") {
            self.flv_bytes = n;
        } else if line.trim_end() == "progress=end" {
            self.ended = true;
        } else if line.len() <= log_limit && self.error.is_none() {
            if line.contains("Unknown encoder") || line.contains("Error opening encoder") {
                self.error = Some("无法启动编码器，请检查 FFmpeg 的 libx264 和 AAC 支持");
            } else if line.contains("No such filter") || line.contains("Unknown input format") {
                self.error = Some("测试信号不可用，请检查 FFmpeg 的 lavfi、testsrc2 和 sine 支持");
            }
        }
    }

    fn complete(&self, seconds: u64, fps: u32) -> bool {
        self.ended
            && self.frames >= u64::from(fps) * seconds
            && self.elapsed_ms.saturating_add(80) >= seconds * 1000
    }
}

async fn read_progress(mut stderr: impl AsyncRead + Unpin, log_limit: usize) -> Progress {
    let mut progress = Progress::default();
    let mut buf = [0; 4096];
    // A custom binary can emit a long unterminated line. Bound the scratch
    // space independently of the number of frames and ignore oversized lines.
    let mut line = Vec::with_capacity(512);
    while let Ok(n) = stderr.read(&mut buf).await {
        if n == 0 {
            if line.len() < 512 {
                progress.line(&line, log_limit);
            }
            break;
        }
        for &b in &buf[..n] {
            if b == b'\n' {
                if line.len() < 512 {
                    progress.line(&line, log_limit);
                }
                line.clear();
            } else if line.len() < 512 {
                line.push(b);
            }
        }
    }
    progress
}

// FFmpeg only creates media. The Rust publisher owns the socket, TLS and
// credentials, and never passes a stream URL or key to a child process.
fn encoder(bin: &Path, o: &Options, seconds: u64, card: Option<&Path>) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:2",
        "-re",
    ]);
    if let Some(path) = card {
        cmd.args(["-stream_loop", "-1", "-i"]).arg(path);
        cmd.args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=0:sample_rate=44100",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "64k",
        ]);
    } else {
        let source = format!("testsrc2=size={}x{}:rate={}", o.width, o.height, o.fps);
        let rate = format!("{}k", o.bitrate_kbps);
        let gop = (o.fps * 2).to_string();
        cmd.args([
            "-f",
            "lavfi",
            "-i",
            &source,
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=0:sample_rate=48000",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-g",
            &gop,
            "-b:v",
            &rate,
            "-minrate",
            &rate,
            "-maxrate",
            &rate,
            "-bufsize",
            &rate,
            "-x264-params",
            "nal-hrd=cbr:force-cfr=1:scenecut=0:vbv-init=0.50",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-b:a",
            "160k",
        ]);
    }
    cmd.args(["-flvflags", "no_duration_filesize", "-f", "flv", "-t"])
        .arg(seconds.to_string())
        .arg("pipe:1")
        .stderr(Stdio::piped());
    cmd
}

pub(crate) async fn push(
    r: &mut Report,
    t: &Target,
    o: &Options,
    rules: &Rules,
    addr: std::net::SocketAddr,
) -> Result<(), Code> {
    #[cfg(feature = "embedded-media")]
    let bundled = crate::bundled_media::Tool::resolve("ffmpeg", &o.ffmpeg_path)
        .await
        .map_err(|_| "FFMPEG_NOT_FOUND")?;
    #[cfg(feature = "embedded-media")]
    let bin = bundled.path.as_path();
    #[cfg(not(feature = "embedded-media"))]
    let bin = Path::new(&o.ffmpeg_path);
    version(bin).await.map_err(|_| "FFMPEG_NOT_FOUND")?;

    let independent = !o.allow_push_original && (o.test_url.is_some() || o.test_stream.is_some());
    if o.stability && !independent {
        return Err("URL_INVALID");
    }
    let seconds = if independent {
        o.push_duration
    } else {
        o.push_duration.min(3)
    };
    let (width, height, fps, source, label) = if o.stability {
        (o.width, o.height, o.fps, "testsrc2", "动态测试图")
    } else {
        (640, 360, 25, "test-card", "静态测试图")
    };

    let dir = if o.stability {
        None
    } else {
        Some(
            tempfile::Builder::new()
                .prefix("rtmp-check-")
                .tempdir()
                .map_err(|_| "UNKNOWN")?,
        )
    };
    let card = dir.as_ref().map(|d| d.path().join("test-card.mp4"));
    if let Some(path) = &card {
        std::fs::write(path, include_bytes!("../assets/test-card.mp4")).map_err(|_| "UNKNOWN")?;
    }
    let cmd = encoder(bin, o, seconds, card.as_deref());

    r.v["side_effects_notice"] = json!(
        "试推可能触发录制、转码、计费与业务告警，结束后按服务端策略回收。请另行核实下游播放。"
    );
    let mut session = crate::publish::connect(t, o, addr, rules).await?;
    let stats = r.publish.insert(crate::publish::Stats::new(addr));
    let started = std::time::Instant::now();
    let mut process = spawn(cmd).await.map_err(|_| "FFMPEG_NOT_FOUND")?;
    let child = &mut process.0;
    let stdout = child.stdout.take().ok_or("FFMPEG_NOT_FOUND")?;
    let stderr = child.stderr.take().ok_or("FFMPEG_NOT_FOUND")?;
    // Drain stderr concurrently so the encoder cannot stall on a full pipe.
    // Reap it on network errors. MediaProcess covers cancellation and timeout.
    let publish = async {
        let result = crate::publish::stream(&mut session, stdout, t, o, rules, stats).await;
        if result.is_err() {
            let _ = child.start_kill();
        }
        let exit = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1);
        (result, exit)
    };
    let ((result, exit), progress) = tokio::join!(publish, read_progress(stderr, o.max_log_bytes));
    let sent = stats.transfer.frames;
    let dropped = stats.transfer.dropped;
    let unstable = stats.unstable();
    let low = o.stability && stats.bitrate_kbps() * 10 < u128::from(o.bitrate_kbps) * 8;
    let complete = result.is_ok()
        && exit == 0
        && progress.complete(seconds, fps)
        && sent + dropped == progress.frames;
    let code = result.as_ref().err().copied().unwrap_or("UNKNOWN");
    let frames = progress.frames;
    let elapsed_ms = progress.elapsed_ms;
    let split_input = o.test_url.is_none()
        && o.stream_key
            .as_deref()
            .is_some_and(|key| !key.trim().is_empty());
    r.ev(json!({
        "stage":"D", "type":"ffmpeg", "returncode":exit, "seconds":seconds.to_string(),
        "progress":[format!("frame={frames}"),format!("time_ms={elapsed_ms}")],
        "source":source, "video":"h264", "audio":"aac-silent", "frames":frames,
        "width":width, "height":height, "fps":fps,
        "bitrate_kbps":o.stability.then_some(o.bitrate_kbps),
        "audio_hz":if o.stability {48000} else {44100},
        "audio_channels":if o.stability {2} else {1},
        "wall_ms":started.elapsed().as_millis(), "flv_bytes":progress.flv_bytes,
        "elapsed_ms":elapsed_ms, "complete":complete,
        "matched_rule":(!complete).then_some(code),
        "address_format":if split_input {"server_and_key"} else {"url"}
    }));
    if !complete {
        if code == "UNKNOWN" {
            let reason = progress.error.unwrap_or(if frames > 0 {
                "推流提前中断或未完整发送"
            } else {
                "未确认视频输出"
            });
            r.check(
                "D",
                "FAIL",
                Some(code),
                format!("{reason}，已输出 {frames} 帧，FFmpeg 退出码 {exit}"),
            );
        }
        return Err(code);
    }
    let detail = format!(
        "{label} · {width}×{height} {fps} fps · H.264 + 静音 AAC · 已发送 {sent} / {frames} 帧 · {:.2} 秒",
        elapsed_ms as f64 / 1000.
    );
    if low {
        r.warn("BITRATE_LOW");
    }
    if unstable {
        r.warn("PUBLISH_UNSTABLE");
        r.check("D", "WARN", Some("PUBLISH_UNSTABLE"), detail);
    } else if low {
        r.check("D", "WARN", Some("BITRATE_LOW"), detail);
    } else {
        r.pass("D", detail);
    }
    Ok(())
}
pub async fn inspect(o: &Options, path: &str) -> Result<(Value, Vec<Code>), Code> {
    let file = std::fs::canonicalize(path).map_err(|_| "INPUT_INVALID")?;
    if !file.is_file() || o.input_type != "file" {
        return Err("INPUT_INVALID");
    }
    #[cfg(feature = "embedded-media")]
    let bundled = crate::bundled_media::Tool::resolve("ffprobe", &o.ffprobe_path)
        .await
        .map_err(|_| "FFPROBE_NOT_FOUND")?;
    #[cfg(feature = "embedded-media")]
    let bin = bundled.path.as_path();
    #[cfg(not(feature = "embedded-media"))]
    let bin = Path::new(&o.ffprobe_path);
    version(bin).await.map_err(|_| "FFPROBE_NOT_FOUND")?;
    let (status, out) = process(
        bin,
        &[
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-show_entries",
            "stream=index,codec_type,codec_name,width,height,bit_rate",
            "-of",
            "json",
            file.to_str().ok_or("INPUT_INVALID")?,
        ],
        262144,
    )
    .await
    .map_err(|_| "INPUT_INVALID")?;
    if status != 0 {
        return Err("INPUT_INVALID");
    }
    let data: Value = serde_json::from_str(&out).map_err(|_| "INPUT_INVALID")?;
    assess(data, o)
}
pub fn assess(data: Value, o: &Options) -> Result<(Value, Vec<Code>), Code> {
    let list = data["streams"].as_array().ok_or("INPUT_INVALID")?;
    let mut videos = list.iter().filter(|s| s["codec_type"] == "video");
    let v = videos.next().ok_or("MEDIA_CODEC_INVALID")?;
    let a = list.iter().find(|s| s["codec_type"] == "audio");
    let mut codes = vec![];
    if v["codec_name"] != "h264" || a.is_some_and(|a| a["codec_name"] != "aac") {
        codes.push("MEDIA_CODEC_INVALID")
    }
    if videos.next().is_some() {
        codes.push("MEDIA_MULTIPLE_VIDEO")
    }
    if a.is_none() && o.warn_no_audio {
        codes.push("MEDIA_NO_AUDIO")
    }
    if v["width"].as_u64().unwrap_or(0) > o.max_width
        || v["height"].as_u64().unwrap_or(0) > o.max_height
    {
        codes.push("MEDIA_LIMIT_EXCEEDED")
    }
    for stream in [Some(v), a].into_iter().flatten() {
        match stream["bit_rate"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
        {
            None | Some(0) => codes.push("MEDIA_BITRATE_UNKNOWN"),
            Some(n) if n > o.max_bitrate => codes.push("MEDIA_LIMIT_EXCEEDED"),
            _ => {}
        }
    }
    Ok((data, codes))
}

#[tokio::test]
async fn publish_requires_full_duration_and_video_progress() {
    let complete = b"frame=1\nframe=75\r\nout_time_us=3000000\r\nprogress=end\r\n";
    for limit in [0, 1, 64, 65536] {
        let p = read_progress(&complete[..], limit).await;
        assert!(p.complete(3, 25));
        assert!(!p.complete(3, 30));
    }
    for partial in [
        "",
        "frame=0\nout_time_ms=3000000\nprogress=end",
        "frame=75\nout_time_us=500000\nprogress=end",
        "frame=75\nout_time_us=3000000\nprogress=continue",
    ] {
        assert!(!read_progress(partial.as_bytes(), 0).await.complete(3, 25));
    }
}

#[tokio::test]
async fn progress_survives_chunk_boundaries_and_oversized_messages() {
    let mut data = vec![b'x'; 8190];
    data.extend_from_slice(b"\nframe=300\nout_time_ms=5000000\ntotal_size=2000000\nprogress=end");
    let p = read_progress(data.as_slice(), 64).await;
    assert!(p.complete(5, 60));
    assert_eq!(p.flv_bytes, 2_000_000);
}

#[test]
fn stability_encoder_has_no_network_destination_or_secret() {
    let o = Options {
        stability: true,
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate_kbps: 6000,
        push_url: "rtmps://server/live/private".into(),
        stream_key: Some("key-should-never-leave-rust".into()),
        ..Options::default()
    };
    let cmd = encoder(Path::new("ffmpeg"), &o, 15, None);
    let args: Vec<_> = cmd
        .as_std()
        .get_args()
        .map(|s| s.to_str().unwrap())
        .collect();
    assert_eq!(args.last(), Some(&"pipe:1"));
    assert!(args.contains(&"testsrc2=size=1920x1080:rate=60"));
    assert!(args.windows(2).any(|w| w == ["-g", "120"]));
    assert!(args.windows(2).any(|w| w == ["-maxrate", "6000k"]));
    assert!(!args
        .iter()
        .any(|s| s.contains("rtmps://") || s.contains("key-should-never-leave-rust")));
}

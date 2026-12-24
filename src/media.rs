use super::*;
use std::{path::Path, process::Stdio};
use tokio::{io::AsyncReadExt, process::Command};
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
async fn process(
    bin: &Path,
    args: &[&str],
    stderr: bool,
    limit: usize,
) -> Result<(i32, String), ()> {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if stderr {
        cmd.stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::piped());
    }
    let mut attempts = 0;
    let mut child = loop {
        match cmd.spawn() {
            Ok(child) => break child,
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 4 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(10 * attempts)).await;
            }
            Err(err) => {
                logbook::event("MEDIA_SPAWN_FAILED", err.raw_os_error().map(i64::from));
                return Err(());
            }
        }
    };
    let mut pipe: Box<dyn tokio::io::AsyncRead + Unpin + Send> = if stderr {
        Box::new(child.stderr.take().unwrap())
    } else {
        Box::new(child.stdout.take().unwrap())
    };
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
    let (exit, ver) = process(bin, &["-version"], false, 8192)
        .await
        .map_err(|_| ())?;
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
// FFmpeg prints machine-readable progress to the same bounded pipe as errors.
// Keep only numeric samples, never URLs, stream keys or raw server messages.
fn progress(log: &str, seconds: u64) -> (u64, u64, bool) {
    let number = |key: &str| {
        log.lines()
            .rev()
            .filter_map(|l| l.strip_prefix(key)?.trim().parse::<u64>().ok())
            .next()
            .unwrap_or(0)
    };
    let micros = number("out_time_us=").max(number("out_time_ms=")); // both fields use µs
    let frames = number("frame=");
    let elapsed_ms = micros / 1000;
    let complete = log.lines().any(|s| s == "progress=end")
        && frames >= 25 * seconds
        && elapsed_ms.saturating_add(80) >= seconds * 1000;
    (frames, elapsed_ms, complete)
}

pub(crate) async fn push(
    r: &mut Report,
    t: &Target,
    o: &Options,
    rules: &Rules,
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
    let seconds = if !o.allow_push_original && (o.test_url.is_some() || o.test_stream.is_some()) {
        o.push_duration
    } else {
        o.push_duration.min(3)
    };
    // The SVG is pre-rendered into a one-second H.264 loop. Stream copy works
    // with the minimal embedded build, without an image decoder or live encoder.
    let card_dir = tempfile::Builder::new()
        .prefix("rtmp-check-")
        .tempdir()
        .map_err(|_| "UNKNOWN")?;
    let card = card_dir.path().join("test-card.mp4");
    std::fs::write(&card, include_bytes!("../assets/test-card.mp4")).map_err(|_| "UNKNOWN")?;
    let duration = seconds.to_string();
    let mut args = vec![
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:2",
        "-re",
        "-stream_loop",
        "-1",
        "-i",
        card.to_str().ok_or("UNKNOWN")?,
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
        "-flvflags",
        "no_duration_filesize",
        "-f",
        "flv",
        "-t",
        &duration,
    ];
    if t.secure {
        args.extend(["-tls_verify", "1", "-verifyhost", &t.host])
    }
    if let Some(split) = &t.publish {
        args.extend([
            "-rtmp_flashver",
            "FMLE/3.0 (compatible; FMSc/1.0)",
            "-rtmp_app",
            split.app.as_str(),
            "-rtmp_tcurl",
            split.tc_url.as_str(),
            "-rtmp_swfurl",
            split.tc_url.as_str(),
            "-rtmp_playpath",
            split.playpath.as_str(),
            split.tc_url.as_str(),
        ]);
    } else {
        args.push(&t.raw);
    }
    r.v["side_effects_notice"]=json!(format!("测试流 {} 可能触发录制、转码、计费与业务告警，结束后按服务端策略回收。FFmpeg 仅为参考客户端。",t.display_stream()));
    let (exit, log) = timeout(
        sec(o.push_timeout),
        process(bin, &args, true, o.max_log_bytes),
    )
    .await
    .map_err(|_| "PUSH_TIMEOUT")?
    .map_err(|_| "FFMPEG_NOT_FOUND")?;
    let (frames, elapsed_ms, finished) = progress(&log, seconds);
    let complete = exit == 0 && finished;
    let code = if exit == 0 {
        "UNKNOWN"
    } else {
        rules.classify(&log)
    };
    let layout = if t.publish.is_some() {
        "server_and_key"
    } else {
        "url"
    };
    r.ev(json!({"stage":"D","type":"ffmpeg","returncode":exit,"seconds":duration,
        "progress":[format!("frame={frames}"),format!("time_ms={elapsed_ms}")],
        "source":"test-card","video":"h264","audio":"aac-silent","frames":frames,
        "elapsed_ms":elapsed_ms,"complete":complete,"matched_rule":(!complete).then_some(code),"address_format":layout}));
    if !complete {
        if code == "UNKNOWN" {
            let reason = if frames > 0 {
                "推流提前中断"
            } else if log.contains("Error opening output") {
                "发布连接未建立"
            } else {
                "未确认视频输出"
            };
            r.check(
                "D",
                "FAIL",
                Some(code),
                format!("{reason}，已输出 {frames} 帧，FFmpeg 退出码 {exit}"),
            );
        }
        return Err(code);
    }
    r.pass(
        "D",
        format!(
            "静态测试图 · H.264 + 静音 AAC · {frames} 帧 / {:.2} 秒",
            elapsed_ms as f64 / 1000.
        ),
    );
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
        false,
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

#[test]
fn publish_requires_full_duration_and_video_progress() {
    let complete = "frame=1\nframe=75\r\nout_time_us=3000000\r\nprogress=end\r\n";
    assert_eq!(progress(complete, 3), (75, 3000, true));
    for partial in [
        "",
        "frame=0\nout_time_ms=3000000\nprogress=end",
        "frame=75\nout_time_us=500000\nprogress=end",
        "frame=75\nout_time_us=3000000\nprogress=continue",
    ] {
        assert!(!progress(partial, 3).2);
    }
}

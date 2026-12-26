use rtmp_check::{builtin, diagnose, logbook, Options};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct NetworkSettings {
    trace: String,
    mtr: bool,
    rdns: bool,
    online_geo: bool,
    mmdb: Option<String>,
    resolver: Option<String>,
    trace_index: Option<usize>,
}
impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            trace: "all".into(),
            mtr: true,
            rdns: true,
            online_geo: false,
            mmdb: None,
            resolver: None,
            trace_index: None,
        }
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    url: String,
    stream_key: Option<String>,
    test: Option<String>,
    input: Option<String>,
    stability: Option<bool>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    bitrate_kbps: Option<u32>,
    push_duration: Option<u64>,
    reconnect: Option<bool>,
    bind_ip: Option<std::net::IpAddr>,
    ip_family: Option<String>,
    username: Option<String>,
    password: Option<String>,
    original: bool,
    confirmed: bool,
    #[serde(default)]
    network: NetworkSettings,
}
const LIMIT: u64 = 65536;
fn execute() -> Result<(), &'static str> {
    logbook::event("WORKER_START", None);
    // The desktop keeps the pipe open as a lifetime signal. Standalone
    // callers still send an unframed JSON request terminated by EOF.
    let framed = std::env::args_os().nth(3).as_deref() == Some(std::ffi::OsStr::new("--framed"));
    let data = if framed {
        let mut header = [0; 4];
        io::stdin()
            .read_exact(&mut header)
            .map_err(|_| "READ_ERROR")?;
        let size = u32::from_be_bytes(header);
        if u64::from(size) > LIMIT {
            return Err("REQUEST_TOO_LARGE");
        }
        let mut data = vec![0; size as usize];
        io::stdin()
            .read_exact(&mut data)
            .map_err(|_| "READ_ERROR")?;
        data
    } else {
        let mut data = Vec::new();
        io::stdin()
            .take(LIMIT + 1)
            .read_to_end(&mut data)
            .map_err(|_| "READ_ERROR")?;
        if data.len() as u64 > LIMIT {
            return Err("REQUEST_TOO_LARGE");
        }
        data
    };
    let req: Request = serde_json::from_slice(&data).map_err(|_| "BAD_REQUEST")?;
    let n = req.network;
    let stability = req.stability.unwrap_or(false) && req.confirmed;
    let duration = if stability {
        req.push_duration.unwrap_or(15)
    } else {
        8
    };
    let extra = if stability { duration.min(60) } else { 0 };
    let options = Options {
        stability,
        width: req.width.unwrap_or(1280),
        height: req.height.unwrap_or(720),
        fps: req.fps.unwrap_or(30),
        bitrate_kbps: req.bitrate_kbps.unwrap_or(3000),
        reconnect: stability && req.reconnect.unwrap_or(false),
        bind_ip: req.bind_ip,
        ip_family: req.ip_family.unwrap_or_else(|| "auto".into()),
        username: req.username,
        password: req.password,
        push_duration: duration,
        push_timeout: 20 + extra,
        global_timeout: 40 + extra,
        no_push: !req.confirmed,
        push_url: req.url,
        stream_key: req.stream_key,
        test_url: req.test,
        input: req.input,
        allow_push_original: req.original,
        yes: req.confirmed,
        trace: n.trace,
        mtr: n.mtr,
        rdns: n.rdns,
        online_geo: n.online_geo,
        mmdb: n.mmdb,
        resolver: n.resolver,
        trace_index: n.trace_index.unwrap_or(0),
        ..Default::default()
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .map_err(|_| "RUNTIME_ERROR")?;
    let rules = builtin();
    let result = rt.block_on(async {
        use tokio::io::AsyncReadExt;
        let mut parent = tokio::io::stdin();
        tokio::select! {
            biased;
            _ = parent.read_u8(), if framed => Err("CHECK_CANCELLED"),
            report = Box::pin(diagnose(options, &rules)) => Ok(report),
        }
    });
    // stdin may still be waiting for the parent on a normal completion.
    rt.shutdown_background();
    let report = result?;
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &report).map_err(|_| "WRITE_ERROR")?;
    output.flush().map_err(|_| "WRITE_ERROR")?;
    logbook::event("WORKER_FINISHED", None);
    Ok(())
}
pub fn run() -> i32 {
    // A desktop parent already reset the files and recorded CHECK_STARTED.
    if std::env::args_os().nth(2).as_deref() != Some(std::ffi::OsStr::new("--log-initialized")) {
        logbook::begin_check();
    }
    match std::thread::Builder::new()
        .name("diagnosis".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(execute)
    {
        Ok(thread) => match thread.join() {
            Ok(Ok(())) => 0,
            Ok(Err(code)) => {
                logbook::event(code, None);
                2
            }
            Err(_) => 2,
        },
        Err(e) => {
            logbook::event("THREAD_ERROR", e.raw_os_error().map(i64::from));
            2
        }
    }
}
#[cfg(feature = "desktop")]
pub async fn launch(
    request: Request,
    cancel: tokio::sync::oneshot::Receiver<()>,
) -> Result<serde_json::Value, &'static str> {
    use std::process::Stdio;
    use tokio::{
        io::AsyncWriteExt,
        time::{timeout, Duration},
    };
    logbook::begin_check();
    let limit = 45
        + if request.stability == Some(true) {
            request.push_duration.unwrap_or(15).min(60)
        } else {
            0
        };
    let data = serde_json::to_vec(&request).map_err(|_| "BAD_REQUEST")?;
    if data.len() as u64 > LIMIT {
        return Err("REQUEST_TOO_LARGE");
    }
    let mut cmd = tokio::process::Command::new(std::env::current_exe().map_err(|_| "EXE_ERROR")?);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd
        .args(["--diagnostic-worker", "--log-initialized", "--framed"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            logbook::event("SPAWN_ERROR", e.raw_os_error().map(i64::from));
            "SPAWN_ERROR"
        })?;
    logbook::event("CHECK_STARTED", child.id().map(i64::from));
    let mut input = child.stdin.take().ok_or("PIPE_ERROR")?;
    let wait = child.wait_with_output();
    tokio::pin!(wait);
    let work = async {
        input
            .write_all(&(data.len() as u32).to_be_bytes())
            .await
            .map_err(|_| "PIPE_ERROR")?;
        input.write_all(&data).await.map_err(|_| "PIPE_ERROR")?;
        let out = (&mut wait).await.map_err(|_| "WAIT_ERROR")?;
        if !out.status.success() {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(signal) = out.status.signal() {
                    logbook::event("WORKER_SIGNAL", Some(signal.into()))
                }
            }
            logbook::event("WORKER_EXIT", out.status.code().map(i64::from));
            return Err("WORKER_EXIT");
        }
        serde_json::from_slice(&out.stdout).map_err(|_| "INVALID_REPORT")
    };
    let reason = tokio::select! {
        biased;
        _ = cancel => "CHECK_CANCELLED",
        result = timeout(Duration::from_secs(limit), work) => match result {
            Ok(result) => return result,
            Err(_) => "WORKER_TIMEOUT",
        }
    };
    // EOF cancels the worker even when the desktop exits unexpectedly.
    // Give it time to drop its sockets and encoder, then kill on drop.
    drop(input);
    let _ = timeout(Duration::from_secs(2), wait).await;
    Err(reason)
}

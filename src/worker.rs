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
    original: bool,
    confirmed: bool,
    #[serde(default)]
    network: NetworkSettings,
}
const LIMIT: u64 = 65536;
fn execute() -> Result<(), &'static str> {
    logbook::event("WORKER_START", None);
    let mut data = Vec::new();
    io::stdin()
        .take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|_| "READ_ERROR")?;
    if data.len() as u64 > LIMIT {
        return Err("REQUEST_TOO_LARGE");
    }
    let req: Request = serde_json::from_slice(&data).map_err(|_| "BAD_REQUEST")?;
    let n = req.network;
    let options = Options {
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
    let report = rt.block_on(Box::pin(diagnose(options, &rules)));
    rt.shutdown_background();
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
pub async fn launch(request: Request) -> Result<serde_json::Value, &'static str> {
    use std::process::Stdio;
    use tokio::{
        io::AsyncWriteExt,
        time::{timeout, Duration},
    };
    logbook::begin_check();
    let data = serde_json::to_vec(&request).map_err(|_| "BAD_REQUEST")?;
    if data.len() as u64 > LIMIT {
        return Err("REQUEST_TOO_LARGE");
    }
    let mut cmd = tokio::process::Command::new(std::env::current_exe().map_err(|_| "EXE_ERROR")?);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd
        .args(["--diagnostic-worker", "--log-initialized"])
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
    let work = async move {
        let mut input = child.stdin.take().ok_or("PIPE_ERROR")?;
        input.write_all(&data).await.map_err(|_| "PIPE_ERROR")?;
        drop(input);
        let out = child.wait_with_output().await.map_err(|_| "WAIT_ERROR")?;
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
    timeout(Duration::from_secs(45), work)
        .await
        .map_err(|_| "WORKER_TIMEOUT")?
}

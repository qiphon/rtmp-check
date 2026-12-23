// Persist only internal event codes and numeric diagnostics, never request or report bodies.
use serde_json::json;
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};
fn directory() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
    };
    base.filter(|p| p.is_absolute())
        .map(|p| p.join("rtmp-check/logs"))
}
fn write(value: serde_json::Value) -> io::Result<()> {
    let dir = directory().ok_or(io::ErrorKind::NotFound)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join("diagnostic.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() >= 1024 * 1024) {
        let backup = dir.join("diagnostic.previous.log");
        let _ = fs::remove_file(&backup);
        let _ = fs::rename(&path, backup);
    }
    let mut opts = fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut line =
        json!({"time":chrono::Utc::now().to_rfc3339(),"version":env!("CARGO_PKG_VERSION"),
 "os":std::env::consts::OS,"pid":std::process::id(),"event":value})
        .to_string();
    line.push('\n');
    opts.open(path)?.write_all(line.as_bytes())
}
pub fn event(code: &'static str, number: Option<i64>) {
    let _ = write(json!({"code":code,"value":number}));
}
pub(crate) fn stage(stage: &str, status: &str, code: Option<&'static str>) {
    let _ = write(json!({"stage":stage,"status":status,"code":code}));
}
pub fn install() {
    std::panic::set_hook(Box::new(|info| {
        let location = info.location().map(|p| {
            format!(
                "{}:{}:{}",
                p.file().rsplit(['/', '\\']).next().unwrap_or("?"),
                p.line(),
                p.column()
            )
        });
        let _ = write(json!({"code":"RUST_PANIC","location":location}));
    }));
}
#[cfg(feature = "desktop")]
pub fn recent() -> Result<String, ()> {
    use std::io::{Read, Seek, SeekFrom};
    let path = directory().ok_or(())?.join("diagnostic.log");
    let mut file = fs::File::open(&path).map_err(|_| ())?;
    let size = file.metadata().map_err(|_| ())?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(65536)))
        .map_err(|_| ())?;
    let mut bytes = vec![];
    file.take(65536).read_to_end(&mut bytes).map_err(|_| ())?;
    Ok(format!(
        "{}\n{}",
        path.display(),
        String::from_utf8_lossy(&bytes)
    ))
}

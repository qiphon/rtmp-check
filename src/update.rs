// Adapted from qiphon/autobackup's desktop updater. Only the backend selects URLs,
// digests and installation paths. The UI confirms a previously checked build ID.
use flate2::read::{DeflateDecoder, GzDecoder};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tempfile::NamedTempFile;
type Result<T> = std::result::Result<T, &'static str>;
const REPO: &str = "https://github.com/qiphon/rtmp-check";
const API: &str = "https://api.github.com/repos/qiphon/rtmp-check/releases?per_page=30";
const LINUX: &str = "rtmp-check-linux-x86_64.tar.gz";
const WINDOWS: &str = "rtmp-check-windows-x86_64.zip";
const INVALID: &str = "更新文件校验失败，已停止升级。";
const NETWORK: &str = "无法连接 GitHub，请检查网络后重试。";
const WRITE: &str = "无法写入程序目录，请将软件移至可写目录并检查剩余空间。";
const MAX_SIZE: u64 = 64 * 1024 * 1024;

fn package() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some(WINDOWS),
        ("linux", "x86_64") => Some(LINUX),
        _ => None,
    }
}
fn installed() -> u64 {
    option_env!("GITHUB_RUN_ID")
        .and_then(|id| id.parse().ok())
        .unwrap_or(0)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}
#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}
#[derive(Deserialize)]
struct Manifest {
    tag: String,
    build: String,
    channel: String,
    files: Vec<FileInfo>,
}
#[derive(Deserialize, Clone)]
struct FileInfo {
    name: String,
    size: u64,
    sha256: String,
    exe_size: u64,
    exe_sha256: String,
}
#[derive(Serialize, Clone)]
pub struct Update {
    tag: String,
    build: String,
    size: u64,
    #[serde(skip)]
    file: FileInfo,
}
fn valid_tag(tag: &str) -> bool {
    tag.starts_with('v')
        && tag.len() <= 100
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn latest(releases: Vec<Release>, name: &str, current: u64) -> Option<(String, u64, Asset)> {
    let prefix = format!("{REPO}/actions/runs/");
    releases
        .into_iter()
        .filter_map(|r| {
            let body = r.body?;
            if r.draft
                || !valid_tag(&r.tag_name)
                || !body.lines().any(|s| s == "Update-Channel: desktop")
            {
                return None;
            }
            let id = body
                .split_whitespace()
                .find_map(|v| v.strip_prefix(&prefix)?.parse::<u64>().ok())?;
            if id <= current
                || !r
                    .assets
                    .iter()
                    .any(|a| a.name == "updates.json" && a.state == "uploaded")
            {
                return None;
            }
            let asset = r
                .assets
                .into_iter()
                .find(|a| a.name == name && a.state == "uploaded")?;
            Some((r.tag_name, id, asset))
        })
        .max_by_key(|r| r.1)
}
fn select(
    manifest: Manifest,
    tag: &str,
    name: &str,
    current: u64,
    expected: Option<(u64, Asset)>,
) -> Result<Option<Update>> {
    if !valid_tag(tag) || manifest.tag != tag {
        return Err(INVALID);
    }
    if manifest.channel != "desktop" {
        return Ok(None);
    }
    let id = manifest.build.parse::<u64>().map_err(|_| INVALID)?;
    if id <= current {
        return Ok(None);
    }
    let file = manifest
        .files
        .into_iter()
        .find(|f| f.name == name)
        .ok_or(INVALID)?;
    if !(1..=MAX_SIZE).contains(&file.size)
        || !(1..=MAX_SIZE * 2).contains(&file.exe_size)
        || !valid_hash(&file.sha256)
        || !valid_hash(&file.exe_sha256)
    {
        return Err(INVALID);
    }
    if let Some((build, asset)) = expected {
        if id != build
            || asset.size != file.size
            || asset
                .digest
                .as_ref()
                .is_some_and(|s| s != &format!("sha256:{}", file.sha256))
        {
            return Err(INVALID);
        }
    }
    Ok(Some(Update {
        tag: tag.into(),
        build: manifest.build,
        size: file.size,
        file,
    }))
}
fn client(seconds: u64) -> Result<Client> {
    Client::builder()
        .user_agent("rtmp-check-updater")
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(seconds))
        .redirect(reqwest::redirect::Policy::custom(|a| {
            let u = a.url();
            if a.previous().len() < 5
                && u.scheme() == "https"
                && matches!(
                    u.host_str(),
                    Some(
                        "github.com"
                            | "api.github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(|_| NETWORK)
}
async fn bytes(mut res: reqwest::Response, limit: u64, counter: &AtomicU64) -> Result<Vec<u8>> {
    if res.content_length().is_some_and(|v| v > limit) {
        return Err(INVALID);
    }
    let mut data = vec![];
    while let Some(chunk) = res.chunk().await.map_err(|_| NETWORK)? {
        if data.len() + chunk.len() > limit as usize {
            return Err(INVALID);
        }
        counter.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
async fn metadata(http: &Client, url: &str) -> Result<Vec<u8>> {
    let res = http.get(url).send().await.map_err(|_| NETWORK)?;
    if res.status() != StatusCode::OK {
        return Err(NETWORK);
    }
    bytes(res, 2_000_000, &AtomicU64::new(0)).await
}
fn url(tag: &str, name: &str) -> String {
    format!("{REPO}/releases/download/{tag}/{name}")
}
async fn discover() -> Result<Option<Update>> {
    let http = client(10)?;
    let name = package().ok_or("当前平台不支持应用内升级。")?;
    let current = installed();
    let primary = metadata(&http, API)
        .await
        .ok()
        .and_then(|data| serde_json::from_slice::<Vec<Release>>(&data).ok());
    if let Some(releases) = primary {
        let Some((tag, id, asset)) = latest(releases, name, current) else {
            return Ok(None);
        };
        let raw = metadata(&http, &url(&tag, "updates.json")).await?;
        return select(
            serde_json::from_slice(&raw).map_err(|_| INVALID)?,
            &tag,
            name,
            current,
            Some((id, asset)),
        );
    }
    // API rate limiting: the public release feed works without credentials.
    let feed = metadata(&http, &format!("{REPO}/releases.atom")).await?;
    let prefix = format!("href=\"{REPO}/releases/tag/");
    let text = String::from_utf8_lossy(&feed);
    for entry in text.split("<entry>").skip(1).take(5) {
        let Some(tag) = entry
            .split_once(&prefix)
            .and_then(|(_, v)| v.split('"').next())
            .filter(|s| valid_tag(s))
        else {
            continue;
        };
        let raw = metadata(&http, &url(tag, "updates.json")).await?;
        let m: Manifest = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
        if m.channel == "desktop" {
            return select(m, tag, name, current, None);
        }
    }
    Err(NETWORK)
}

fn hash(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
async fn download(
    http: &Client,
    link: &str,
    file: &FileInfo,
    progress: &AtomicU64,
) -> Result<Vec<u8>> {
    let size = file.size;
    let parallel = async {
        let parts = (0..4).map(|i| async move {
            let start = size * i / 4;
            let end = size * (i + 1) / 4 - 1;
            let res = http
                .get(link)
                .header("Range", format!("bytes={start}-{end}"))
                .send()
                .await
                .map_err(|_| NETWORK)?;
            let expected = format!("bytes {start}-{end}/{size}");
            if res.status() != StatusCode::PARTIAL_CONTENT
                || res
                    .headers()
                    .get("Content-Range")
                    .and_then(|h| h.to_str().ok())
                    != Some(expected.as_str())
            {
                return Err(INVALID);
            }
            let part = bytes(res, end - start + 1, progress).await?;
            if part.len() as u64 != end - start + 1 {
                return Err(INVALID);
            }
            Ok(part)
        });
        futures::future::try_join_all(parts)
            .await
            .map(|v| v.concat())
    };
    if size >= 1024 * 1024 {
        if let Ok(data) = parallel.await {
            if hash(&data) == file.sha256 {
                return Ok(data);
            }
        }
    }
    progress.store(0, Ordering::Relaxed);
    let resp = http.get(link).send().await.map_err(|_| NETWORK)?;
    if resp.status() != StatusCode::OK {
        return Err(NETWORK);
    }
    let data = bytes(resp, size, progress).await?;
    if data.len() as u64 != size || hash(&data) != file.sha256 {
        return Err(INVALID);
    }
    Ok(data)
}

// Read only the fixed first member generated by build.yml. Never extract a path
// supplied by an archive. Both archive and decompressed executable are hashed.
fn payload<'a>(data: &'a [u8], file: &FileInfo) -> Result<Box<dyn Read + 'a>> {
    match file.name.as_str() {
        LINUX => {
            let mut reader = GzDecoder::new(data);
            let mut header = [0; 512];
            reader.read_exact(&mut header).map_err(|_| INVALID)?;
            if !header.starts_with(b"rtmp-check\0") || header[156] != b'0' {
                return Err(INVALID);
            }
            let len = std::str::from_utf8(&header[124..136])
                .map_err(|_| INVALID)?
                .trim_matches([' ', '\0']);
            if u64::from_str_radix(len, 8).ok() != Some(file.exe_size) {
                return Err(INVALID);
            }
            Ok(Box::new(reader))
        }
        WINDOWS => {
            if data.len() < 30 || !data.starts_with(b"PK\x03\x04") {
                return Err(INVALID);
            }
            let field = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]) as usize;
            let end = 30 + field(26);
            if data.get(30..end) != Some(b"rtmp-check.exe".as_slice()) || field(6) & 9 != 0 {
                return Err(INVALID);
            }
            let body = data.get(end + field(28)..).ok_or(INVALID)?;
            match field(8) {
                8 => Ok(Box::new(DeflateDecoder::new(body))),
                0 => Ok(Box::new(body)),
                _ => Err(INVALID),
            }
        }
        _ => Err(INVALID),
    }
}
fn stage(dir: &Path, data: &[u8], file: &FileInfo) -> Result<NamedTempFile> {
    if data.len() as u64 != file.size || hash(data) != file.sha256 {
        return Err(INVALID);
    }
    let mut reader = payload(data, file)?.take(file.exe_size);
    let mut temp = NamedTempFile::new_in(dir).map_err(|_| WRITE)?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 32768];
    loop {
        let n = reader.read(&mut buf).map_err(|_| INVALID)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        temp.write_all(&buf[..n]).map_err(|_| WRITE)?;
    }
    if reader.limit() != 0 || hex::encode(digest.finalize()) != file.exe_sha256 {
        return Err(INVALID);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))
            .map_err(|_| WRITE)?;
    }
    temp.as_file().sync_all().map_err(|_| WRITE)?;
    Ok(temp)
}

const UPDATE_BUSY: &str = "另一实例正在安装更新。";

struct UpdateLock(fs::File);

impl UpdateLock {
    fn acquire(path: &Path) -> Result<Self> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .read(true)
            .open(path)
            .map_err(|_| WRITE)?;
        file.try_lock().map_err(|err| match err {
            fs::TryLockError::WouldBlock => UPDATE_BUSY,
            fs::TryLockError::Error(_) => WRITE,
        })?;
        Ok(Self(file))
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        // On Linux, a concurrent fork can keep the same open file description
        // alive until exec. Closing our descriptor alone can leave it locked.
        let _ = self.0.unlock();
    }
}

// Keep the previous executable in a reserved directory on the same volume.
// Windows permits renaming a running executable but not overwriting its image.
async fn replace(exe: &Path, temp: NamedTempFile, build: &str) -> Result<()> {
    let dir = exe.parent().ok_or(WRITE)?;
    let reserved = dir.join(format!(
        ".{}.rollback",
        exe.file_name().and_then(|n| n.to_str()).ok_or(WRITE)?
    ));
    fs::create_dir_all(&reserved).map_err(|_| WRITE)?;
    let _guard = UpdateLock::acquire(&reserved.join("update.lock"))?;
    let previous = reserved.join("previous");
    #[cfg(windows)]
    fs::rename(exe, &previous).map_err(|_| WRITE)?;
    #[cfg(unix)]
    {
        if previous.exists() {
            fs::remove_file(&previous).map_err(|_| WRITE)?
        }
        fs::hard_link(exe, &previous).map_err(|_| WRITE)?;
    }
    if temp.into_temp_path().persist(exe).is_err() {
        #[cfg(windows)]
        fs::rename(&previous, exe).map_err(|_| "写入失败，请从 .rollback 目录恢复 previous。")?;
        return Err(WRITE);
    }
    if let Err(reason) = launch(exe, build).await {
        fs::rename(&previous, exe).map_err(|_| "新版未启动，请从回滚目录恢复 previous。")?;
        return Err(reason);
    }
    Ok(())
}

const SPAWN_FAILED: &str = "无法启动新版程序，已恢复原程序。";
const WRONG_BUILD: &str = "新版启动确认不匹配，已恢复原程序。";
const NO_READY: &str = "未收到新版启动确认，已恢复原程序。";
const READY_TIMEOUT: &str = "新版启动超时，已恢复原程序。";

fn executable_busy(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::ExecutableFileBusy
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)))
}

async fn spawn_updated(exe: &Path, build: &str) -> std::io::Result<tokio::process::Child> {
    use std::process::Stdio;
    // A concurrent fork can retain a writable descriptor until exec, even after
    // we closed our own copy. Retry only a busy image, never a started child.
    let mut delays = [10, 20, 40, 80, 160, 320].into_iter();
    loop {
        let result = tokio::process::Command::new(exe)
            .env("RTMP_CHECK_RESTART", build)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        match result {
            Err(e) if executable_busy(&e) => {
                let Some(ms) = delays.next() else {
                    return Err(e);
                };
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            other => return other,
        }
    }
}

async fn launch(exe: &Path, build: &str) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut child = spawn_updated(exe, build).await.map_err(|error| {
        #[cfg(test)]
        eprintln!("Update spawn failed: {error}");
        #[cfg(not(test))]
        rtmp_check::logbook::event("UPDATE_SPAWN_FAILED", error.raw_os_error().map(i64::from));
        SPAWN_FAILED
    })?;
    let mut line = String::new();
    let reason = if let Some(pipe) = child.stdout.take() {
        let mut input = BufReader::new(pipe);
        match tokio::time::timeout(Duration::from_secs(30), input.read_line(&mut line)).await {
            Ok(Ok(0)) | Ok(Err(_)) => NO_READY,
            Ok(Ok(_)) if line.trim() == format!("READY {build}") => return Ok(()),
            Ok(Ok(_)) => WRONG_BUILD,
            Err(_) => READY_TIMEOUT,
        }
    } else {
        NO_READY
    };
    let _ = child.kill().await;
    let _ = child.wait().await;
    Err(reason)
}

#[cfg(feature = "desktop")]
pub mod desktop {
    use super::*;
    use rtmp_check::logbook;
    use tauri::{AppHandle, State};
    #[derive(Default)]
    pub struct Updater {
        pending: tokio::sync::Mutex<Option<Update>>,
        pub busy: tokio::sync::Mutex<()>,
        downloaded: AtomicU64,
    }
    #[tauri::command]
    pub fn update_info() -> serde_json::Value {
        static READY: std::sync::Once = std::sync::Once::new();
        READY.call_once(|| {
            if installed() > 0
                && std::env::var("RTMP_CHECK_RESTART").ok() == Some(installed().to_string())
            {
                let mut output = std::io::stdout().lock();
                let _ = writeln!(output, "READY {}", installed());
                let _ = output.flush();
            }
        });
        serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"number":option_env!("GITHUB_RUN_NUMBER"),"supported":package().is_some()&&installed()>0})
    }
    #[tauri::command]
    pub async fn check_update(
        state: State<'_, Updater>,
    ) -> std::result::Result<Option<Update>, String> {
        if installed() == 0 {
            return Err("本地构建未启用自动更新。".into());
        }
        let mut pending = state.pending.try_lock().map_err(|_| "更新操作正在进行。")?;
        *pending = None;
        let result = tokio::time::timeout(Duration::from_secs(25), discover())
            .await
            .unwrap_or(Err(NETWORK));
        if result.is_err() {
            logbook::event("UPDATE_CHECK_FAILED", None)
        }
        *pending = result?;
        Ok(pending.clone())
    }
    #[tauri::command]
    pub fn update_progress(state: State<'_, Updater>) -> u64 {
        state.downloaded.load(Ordering::Relaxed)
    }
    async fn apply(update: &Update, progress: &AtomicU64) -> Result<()> {
        let exe = std::env::current_exe().map_err(|_| WRITE)?;
        let dir = exe.parent().ok_or(WRITE)?.to_path_buf();
        let file = update.file.clone();
        let data = download(
            &client(120)?,
            &url(&update.tag, &file.name),
            &file,
            progress,
        )
        .await?;
        let temp = tokio::task::spawn_blocking(move || stage(&dir, &data, &file))
            .await
            .map_err(|_| WRITE)??;
        replace(&exe, temp, &update.build).await
    }
    #[tauri::command]
    pub async fn install_update(
        app: AppHandle,
        state: State<'_, Updater>,
        build: String,
    ) -> std::result::Result<(), String> {
        let _busy = state
            .busy
            .try_lock()
            .map_err(|_| "诊断或更新进行中，请稍后再试。")?;
        let pending = state.pending.try_lock().map_err(|_| "请等待检查完成。")?;
        let update = pending
            .as_ref()
            .filter(|u| u.build == build)
            .ok_or("请重新检查更新。")?;
        state.downloaded.store(0, Ordering::Relaxed);
        logbook::event("UPDATE_START", None);
        if let Err(e) = apply(update, &state.downloaded).await {
            logbook::event("UPDATE_FAILED", None);
            return Err(e.into());
        }
        logbook::event("UPDATE_RESTART", None);
        app.exit(0);
        Ok(())
    }
}
#[cfg(feature = "desktop")]
pub use desktop::Updater;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn release(build: u64, channel: &str, draft: bool) -> Release {
        serde_json::from_value(
            json!({"tag_name":format!("v1.1.0-preview.{build}"),"draft":draft,
 "body":format!("Build: {REPO}/actions/runs/{build}\nUpdate-Channel: {channel}"),
 "assets":[{"state":"uploaded","name":"updates.json","size":230},
 {"state":"uploaded","name":LINUX,"size":42,"digest":format!("sha256:{}","a".repeat(64))}]}),
        )
        .unwrap()
    }
    fn manifest() -> Manifest {
        Manifest {
            tag: "v1.1.0-preview.12".into(),
            build: "12".into(),
            channel: "desktop".into(),
            files: vec![FileInfo {
                name: LINUX.into(),
                size: 42,
                sha256: "a".repeat(64),
                exe_size: 100,
                exe_sha256: "b".repeat(64),
            }],
        }
    }
    #[test]
    fn versions() {
        let releases = vec![
            release(14, "manual", false),
            release(12, "desktop", false),
            release(15, "desktop", true),
            release(11, "desktop", false),
        ];
        let (tag, id, asset) = latest(releases, LINUX, 10).unwrap();
        assert_eq!(id, 12);
        assert!(latest(vec![release(12, "desktop", false)], LINUX, 12).is_none());
        assert!(latest(vec![release(12, "desktop", false)], WINDOWS, 10).is_none());
        assert!(
            select(manifest(), &tag, LINUX, 11, Some((id, asset.clone())))
                .unwrap()
                .is_some()
        );
        assert!(select(manifest(), &tag, LINUX, 11, Some((13, asset.clone()))).is_err());
        let mut bad = manifest();
        bad.files[0].sha256 = "c".repeat(64);
        assert!(select(bad, &tag, LINUX, 11, Some((id, asset))).is_err());
        assert!(select(manifest(), "../fake", LINUX, 11, None).is_err());
        assert!(select(manifest(), &tag, LINUX, 12, None).unwrap().is_none());
    }
    #[tokio::test]
    async fn range_and_fallback() {
        use axum::{
            http::{HeaderMap, StatusCode},
            response::IntoResponse,
            routing::get,
            Router,
        };
        use std::sync::Arc;
        let data = Arc::new((0..1_048_580).map(|v| (v % 251) as u8).collect::<Vec<_>>());
        let mut file = manifest().files.remove(0);
        file.size = data.len() as u64;
        file.sha256 = hash(&data);
        for ranges in [true, false] {
            let hits = Arc::new(AtomicU64::new(0));
            let handler = {
                let hits = hits.clone();
                let data = data.clone();
                move |headers: HeaderMap| {
                    let data = data.clone();
                    let hits = hits.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        if let Some(h) = headers.get("Range").filter(|_| ranges) {
                            let (a, b) = h.to_str().unwrap()[6..].split_once('-').unwrap();
                            let (a, b) = (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap());
                            return (
                                StatusCode::PARTIAL_CONTENT,
                                [("Content-Range", format!("bytes {a}-{b}/{}", data.len()))],
                                data[a..=b].to_vec(),
                            )
                                .into_response();
                        }
                        data.to_vec().into_response()
                    }
                }
            };
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = server.local_addr().unwrap();
            let task = tokio::spawn(async move {
                axum::serve(server, Router::new().route("/", get(handler)))
                    .await
                    .unwrap()
            });
            let n = AtomicU64::new(0);
            let http = Client::builder().no_proxy().build().unwrap();
            let url = format!("http://{addr}/");
            assert_eq!(download(&http, &url, &file, &n).await.unwrap(), *data);
            assert_eq!(n.load(Ordering::Relaxed), file.size);
            if ranges {
                assert_eq!(hits.load(Ordering::Relaxed), 4)
            } else {
                assert!(hits.load(Ordering::Relaxed) >= 2)
            }
            let mut bad = file.clone();
            bad.sha256 = "0".repeat(64);
            assert!(download(&http, &url, &bad, &n).await.is_err());
            task.abort();
        }
    }
    #[cfg(unix)]
    #[test]
    fn ci_archives() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in ["rtmp-check", "rtmp-check.exe"] {
            fs::write(root.join(name), vec![b'X'; 10000]).unwrap()
        }
        let runner = |prog: &str, args: &[&str]| {
            assert!(Command::new(prog)
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success())
        };
        runner("tar", &["-czf", LINUX, "rtmp-check"]);
        runner("zip", &["-qXj", WINDOWS, "rtmp-check.exe"]);
        assert!(Command::new("python3")
            .args([
                ".github/scripts/update_manifest.py",
                root.to_str().unwrap(),
                "v1.1.0-preview.12",
                "desktop"
            ])
            .env("GITHUB_RUN_ID", "12")
            .status()
            .unwrap()
            .success());
        let m: Manifest =
            serde_json::from_slice(&fs::read(root.join("updates.json")).unwrap()).unwrap();
        for mut file in m.files {
            let archive = fs::read(root.join(&file.name)).unwrap();
            let temp = stage(root, &archive, &file).unwrap();
            assert_eq!(fs::read(temp.path()).unwrap(), vec![b'X'; 10000]);
            assert!(stage(root, &archive[1..], &file).is_err());
            file.exe_sha256 = "0".repeat(64);
            assert!(stage(root, &archive, &file).is_err())
        }
    }
    #[cfg(unix)]
    fn staged_script(dir: &Path, body: &str) -> NamedTempFile {
        use std::os::unix::fs::PermissionsExt;
        let mut temp = NamedTempFile::new_in(dir).unwrap();
        writeln!(temp, "#!/bin/sh\n{body}").unwrap();
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))
            .unwrap();
        temp
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn update_lock_released_with_inherited_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update.lock");
        let guard = UpdateLock::acquire(&path).unwrap();
        // dup shares the lock just like fork, without relying on fork timing.
        let inherited = guard.0.try_clone().unwrap();
        assert!(matches!(UpdateLock::acquire(&path), Err(UPDATE_BUSY)));
        drop(guard);
        let _next = UpdateLock::acquire(&path).unwrap();
        drop(inherited);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn concurrent_update_leaves_executable_and_backup_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("demo");
        let reserved = dir.path().join(".demo.rollback");
        fs::create_dir(&reserved).unwrap();
        fs::write(&exe, "old").unwrap();
        fs::write(reserved.join("previous"), "backup").unwrap();
        let _guard = UpdateLock::acquire(&reserved.join("update.lock")).unwrap();
        let temp = staged_script(dir.path(), "echo READY 12");
        assert_eq!(replace(&exe, temp, "12").await, Err(UPDATE_BUSY));
        assert_eq!(fs::read_to_string(&exe).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(reserved.join("previous")).unwrap(),
            "backup"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restart_or_restore() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("demo");
        fs::write(&exe, "old").unwrap();
        for (body, reason) in [("echo READY 99", WRONG_BUILD), ("exit 1", NO_READY)] {
            let result = replace(&exe, staged_script(dir.path(), body), "12").await;
            assert_eq!(result, Err(reason));
            assert_eq!(fs::read_to_string(&exe).unwrap(), "old");
        }
        let temp = staged_script(dir.path(), "echo READY $RTMP_CHECK_RESTART");
        replace(&exe, temp, "12").await.unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".demo.rollback/previous")).unwrap(),
            "old"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn restart_with_busy_executable() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("demo");
        fs::write(&exe, "old").unwrap();
        let temp = staged_script(dir.path(), "echo READY $RTMP_CHECK_RESTART");
        let writer = temp.as_file().try_clone().unwrap();
        // Poll replace first, so the first spawn must encounter ETXTBSY.
        let (result, ()) = tokio::join!(
            biased;
            replace(&exe, temp, "12"),
            async { drop(writer) }
        );
        result.unwrap();
        let installed = fs::read(&exe).unwrap();
        let blocked = staged_script(dir.path(), "echo READY 13");
        let writer = blocked.as_file().try_clone().unwrap();
        let result = replace(&exe, blocked, "13").await;
        drop(writer);
        assert_eq!(result, Err(SPAWN_FAILED));
        assert_eq!(fs::read(&exe).unwrap(), installed);
    }
}

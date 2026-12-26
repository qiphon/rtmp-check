// Release builds carry both executables. Only extract the tool a check needs,
// in its own private directory, and keep it alive through process exit.
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
};
use tempfile::TempDir;

pub(super) struct Tool {
    pub(super) path: PathBuf,
    _dir: Option<TempDir>,
}

impl Tool {
    pub(super) async fn resolve(name: &'static str, configured: &str) -> Result<Self, ()> {
        if configured != name {
            return Ok(Self {
                path: configured.into(),
                _dir: None,
            });
        }
        let result = tokio::task::spawn_blocking(move || unpack(name))
            .await
            .map_err(|_| ())?;
        result.map_err(|error| {
            crate::logbook::event("MEDIA_EXTRACT_FAILED", error.raw_os_error().map(i64::from));
        })
    }
}

fn unpack(name: &str) -> io::Result<Tool> {
    let (data, digest): (&[u8], &str) = match name {
        "ffmpeg" => (
            include_bytes!("../media-bin/ffmpeg.gz"),
            include_str!("../media-bin/ffmpeg.sha256"),
        ),
        "ffprobe" => (
            include_bytes!("../media-bin/ffprobe.gz"),
            include_str!("../media-bin/ffprobe.sha256"),
        ),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    extract(name, data, digest)
}

fn extract(name: &str, data: &[u8], digest: &str) -> io::Result<Tool> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("rtmp-check-");
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(0o700));
    let dir = builder.tempdir()?;
    let path = dir
        .path()
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let mut file = fs::File::create_new(&path)?;
    let mut reader = GzDecoder::new(data);
    let mut hash = Sha256::new();
    let mut buf = [0u8; 32768];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n])?;
    }
    if hex::encode(hash.finalize()) != digest.trim() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(0o700))?;
    drop(file);
    Ok(Tool {
        path,
        _dir: Some(dir),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_executables_are_removed_after_use() {
        for name in ["ffmpeg", "ffprobe"] {
            let first = unpack(name).unwrap();
            let second = unpack(name).unwrap();
            assert_ne!(first.path, second.path);
            let path = first.path.clone();
            assert!(path.is_file());
            #[cfg(unix)]
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o700
            );
            drop(first);
            assert!(!path.exists());
            assert!(second.path.is_file());
        }
    }

    #[test]
    fn damaged_media_never_executes() {
        let data = include_bytes!("../media-bin/ffmpeg.gz");
        assert!(extract("ffmpeg", data, "bad digest").is_err());
        assert!(extract("ffmpeg", &data[..8], "truncated").is_err());
    }

    #[tokio::test]
    async fn explicit_tool_override_is_preserved() {
        let tool = Tool::resolve("ffmpeg", "other/ffmpeg").await.unwrap();
        assert_eq!(tool.path, std::path::Path::new("other/ffmpeg"));
        assert!(tool._dir.is_none());
    }
}

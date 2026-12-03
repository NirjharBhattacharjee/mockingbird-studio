//! The video-making harness. No Apple code: CI builds and tests it on macOS,
//! Linux and Windows.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

/// Replaces `path` with `bytes` so that a crash leaves either the old file or
/// the new one, never half of it: write a temporary file beside it, flush it
/// to disk, then rename it over `path`.
// ponytail: one temporary name per file, so two writers of the same file race;
// add the process and thread to the name if a file ever gets two writers.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let mut file = File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)?;
    // The rename lives in the folder: flush it too. Windows can't open a folder
    // as a file, and its rename is already durable once it returns.
    #[cfg(unix)]
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(test: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("studio-harness-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn writes_then_replaces_and_leaves_nothing_behind() {
        let dir = folder("replace");
        let path = dir.join("plan.json");
        write_atomic(&path, b"{\"try\": 1}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{\"try\": 1}");
        write_atomic(&path, b"{\"try\": 2}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{\"try\": 2}");
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["plan.json"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_folder_is_an_error_not_a_panic() {
        let dir = folder("missing");
        let err = write_atomic(&dir.join("gone").join("plan.json"), b"{}").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(write_atomic(Path::new("/"), b"{}").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}

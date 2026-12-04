//! The video-making harness. No Apple code: CI builds and tests it on macOS,
//! Linux and Windows.

pub mod agent;
pub mod checks;
pub mod inject;
pub mod make;
pub mod making;
pub mod mix;
pub mod noise;
pub mod picture;
pub mod prompts;
pub mod redo;
pub mod review;
pub mod run;
pub mod sound;
pub mod story;
pub mod trial;
pub mod video;

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

/// Replaces `path` with `bytes` so that a crash leaves either the old file or
/// the new one, never half of it: write a temporary file beside it, flush it
/// to disk, then rename it over `path`. If writing, flushing or renaming
/// fails, the temporary file is removed. If flushing the folder fails after
/// the rename, the new file is already in place but this still returns the
/// error: the rename may not survive a power cut.
///
/// core's `store::write` does the same for the app; the harness can't depend
/// on core, which is Mac-only.
// ponytail: one temporary name per file, so two writers of the same file race;
// add the process and thread to the name if a file ever gets two writers.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let written = File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // The rename lives in the folder: flush it too. Windows can't open a folder
    // as a file; there the rename is atomic, but std doesn't make it write
    // through to disk.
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
        // A rename that fails takes its temporary file with it.
        fs::create_dir_all(dir.join("plan.json").join("full")).unwrap();
        assert!(write_atomic(&dir.join("plan.json"), b"{}").is_err());
        assert!(!dir.join("plan.json.tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}

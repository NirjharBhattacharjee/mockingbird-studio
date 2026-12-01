//! Generic passwords in the macOS Keychain, one service per kind of secret
//! so that two items with the same name never meet. Nothing here logs or
//! returns an item except to the caller that asked for it.
//!
//! A debug build that sets `MOCKINGBIRD_STUDIO_KEYCHAIN_DIR` keeps each item
//! in a file instead: Google's tokens at `<dir>/<account>`, as the tests
//! have always written them, and every other service at
//! `<dir>/<service>/<account>`. A release build always uses the Keychain.

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use crate::project::Result;

/// Google's refresh tokens, one item per channel label.
pub(crate) const TOKENS: &str = "mockingbird-studio";
/// Platforms' stream keys, one item per platform name.
pub(crate) const STREAM_KEYS: &str = "mockingbird-studio-stream-key";

fn file(service: &str, account: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(crate::youtube::test_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR")?);
    Some(if service == TOKENS {
        dir.join(account)
    } else {
        dir.join(service).join(account)
    })
}

pub(crate) fn save(service: &str, account: &str, bytes: &[u8]) -> Result<()> {
    match file(service, account) {
        Some(path) => {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(path)
                .and_then(|mut f| f.write_all(bytes))
                .map_err(|e| e.to_string())
        }
        None => security_framework::passwords::set_generic_password(service, account, bytes)
            .map_err(|e| format!("can't save to the Keychain: {e}")),
    }
}

pub(crate) fn load(service: &str, account: &str) -> Result<Option<Vec<u8>>> {
    match file(service, account) {
        Some(path) => match fs::read(path) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        },
        None => match security_framework::passwords::get_generic_password(service, account) {
            Ok(b) => Ok(Some(b)),
            // errSecItemNotFound
            Err(e) if e.code() == -25300 => Ok(None),
            Err(e) => Err(format!("can't read the Keychain: {e}")),
        },
    }
}

/// Deletes the item. One that isn't there is not an error.
pub(crate) fn delete(service: &str, account: &str) -> Result<()> {
    match file(service, account) {
        Some(path) => match fs::remove_file(path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
        None => match security_framework::passwords::delete_generic_password(service, account) {
            Err(e) if e.code() != -25300 => Err(format!("can't delete from the Keychain: {e}")),
            _ => Ok(()),
        },
    }
}

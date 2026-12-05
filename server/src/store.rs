//! The server's store: `<home>/server.db` and the videos' folders beside
//! it. A token is kept only as its SHA-256; ids are made here from the
//! operating system's randomness, so no path is built from what a client
//! sent.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The schema's version, in SQLite's `user_version`.
const VERSION: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    token_hash BLOB NOT NULL,
    made_ms INTEGER NOT NULL
);
CREATE TABLE videos (
    id TEXT PRIMARY KEY,
    owner INTEGER NOT NULL REFERENCES users(id),
    state TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    made_ms INTEGER NOT NULL,
    finished_ms INTEGER,
    deleted_ms INTEGER,
    failure TEXT
);
CREATE INDEX videos_owner ON videos(owner);
";

/// A video waiting for its recording.
pub const UPLOADING: &str = "uploading";
/// A video whose recording has all arrived and matched its SHA-256.
pub const UPLOADED: &str = "uploaded";
/// A video that failed; `failure` says what to do.
pub const FAILED: &str = "failed";

/// What the upload route needs of a video.
pub struct Upload {
    pub id: String,
    pub state: String,
    pub size: u64,
    pub sha256: String,
    pub failure: Option<String>,
}

pub struct Store {
    db: Connection,
    home: PathBuf,
}

/// A failure, as the sentence to show.
type Result<T> = std::result::Result<T, String>;

fn db_err(e: rusqlite::Error) -> String {
    format!("The server's database failed ({e}).")
}

impl Store {
    /// Opens `<home>/server.db`, making it on first use. `home` must exist.
    pub fn open(home: &Path) -> Result<Store> {
        let home = home
            .canonicalize()
            .map_err(|e| format!("Couldn't open the server's home {} ({e}).", home.display()))?;
        let db = Connection::open(home.join("server.db")).map_err(db_err)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(db_err)?;
        db.pragma_update(None, "foreign_keys", true)
            .map_err(db_err)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(db_err)?;
        match version {
            0 => db
                .execute_batch(&format!(
                    "BEGIN; {SCHEMA} PRAGMA user_version = {VERSION}; COMMIT;"
                ))
                .map_err(db_err)?,
            1 => db
                .execute_batch(&format!(
                    "BEGIN; ALTER TABLE videos ADD COLUMN failure TEXT; PRAGMA user_version = {VERSION}; COMMIT;"
                ))
                .map_err(db_err)?,
            VERSION => {}
            v => {
                return Err(format!(
                    "{} was made by a newer server (schema {v}); run that server.",
                    home.join("server.db").display()
                ));
            }
        }
        Ok(Store { db, home })
    }

    /// A video's folder. `id` comes from this store, never a client.
    pub fn folder(&self, id: &str) -> PathBuf {
        self.home.join("videos").join(id)
    }

    /// Makes a person called `name` and returns their token, which is kept
    /// nowhere: only its hash is stored.
    pub fn add_user(&self, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the person a name.".into());
        }
        let token = hex(&random::<32>()?);
        let made = self
            .db
            .execute(
                "INSERT INTO users (name, token_hash, made_ms) VALUES (?1, ?2, ?3)",
                params![name, hash(&token), now_ms()],
            )
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _)
                    if f.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    format!("There's already a person called {name}.")
                }
                e => db_err(e),
            });
        made.map(|_| token)
    }

    /// Removes the person called `name` and every video of theirs, files
    /// and rows. Returns how many videos went.
    pub fn remove_user(&mut self, name: &str) -> Result<usize> {
        let tx = self.db.transaction().map_err(db_err)?;
        let Some(user): Option<i64> = tx
            .query_row("SELECT id FROM users WHERE name = ?1", [name.trim()], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_err)?
        else {
            return Err(format!("There's no person called {}.", name.trim()));
        };
        let ids: Vec<String> = tx
            .prepare("SELECT id FROM videos WHERE owner = ?1")
            .and_then(|mut s| s.query_map([user], |r| r.get(0))?.collect())
            .map_err(db_err)?;
        tx.execute("DELETE FROM videos WHERE owner = ?1", [user])
            .map_err(db_err)?;
        tx.execute("DELETE FROM users WHERE id = ?1", [user])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        // After the commit: the rows are gone, so a failure here leaves
        // only files no route reaches.
        for id in &ids {
            match fs::remove_dir_all(self.home.join("videos").join(id)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(format!(
                        "{} is removed, but video {id}'s files couldn't be ({e}). Remove {} by hand.",
                        name.trim(),
                        self.home.join("videos").join(id).display()
                    ));
                }
                _ => {}
            }
        }
        Ok(ids.len())
    }

    /// The person whose token this is. Every stored hash is compared, each
    /// in constant time, so the answer's timing says nothing about which.
    // ponytail: a scan of every person, an indexed lookup if there are
    // thousands.
    pub fn user_of(&self, token: &str) -> Option<i64> {
        let sent = hash(token);
        let mut found = None;
        let mut rows = self
            .db
            .prepare_cached("SELECT id, token_hash FROM users")
            .ok()?;
        let all = rows
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .ok()?;
        for (id, stored) in all.flatten() {
            if same(&stored, &sent) {
                found = Some(id);
            }
        }
        found
    }

    /// A new video's id, folder and row. `write` fills the folder; if it
    /// fails, nothing is kept.
    pub fn add_video(
        &self,
        owner: i64,
        size: u64,
        sha256: &str,
        write: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<String> {
        let id = hex(&random::<16>()?);
        let folder = self.folder(&id);
        let made = fs::create_dir_all(folder.join("in"))
            .and_then(|()| fs::create_dir_all(folder.join("own")))
            .map_err(|e| format!("Couldn't make the video's folder ({e})."))
            .and_then(|()| write(&folder))
            .and_then(|()| {
                self.db
                    .execute(
                        "INSERT INTO videos (id, owner, state, size, sha256, made_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![id, owner, UPLOADING, size as i64, sha256, now_ms()],
                    )
                    .map_err(db_err)
            });
        match made {
            Ok(_) => Ok(id),
            Err(e) => {
                let _ = fs::remove_dir_all(&folder);
                Err(e)
            }
        }
    }

    /// The owner's videos, newest first.
    pub fn videos(&self, owner: i64) -> Result<Vec<Value>> {
        self.db
            .prepare(&format!(
                "{SELECT} WHERE owner = ?1 AND deleted_ms IS NULL ORDER BY made_ms DESC, id"
            ))
            .and_then(|mut s| s.query_map([owner], row)?.collect())
            .map_err(db_err)
    }

    /// One of the owner's videos. Another person's is `None`, as a made-up
    /// id is.
    pub fn video(&self, owner: i64, id: &str) -> Result<Option<Value>> {
        self.db
            .query_row(
                &format!("{SELECT} WHERE owner = ?1 AND id = ?2 AND deleted_ms IS NULL"),
                params![owner, id],
                row,
            )
            .optional()
            .map_err(db_err)
    }

    /// One of the owner's videos, for the upload route.
    pub fn upload(&self, owner: i64, id: &str) -> Result<Option<Upload>> {
        self.db
            .query_row(
                "SELECT id, state, size, sha256, failure FROM videos WHERE owner = ?1 AND id = ?2 AND deleted_ms IS NULL",
                params![owner, id],
                |r| {
                    Ok(Upload {
                        id: r.get(0)?,
                        state: r.get(1)?,
                        size: r.get::<_, i64>(2)? as u64,
                        sha256: r.get(3)?,
                        failure: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)
    }

    /// Moves video `id` to `state`, with the sentence when it failed.
    pub fn set_state(&self, id: &str, state: &str, failure: Option<&str>) -> Result<()> {
        self.db
            .execute(
                "UPDATE videos SET state = ?2, failure = ?3 WHERE id = ?1",
                params![id, state, failure],
            )
            .map(|_| ())
            .map_err(db_err)
    }
}

const SELECT: &str = "SELECT id, state, size, made_ms, finished_ms, failure FROM videos";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "state": r.get::<_, String>(1)?,
        "size": r.get::<_, i64>(2)?,
        "made_ms": r.get::<_, i64>(3)?,
        "finished_ms": r.get::<_, Option<i64>>(4)?,
        "failure": r.get::<_, Option<String>>(5)?,
    }))
}

fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Whether `a` equals `b`, in a time that depends only on their lengths.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

/// `N` bytes from the operating system's randomness.
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("Couldn't read the system's randomness ({e})."))?;
    Ok(bytes)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Store {
        fn folders(&self) -> usize {
            fs::read_dir(self.home.join("videos")).map_or(0, |d| d.count())
        }
    }

    #[test]
    fn same_compares_bytes() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
    }

    #[test]
    fn a_token_is_kept_as_its_hash_and_finds_its_person() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(dir.path()).unwrap();
        let ann = s.add_user("ann").unwrap();
        let bob = s.add_user("bob").unwrap();
        assert_eq!(ann.len(), 64);
        assert_ne!(ann, bob);
        assert!(s.add_user("ann").unwrap_err().contains("already"));
        let (a, b) = (s.user_of(&ann).unwrap(), s.user_of(&bob).unwrap());
        assert_ne!(a, b);
        assert_eq!(s.user_of("nope"), None);
        assert_eq!(s.remove_user("ann").unwrap(), 0);
        assert_eq!(s.user_of(&ann), None);
        assert!(s.remove_user("ann").unwrap_err().contains("no person"));
        // A removed person owns nothing new, and their id isn't reused.
        assert!(s.add_video(a, 1, "ab", |_| Ok(())).is_err());
        assert_eq!(s.folders(), 0);
        let cy = s.add_user("cy").unwrap();
        assert!(s.user_of(&cy).unwrap() > b);
    }

    #[test]
    fn a_first_schema_store_gains_the_failure_column() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        s.db.execute_batch("ALTER TABLE videos DROP COLUMN failure; PRAGMA user_version = 1;")
            .unwrap();
        drop(s);
        let s = Store::open(dir.path()).unwrap();
        let ann = s.user_of(&s.add_user("ann").unwrap()).unwrap();
        let id = s.add_video(ann, 1, "ab", |_| Ok(())).unwrap();
        s.set_state(&id, FAILED, Some("why")).unwrap();
        assert_eq!(s.video(ann, &id).unwrap().unwrap()["failure"], "why");
    }
}

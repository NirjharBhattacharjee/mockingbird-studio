//! Studio's own encoder, from the outside (docs/ENCODER.md). The encoder is
//! `mockingbird-studio encoder` in its own session, started here the way
//! `jobs` starts the runner. It talks through files in
//! `~/.mockingbird-studio/encoder/`: it holds `lock`, writes `status.json`
//! once a second, takes commands from `commands/` and writes a preview
//! picture per layout. Both sides of those files are in this module, so the
//! encoder crate only draws and encodes.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use serde_json::{Value, json};

use crate::jobs;
use crate::live;
use crate::ops::Args;
use crate::project::{Result, Via};
use crate::store;

/// A preview stops by itself this long after the last `preview` call.
pub const PREVIEW_FOR: Duration = Duration::from_secs(10 * 60);
/// A status older than this means the encoder has stopped answering.
const STALE: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(50);

pub fn dir() -> PathBuf {
    store::home().join("encoder")
}

fn lock_path() -> PathBuf {
    dir().join("lock")
}

fn status_path() -> PathBuf {
    dir().join("status.json")
}

/// The pid of an encoder that `start` spawned and that hasn't taken its
/// lock yet.
fn starting_path() -> PathBuf {
    dir().join("starting")
}

fn commands_dir() -> PathBuf {
    dir().join("commands")
}

pub fn preview_path(layout: &str) -> PathBuf {
    dir().join(format!("preview-{layout}.jpg"))
}

/// How long a preview runs unrenewed. Debug builds take
/// `MOCKINGBIRD_STUDIO_PREVIEW_SECONDS`, so a test needn't wait ten minutes.
pub fn preview_for() -> Duration {
    let short = std::env::var("MOCKINGBIRD_STUDIO_PREVIEW_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|_| cfg!(debug_assertions));
    short.map_or(PREVIEW_FOR, Duration::from_secs)
}

/// The encoder's pid while a process holds the lock. A check only: a
/// shared lock, let go at once, so two checkers never see each other.
pub fn running() -> Option<u32> {
    let mut f = File::open(lock_path()).ok()?;
    match f.try_lock_shared() {
        Err(TryLockError::WouldBlock) => {
            let mut pid = String::new();
            let _ = f.read_to_string(&mut pid);
            Some(pid.trim().parse().unwrap_or(0))
        }
        _ => None,
    }
}

/// The encoder's pid while it runs or is starting: what holds jobs and
/// stops a stream starting.
pub fn busy() -> Option<u32> {
    running().or_else(|| {
        let pid: u32 = store::read_json(&starting_path()).ok()?;
        // Not the starting encoder itself, asking whether it may start.
        // SAFETY: signal 0 only asks whether the process exists.
        (pid != std::process::id() && unsafe { libc::kill(pid as i32, 0) } == 0).then_some(pid)
    })
}

/// For the encoder process: takes the lock and writes its pid in it, or
/// says another encoder has it. Tries for a second, because `running`
/// holds a free lock for a moment while it looks.
pub fn take_lock() -> Result<File> {
    let io = |e: std::io::Error| format!("can't open {}: {e}", lock_path().display());
    fs::create_dir_all(commands_dir()).map_err(io)?;
    let mut f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path())
        .map_err(io)?;
    for _ in 0..20 {
        match f.try_lock() {
            Ok(()) => {
                f.set_len(0).map_err(io)?;
                write!(f, "{}", std::process::id()).map_err(io)?;
                return Ok(f);
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(TICK),
            Err(TryLockError::Error(e)) => return Err(io(e)),
        }
    }
    Err(format!(
        "another encoder is running (pid {})",
        running().unwrap_or(0)
    ))
}

/// For the encoder process: writes `status.json` through a temp file and
/// a rename. `updated` and `pid` are added here.
pub fn write_status(mut status: Value) -> Result<()> {
    status["updated"] = json!(Timestamp::now());
    status["pid"] = json!(std::process::id());
    store::write_json(&status_path(), &status)
}

/// For the encoder process: the commands waiting, oldest first, each
/// removed as it's taken, with what each file holds.
pub fn take_commands() -> Vec<(String, Value)> {
    let Ok(dir) = fs::read_dir(commands_dir()) else {
        return vec![];
    };
    let mut names: Vec<String> = dir
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|n| {
            let path = commands_dir().join(&n);
            let body = store::read_json(&path).unwrap_or(Value::Null);
            fs::remove_file(path).ok()?;
            let (_, rest) = n.split_once('-')?;
            Some((rest.strip_suffix(".json")?.to_string(), body))
        })
        .collect()
}

/// Leaves a command for the encoder: `commands/<n>-<name>.json`, where `n`
/// orders them.
pub fn command(name: &str) -> Result<()> {
    command_with(name, json!({}))
}

/// A command with what it needs, such as `record`'s `{"folder": …}`.
pub fn command_with(name: &str, body: Value) -> Result<()> {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    store::write_json(&commands_dir().join(format!("{n:020}-{name}.json")), &body)
}

/// The encoder's status, as it last wrote it, corrected when it has died
/// (no process holds the lock) or stopped answering (a status more than 5
/// seconds old): both are `failed`, with the reason in `error`.
pub fn status() -> Value {
    let mut s: Value = store::read_json(&status_path()).unwrap_or(json!({"state": "stopped"}));
    let updated = s["updated"].as_str().unwrap_or("never").to_string();
    let age = s["updated"]
        .as_str()
        .and_then(|t| t.parse::<Timestamp>().ok())
        .map(|t| Timestamp::now().duration_since(t));
    match running() {
        None if s["state"] != "stopped" && s["state"] != "failed" => {
            s["state"] = json!("failed");
            s["error"] = json!(format!(
                "the encoder stopped without saying why; its last status was at {updated}"
            ));
        }
        None => {}
        Some(pid) if s["pid"] != pid => s = json!({"state": "starting", "pid": pid}),
        Some(_) if age.is_none_or(|a| a.as_secs_f64() > STALE.as_secs_f64()) => {
            s["state"] = json!("failed");
            s["error"] = json!(format!(
                "the encoder is running but hasn't written its status since {updated}"
            ));
        }
        Some(_) => {}
    }
    s
}

/// Why the runner holds jobs while the encoder runs, in any state.
pub fn held() -> Option<String> {
    busy().map(|pid| {
        format!(
            "jobs wait while the encoder runs (pid {pid}); preview on=no stops a preview, and one nobody renews stops by itself"
        )
    })
}

fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + WAIT;
    while !done() {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(TICK);
    }
    true
}

/// The last line the encoder wrote to its log.
fn last_log_line() -> String {
    fs::read_to_string(dir().join("log.txt"))
        .unwrap_or_default()
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("nothing in its log")
        .to_string()
}

/// `preview`: on=yes starts the encoder in its preview state, or keeps a
/// running preview going another ten minutes; on=no stops it. Left out,
/// only says how the encoder is.
pub(crate) fn preview(a: &Args, _: Via) -> Result<Value> {
    match a.opt("on").as_deref() {
        None => Ok(status()),
        Some("yes") => start(),
        Some("no") => stop(),
        Some(o) => Err(format!("on should be yes or no, not {o:?}")),
    }
}

fn start() -> Result<Value> {
    fs::create_dir_all(dir()).map_err(|e| format!("can't make {}: {e}", dir().display()))?;
    // Spawned under the live file's lock, which the runner takes before it
    // starts a job, and named in `starting` until the encoder holds its own
    // lock. The wait happens after the lock is let go.
    let pid = store::locked(&live::live_file(), || {
        if let Some(pid) = busy() {
            command("preview")?;
            return Ok(pid);
        }
        if let Some(why) = live::held() {
            return Err(format!("no preview while a stream is live: {why}"));
        }
        if let Some(why) = live::uploading() {
            return Err(format!("no preview now: {why}"));
        }
        // Old commands were meant for an encoder that has gone.
        let _ = fs::remove_dir_all(commands_dir());
        let pid = jobs::spawn_detached("encoder", &dir().join("log.txt"))?;
        store::write_json(&starting_path(), &pid)?;
        Ok(pid)
    })?;
    // Its own pid in the lock, not an older encoder's on its way out. The
    // runner can't start a job meanwhile: it checks `starting` too.
    let took = wait_for(|| running() == Some(pid));
    let _ = fs::remove_file(starting_path());
    if !took {
        return Err(format!("the encoder didn't start: {}", last_log_line()));
    }
    // Its first status comes once its picture is up.
    wait_for(|| {
        let s = status();
        s["pid"] == pid && s["state"] != "starting" || running().is_none()
    });
    let s = status();
    if s["state"] == "failed" || running().is_none() {
        let why = s["error"]
            .as_str()
            .map_or_else(last_log_line, str::to_string);
        return Err(format!("the encoder didn't start: {why}"));
    }
    Ok(s)
}

fn stop() -> Result<Value> {
    let Some(pid) = running() else {
        return Ok(status());
    };
    let s = status();
    if s["state"] == "live" {
        return Err("the encoder is live; stream_end stops it".into());
    }
    if s["state"] == "failed" {
        // Running but not answering: it won't read a command either.
        let kill = |sig| unsafe { libc::kill(pid as i32, sig) };
        kill(libc::SIGTERM);
        if !wait_for(|| running().is_none()) {
            kill(libc::SIGKILL);
        }
    } else {
        command("stop")?;
    }
    if !wait_for(|| running().is_none()) {
        return Err(format!(
            "the encoder (pid {pid}) didn't stop in {} seconds",
            WAIT.as_secs()
        ));
    }
    Ok(status())
}

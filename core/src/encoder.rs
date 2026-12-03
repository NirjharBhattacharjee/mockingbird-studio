//! Studio's own encoder, from the outside (docs/ENCODER.md). The encoder is
//! `mockingbird-studio encoder` in its own session. With real capture it's
//! started through LaunchServices as a new instance of Studio's bundle, so
//! macOS names Studio as the app capturing (E-S8); the test source needs
//! no permission and is started the way `jobs` starts the runner. It talks through files in
//! `~/.mockingbird-studio/encoder/`: it holds `lock`, writes `status.json`
//! once a second, takes commands from `commands/` and writes a preview
//! picture per layout. Both sides of those files are in this module, so the
//! encoder crate only draws and encodes.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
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
/// How long `stream_end` waits for the encoder to finish its file.
const END_WAIT: Duration = Duration::from_secs(30);
/// How long a restart waits for an encoder that's late to go live.
const LATE: Duration = Duration::from_secs(2);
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

/// The bundle's identifier (scripts/bundle.sh).
pub const BUNDLE_ID: &str = "dev.mockingbird.studio";

/// What the encoder draws from: `display`, the screen chosen in
/// `[sources]`. Debug builds take `MOCKINGBIRD_STUDIO_CAPTURE`: `test` for
/// the test source, `none` for no capture and no encoder at all, so tests
/// in CI can drive the process's files.
pub fn capture() -> &'static str {
    let chosen = std::env::var("MOCKINGBIRD_STUDIO_CAPTURE")
        .ok()
        .filter(|_| cfg!(debug_assertions));
    match chosen.as_deref() {
        Some("test") => "test",
        Some("none") => "none",
        _ => "display",
    }
}

/// `open` set to start a new instance of Studio's bundle with `args`, the
/// instance's output to `out` and its errors to `err`, and to wait while
/// it runs. Refused outside the bundle, so LaunchServices never starts
/// another copy of Studio, such as the one installed. `open` passes no
/// environment: Studio's home goes with it, and in debug builds every
/// `MOCKINGBIRD_STUDIO_*` setting.
pub(crate) fn studio_app(args: &[&str], out: &Path, err: &Path) -> Result<Command> {
    let app = crate::sources::bundle().ok_or(
        "Studio has to run from its app to capture: run scripts/bundle.sh, then start Studio from the app it makes",
    )?;
    let mut cmd = Command::new("/usr/bin/open");
    // -g: in the background, so it never takes focus from the window.
    cmd.args(["-n", "-g", "-W", "--stdout"])
        .arg(out)
        .arg("--stderr")
        .arg(err);
    for (k, v) in std::env::vars_os() {
        let ours = k.to_str().is_some_and(|k| {
            k == "MOCKINGBIRD_STUDIO_HOME"
                || (cfg!(debug_assertions) && k.starts_with("MOCKINGBIRD_STUDIO_"))
        });
        if ours {
            let mut env = k;
            env.push("=");
            env.push(v);
            cmd.arg("--env").arg(env);
        }
    }
    cmd.arg(app).arg("--args").args(args);
    Ok(cmd)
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
            // It can't have said so itself: nothing is sent any more.
            for o in s["outputs"].as_array_mut().into_iter().flatten() {
                o["kbps"] = json!(0.0);
                if o["state"] != "failed" {
                    o["state"] = json!("stopped");
                }
            }
            if s["chat"].is_object() && s["chat"]["state"] != "off" {
                s["chat"]["state"] = json!("stopped");
            }
            s["closing"] = json!(false);
        }
        None => s["closing"] = json!(false),
        Some(pid) if s["pid"] != pid => s = json!({"state": "starting", "pid": pid}),
        Some(_) if age.is_none_or(|a| a.as_secs_f64() > STALE.as_secs_f64()) => {
            s["state"] = json!("failed");
            s["error"] = json!(format!(
                "the encoder is running but hasn't written its status since {updated}"
            ));
            // It can't finish closing while it doesn't answer.
            s["closing"] = json!(false);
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

fn wait_for(done: impl FnMut() -> bool) -> bool {
    wait_up_to(WAIT, done)
}

fn wait_up_to(wait: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + wait;
    while !done() {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(TICK);
    }
    true
}

/// The last line the encoder wrote to its log, else the last `open` wrote
/// when it started the encoder through LaunchServices.
fn last_log_line() -> String {
    ["log.txt", "open.txt"]
        .iter()
        .find_map(|f| {
            let text = fs::read_to_string(dir().join(f)).ok()?;
            let line = text.lines().rev().find(|l| !l.trim().is_empty())?;
            Some(line.to_string())
        })
        .unwrap_or_else(|| "nothing in its log".into())
}

/// `preview`: on=yes starts the encoder in its preview state, or keeps a
/// running preview going another ten minutes; on=no stops it. Left out,
/// only says how the encoder is.
pub(crate) fn preview(a: &Args, _: Via) -> Result<Value> {
    match a.opt("on").as_deref() {
        None => Ok(status()),
        Some("yes") => start(false),
        Some("no") => stop(),
        Some(o) => Err(format!("on should be yes or no, not {o:?}")),
    }
}

pub(crate) fn start(during_stream: bool) -> Result<Value> {
    fs::create_dir_all(dir()).map_err(|e| format!("can't make {}: {e}", dir().display()))?;
    // Spawned under the live file's lock, which the runner takes before it
    // starts a job, and named in `starting` until the encoder holds its own
    // lock. The wait happens after the lock is let go.
    let pid = store::locked(&live::live_file(), || {
        if let Some(pid) = busy() {
            command("preview")?;
            return Ok(pid);
        }
        if let Some(why) = live::held().filter(|_| !during_stream) {
            return Err(format!("no preview while a stream is live: {why}"));
        }
        if let Some(why) = live::uploading() {
            return Err(format!("no preview now: {why}"));
        }
        // Old commands were meant for an encoder that has gone.
        let _ = fs::remove_dir_all(commands_dir());
        let log = dir().join("log.txt");
        // A fresh log, so its last line is this encoder's.
        let _ = fs::write(&log, "");
        // Through LaunchServices `open` waits while the encoder runs, so
        // its pid stands for the encoder's until the lock has it.
        let pid = match capture() {
            // The encoder's own errors to its log, and `open`'s to a file
            // of its own: two writers never share one.
            "display" => {
                let app = studio_app(&["encoder"], Path::new("/dev/null"), &log)?;
                jobs::detach(app, &dir().join("open.txt"), "encoder")?
            }
            _ => jobs::spawn_detached("encoder", &log)?,
        };
        store::write_json(&starting_path(), &pid)?;
        Ok(pid)
    })?;
    // Its own pid in the lock, not an older encoder's on its way out. The
    // runner can't start a job meanwhile: it checks `starting` too. Nothing
    // held the lock before, so through `open`, whoever holds it is ours.
    let direct = capture() != "display";
    let took = wait_for(|| running().is_some_and(|p| p == pid || !direct));
    let _ = fs::remove_file(starting_path());
    let Some(pid) = running().filter(|_| took) else {
        return Err(format!("the encoder didn't start: {}", last_log_line()));
    };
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

/// For `preview` on=no, and a start that's refused. Held under the live
/// file's lock until it has gone, so no stream can take the encoder over
/// while it's being stopped: a stream owns it from the moment its live
/// file is there. A live one that no live file answers for is stopped.
pub(crate) fn stop() -> Result<Value> {
    store::locked(&live::live_file(), || {
        // A stale live file owns no preview.
        if running().is_some() && live::live_file().exists() && !live::stale() {
            return Err(
                "a stream is live, so its encoder isn't stopped; stream_end stops it".into(),
            );
        }
        stop_idle()
    })
}

/// Stops the encoder unless it's a stream's and live.
pub(crate) fn stop_idle() -> Result<Value> {
    let Some(pid) = running() else {
        return Ok(status());
    };
    let live = status()["state"] == "live";
    if live && live::live_file().exists() {
        return Err("the encoder is live; stream_end stops it".into());
    }
    // A live one has a file and its outputs to finish.
    halt(pid, if live { END_WAIT } else { WAIT })?;
    Ok(status())
}

fn kill(pid: u32, sig: i32) {
    // SAFETY: a signal to the pid that holds the encoder's lock.
    unsafe { libc::kill(pid as i32, sig) };
}

/// Stops the encoder by its `stop` command, or by a signal when it isn't
/// answering, and waits `wait` for it to go.
fn halt(pid: u32, wait: Duration) -> Result<()> {
    if status()["state"] == "failed" {
        // Running but not answering: it won't read a command either.
        kill(pid, libc::SIGTERM);
        if !wait_for(|| running().is_none()) {
            kill(pid, libc::SIGKILL);
        }
    } else {
        command("stop")?;
    }
    if !wait_up_to(wait, || running().is_none()) {
        return Err(format!(
            "the encoder (pid {pid}) didn't stop in {} seconds",
            wait.as_secs()
        ));
    }
    Ok(())
}

/// The status for `stream_status`: a failed encoder comes with the last
/// line of its log.
pub(crate) fn report() -> Value {
    let mut s = status();
    if s["state"] == "failed" {
        s["log"] = json!(last_log_line());
    }
    s
}

/// For `stream_start`: makes the running encoder live, recording into
/// `folder`, sending to `platforms` and reading chat as `chat` says
/// (`chat::plan`), and waits for its first frame to be written.
/// `record_only` is why it's sent nowhere, for the status. `restarted`: it
/// takes over mid-stream from one that died. The reply is its status, with `recording.record_zero` once that frame is in the file.
pub(crate) fn record(
    folder: &Path,
    platforms: &[String],
    record_only: Option<&str>,
    chat: Value,
    restarted: bool,
) -> Result<Value> {
    command_with(
        "record",
        json!({
            "folder": folder, "platforms": platforms, "record_only": record_only,
            "chat": chat, "restarted": restarted,
        }),
    )?;
    // The file starts at the next keyframe, up to two seconds on, and the
    // status is written once a second.
    wait_up_to(WAIT, || {
        let s = status();
        match s["state"].as_str() {
            Some("live") => {
                recording_of(&s, folder)["record_zero"].is_string()
                    || !s["recording"]["error"].is_null()
            }
            Some("preview" | "starting") => false,
            _ => true,
        }
    });
    let s = report();
    match s["state"].as_str() {
        Some("live") => Ok(s),
        _ => Err(format!(
            "the encoder didn't go live: {}",
            s["error"]
                .as_str()
                .map_or_else(last_log_line, str::to_string)
        )),
    }
}

/// After `record` gave up: the encoder if it went live just after, for
/// `folder` and sending to exactly `platforms`, else None. Asked before
/// anything is stopped, since an encoder that takes a `stop` after going
/// live quits with the stream unrecorded. The status is written once a
/// second, so it's given two to say so.
pub(crate) fn late_live(folder: &Path, platforms: &[String]) -> Option<Value> {
    wait_up_to(LATE, || {
        !matches!(status()["state"].as_str(), Some("preview" | "starting"))
    });
    let s = report();
    let mut sends: Vec<&str> = s["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o["platform"].as_str())
        .collect();
    let mut wanted: Vec<&str> = platforms.iter().map(String::as_str).collect();
    sends.sort_unstable();
    wanted.sort_unstable();
    let ours = s["state"] == "live" && !recording_of(&s, folder).is_null();
    (ours && sends == wanted).then_some(s)
}

/// For `platform_key_set`: a live encoder tries the platform again, if its
/// output has failed or is reconnecting. The key isn't in the command: the
/// encoder reads it from the Keychain.
pub(crate) fn key_set(platform: &str) -> Result<()> {
    match status()["state"].as_str() {
        Some("live") => command_with("key", json!({ "platform": platform })),
        _ => Ok(()),
    }
}

/// The status's `recording` when it's this stream's, else Null.
pub(crate) fn recording_of(s: &Value, folder: &Path) -> Value {
    let r = &s["recording"];
    match r["folder"].as_str() {
        Some(f) if Path::new(f) == folder => r.clone(),
        _ => Value::Null,
    }
}

/// The clock time of the first frame of `folder`'s recording, as the
/// encoder last said it, running or not.
pub(crate) fn record_zero(folder: &Path) -> Option<Timestamp> {
    recording_of(&status(), folder)["record_zero"]
        .as_str()?
        .parse()
        .ok()
}

/// The file the encoder records `folder`'s stream into, as it last said.
pub(crate) fn recording_path(folder: &Path) -> Option<String> {
    recording_of(&status(), folder)["path"]
        .as_str()
        .map(str::to_string)
}

/// For `stream_end`: stops the encoder in whatever state, waiting for it
/// to finish its file. One that won't stop is killed, and its file is used
/// as it stands: written in fragments, it plays to the last few seconds.
/// One that has died is left as it is. Answers its last status.
pub(crate) fn end() -> Value {
    if let Some(pid) = running()
        && let Err(e) = halt(pid, END_WAIT)
    {
        kill(pid, libc::SIGKILL);
        wait_for(|| running().is_none());
        let mut s = report();
        s["warning"] = json!(format!("{e}, so it was killed"));
        return s;
    }
    report()
}

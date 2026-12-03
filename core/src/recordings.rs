//! A stream whose encoder stopped mid-stream and was started again
//! (docs/ENCODER.md, Record). Each start writes a new file, and
//! `[[recording]]` lists them with the clock time each starts and ends, so
//! `prep` finds every marker's stretch in the file that holds it. A stream
//! recorded in one file has no `[[recording]]` and is cut as before.

use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::encoder;
use crate::golive;
use crate::live::{self, Live, LiveState, opt_time};
use crate::ops::Args;
use crate::prep::{Cut, cut};
use crate::project::{Project, Result, Via};
use crate::store;

/// `[[recording]]`: one file of the stream.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Recording {
    /// None when the encoder recorded no file, as with nothing captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The clock time of its first frame.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub start: Option<Timestamp>,
    /// The clock time of its end, once it has ended.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub end: Option<Timestamp>,
    /// Why it ended before the stream did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(flatten)]
    pub rest: toml::Table,
}

/// The stream's files: empty for a stream recorded in one.
pub fn files(p: &Project) -> Result<Vec<Recording>> {
    live::list(p, "recording")
}

fn time(v: &Value) -> Option<Timestamp> {
    v.as_str()?.parse().ok()
}

/// The file the encoder's status `s` says it records `dir`'s stream into.
fn begun(s: &Value, dir: &Path) -> Recording {
    let r = encoder::recording_of(s, dir);
    Recording {
        path: r["path"].as_str().map(str::to_string),
        start: time(&r["record_zero"]),
        end: None,
        why: None,
        rest: Default::default(),
    }
}

/// Ends `file` where the encoder's last status `s` says it ended: where
/// its recording stopped early, else its first frame plus its length, else
/// the status's own time. Left alone when the status is of another file.
fn close(file: &mut Recording, s: &Value, dir: &Path) {
    let r = encoder::recording_of(s, dir);
    let path = r["path"].as_str();
    if r.is_null() || file.path.is_some() && path != file.path.as_deref() {
        return;
    }
    file.path = file.path.take().or(path.map(str::to_string));
    file.start = file.start.or(time(&r["record_zero"]));
    let stopped = &r["stopped"];
    let length = r["seconds"].as_f64().map(SignedDuration::from_secs_f64);
    file.end = time(&stopped["at"])
        .or(file.start.zip(length).map(|(z, l)| z + l))
        .or(time(&s["updated"]));
    file.why = stopped["why"]
        .as_str()
        .or(s["error"].as_str().filter(|_| s["state"] == "failed"))
        .map(str::to_string);
}

/// For `stream_end`, once the encoder has stopped: an early stop its
/// status reports goes in `[live]` (the encoder writes it there itself,
/// and this catches a write it couldn't make), and the last file of a
/// stream recorded in several is ended.
pub(crate) fn ended(dir: &Path, s: &Value) -> Result<()> {
    let r = encoder::recording_of(s, dir);
    if let (Some(at), Some(why)) = (time(&r["stopped"]["at"]), r["stopped"]["why"].as_str()) {
        live::recording_stopped(dir, at, why)?;
    }
    store::update_project(dir, |p| {
        let mut list = files(p)?;
        if let Some(last) = list.last_mut() {
            close(last, s, dir);
            live::put_list(p, "recording", &list)?;
        }
        Ok(())
    })
}

/// `stream_start` on a stream that's live on Studio's encoder: starts the
/// encoder again when it has stopped, recording into the next file. The
/// file before is ended where the encoder last said, and both are listed.
/// One restart at a time: a second waits for the first, then finds the
/// encoder running and is refused.
pub(crate) fn restart(dir: &Path, a: &Args, via: Via) -> Result<Value> {
    one_at_a_time(|| restart_now(dir, a, via))
}

/// Starting a stream's encoder, starting it again and ending the stream:
/// one at a time, so nothing goes on air once the stream has ended. Taken
/// before the live file's lock, never inside it.
pub(crate) fn one_at_a_time<R>(f: impl FnOnce() -> Result<R>) -> Result<R> {
    std::fs::create_dir_all(encoder::dir())
        .map_err(|e| format!("can't make {}: {e}", encoder::dir().display()))?;
    store::locked(&encoder::dir().join("restart"), f)
}

fn restart_now(dir: &Path, a: &Args, via: Via) -> Result<Value> {
    // It may have ended while this waited its turn.
    let live: Live = live::started(&live::read(dir)?)?;
    if live.state != LiveState::Live || live::live_path().is_none_or(|d| d != dir) {
        return Err("this stream has ended".into());
    }
    let s = encoder::status();
    // A recording that stopped early, its encoder still running, isn't
    // started again: the encoder is live, and a second would kill it.
    if s["state"] == "live" && !encoder::recording_of(&s, dir)["stopped"].is_null() {
        return Err("this stream's recording stopped while its encoder runs on; it isn't started again mid-stream, so nothing more is recorded until stream_end".into());
    }
    if s["state"] == "live" {
        return Err("this stream is already live, and its encoder is running".into());
    }
    // Only a dead or hung encoder is started again, never one starting.
    // One that came up after an earlier restart gave up on it is taken over.
    let preview = s["state"] == "preview";
    if let Some(pid) = encoder::busy().filter(|_| s["state"] != "failed" && !preview) {
        return Err(format!(
            "the encoder is {} (pid {pid}); wait until it's live or has failed",
            s["state"].as_str().unwrap_or("starting")
        ));
    }
    let (to, record_only) = golive::choose(a, via, Some(&live.platforms))?;
    // A hung encoder is stopped; a dead one is left as it is.
    let last = if preview { s } else { encoder::end() };
    store::update_project(dir, |p| {
        let live: Live = live::started(p)?;
        let mut list = files(p)?;
        if list.is_empty() {
            list.push(Recording {
                path: live.recording.clone(),
                start: live.record_zero,
                end: None,
                why: None,
                rest: Default::default(),
            });
        }
        if let Some(l) = list.last_mut() {
            close(l, &last, dir);
        }
        live::put_list(p, "recording", &list)
    })?;
    // A refused start, said as a refused restart.
    encoder::start(true).map_err(|e| {
        let e = e.strip_prefix("no preview now: ").unwrap_or(&e);
        format!("{e}; the stream stays live")
    })?;
    let s = match encoder::record(
        dir,
        &to,
        record_only,
        crate::chat::plan(dir, via, &to),
        true,
    ) {
        Ok(s) => s,
        Err(e) => {
            let stopped = encoder::stop_idle();
            let s = encoder::report();
            // It went live just after the wait, too late to stop: it's this
            // stream's and sends where the user chose, so it's kept.
            if stopped.is_ok() || s["state"] != "live" || encoder::recording_of(&s, dir).is_null() {
                return Err(format!("{e}; the stream stays live"));
            }
            s
        }
    };
    store::update_project(dir, |p| {
        let mut list = files(p)?;
        list.push(begun(&s, dir));
        live::put_list(p, "recording", &list)?;
        let mut live: Live = live::started(p)?;
        live.platforms = to.clone();
        live::put(p, "live", &live)
    })?;
    let mut v = live::view_of(dir)?;
    v["encoder"] = s;
    v["restarted"] = true.into();
    v["record_only"] = json!(record_only);
    Ok(v)
}

/// Where a marker falls in a stream recorded in several files.
#[derive(Debug, PartialEq)]
pub struct Placed {
    /// The file that holds it: the last to start by the marker's time.
    pub file: usize,
    pub cut: Cut,
    /// The stretch began before this file did, in the gap.
    pub began_late: bool,
    /// It ends after this file did.
    pub ended_early: bool,
}

/// A marker `at` seconds into the stream's clock, of `minutes`, padded by
/// `pad`, among `files`, each its start and end in seconds on that clock.
/// Its stretch is in seconds into its file. A marker made while no
/// encoder ran comes back `After`; one before the first file, `Outside`.
pub fn place(files: &[(f64, f64)], at: f64, minutes: u64, pad: f64) -> Placed {
    let file = files.iter().rposition(|f| f.0 <= at).unwrap_or(0);
    let (start, end) = files.get(file).copied().unwrap_or((0.0, 0.0));
    let (local, length) = (at - start, end - start);
    let began_late = file > 0 && local < (minutes * 60) as f64;
    let ended_early = local > length;
    let cut = match cut(local, minutes, pad, Some(length), Some(length)) {
        Cut::Whole(s) if began_late => Cut::Short(s),
        c => c,
    };
    Placed {
        file,
        cut,
        began_late,
        ended_early,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prep::Stretch;

    fn s(from: f64, to: f64, mark_from: f64, mark_to: f64) -> Stretch {
        Stretch {
            from,
            to,
            mark_from,
            mark_to,
        }
    }

    /// Issue #153: the first file runs 0 to 1000 s of the stream's clock,
    /// the encoder is dead until 1100 s, and the second runs 1100 to 3000.
    #[test]
    fn each_marker_is_cut_from_the_file_that_holds_it() {
        let files = [(0.0, 1000.0), (1100.0, 3000.0)];
        // In the first file: whole, as with one file.
        let p = place(&files, 600.0, 3, 20.0);
        assert_eq!(p.file, 0);
        assert_eq!(p.cut, Cut::Whole(s(400.0, 620.0, 420.0, 600.0)));
        // In the second: whole, in seconds into the second file.
        let p = place(&files, 1500.0, 3, 20.0);
        assert_eq!(p.file, 1);
        assert_eq!(p.cut, Cut::Whole(s(200.0, 420.0, 220.0, 400.0)));
        // Across the gap, made in the second file: what the second holds.
        let p = place(&files, 1160.0, 3, 20.0);
        assert_eq!(p.file, 1);
        assert!(p.began_late && !p.ended_early);
        assert_eq!(p.cut, Cut::Short(s(0.0, 80.0, 0.0, 60.0)));
        // Across the gap, made in it: what the first holds.
        let p = place(&files, 1050.0, 3, 20.0);
        assert_eq!(p.file, 0);
        assert!(p.ended_early && !p.began_late);
        assert_eq!(p.cut, Cut::Short(s(850.0, 1000.0, 870.0, 1000.0)));
        // Inside the gap: no cut.
        let p = place(&files, 1090.0, 1, 20.0);
        assert_eq!((p.file, p.cut), (0, Cut::After));
        // After the last file ended, and before the first began.
        assert_eq!(place(&files, 3100.0, 1, 20.0).cut, Cut::After);
        assert_eq!(place(&files, -5.0, 1, 20.0).cut, Cut::Outside);
    }
}

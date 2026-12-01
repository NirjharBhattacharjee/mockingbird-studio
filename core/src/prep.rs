//! The `prep` job (docs/LIVE.md, "After the stream"): for each marker of an
//! ended stream, copy its stretch out of the recording with `ffmpeg`, no
//! re-encode (D11), have mockingbird transcribe it, then submit `cuts` with a
//! `marked` segment per video. `stream_end` queues it; `job_start` with kind
//! `prep` runs it again after a failure, and it skips what's already there.
//! A redo of `cuts` queues it again ([`recut`]); in `redo` it makes every
//! cut and transcript again, overwriting what's there.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::jobs::{self, Job, JobState};
use crate::live::{Live, LiveState, Marker};
use crate::project::{Project, Result, State, Via};
use crate::store::{self, PROJECT_FILE};
use crate::{mockingbird, ops, proxy};

const CUTS: &str = "cuts";
const PAD: f64 = 20.0;

/// One marker's stretch, in seconds into the recording: the cut with its
/// pad, and the part that was marked.
#[derive(Debug, PartialEq)]
pub struct Stretch {
    pub from: f64,
    pub to: f64,
    pub mark_from: f64,
    pub mark_to: f64,
}

/// `at`: where the marker sits in the recording. From `at − minutes × 60 −
/// pad` to `at + pad`, kept inside `0..duration` when the length is known.
/// None when nothing of it is inside the recording.
pub fn stretch(at: f64, minutes: u64, pad: f64, duration: Option<f64>) -> Option<Stretch> {
    let end = duration.unwrap_or(f64::INFINITY);
    let mark_to = at.min(end);
    let mark_from = (at - minutes as f64 * 60.0).max(0.0);
    let s = Stretch {
        from: (mark_from - pad).max(0.0),
        to: (at + pad).min(end),
        mark_from,
        mark_to,
    };
    (s.mark_from < s.mark_to).then_some(s)
}

/// What prep makes of a marker, given where the recording stopped early.
#[derive(Debug, PartialEq)]
pub enum Cut {
    Whole(Stretch),
    /// The marker's stretch crosses the stop: cut from what exists.
    Short(Stretch),
    /// Made after the recording stopped: nothing to cut.
    After,
    /// Wholly outside the recording for another reason.
    Outside,
}

/// A marker at `at` seconds into the recording, of `minutes`, padded by
/// `pad`, in a recording `length` long that stopped early at `stopped`.
pub fn cut(at: f64, minutes: u64, pad: f64, length: Option<f64>, stopped: Option<f64>) -> Cut {
    let Some(stop) = stopped else {
        return stretch(at, minutes, pad, length).map_or(Cut::Outside, Cut::Whole);
    };
    if (at - minutes as f64 * 60.0).max(0.0) >= stop {
        return Cut::After;
    }
    let end = length.map_or(stop, |l| l.min(stop));
    match stretch(at, minutes, pad, Some(end)) {
        None => Cut::Outside,
        // Against the file's end: it may end a little before the stop.
        Some(s) if at > end => Cut::Short(s),
        Some(s) => Cut::Whole(s),
    }
}

/// A short cut's label: how far into the marker the recording began again
/// and why it had stopped, and how long before the marker it stopped and
/// why, whichever apply.
fn short_label(began: Option<(f64, String)>, ended: Option<(f64, String)>) -> String {
    let parts: Vec<String> =
        began
            .map(|(s, why)| format!("the recording began again {s:.0} s into the marker ({why})"))
            .into_iter()
            .chain(ended.map(|(s, why)| {
                format!("the recording stopped {s:.0} s before the marker ({why})")
            }))
            .collect();
    format!("marked, short: {}", parts.join(", and "))
}

/// Seconds into the recording of a clock time: after its zero, else the
/// stream's start. With several files, the first file's zero.
pub(crate) fn into_recording(at: jiff::Timestamp, live: &Live) -> f64 {
    (at - live.record_zero.unwrap_or(live.started)).as_secs_f64()
}

/// Where a marker sits in the recording: OBS's timecode, else its clock time
/// minus the recording's zero, else minus the stream's start.
pub fn position(m: &Marker, live: &Live) -> f64 {
    m.timecode.unwrap_or_else(|| into_recording(m.at, live))
}

fn table<T: DeserializeOwned>(p: &Project, key: &str) -> Result<Option<T>> {
    p.rest
        .get(key)
        .map(|v| v.clone().try_into().map_err(|e| format!("[{key}]: {e}")))
        .transpose()
}

/// `[live]` in config.toml: (pad, language, model).
pub(crate) fn settings() -> (f64, Option<String>, Option<String>) {
    let live = store::read_config()
        .ok()
        .and_then(|c| c.rest.get("live").cloned());
    let s = |k: &str| {
        live.as_ref()
            .and_then(|l| l.get(k))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    let pad = live
        .as_ref()
        .and_then(|l| l.get("pad_seconds"))
        .and_then(crate::project::seconds)
        .filter(|p| *p >= 0.0)
        .unwrap_or(PAD);
    (pad, s("language"), s("model"))
}

/// The stream's prep job, if one is queued or running.
pub(crate) fn busy(dir: &Path) -> Option<Job> {
    jobs::list(Some(dir))
        .into_iter()
        .find(|j| j.kind == "prep" && matches!(j.state, JobState::Queued | JobState::Running))
}

/// Queues the prep job for a stream, unless one is already queued or running.
pub fn start(dir: PathBuf) -> Result<Job> {
    let p: Project = store::read(&dir.join(PROJECT_FILE))?;
    p.step(CUTS)
        .map_err(|_| format!("prep needs a {CUTS} step: use the live workflow"))?;
    if let Some(j) = busy(&dir) {
        return Err(format!("the prep job {} is already {:?}", j.id, j.state).to_lowercase());
    }
    let exe = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let command = vec![
        exe.to_string_lossy().into_owned(),
        "prep".into(),
        dir.to_string_lossy().into_owned(),
    ];
    jobs::queue(
        "prep",
        "prep",
        command,
        Some(dir),
        Some(CUTS.into()),
        Default::default(),
        None,
    )
}

/// A redo of `cuts`, called with the project locked and `p` already sent
/// back: refuses while any job of this stream is queued or running (a render
/// may be reading the cuts), then queues prep if the stream has ended
/// (`stream_end` queues it otherwise). Nothing is removed: prep sees `redo`
/// and overwrites each cut and transcript. Prep reads the project under the
/// same lock, so it runs only after the redo is saved.
pub(crate) fn recut(dir: &Path, p: &Project) -> Result<Option<Job>> {
    if let Some(j) = jobs::list(Some(dir))
        .into_iter()
        .find(|j| matches!(j.state, JobState::Queued | JobState::Running))
    {
        return Err(format!(
            "the {} job {} is {:?}; wait for it or job_cancel it",
            j.tool, j.id, j.state
        )
        .to_lowercase());
    }
    let ended = table::<Live>(p, "live")?.is_some_and(|l| l.state == LiveState::Ended);
    if ended {
        start(dir.to_path_buf()).map(Some)
    } else {
        Ok(None)
    }
}

/// Whether prep makes every cut again (`Some(true)`, a redo), only the
/// missing ones (`Some(false)`), or skips because `cuts` is submitted.
fn rebuild(cuts: State) -> Option<bool> {
    match cuts {
        State::Todo => Some(false),
        State::Redo => Some(true),
        _ => None,
    }
}

/// `mockingbird-studio prep <project>`, run by the runner.
pub fn run(args: &[String]) -> ExitCode {
    let [dir] = args else {
        eprintln!("usage: mockingbird-studio prep <project>");
        return ExitCode::from(2);
    };
    match prep(Path::new(dir)) {
        Ok(v) => {
            println!("{v}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("prep: {e}");
            ExitCode::FAILURE
        }
    }
}

fn tool(name: &str) -> Result<PathBuf> {
    proxy::find(name, &mut vec![]).ok_or(format!("prep needs {name}; none found"))
}

fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("can't run {:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "{:?} failed: {}",
            cmd.get_program(),
            err.lines().last().unwrap_or_default()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn file_arg(p: &Path) -> std::ffi::OsString {
    let mut a = std::ffi::OsString::from("file:");
    a.push(p);
    a
}

/// One `format=<key>` number of the recording, such as its duration.
fn format_number(ffprobe: &Path, rec: &Path, key: &str) -> Option<f64> {
    output(
        Command::new(ffprobe)
            .args(["-v", "error", "-show_entries"])
            .arg(format!("format={key}"))
            .args(["-of", "csv=p=0"])
            .arg(file_arg(rec)),
    )
    .ok()?
    .trim()
    .parse()
    .ok()
}

/// The last video keyframe at or before `at`, where a copy really starts.
/// `at` and the answer count from the recording's start, as `ffmpeg -ss`
/// does; ffprobe's times count from `zero`, the file's `start_time`.
// ponytail: with no keyframe in the 30 s before `at` (no video, a GOP
// longer than 30 s, or ffprobe failing) this answers `at`, so the marked
// stretch's offsets may be off by up to one GOP. Widen the window if it bites.
fn keyframe(ffprobe: &Path, rec: &Path, at: f64, zero: f64) -> f64 {
    let abs = at + zero;
    let probe = output(
        Command::new(ffprobe)
            .args(["-v", "error", "-select_streams", "v:0", "-skip_frame"])
            .args(["nokey", "-show_entries", "frame=pts_time", "-of", "csv=p=0"])
            .arg("-read_intervals")
            .arg(format!("{}%{}", (abs - 30.0).max(0.0), abs + 0.5))
            .arg(file_arg(rec)),
    );
    probe
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok())
        .filter(|t| *t <= abs + 0.001)
        .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.max(t))))
        .map_or(at, |t| (t - zero).max(0.0))
}

/// A marker's cut and transcript: `cuts/NN.mp4` and `cuts/NN.txt`.
pub(crate) fn cut_files(dir: &Path, id: u64) -> (PathBuf, PathBuf) {
    let cuts = dir.join(CUTS);
    (
        cuts.join(format!("{id:02}.mp4")),
        cuts.join(format!("{id:02}.txt")),
    )
}

/// Writes through `<to>.tmp`, so a stopped job leaves no half file.
fn whole(to: &Path, f: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let mut tmp = to.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let r = f(&tmp).and_then(|()| {
        fs::rename(&tmp, to).map_err(|e| format!("can't write {}: {e}", to.display()))
    });
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn prep(dir: &Path) -> Result<Value> {
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    // Under the lock: a redo of `cuts` queues this job before it saves.
    let path = dir.join(PROJECT_FILE);
    let p: Project = store::locked(&path, || store::read(&path))?;
    let live: Live = table(&p, "live")?.ok_or("this stream hasn't started")?;
    if live.state != LiveState::Ended {
        return Err("the stream is still live; prep runs after stream_end".into());
    }
    // Every write below goes through `whole` (a temp file, then a rename),
    // so a redo overwrites a cut safely.
    let Some(redo) = rebuild(p.step(CUTS)?.state) else {
        return Ok(json!({"skipped": "cuts is already submitted"}));
    };
    // Several files when the encoder was started again mid-stream; each
    // that recorded anything, with its start and end on the stream's clock.
    let several = crate::recordings::files(&p)?;
    let recs: Vec<(PathBuf, f64, Option<f64>, String)> = if several.is_empty() {
        let rec = live
            .recording
            .clone()
            .ok_or("the stream has no recording")?;
        vec![(PathBuf::from(rec), 0.0, None, String::new())]
    } else {
        several
            .iter()
            .filter_map(|f| {
                let why = f
                    .why
                    .clone()
                    .unwrap_or_else(|| "the encoder stopped".into());
                let at = |t| into_recording(t, &live);
                Some((
                    PathBuf::from(f.path.clone()?),
                    at(f.start?),
                    f.end.map(at),
                    why,
                ))
            })
            .collect()
    };
    let markers: Vec<Marker> = table(&p, "marker")?.unwrap_or_default();
    if markers.is_empty() {
        return Ok(json!({"skipped": "no markers, so nothing to cut"}));
    }
    let (ffmpeg, ffprobe) = (tool("ffmpeg")?, tool("ffprobe")?);
    let (pad, language, model) = settings();
    // Each file's length and first timestamp; with several, its end on
    // the clock, bounded by what's in the file.
    let probed: Vec<(Option<f64>, f64)> = recs
        .iter()
        .map(|(rec, ..)| {
            let length = format_number(&ffprobe, rec, "duration");
            (
                length,
                format_number(&ffprobe, rec, "start_time").unwrap_or(0.0),
            )
        })
        .collect();
    let spans: Vec<(f64, f64)> = recs
        .iter()
        .zip(&probed)
        .map(|((_, start, end, _), (length, _))| {
            let by_file = length.map(|l| start + l);
            let end = match (end, by_file) {
                (Some(e), Some(f)) => e.min(f),
                (e, f) => e.or(f).unwrap_or(f64::INFINITY),
            };
            (*start, end)
        })
        .collect();
    let cuts = dir.join(CUTS);
    fs::create_dir_all(&cuts).map_err(|e| format!("can't make {}: {e}", cuts.display()))?;
    let stopped = live.record_stopped.map(|t| into_recording(t, &live));
    let why = live
        .record_stopped_why
        .clone()
        .unwrap_or_else(|| "it stopped early".into());
    let mut files = vec![];
    let mut segments = serde_json::Map::new();
    let mut not_cut = vec![];
    for m in &markers {
        let name = format!("{:02}", m.id);
        let at = position(m, &live);
        // The file that holds it, where it sits in that file, the cut, why
        // the file before it stopped when the stretch began in the gap, and
        // why this file stopped when the stretch runs past its end.
        let (i, at, c, late, ended) = if several.is_empty() {
            let c = cut(at, m.minutes, pad, probed[0].0, stopped);
            (0, at, c, None, Some(why.clone()))
        } else if spans.is_empty() {
            (0, at, Cut::Outside, None, Some(why.clone()))
        } else {
            let p = crate::recordings::place(&spans, at, m.minutes, pad);
            let i = p.file;
            let late =
                (p.began_late && !matches!(p.cut, Cut::After)).then(|| recs[i - 1].3.clone());
            let ended = (late.is_none() || p.ended_early).then(|| recs[i].3.clone());
            (i, at - spans[i].0, p.cut, late, ended)
        };
        let why = ended.clone().unwrap_or_default();
        let gap = i + 1 < recs.len();
        let (s, label) = match c {
            Cut::Whole(s) => (s, "marked".to_string()),
            Cut::Short(s) => {
                let began = late.map(|w| (s.mark_from - (at - (m.minutes * 60) as f64), w));
                let ended = ended.map(|w| (at - s.mark_to, w));
                (s, short_label(began, ended))
            }
            Cut::After => {
                let reason = if gap {
                    format!("made while no encoder ran ({why})")
                } else {
                    format!("made after the recording stopped ({why})")
                };
                println!("marker {}: {reason}, no cut", m.id);
                not_cut.push(json!({"marker": m.id, "reason": reason}));
                continue;
            }
            Cut::Outside => {
                println!("marker {}: outside the recording, skipped", m.id);
                continue;
            }
        };
        let (rec, zero) = (&recs[i].0, probed[i].1);
        let start = keyframe(&ffprobe, rec, s.from, zero);
        let (video, text) = cut_files(&dir, m.id);
        if redo || !video.is_file() {
            whole(&video, |tmp| {
                output(
                    Command::new(&ffmpeg)
                        .args(["-v", "error", "-y", "-ss", &start.to_string(), "-i"])
                        .arg(file_arg(rec))
                        .args(["-t", &(s.to - start).to_string()])
                        .args(["-map", "0:v?", "-map", "0:a?", "-c", "copy"])
                        .args(["-avoid_negative_ts", "make_zero", "-f", "mp4"])
                        .arg(file_arg(tmp)),
                )
                .map(drop)
            })?;
        }
        if redo || !text.is_file() {
            let mut args = json!({"path": video});
            if let Some(l) = &language {
                args["language"] = l.clone().into();
            }
            if let Some(m) = &model {
                args["model"] = m.clone().into();
            }
            let said = mockingbird::call(&mockingbird::program()?, "transcribe", args)
                .map_err(|e| format!("transcribe {name}.mp4: {e}"))?;
            whole(&text, |tmp| {
                fs::write(tmp, said + "\n").map_err(|e| format!("{}: {e}", tmp.display()))
            })?;
        }
        println!("marker {}: {name}.mp4 and {name}.txt", m.id);
        let rel = format!("{CUTS}/{name}.mp4");
        segments.insert(
            rel.clone(),
            json!([{"label": label, "from": s.mark_from - start, "to": s.mark_to - start}]),
        );
        files.push(rel);
        files.push(format!("{CUTS}/{name}.txt"));
    }
    let not_cut_line = not_cut
        .iter()
        .map(|n| {
            format!(
                " Marker {}: {}, no cut.",
                n["marker"],
                n["reason"].as_str().unwrap_or_default()
            )
        })
        .collect::<String>();
    if files.is_empty() && not_cut.is_empty() {
        return Err("no marker falls inside the recording.".into());
    }
    if files.is_empty() {
        // Every marker came after the recording stopped: the step is done
        // with no cut, and says why.
        // The guard and the round's copy `submit` keeps, as it would.
        let step = store::update_project(&dir, |p| {
            for s in p.later(CUTS) {
                crate::upload::check_idle(p, &s)?;
            }
            p.submit(
                CUTS,
                vec![],
                Some(format!("No cuts.{not_cut_line}")),
                Via::Cli,
                jiff::Timestamp::now(),
            )?;
            let s = p.step(CUTS)?;
            crate::rounds::keep(&dir, CUTS, s.round, &s.outputs)?;
            Ok(json!(s))
        })?;
        return Ok(json!({"step": step, "not_cut": not_cut}));
    }
    let mut v = ops::dispatch(
        "submit",
        &json!({
            "project": dir,
            "step": CUTS,
            "files": files,
            "segments": Value::Object(segments).to_string(),
            "summary": format!("{} marked stretches, cut and transcribed by the prep job.{not_cut_line}", files.len() / 2),
        }),
        Via::Cli,
    )?;
    if !not_cut.is_empty() {
        v["not_cut"] = json!(not_cut);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(from: f64, to: f64, mark_from: f64, mark_to: f64) -> Option<Stretch> {
        Some(Stretch {
            from,
            to,
            mark_from,
            mark_to,
        })
    }

    /// Gateway's review of #193: a marker that began in the gap and runs
    /// past a short second file says both.
    #[test]
    fn a_short_label_says_each_end_that_was_lost() {
        let w = |s: &str| s.to_string();
        assert_eq!(
            short_label(Some((20.0, w("killed"))), Some((5.0, w("disk full")))),
            "marked, short: the recording began again 20 s into the marker (killed), and the recording stopped 5 s before the marker (disk full)"
        );
        assert_eq!(
            short_label(None, Some((5.0, w("disk full")))),
            "marked, short: the recording stopped 5 s before the marker (disk full)"
        );
        assert_eq!(
            short_label(Some((20.0, w("killed"))), None),
            "marked, short: the recording began again 20 s into the marker (killed)"
        );
    }

    #[test]
    fn the_stretch_has_its_pad_and_stays_inside_the_recording() {
        // The pad on both sides.
        assert_eq!(
            stretch(600.0, 3, 20.0, Some(3600.0)),
            s(400.0, 620.0, 420.0, 600.0)
        );
        // A marker in the first minute: nothing before 0:00.
        assert_eq!(
            stretch(40.0, 1, 20.0, Some(3600.0)),
            s(0.0, 60.0, 0.0, 40.0)
        );
        // One at the very end: nothing after the last second.
        assert_eq!(
            stretch(3600.0, 5, 20.0, Some(3600.0)),
            s(3280.0, 3600.0, 3300.0, 3600.0)
        );
        // A clock a little past the end still cuts what's there.
        assert_eq!(
            stretch(3610.0, 1, 20.0, Some(3600.0)),
            s(3530.0, 3600.0, 3550.0, 3600.0)
        );
        // Wholly past the end, or a length unknown.
        assert_eq!(stretch(4000.0, 1, 20.0, Some(3600.0)), None);
        assert_eq!(stretch(120.0, 1, 20.0, None), s(40.0, 140.0, 60.0, 120.0));
    }

    /// Issue #147: the recording stopped early at 1000 s of a 1000 s file.
    #[test]
    fn a_recording_that_stopped_early_cuts_what_exists() {
        let stop = Some(1000.0);
        // Before the stop: whole.
        assert_eq!(
            cut(600.0, 3, 20.0, Some(1000.0), stop),
            Cut::Whole(s(400.0, 620.0, 420.0, 600.0).unwrap())
        );
        // Crossing it: cut to the stop, and short.
        assert_eq!(
            cut(1100.0, 3, 20.0, Some(1000.0), stop),
            Cut::Short(s(900.0, 1000.0, 920.0, 1000.0).unwrap())
        );
        // A file that ends a little before the clock's stop still bounds it.
        assert_eq!(
            cut(1100.0, 3, 20.0, Some(998.0), stop),
            Cut::Short(s(900.0, 998.0, 920.0, 998.0).unwrap())
        );
        // A marker between the file's end and the stop is short too.
        assert_eq!(
            cut(999.0, 3, 20.0, Some(998.0), stop),
            Cut::Short(s(799.0, 998.0, 819.0, 998.0).unwrap())
        );
        // After it: no cut, whatever the pad reaches.
        assert_eq!(cut(1100.0, 1, 20.0, Some(1000.0), stop), Cut::After);
        assert_eq!(cut(1060.0, 1, 20.0, Some(1000.0), stop), Cut::After);
        // No stop: as before.
        assert_eq!(cut(4000.0, 1, 20.0, Some(3600.0), None), Cut::Outside);
    }

    #[test]
    fn a_redo_makes_every_cut_again() {
        assert_eq!(rebuild(State::Todo), Some(false));
        assert_eq!(rebuild(State::Redo), Some(true));
        assert_eq!(rebuild(State::Done), None);
    }

    #[test]
    fn a_marker_without_a_timecode_counts_from_the_clock() {
        let live: Live = toml::from_str(
            "state = \"ended\"\nstarted = \"2026-12-01T14:00:05Z\"\nnext_marker = 2\n",
        )
        .unwrap();
        let marker = |extra: &str| -> Marker {
            toml::from_str(&format!(
                "id = 1\nat = \"2026-12-01T14:10:05Z\"\nminutes = 1\nvia = \"cli\"\n{extra}"
            ))
            .unwrap()
        };
        assert_eq!(position(&marker(""), &live), 600.0);
        assert_eq!(position(&marker("timecode = 598.5"), &live), 598.5);
        let mut zeroed = live.clone();
        zeroed.record_zero = Some("2026-12-01T13:59:58Z".parse().unwrap());
        assert_eq!(position(&marker(""), &zeroed), 607.0);
    }
}

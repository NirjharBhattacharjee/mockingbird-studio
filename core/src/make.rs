//! `make`: one video from one recording and one line, by the harness
//! (DECEMBER.md B10). It runs as a job, `mockingbird-studio make-run`, so it
//! keeps going after the chat or window that started it, and `job_cancel`
//! stops it. The video's folder is `videos/<job id>/` in Studio's home.
//!
//! Fix notes (`make_notes` fix=yes) is a make job too, on the same folder:
//! it makes again only the moments the person's notes are on (C5). Its
//! args name the video it fixes; `make_status` on the video follows the
//! newest job on it.
//!
//! A run is a heavy job: no run starts while a stream is live (the runner
//! holds it, and `make` refuses), and a stream doesn't start while one runs
//! ([`crate::live::uploading`]).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use studio_harness::agent::{Agent, Cancel};
use studio_harness::checks::{Asked, Mockingbird};
use studio_harness::making::{LookSetting, VIDEO};
use studio_harness::prompts;
use studio_harness::redo::{self, About, Makers};
use studio_harness::run;
use studio_harness::story::{Brand, Brief, Length};
use studio_harness::video::{ATTEMPTS, BRIEF, Entry, Event, LOG, MIX, State, Video, read_log};

use crate::jobs::{self, Job, JobState};
use crate::live;
use crate::ops::Args;
use crate::project::{Note, NoteState, Result, Via};
use crate::store;

/// The frame rate a hit's distance from its cut is counted in.
// ponytail: fixed at mockingbird's default; take it from the brief if a
// layout ever needs another.
const FPS: f64 = 30.0;
/// How long one step's agent run may take unless `[make] minutes` says.
const MINUTES: u64 = 30;
/// How many agent runs make a video's picture at once unless `[make]
/// at_once` says.
// ponytail: 1, one run for the whole picture. Each part's agent picks its
// own look, so splitting waits for a shared look step; set `[make] at_once`
// to try it.
const AT_ONCE: usize = 1;
const LENGTH: &str = "30-60";
const LAYOUT: &str = "16:9";
const KIND: &str = "make";

/// "Studio picks the look": the user's switch, in Studio's own settings,
/// outside every video's folder.
pub fn look_file() -> PathBuf {
    store::home().join("look.json")
}

/// The person's brand, in Studio's own settings.
fn brand_file() -> PathBuf {
    store::home().join("brand.json")
}

/// The saved brand, as brand.json holds it.
fn read_brand() -> Result<Option<Brand>> {
    let path = brand_file();
    if !path.exists() {
        return Ok(None);
    }
    store::read_json(&path).map(Some)
}

/// The saved brand. brand.json can be edited by hand, so it's held to the
/// same limit as a brand that's set.
fn saved_brand() -> Result<Option<Brand>> {
    let b = read_brand()?;
    if let Some(b) = &b {
        for (key, field) in [
            ("name", &b.name),
            ("colours", &b.colours),
            ("tone", &b.tone),
        ] {
            within(key, field).map_err(|e| format!("{e}, in {}", brand_file().display()))?;
        }
    }
    Ok(b)
}

/// Refuses a brand field over [`BRAND_TEXT`] characters.
fn within(key: &str, text: &str) -> Result<()> {
    match text.chars().count() > BRAND_TEXT {
        true => Err(format!("{key}: at most {BRAND_TEXT} characters")),
        false => Ok(()),
    }
}

/// The longest a brand's name, colours or tone may be, in characters.
const BRAND_TEXT: usize = 500;

/// The `brand` operation: reads the saved brand, after changing the fields
/// given.
pub(crate) fn brand(a: &Args, _: Via) -> Result<Value> {
    let set = ["name", "colours", "tone"].iter().any(|k| a.has(k));
    // A set doesn't fail on the saved brand: it's what fixes one too long.
    let mut saved = if set { read_brand()? } else { saved_brand()? };
    if set {
        let mut b = saved.unwrap_or_default();
        for (key, field) in [
            ("name", &mut b.name),
            ("colours", &mut b.colours),
            ("tone", &mut b.tone),
        ] {
            let Some(v) = a.opt(key) else { continue };
            *field = v.trim().to_string();
            within(key, field)?;
        }
        if b.name.is_empty() {
            return Err("a brand needs a name".into());
        }
        store::write_json(&brand_file(), &b)?;
        saved = Some(b);
    }
    Ok(json!({"brand": saved}))
}

/// The `prompt_compare` operation: two versions of a role's prompt, from the
/// runs logged in every video's log.jsonl.
pub(crate) fn prompt_compare(a: &Args, _: Via) -> Result<Value> {
    let role = a.text("role");
    let Some(step) = prompts::step(&role) else {
        let roles: Vec<&str> = prompts::STEPS.iter().map(|s| s.role).collect();
        return Err(format!("role: one of {}", roles.join(", ")));
    };
    let (x, y) = (a.text("a"), a.text("b"));
    let logs: Vec<Vec<Entry>> = std::fs::read_dir(store::home().join("videos"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| read_log(&d.path().join(LOG)).ok())
        .map(|(entries, _)| entries)
        .collect();
    Ok(json!({
        "role": role,
        "current": step.version(),
        "videos": logs.len(),
        "versions": prompts::compare(&role, &[&x, &y], &logs),
    }))
}

/// The `run_report` operation: one video's run, or two side by side.
pub(crate) fn run_report(a: &Args, _: Via) -> Result<Value> {
    let one = |id: String| -> Result<Value> {
        if !jobs::valid_id(&id) {
            return Err(format!("{id:?} isn't a video's id"));
        }
        let (entries, _) = read_log(&video_dir(&id).join(LOG)).map_err(|e| e.0)?;
        Ok(json!({"id": id, "run": run::report(&entries)}))
    };
    let mut runs = vec![one(a.text("id"))?];
    if let Some(other) = a.opt("other") {
        runs.push(one(other)?);
    }
    Ok(json!({"runs": runs}))
}

pub(crate) fn video_dir(id: &str) -> PathBuf {
    store::home().join("videos").join(id)
}

/// The person's notes on a made video, in Studio's own home outside every
/// video's folder, as `look.json` is: the agent writes in the video's
/// folder, so a note there couldn't be told from one it made up.
pub fn notes_file(id: &str) -> PathBuf {
    store::home().join("notes").join(format!("{id}.json"))
}

/// `[make]` in config.toml.
pub(crate) struct Conf {
    agent: Vec<String>,
    minutes: u64,
    at_once: usize,
    plugin: PathBuf,
    pub(crate) ffmpeg: PathBuf,
}

pub(crate) fn conf() -> Result<Conf> {
    let c = store::read_config()?;
    let make = c.rest.get("make");
    let get = |k: &str| make.and_then(|m| m.get(k));
    let path = store::config_path();
    let agent = match get("agent") {
        Some(v) => v
            .as_array()
            .and_then(|a| a.iter().map(|w| w.as_str().map(str::to_string)).collect())
            .filter(|a: &Vec<String>| a.first().is_some_and(|w| !w.is_empty()))
            .ok_or("[make] agent should be the agent CLI's words, such as [\"claude\"]")?,
        // The CLI the morning scan runs; Studio gives it its own flags.
        None => crate::scan::command(&c)?.into_iter().take(1).collect(),
    };
    if agent.is_empty() {
        return Err(format!(
            "no agent CLI: set [make] agent = [\"claude\"] in {}",
            path.display()
        ));
    }
    let minutes = match get("minutes") {
        None => MINUTES,
        Some(v) => v
            .as_integer()
            .filter(|m| *m > 0)
            .ok_or("[make] minutes should be a whole number of minutes, 1 or more")?
            as u64,
    };
    let at_once = match get("at_once") {
        None => AT_ONCE,
        Some(v) => v.as_integer().filter(|n| (1..=16).contains(n)).ok_or(
            "[make] at_once should be how many agent runs may make a picture at once, 1 to 16",
        )? as usize,
    };
    let plugin = get("plugin")
        .and_then(|p| p.as_str())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            format!(
                "set [make] plugin to mockingbird's plugin folder, a full path, in {}",
                path.display()
            )
        })?;
    let ffmpeg = PathBuf::from(get("ffmpeg").and_then(|f| f.as_str()).unwrap_or("ffmpeg"));
    Ok(Conf {
        agent,
        minutes,
        at_once,
        plugin,
        ffmpeg,
    })
}

/// The pixel size a layout asks for, from the shape it starts with: 1080 on
/// the short side, so 16:9 is 1920x1080 and 9:16 is 1080x1920.
fn size(layout: &str) -> Result<(u32, u32)> {
    let bad = || format!("layout {layout:?} should start with its shape, such as 16:9 or 9:16");
    let shape = layout.split([',', ' ']).next().unwrap_or_default();
    let (w, h) = shape.split_once(':').ok_or_else(bad)?;
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| (1..=100).contains(n));
    let (Some(w), Some(h)) = (side(w), side(h)) else {
        return Err(bad());
    };
    // Even, as encoders want.
    let long = |a: u32, b: u32| (1080 * a / b).div_ceil(2) * 2;
    Ok(if w >= h {
        (long(w, h), 1080)
    } else {
        (1080, long(h, w))
    })
}

/// `30-60` is 30 to 60 seconds; `60` is at most a minute.
fn length(s: &str) -> Result<Length> {
    let bad =
        || format!("length {s:?} should be seconds, such as 30-60, or 60 for at most a minute");
    let num = |t: &str| t.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let (min_s, max_s) = match s.split_once('-') {
        Some((a, b)) => (num(a), num(b)),
        None => (Some(1.0), num(s)),
    };
    match (min_s, max_s) {
        (Some(min_s), Some(max_s)) if 0.0 < min_s && min_s <= max_s => Ok(Length { min_s, max_s }),
        _ => Err(bad()),
    }
}

fn look() -> Option<LookSetting> {
    serde_json::from_slice(&std::fs::read(look_file()).ok()?).ok()
}

/// The brief `make`'s arguments ask for, once everything that can be
/// checked before a job is queued has been.
pub(crate) fn brief(a: &Args) -> Result<Brief> {
    if let Some(why) = live::held() {
        return Err(format!(
            "no video is made during a stream or a preview: {why}"
        ));
    }
    let given = a.text("recording");
    let recording = Path::new(&given)
        .canonicalize()
        .ok()
        .filter(|p| p.is_file())
        .ok_or(format!("recording: {given} isn't a file"))?;
    let line = a.text("line").trim().to_string();
    if line.is_empty() || line.contains('\n') {
        return Err("line: one line saying what the video should be".into());
    }
    let layout = a.opt("layout").unwrap_or(LAYOUT.into());
    size(&layout)?;
    let length = length(&a.opt("length").unwrap_or(LENGTH.into()))?;
    conf()?;
    if !look().is_some_and(|l| l.studio_picks) {
        return Err(
            "\"Studio picks the look\" is off, and only you approve a video's look: switch it on with look_setting on=yes, then make the video".into(),
        );
    }
    Ok(Brief {
        line,
        recording,
        length,
        layout,
        brand: saved_brand()?,
        rejected: crate::feedback::rejected()?,
    })
}

/// The `make` operation: checks what it can now, then queues the run.
pub(crate) fn make(a: &Args, via: Via) -> Result<Value> {
    // Over MCP a make is the person's ask, as an approval is: their words.
    let note = a.opt("note").filter(|n| !n.trim().is_empty());
    if via == Via::Mcp && note.is_none() {
        return Err(
            "make only when the person asked for this video in this chat, and put their words in note"
                .into(),
        );
    }
    let brief = brief(a)?;
    // The job keeps the brief and who asked, when and in what words.
    let args = json!({
        "brief": brief,
        "asked": {"via": via, "at": jiff::Timestamp::now(), "note": note},
    })
    .to_string();
    let exe = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let job = jobs::queue(
        KIND,
        "harness",
        vec![exe.to_string_lossy().into_owned(), "make-run".into()],
        None,
        None,
        Default::default(),
        Some(args),
    )?;
    let folder = video_dir(&job.id);
    Ok(json!({"job": job, "folder": folder}))
}

/// The video a fix job fixes; None for a make.
fn fixes(job: &Job) -> Option<String> {
    let args: Value = serde_json::from_str(job.args.as_deref()?).ok()?;
    let id = args["fix"]["video"].as_str()?;
    jobs::valid_id(id).then(|| id.to_string())
}

/// The newest job on video `id` among `all`, oldest first: the make that
/// made it, or a fix of it since.
fn newest(id: &str, all: &[Job]) -> Option<Job> {
    all.iter()
        .rfind(|j| j.kind == KIND && (j.id == id || fixes(j).as_deref() == Some(id)))
        .cloned()
}

/// The `make_status` operation: the newest job on the video, and the
/// video's step from its log. A fix job's id stands for the video it fixes.
pub(crate) fn status(a: &Args, _: Via) -> Result<Value> {
    let asked = a.text("id");
    let job = jobs::read(&asked)?;
    if job.kind != KIND {
        return Err(format!("job {asked} is a {} job, not a make", job.kind));
    }
    let id = fixes(&job).unwrap_or(asked);
    let job = newest(&id, &jobs::list(None)).unwrap_or(job);
    jobs::wake(std::slice::from_ref(&job));
    let folder = video_dir(&id);
    // No log yet: not started.
    let (entries, _) = read_log(&folder.join(LOG)).unwrap_or_default();
    let (state, fix, tries, mix) = replay(&entries);
    let made = (state == Some(State::Ready))
        .then(|| folder.join(ATTEMPTS).join(tries.to_string()).join(VIDEO));
    let recent: Vec<_> = entries.iter().rev().take(10).rev().collect();
    let frames = if tries == 0 {
        vec![]
    } else {
        frames(&folder.join(ATTEMPTS).join(tries.to_string()))
    };
    Ok(json!({
        "id": id,
        "job": job,
        "folder": folder,
        "state": state,
        "fix": fix,
        "tries": tries,
        "frames": frames,
        "mix": mix.then(|| folder.join(MIX)),
        "video": made,
        "recent": recent,
        "log": jobs::log_tail(&id),
    }))
}

/// The `make_list` operation: every make, newest first: its line, its job's
/// state, its step, the made video once it's ready, and the first of its
/// last try's pictures, for a thumbnail.
// ponytail: reads every make's log on each call; keep a summary per video
// if Home's list grows into the hundreds.
pub(crate) fn list(_: &Args, _: Via) -> Result<Value> {
    let all = jobs::list(None);
    jobs::wake(&all);
    let mut makes: Vec<&Job> = all
        .iter()
        // Only ids jobs::read would take become a path. A fix is its
        // video's, not a video of its own.
        .filter(|j| j.kind == KIND && jobs::valid_id(&j.id) && fixes(j).is_none())
        .collect();
    makes.reverse();
    let videos: Vec<Value> = makes
        .iter()
        .map(|job| {
            let folder = video_dir(&job.id);
            let now = newest(&job.id, &all);
            let (entries, _) = read_log(&folder.join(LOG)).unwrap_or_default();
            let (state, fix, tries, _) = replay(&entries);
            let attempt = folder.join(ATTEMPTS).join(tries.to_string());
            let line = job
                .args
                .as_deref()
                .and_then(|a| serde_json::from_str::<Value>(a).ok())
                .and_then(|a| a["brief"]["line"].as_str().map(str::to_string));
            json!({
                "id": job.id,
                "line": line,
                "created": job.created,
                "job": now.map_or(job.state, |j| j.state),
                "state": state,
                "fix": fix,
                "video": (state == Some(State::Ready)).then(|| attempt.join(VIDEO)),
                "picture": (tries > 0).then(|| frames(&attempt).into_iter().next()).flatten(),
            })
        })
        .collect();
    Ok(json!({"videos": videos}))
}

/// The video's step, what to do when it failed, its last try, and whether
/// the mix passed its checks since the sound step last started, as
/// [`Video`] keeps it.
// ponytail: trusts the logged pass and doesn't hash the mix again on each
// read; the harness itself refuses a mix changed after its pass.
fn replay(entries: &[Entry]) -> (Option<State>, Option<String>, u32, bool) {
    let (mut state, mut fix, mut tries, mut mix) = (None, None, 0, false);
    for e in entries {
        match &e.event {
            Event::State { to, fix: f } => {
                if *to == State::Sound {
                    mix = false;
                }
                (state, fix) = (Some(*to), f.clone());
            }
            Event::Try { n } => tries = *n,
            // A fix that didn't go through: back on the try ready before it.
            Event::Restore { n, why, .. } => {
                (state, fix, tries, mix) = (Some(State::Ready), Some(why.clone()), *n, true);
            }
            Event::Check {
                what,
                passed,
                stamp,
                ..
            } if what == MIX => mix = *passed && stamp.is_some(),
            _ => {}
        }
    }
    (state, fix, tries, mix)
}

/// [`notes_file`]: the notes, oldest first, and each Fix notes.
#[derive(Serialize, Deserialize, Default)]
struct Notes {
    #[serde(default)]
    notes: Vec<Note>,
    #[serde(default)]
    fixes: Vec<Fix>,
}

/// One Fix notes, written with the time as an approval is: the notes it
/// handed over, where from, and the person's words.
#[derive(Serialize, Deserialize)]
struct Fix {
    notes: Vec<u64>,
    at: Timestamp,
    via: Via,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    /// The make job that fixes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    job: Option<String>,
}

impl Fix {
    /// Its job, if it can be read.
    fn job(&self) -> Option<Job> {
        jobs::read(self.job.as_deref()?).ok()
    }

    /// Whether it still holds its notes: not once its job failed or was
    /// cancelled, so they can be fixed again.
    fn holds(&self) -> bool {
        self.job()
            .is_none_or(|j| !matches!(j.state, JobState::Failed | JobState::Cancelled))
    }
}

/// The `make_notes` operation: lists a made video's notes, after adding
/// one, taking one off or handing them over to be fixed. Fix notes records
/// the hand-off with its time, then queues a make job that makes only the
/// noted moments again; the answer carries that job.
pub(crate) fn notes(a: &Args, via: Via) -> Result<Value> {
    let id = a.text("id");
    let job = jobs::read(&id)?;
    if job.kind != KIND || fixes(&job).is_some() {
        return Err(format!("job {id} isn't a made video"));
    }
    let path = notes_file(&id);
    let read = || -> Result<Notes> {
        match path.exists() {
            true => store::read_json(&path),
            false => Ok(Notes::default()),
        }
    };
    let fix = match a.opt("fix").as_deref() {
        None => false,
        Some("yes") => true,
        Some(_) => return Err("fix: yes, or leave it out".into()),
    };
    let asks = [a.has("text"), a.has("remove"), fix];
    match asks.iter().filter(|x| **x).count() {
        0 => return Ok(answer(&read()?, &id)),
        1 => {}
        _ => return Err("one change at a time: text, remove or fix".into()),
    }
    let (entries, _) = read_log(&video_dir(&id).join(LOG)).unwrap_or_default();
    let (state, _, tries, _) = replay(&entries);
    if state != Some(State::Ready) {
        let state = state.map_or("not started".into(), |s| s.to_string());
        return Err(format!(
            "notes are for a made video, and this one is {state}: wait until it's ready"
        ));
    }
    let words = a.opt("note").filter(|n| !n.trim().is_empty());
    if fix && via == Via::Mcp && words.is_none() {
        return Err(
            "fix only when the person asked for these notes to be fixed in this chat, and put their words in note"
                .into(),
        );
    }
    if fix {
        if let Some(why) = live::held() {
            return Err(format!(
                "no video is made again during a stream or a preview: {why}"
            ));
        }
        if let Some(j) = newest(&id, &jobs::list(None))
            .filter(|j| matches!(j.state, JobState::Queued | JobState::Running))
        {
            return Err(format!(
                "job {} is still working on this video: wait for it or job_cancel it",
                j.id
            ));
        }
    }
    let dir = path.parent().unwrap_or(&path);
    std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    store::locked(&path, || {
        let mut n = read()?;
        let handed =
            |n: &Notes, id: u64| n.fixes.iter().any(|f| f.holds() && f.notes.contains(&id));
        if fix {
            // Read before the hand-off is written, so a failure leaves none.
            let rejected = crate::feedback::rejected()?;
            let open: Vec<u64> = n
                .notes
                .iter()
                .map(|x| x.id)
                .filter(|id| !handed(&n, *id))
                .collect();
            if open.is_empty() {
                return Err("no notes to fix: add one first".into());
            }
            let fix = Fix {
                notes: open,
                at: Timestamp::now(),
                via,
                note: words.clone(),
                job: None,
            };
            n.fixes.push(fix);
            store::write_json(&path, &n)?;
            // Written first, so the job finds its notes; taken back if it
            // can't be queued, so the notes can be fixed again.
            let brief = job
                .args
                .as_deref()
                .and_then(|a| serde_json::from_str::<Value>(a).ok())
                .map(|a| a["brief"].clone())
                .unwrap_or_default();
            // The rejections saved since the video was made apply too.
            let mut brief = brief;
            if let Some(b) = brief.as_object_mut() {
                b.insert("rejected".into(), json!(rejected));
            }
            let fix = &n.fixes[n.fixes.len() - 1];
            let args = json!({
                "brief": brief,
                "fix": {"video": id, "n": n.fixes.len() - 1},
                "asked": {"via": fix.via, "at": fix.at, "note": fix.note},
            });
            let queued = std::env::current_exe()
                .map_err(|e| format!("can't find this program: {e}"))
                .and_then(|exe| {
                    jobs::queue(
                        KIND,
                        "harness",
                        vec![exe.to_string_lossy().into_owned(), "make-run".into()],
                        None,
                        None,
                        Default::default(),
                        Some(args.to_string()),
                    )
                });
            return match queued {
                Ok(job) => {
                    if let Some(f) = n.fixes.last_mut() {
                        f.job = Some(job.id.clone());
                    }
                    store::write_json(&path, &n)?;
                    let mut v = answer(&n, &id);
                    v["job"] = json!(job);
                    // Each handed note is kept as feedback too (L13).
                    let fix = &n.fixes[n.fixes.len() - 1];
                    for x in n.notes.iter().filter(|x| fix.notes.contains(&x.id)) {
                        let kind = crate::feedback::Kind::Note;
                        let words = fix.note.as_deref();
                        if let Err(e) =
                            crate::feedback::add(kind, &x.step, &x.text, via, Some(&id), words)
                        {
                            v["feedback_error"] = json!(e);
                        }
                    }
                    Ok(v)
                }
                Err(e) => {
                    n.fixes.pop();
                    store::write_json(&path, &n)?;
                    Err(e)
                }
            };
        } else if a.has("remove") {
            let gone = a
                .number("remove")
                .filter(|g| g.fract() == 0.0 && *g >= 1.0)
                .ok_or("remove: a note's id")? as u64;
            let Some(at) = n.notes.iter().position(|x| x.id == gone) else {
                return Err(format!("no note {gone}"));
            };
            if handed(&n, n.notes[at].id) {
                return Err("that note was handed over to be fixed, so it stays".into());
            }
            n.notes.remove(at);
        } else {
            let video = video_dir(&id)
                .join(ATTEMPTS)
                .join(tries.to_string())
                .join(VIDEO);
            let note = note(a, &n.notes, tries, via)?;
            // Skipped without ffprobe: the window clamps to the player's length.
            if let Some(length) = crate::proxy::duration(&video)
                && note.to.or(note.at).is_some_and(|t| t > length)
            {
                return Err(format!(
                    "the note is past the video's end ({length:.1} s): pin it inside the video"
                ));
            }
            n.notes.push(note);
        }
        store::write_json(&path, &n)?;
        Ok(answer(&n, &id))
    })
}

/// `make_notes`'s answer: the notes, each fix with its job's state and
/// error, and the video's id, so a reply can't be taken for another
/// video's.
fn answer(n: &Notes, id: &str) -> Value {
    let mut v = json!(n);
    v["id"] = json!(id);
    for (f, out) in n
        .fixes
        .iter()
        .zip(v["fixes"].as_array_mut().into_iter().flatten())
    {
        if let Some(j) = f.job() {
            out["job_state"] = json!(j.state);
            out["error"] = json!(j.error);
        }
    }
    v
}

/// A new note from `make_notes`'s text, about, at and to.
fn note(a: &Args, notes: &[Note], tries: u32, via: Via) -> Result<Note> {
    let text = a.text("text").trim().to_string();
    if text.is_empty() {
        return Err("a note needs text".into());
    }
    let about = a.text("about");
    if !matches!(about.as_str(), "sound" | "picture") {
        return Err("about: sound or picture".into());
    }
    let at = a
        .number("at")
        .filter(|t| t.is_finite() && *t >= 0.0)
        .ok_or("at: where in the video the note is, in seconds, 0 or more")?;
    let to = a.number("to");
    if to.is_some_and(|to| !(to.is_finite() && to > at)) {
        return Err(format!("to must come after at ({at} s)"));
    }
    let mut rest = toml::Table::new();
    rest.insert("via".into(), json!(via).as_str().unwrap_or_default().into());
    Ok(Note {
        id: notes.iter().map(|n| n.id + 1).max().unwrap_or(1),
        step: about,
        path: None,
        at: Some(at),
        to,
        text,
        created: Timestamp::now(),
        round: tries,
        state: NoteState::Open,
        reply: None,
        rest,
    })
}

/// The most pictures [`frames`] gives.
const FRAMES: usize = 12;

/// The pictures in a try's folder and the folders under it, oldest first,
/// the last [`FRAMES`] of them: what the making step has drawn so far.
fn frames(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u8, found: &mut Vec<(std::time::SystemTime, PathBuf)>) {
        let Ok(list) = std::fs::read_dir(dir) else {
            return;
        };
        for e in list.flatten() {
            let (path, Ok(meta)) = (e.path(), e.metadata()) else {
                continue;
            };
            let picture = path
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| ["png", "jpg", "jpeg"].contains(&x.to_ascii_lowercase().as_str()));
            if meta.is_dir() && depth > 0 {
                walk(&path, depth - 1, found);
            } else if meta.is_file() && picture {
                found.push((meta.modified().unwrap_or(std::time::UNIX_EPOCH), path));
            }
        }
    }
    let mut found = vec![];
    // ponytail: three folders deep is where mockingbird's frames land; walk
    // further if a tool nests them deeper.
    walk(dir, 3, &mut found);
    found.sort();
    let skip = found.len().saturating_sub(FRAMES);
    found.into_iter().skip(skip).map(|(_, p)| p).collect()
}

/// The `look_setting` operation. Over MCP, switching it on is the user's
/// approval, so it needs their words, as `approve` does.
pub(crate) fn look_setting(a: &Args, via: Via) -> Result<Value> {
    let Some(on) = a.opt("on") else {
        return Ok(json!(look().unwrap_or(LookSetting {
            studio_picks: false,
            at_ms: 0,
            via: None,
            note: None,
        })));
    };
    let on = match on.as_str() {
        "yes" => true,
        "no" => false,
        _ => return Err("on: yes or no".into()),
    };
    let note = a.opt("note").filter(|n| !n.trim().is_empty());
    if on && via == Via::Mcp && note.is_none() {
        return Err(
            "switch it on only when the person said yes in this chat, and put their words in note"
                .into(),
        );
    }
    let via = json!(via);
    let saved =
        LookSetting::save_by(&look_file(), on, via.as_str(), note.as_deref()).map_err(|e| e.0)?;
    Ok(json!(saved))
}

static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn term(_: libc::c_int) {
    TERM.store(true, Ordering::SeqCst);
}

/// A cancel the runner's SIGTERM (job_cancel) asks, for a job's process.
pub(crate) fn on_term() -> Cancel {
    let cancel = Cancel::default();
    // SAFETY: the handler only stores to an atomic.
    unsafe { libc::signal(libc::SIGTERM, term as libc::sighandler_t) };
    let flag = cancel.clone();
    std::thread::spawn(move || {
        while !TERM.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        flag.cancel();
    });
    cancel
}

/// `mockingbird-studio make-run`, as the runner starts it for a make job.
/// The runner's SIGTERM (job_cancel) cancels the run, which stops the agent
/// and everything it started.
pub fn run() -> ExitCode {
    match run_job() {
        Ok(made) => {
            println!("made {}", made.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("make: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_job() -> Result<PathBuf> {
    let id =
        std::env::var("MOCKINGBIRD_STUDIO_JOB").map_err(|_| "make-run runs only as a make job")?;
    let job = jobs::read(&id)?;
    let args: Value = job
        .args
        .as_deref()
        .and_then(|a| serde_json::from_str(a).ok())
        .ok_or("the make job has no brief")?;
    let brief = args["brief"].to_string();
    let asked = args["asked"].to_string();
    let (mut video, notes) = match fixes(&job) {
        Some(of) => {
            let notes = handed(&of, &args["fix"]["n"])?;
            let mut video = Video::open(&video_dir(&of)).map_err(|e| e.0)?;
            // The fix plans with the rejections saved when it was asked.
            let path = video.dir().join(BRIEF);
            if let Some(mut b) = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .filter(Value::is_object)
                && let Some(r) = args["brief"].get("rejected")
            {
                b["rejected"] = r.clone();
                video
                    .write(BRIEF, b.to_string().as_bytes())
                    .map_err(|e| e.0)?;
            }
            video
                .decision("asked to fix the notes", &asked)
                .map_err(|e| e.0)?;
            (video, Some(notes))
        }
        None => (fresh(&video_dir(&id), &brief, &asked)?, None),
    };
    if !produce(&mut video, &brief, &on_term(), notes.as_deref())? {
        return Err("cancelled".into());
    }
    Ok(video
        .dir()
        .join(ATTEMPTS)
        .join(video.tries().to_string())
        .join(VIDEO))
}

/// A new video in `dir`, queued from its brief, with who asked for it.
pub(crate) fn fresh(dir: &Path, brief: &str, asked: &str) -> Result<Video> {
    let mut video = Video::create(dir, brief.as_bytes()).map_err(|e| e.0)?;
    video
        .decision("asked for this video", asked)
        .map_err(|e| e.0)?;
    Ok(video)
}

/// [`makers`], with the video left cancelled or failed if it didn't go
/// through. False if it was cancelled.
pub(crate) fn produce(
    video: &mut Video,
    brief: &str,
    cancel: &Cancel,
    notes: Option<&[redo::Note]>,
) -> Result<bool> {
    let made = makers(brief, video, cancel, notes);
    if TERM.load(Ordering::SeqCst) || matches!(made, Ok(false)) {
        let _ = video.cancel();
        if notes.is_some() {
            restore(video, "");
        }
        return Ok(false);
    }
    made.inspect_err(|e| {
        if !matches!(video.state(), State::Failed | State::Cancelled) {
            let _ = video.fail(e);
        }
        // A fix that didn't go through puts the video back as it was.
        if notes.is_some() {
            restore(video, e);
        }
    })
}

/// Puts a fix that didn't go through back on the video before it, or logs
/// why it couldn't.
fn restore(video: &mut Video, why: &str) {
    if let Err(e) = video.restore(why) {
        let _ = video.decision("the video before the fix wasn't put back", &e.0);
    }
}

/// The notes fix `n` of video `id` handed over, from Studio's own notes
/// file: never from the video's folder, where the agent writes.
fn handed(id: &str, n: &Value) -> Result<Vec<redo::Note>> {
    let all: Notes = store::read_json(&notes_file(id))?;
    let fix = n
        .as_u64()
        .and_then(|n| all.fixes.get(n as usize))
        .ok_or("the fix's notes are gone from Studio's notes")?;
    fix.notes
        .iter()
        .map(|want| {
            let n = all
                .notes
                .iter()
                .find(|x| x.id == *want)
                .ok_or(format!("note {want} is gone from Studio's notes"))?;
            let at =
                n.at.ok_or(format!("note {want} isn't pinned to a moment"))?;
            let about = match n.step.as_str() {
                "sound" => About::Sound,
                "picture" => About::Picture,
                other => return Err(format!("note {want} is about {other:?}")),
            };
            Ok(redo::Note {
                about,
                from: at,
                to: n.to.unwrap_or(at),
                text: n.text.clone(),
            })
        })
        .collect()
}

/// The agent CLI `[make]` configures, with mockingbird's MCP server.
pub(crate) fn agent(c: &Conf) -> Result<Agent> {
    Ok(Agent {
        command: c.agent.clone(),
        mockingbird: vec![crate::mockingbird::program()?, "mcp".into()],
        limit: Duration::from_secs(c.minutes * 60),
        at_once: c.at_once,
    })
}

/// Makes the video with the configured agent and mockingbird, or with
/// `notes`, makes again only what they're on. False if it was cancelled.
fn makers(
    brief: &str,
    video: &mut Video,
    cancel: &Cancel,
    notes: Option<&[redo::Note]>,
) -> Result<bool> {
    let c = conf()?;
    let brief: Brief = serde_json::from_str(brief).map_err(|e| format!("the brief: {e}"))?;
    let (width, height) = size(&brief.layout)?;
    let asked = Asked {
        width,
        height,
        min_s: brief.length.min_s,
        max_s: brief.length.max_s,
    };
    let program = crate::mockingbird::program()?;
    let mut tools = Mockingbird::start(Path::new(&program), &c.ffmpeg)?;
    let mut meter = Mockingbird::start(Path::new(&program), &c.ffmpeg)?;
    let agent = agent(&c)?;
    let mut k = Makers {
        agent: &agent,
        tools: &mut tools,
        meter: &mut meter,
        plugin: &c.plugin,
        setting: &look_file(),
        asked: &asked,
        fps: FPS,
    };
    let made = match notes {
        Some(notes) => redo::notes(&mut k, video, cancel, notes),
        None => redo::whole(&mut k, video, cancel),
    }
    .map_err(|e| e.0)?;
    Ok(made.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_gives_its_size() {
        assert_eq!(size("16:9").unwrap(), (1920, 1080));
        assert_eq!(size("9:16, face above the screen").unwrap(), (1080, 1920));
        assert_eq!(size("1:1").unwrap(), (1080, 1080));
        assert_eq!(size("4:5").unwrap(), (1080, 1350));
        for bad in ["", "wide", "16x9", "0:1", "1000:1"] {
            assert!(size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn frames_are_a_tries_pictures_oldest_first_at_most_twelve() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("shots/1")).unwrap();
        assert!(frames(dir).is_empty());
        assert!(frames(&dir.join("none")).is_empty());
        std::fs::write(dir.join("plan.json"), "{}").unwrap();
        for i in 0..14 {
            let name = if i % 2 == 0 {
                format!("shots/1/f{i:02}.png")
            } else {
                format!("f{i:02}.JPG")
            };
            std::fs::write(dir.join(&name), "").unwrap();
            let at = std::time::UNIX_EPOCH + Duration::from_secs(1_000 + i);
            std::fs::File::options()
                .write(true)
                .open(dir.join(&name))
                .unwrap()
                .set_modified(at)
                .unwrap();
        }
        let got = frames(dir);
        assert_eq!(got.len(), FRAMES);
        assert_eq!(got[0], dir.join("shots/1/f02.png"));
        assert_eq!(got[FRAMES - 1], dir.join("f13.JPG"));
    }

    #[test]
    fn a_length_is_a_range_or_a_most() {
        assert_eq!(
            length("30-60").unwrap(),
            Length {
                min_s: 30.0,
                max_s: 60.0
            }
        );
        assert_eq!(
            length("60").unwrap(),
            Length {
                min_s: 1.0,
                max_s: 60.0
            }
        );
        for bad in ["", "x", "60-30", "0-5", "inf"] {
            assert!(length(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_mix_shows_once_passed_until_the_sound_starts_again() {
        let e = |event| Entry { at_ms: 0, event };
        let to = |to| e(Event::State { to, fix: None });
        let check = |what: &str, passed, stamp: Option<&str>| {
            e(Event::Check {
                what: what.into(),
                passed,
                stamp: stamp.map(str::to_string),
                results: vec![],
            })
        };
        let mix = |log: &[Entry]| replay(log).3;
        let mut log = vec![to(State::Sound)];
        assert!(!mix(&log), "nothing checked yet");
        log.push(check(MIX, false, None));
        assert!(!mix(&log), "failed");
        log.push(check(MIX, true, None));
        assert!(!mix(&log), "a pass needs its stamp");
        log.push(check(MIX, true, Some("s")));
        log.push(check("sound.json", false, None));
        log.push(to(State::Making));
        assert!(mix(&log), "passed, and another file's check doesn't count");
        log.push(to(State::Sound));
        assert!(!mix(&log), "a new sound step drops it");
    }

    #[test]
    fn a_restored_fix_shows_the_earlier_try_with_why() {
        let e = |event| Entry { at_ms: 0, event };
        let log = [
            e(Event::Try { n: 2 }),
            e(Event::State {
                to: State::Ready,
                fix: None,
            }),
            e(Event::Try { n: 3 }),
            e(Event::State {
                to: State::Failed,
                fix: Some("it broke".into()),
            }),
            e(Event::Restore {
                n: 2,
                stamp: "s".into(),
                why: "it broke".into(),
            }),
        ];
        assert_eq!(
            replay(&log),
            (Some(State::Ready), Some("it broke".into()), 2, true)
        );
    }
}

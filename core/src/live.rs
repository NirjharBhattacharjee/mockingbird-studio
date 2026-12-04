//! Live streams (docs/LIVE.md): the plan, markers and suggestions of a
//! stream's project, and `~/.mockingbird-studio/live`, which names the one
//! stream that's live. While that file exists the runner starts no job.
//!
//! The `[live]`, `[[plan]]`, `[[marker]]` and `[[suggestion]]` tables live in
//! the project's `rest`, so the schema stays 1 and `project.rs` doesn't
//! change. OBS (`obs.rs`) gives a marker its timecode and the stream its
//! recording; a marker is written whether OBS answers or not.

use std::fs;
use std::path::{Path, PathBuf};

use global_hotkey::hotkey::{HotKey, Modifiers};
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

use crate::jobs::{self, JobState};
use crate::obs::{self, Obs};
use crate::ops::{self, Args};
use crate::project::{Project, Result, State, Via, time};
use crate::store::{self, PROJECT_FILE};

/// The step every stream operation needs: its state says whether the
/// markers can still change.
const CUTS: &str = "cuts";
const LENGTHS: [u64; 3] = [1, 3, 5];
const SUGGESTION_MAX: usize = 200;
/// How many suggestions `stream_status` and `status` show, newest last.
const SUGGESTIONS_SHOWN: usize = 5;
const ENDED: &str = "this stream has ended; markers are made while it's live";
/// `[live] encoder` for Studio's own encoder.
const STUDIO: &str = "studio";

pub(crate) fn opt_time<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Timestamp>, D::Error> {
    time(d).map(Some)
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LiveState {
    Live,
    Ended,
}

/// `[live]`. No table: the stream hasn't started.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Live {
    pub state: LiveState,
    #[serde(deserialize_with = "time")]
    pub started: Timestamp,
    /// The clock time of 0:00 in the recording, from OBS (M6-2).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub record_zero: Option<Timestamp>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub ended: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<String>,
    /// The clock time Studio's recording stopped before the stream ended,
    /// such as when the disk was nearly full, and why (ENCODER.md, Record).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub record_stopped: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_stopped_why: Option<String>,
    /// `studio` when Studio's own encoder records the stream; left out, OBS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoder: Option<String>,
    /// The platforms Studio's encoder was told to send to, for an encoder
    /// started again mid-stream. Left out, none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,
    pub next_marker: u64,
    #[serde(flatten)]
    pub rest: toml::Table,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PlanItem {
    pub id: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u64>,
    /// What to say in it: one line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<String>,
    /// When it was ticked.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub done: Option<Timestamp>,
    #[serde(flatten)]
    pub rest: toml::Table,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Marker {
    pub id: u64,
    /// The clock, always.
    #[serde(deserialize_with = "time")]
    pub at: Timestamp,
    /// Seconds into the recording, from OBS; absent if OBS didn't answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timecode: Option<f64>,
    pub minutes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub via: Via,
    #[serde(flatten)]
    pub rest: toml::Table,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Suggestion {
    #[serde(deserialize_with = "time")]
    pub at: Timestamp,
    pub text: String,
    #[serde(flatten)]
    pub rest: toml::Table,
}

pub(crate) fn get<T: DeserializeOwned>(p: &Project, key: &str) -> Result<Option<T>> {
    p.rest
        .get(key)
        .map(|v| {
            v.clone()
                .try_into()
                .map_err(|e| format!("[{key}] is not valid: {e}"))
        })
        .transpose()
}

pub(crate) fn list<T: DeserializeOwned>(p: &Project, key: &str) -> Result<Vec<T>> {
    Ok(get(p, key)?.unwrap_or_default())
}

pub(crate) fn put<T: Serialize>(p: &mut Project, key: &str, v: &T) -> Result<()> {
    let v = toml::Value::try_from(v).map_err(|e| format!("can't write [{key}]: {e}"))?;
    p.rest.insert(key.into(), v);
    Ok(())
}

pub(crate) fn put_list<T: Serialize>(p: &mut Project, key: &str, v: &[T]) -> Result<()> {
    if v.is_empty() {
        p.rest.remove(key);
        return Ok(());
    }
    put(p, key, &v)
}

/// The stream's `[live]`, refused if it hasn't started.
pub(crate) fn started(p: &Project) -> Result<Live> {
    get(p, "live")?.ok_or_else(|| "this stream hasn't started: stream_start first".into())
}

pub(crate) fn live_file() -> PathBuf {
    store::home().join("live")
}

/// The project the live file names, if there is one.
pub(crate) fn live_path() -> Option<PathBuf> {
    let text = fs::read_to_string(live_file()).ok()?;
    let path = text.trim_end_matches('\n');
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn missing(dir: &Path) -> bool {
    !dir.join(PROJECT_FILE).is_file()
}

/// Whether the live file names a project that has gone.
pub(crate) fn stale() -> bool {
    live_path().is_some_and(|d| missing(&d))
}

fn stale_why(dir: &Path) -> String {
    format!(
        "{} names {}, which has no {PROJECT_FILE}; stream_end with project={} clears it",
        live_file().display(),
        dir.display(),
        dir.display()
    )
}

/// Why the runner holds jobs, or None when no stream is live and the
/// encoder isn't running.
pub fn held() -> Option<String> {
    stream_held().or_else(crate::encoder::held)
}

/// Why nothing heavy may start because of the live file, or None when
/// there's none.
pub fn stream_held() -> Option<String> {
    if !live_file().exists() {
        return None;
    }
    Some(match live_path() {
        Some(dir) if missing(&dir) => format!("jobs wait: {}", stale_why(&dir)),
        Some(dir) => format!(
            "jobs wait while the stream in {} is live; stream_end starts them",
            dir.display()
        ),
        None => format!(
            "jobs wait while {} exists; it names no project, so remove it",
            live_file().display()
        ),
    })
}

/// For the encoder process: why the live file keeps it from starting. The
/// live stream's own encoder may, started again mid-stream (M9-8).
pub fn encoder_held() -> Option<String> {
    let own = live_path()
        .filter(|d| !missing(d))
        .and_then(|d| read(&d).ok())
        .and_then(|p| get::<Live>(&p, "live").ok().flatten())
        .is_some_and(|l| l.state == LiveState::Live && on_studio(&l));
    if own { None } else { stream_held() }
}

/// The `project` argument, else the live stream.
pub(crate) fn project(a: &Args) -> Result<PathBuf> {
    if let Some(p) = a.opt("project") {
        return ops::project_dir(&p);
    }
    match live_path() {
        Some(dir) if missing(&dir) => Err(stale_why(&dir)),
        Some(dir) => Ok(dir),
        None => Err("no stream is live; give project".into()),
    }
}

pub(crate) fn read(dir: &Path) -> Result<Project> {
    store::read(&dir.join(PROJECT_FILE))
}

/// A stream's part of `status`: Null for a project that isn't a stream.
pub fn view(p: &Project) -> Result<Value> {
    let live: Option<Live> = get(p, "live")?;
    let plan: Vec<PlanItem> = list(p, "plan")?;
    if live.is_none() && plan.is_empty() && p.step(CUTS).is_err() {
        return Ok(Value::Null);
    }
    let markers: Vec<Marker> = list(p, "marker")?;
    let suggestions: Vec<Suggestion> = list(p, "suggestion")?;
    let shown = &suggestions[suggestions.len().saturating_sub(SUGGESTIONS_SHOWN)..];
    let now = Timestamp::now();
    let seconds = live
        .as_ref()
        .map(|l| (l.ended.unwrap_or(now) - l.started).as_secs());
    // A bad config.toml mustn't break status.
    let instructions = store::read_config()
        .ok()
        .and_then(|c| c.rest.get("live").cloned())
        .and_then(|l| {
            l.get("instructions")
                .and_then(|i| i.as_str().map(str::to_string))
        });
    let section = live
        .as_ref()
        .filter(|l| l.state == LiveState::Live)
        .map_or(Value::Null, |l| section(&plan, l, now));
    // `starts` is computed on every read: a reserved key, never stored.
    let mut plan_v = json!(plan);
    for (item, s) in plan_v
        .as_array_mut()
        .into_iter()
        .flatten()
        .zip(starts(&plan))
    {
        item["starts"] = json!(s);
    }
    Ok(json!({
        "live": live,
        "seconds": seconds,
        "plan": plan_v,
        "section": section,
        "markers": markers,
        // Each file, once the encoder was started again mid-stream.
        "recordings": crate::recordings::files(p)?,
        "suggestions": shown,
        "polls": crate::poll::polls(p)?,
        "instructions": instructions,
    }))
}

/// Each section's planned start, in seconds into the stream: the minutes
/// before it. None after a section with no minutes.
fn starts(plan: &[PlanItem]) -> Vec<Option<i64>> {
    let mut at = Some(0i64);
    plan.iter()
        .map(|i| {
            let s = at;
            at = at
                .zip(i.minutes)
                .map(|(a, m)| a.saturating_add((m as i64).saturating_mul(60)));
            s
        })
        .collect()
}

/// The section shown `clock` seconds into the stream (docs/ENCODER.md): the
/// one whose planned start the clock has reached, or the one after the last
/// ticked, whichever is further on. `done` is each tick, in seconds into the
/// stream. Gives its index and the seconds since it began; None once every
/// section is ticked. A section with 0 minutes starts where the next does,
/// so the clock passes it straight away.
fn current(starts: &[Option<i64>], done: &[Option<i64>], clock: i64) -> Option<(usize, i64)> {
    let by_clock = starts
        .iter()
        .rposition(|s| s.is_some_and(|s| s <= clock))
        .unwrap_or(0);
    let by_tick = done.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
    let mut i = by_clock.max(by_tick);
    if i >= starts.len() {
        // A later section ticked out of order: back to the first unticked.
        i = done.iter().position(Option::is_none)?;
    }
    // It began when the clock reached its start or the one before it was
    // ticked, whichever came first.
    let began = [starts[i], i.checked_sub(1).and_then(|p| done[p])]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(0);
    Some((i, clock.saturating_sub(began).max(0)))
}

/// `stream_status`'s `section`, in ENCODER.md's shape. Null once every
/// section is ticked.
pub(crate) fn section(plan: &[PlanItem], live: &Live, now: Timestamp) -> Value {
    // A tick made before going live counts as the stream's first second.
    let secs = |t: Timestamp| (t - live.started).as_secs().max(0);
    let done: Vec<_> = plan.iter().map(|i| i.done.map(secs)).collect();
    let Some((i, spent)) = current(&starts(plan), &done, secs(now)) else {
        return Value::Null;
    };
    let item = &plan[i];
    json!({
        "id": item.id,
        "title": item.title,
        "points": item.points,
        "spent": spent,
        "planned": item.minutes.map(|m| m.saturating_mul(60)),
        "next": plan.get(i + 1).map(|n| &n.title),
    })
}

pub(crate) fn view_of(dir: &Path) -> Result<Value> {
    let mut v = view(&read(dir)?)?;
    v["project"] = json!(dir);
    Ok(v)
}

pub(crate) fn one_line(what: &str, text: &str) -> Result<String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(format!("{what} is empty"));
    }
    if t.contains(['\n', '\r']) {
        return Err(format!("{what} is one line"));
    }
    Ok(t.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemIn {
    id: Option<u64>,
    title: String,
    minutes: Option<u64>,
    points: Option<Vec<String>>,
}

const POINTS: usize = 8;
const MAX_MINUTES: u64 = 24 * 60;
const POINT_CHARS: usize = 120;

/// An item's points: at most 8, each one line of at most 120 characters.
fn points(title: &str, points: &[String]) -> Result<Vec<String>> {
    if points.len() > POINTS {
        return Err(format!("{title}: at most {POINTS} points"));
    }
    points
        .iter()
        .map(|t| {
            let t = one_line("a point", t)?;
            if t.chars().count() > POINT_CHARS {
                return Err(format!(
                    "{title}: a point is at most {POINT_CHARS} characters"
                ));
            }
            Ok(t)
        })
        .collect()
}

/// `plan_set`: replaces the plan. An item sent with its id keeps its tick,
/// and its points when it's sent without them.
pub(crate) fn plan_set(a: &Args, _: Via) -> Result<Value> {
    let dir = ops::project_dir(&a.text("project"))?;
    let items: Vec<ItemIn> = a
        .objects("items")
        .iter()
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| format!("items: {e}")))
        .collect::<Result<_>>()?;
    store::update_project(&dir, |p| {
        let old: Vec<PlanItem> = list(p, "plan")?;
        let mut next = old
            .iter()
            .map(|i| i.id)
            .chain(items.iter().filter_map(|i| i.id))
            .max()
            .unwrap_or(0)
            + 1;
        let mut plan: Vec<PlanItem> = vec![];
        for i in &items {
            let id = i.id.unwrap_or_else(|| {
                next += 1;
                next - 1
            });
            if plan.iter().any(|p| p.id == id) {
                return Err(format!("items: id {id} is listed twice"));
            }
            let kept = old.iter().find(|o| o.id == id);
            let title = one_line("an item's title", &i.title)?;
            if i.minutes.is_some_and(|m| m > MAX_MINUTES) {
                return Err(format!("{title}: at most {MAX_MINUTES} minutes (a day)"));
            }
            let points = match &i.points {
                Some(p) => points(&title, p)?,
                None => kept.map(|o| o.points.clone()).unwrap_or_default(),
            };
            plan.push(PlanItem {
                id,
                title,
                minutes: i.minutes,
                points,
                done: kept.and_then(|o| o.done),
                rest: kept.map(|o| o.rest.clone()).unwrap_or_default(),
            });
        }
        crate::poll::unplan(p, &plan)?;
        put_list(p, "plan", &plan)
    })?;
    view_of(&dir)
}

/// `plan_tick`: ticks an item with the time, or unticks it.
pub(crate) fn plan_tick(a: &Args, _: Via) -> Result<Value> {
    let dir = ops::project_dir(&a.text("project"))?;
    let id = a.number("id").unwrap_or_default() as u64;
    let undo = a.flag("undo");
    store::update_project(&dir, |p| {
        let mut plan: Vec<PlanItem> = list(p, "plan")?;
        let item = plan
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or(format!("no plan item {id}"))?;
        item.done = (!undo).then(Timestamp::now);
        put_list(p, "plan", &plan)
    })?;
    view_of(&dir)
}

/// A job that mustn't run during a stream and that holding the queue
/// doesn't stop because it has already started: a post, a render sent to
/// the `command` backend, which may upload, a video being made (#216), or
/// a reviewer trial (L3), noise batch (L4) or injection run (L5), which
/// run the agent too.
pub(crate) fn uploading() -> Option<String> {
    jobs::list(None)
        .into_iter()
        .find(|j| {
            j.state == JobState::Running
                && (j.kind == "youtube"
                    || j.kind == "make"
                    || j.kind == "trial"
                    || j.kind == "noise"
                    || j.kind == "inject"
                    || (j.kind == "render" && j.tool == "command"))
        })
        .map(|j| {
            format!(
                "the {} job {} is running; wait for it or job_cancel it before going live",
                j.kind, j.id
            )
        })
}

/// Running jobs, as `{kind, id}`, for `stream_start`'s reply: a running
/// job isn't stopped by going live, only new ones are held.
fn running() -> Vec<Value> {
    jobs::list(None)
        .into_iter()
        .filter(|j| j.state == JobState::Running)
        .map(|j| json!({"kind": j.kind, "id": j.id}))
        .collect()
}

fn remove_live_file() -> Result<()> {
    let file = live_file();
    match fs::remove_file(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("can't remove {}: {e}", file.display()))
        }
        _ => Ok(()),
    }
}

/// Whether `[live] encoder` in config.toml chooses Studio's own encoder.
fn studio_chosen() -> Result<bool> {
    let c = store::read_config()?;
    Ok(c.rest
        .get("live")
        .and_then(|l| l.get("encoder"))
        .and_then(|e| e.as_str())
        == Some(STUDIO))
}

/// Whether Studio's own encoder records this stream.
fn on_studio(live: &Live) -> bool {
    live.encoder.as_deref() == Some(STUDIO)
}

/// `go_live_check`'s problems refuse a start on Studio's encoder. Answers
/// its warnings.
fn check_go_live(dir: &Path, to: &[String]) -> Result<Value> {
    let dir = Some(dir.to_string_lossy().into_owned());
    let check = crate::platform::check(dir, Some(to))?;
    let problems: Vec<&str> = check["problems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if problems.is_empty() {
        Ok(check["warnings"].clone())
    } else {
        Err(format!("not ready to go live: {}", problems.join("; ")))
    }
}

/// `stream_start`: writes the live file, then `[live]`. One stream at a time.
/// Under the live file's lock, which the runner takes before it starts a
/// job, so no job starts once the file is written. With Studio's encoder,
/// checks `go_live_check` first, starts the encoder (or takes over its
/// preview) and has it record, and send to the platforms `golive` chooses.
pub(crate) fn stream_start(a: &Args, via: Via) -> Result<Value> {
    let dir = ops::project_dir(&a.text("project"))?;
    // Live on Studio's encoder already: its encoder is started again if it
    // has stopped (ENCODER.md, Record).
    if live_path().is_some_and(|d| d == dir)
        && get::<Live>(&read(&dir)?, "live")?
            .is_some_and(|l| l.state == LiveState::Live && on_studio(&l))
    {
        return crate::recordings::restart(&dir, a, via);
    }
    fs::create_dir_all(store::home()).map_err(|e| format!("can't make the studio's home: {e}"))?;
    if studio_chosen()? {
        crate::recordings::one_at_a_time(|| start_now(a, via, &dir, true))
    } else {
        start_now(a, via, &dir, false)
    }
}

fn start_now(a: &Args, via: Via, dir: &Path, studio: bool) -> Result<Value> {
    let (dir, file) = (dir.to_path_buf(), live_file());
    // Started here, so stopped here if the start is refused.
    let mut ours = false;
    let (mut to, mut record_only, mut warnings) = (vec![], None, Value::Null);
    if studio {
        match live_path() {
            Some(other) if missing(&other) => return Err(stale_why(&other)),
            Some(other) => {
                return Err(format!(
                    "the stream in {} is live; stream_end it first",
                    other.display()
                ));
            }
            None => {}
        }
        (to, record_only) = crate::golive::choose(a, via, None)?;
        warnings = check_go_live(&dir, &to)?;
        ours = crate::encoder::busy().is_none();
        // A refused preview, said as a refused start.
        crate::encoder::start(false).map_err(|e| {
            e.strip_prefix("no preview now: ")
                .map_or(e.clone(), str::to_string)
        })?;
    }
    let running = store::locked(&file, || {
        match live_path() {
            Some(other) if missing(&other) => return Err(stale_why(&other)),
            Some(other) => {
                return Err(format!(
                    "the stream in {} is live; stream_end it first",
                    other.display()
                ));
            }
            None if file.exists() => return Err(held().unwrap_or_default()),
            None => {}
        }
        // Nothing heavy beside a broadcast, and the encoder is, unless it's
        // the stream's own.
        if let Some(pid) = crate::encoder::busy().filter(|_| !studio) {
            return Err(format!(
                "Studio's encoder is running (pid {pid}); preview on=no stops it, then stream_start"
            ));
        }
        // A preview stopped since it was taken over: `preview` on=no takes
        // this lock too.
        if studio && crate::encoder::running().is_none() {
            return Err(
                "Studio's encoder stopped as the stream started; stream_start again".into(),
            );
        }
        // The file first: from here the runner starts nothing. Through a
        // rename, so `mark` never reads half a path.
        let tmp = file.with_extension("tmp");
        let io = |e: std::io::Error| format!("can't write {}: {e}", file.display());
        fs::write(&tmp, dir.to_string_lossy().as_bytes()).map_err(io)?;
        fs::rename(&tmp, &file).map_err(io)?;
        let started = uploading().map_or(Ok(()), Err).and_then(|()| {
            store::update_project(&dir, |p| {
                p.step(CUTS).map_err(|_| {
                    format!("a stream's project needs a {CUTS} step: use the live workflow")
                })?;
                if let Some(l) = get::<Live>(p, "live")? {
                    return Err(match l.state {
                        LiveState::Live => "this stream is already live".into(),
                        LiveState::Ended => {
                            "this stream has ended; make a new project for the next".into()
                        }
                    });
                }
                let live = Live {
                    state: LiveState::Live,
                    started: Timestamp::now(),
                    record_zero: None,
                    ended: None,
                    recording: None,
                    record_stopped: None,
                    record_stopped_why: None,
                    encoder: studio.then(|| STUDIO.into()),
                    platforms: to.clone(),
                    next_marker: 1,
                    rest: Default::default(),
                };
                put(p, "live", &live)
            })
        });
        if let Err(e) = started {
            remove_live_file()?;
            return Err(e);
        }
        Ok(running())
    });
    let running = match running {
        Err(e) if ours => {
            let _ = crate::encoder::stop();
            return Err(e);
        }
        r => r?,
    };
    if studio {
        // Live from here whatever the encoder says: a stream is never ended
        // on a guess, and stream_status reports an encoder that failed.
        let encoder = match crate::encoder::record(
            &dir,
            &to,
            record_only,
            crate::chat::plan(&dir, via, &to),
            false,
        ) {
            Ok(s) => {
                let r = &s["recording"];
                let zero = r["record_zero"].as_str().and_then(|t| t.parse().ok());
                let path = r["path"].as_str().map(str::to_string);
                store::update_project(&dir, |p| {
                    let mut live = started(p)?;
                    live.record_zero = zero;
                    live.recording = path.clone();
                    put(p, "live", &live)
                })?;
                s
            }
            Err(e) => {
                json!({ "error": format!("{e}; the stream stays live until stream_end") })
            }
        };
        let mut v = view_of(&dir)?;
        v["running"] = running.into();
        v["encoder"] = encoder;
        v["warnings"] = warnings;
        v["record_only"] = json!(record_only);
        return Ok(v);
    }
    let obs = match start_recording() {
        Ok(zero) => {
            store::update_project(&dir, |p| {
                let mut live = started(p)?;
                live.record_zero = Some(zero);
                put(p, "live", &live)
            })?;
            json!({"recording": true})
        }
        Err(e) => {
            json!({"error": format!("{e}; markers have the clock time only until OBS answers")})
        }
    };
    let mut v = view_of(&dir)?;
    v["running"] = running.into();
    v["obs"] = obs;
    Ok(v)
}

/// The clock time `secs` ago.
fn ago(at: Timestamp, secs: f64) -> Timestamp {
    at - SignedDuration::from_secs_f64(secs)
}

/// Asks OBS to record if it isn't; the clock time of 0:00 in the recording.
fn start_recording() -> Result<Timestamp> {
    let mut obs = Obs::connect()?;
    let (on, secs) = obs.record()?;
    if on {
        return Ok(ago(Timestamp::now(), secs));
    }
    obs.start_record()?;
    // ponytail: 0:00 is taken as StartRecord's reply; S8 measures how far
    // OBS's first frame lands from it.
    Ok(Timestamp::now())
}

/// Slack before `record_zero` when looking for the recording's file.
const SLACK: SignedDuration = SignedDuration::from_secs(5);

/// Where to look for this stream's file in OBS's folder: changed since its
/// recording began. None when OBS never told us it recorded this stream,
/// so an unrelated file is never taken.
fn since(live: &Live) -> Option<Timestamp> {
    live.record_zero.map(|z| z - SLACK)
}

/// The newest file in OBS's recording folder changed since `since`.
fn newest_file(obs: &mut Obs, since: Option<Timestamp>) -> Result<Option<String>> {
    match since {
        Some(t) => Ok(obs::newest(&obs.record_dir()?, t)),
        None => Ok(None),
    }
}

/// What OBS says of a live stream. Ends the stream once OBS has stopped
/// recording and broadcasting and this stream's file is found; never when
/// OBS doesn't answer, because ending a stream lets heavy jobs start.
fn watch(dir: &Path, since: Option<Timestamp>) -> Result<Value> {
    let asked = Obs::connect().and_then(|mut obs| {
        let recording = obs.record()?.0;
        let streaming = obs.streaming()?;
        let file = match recording || streaming {
            true => None,
            false => newest_file(&mut obs, since)?,
        };
        Ok((recording, streaming, file))
    });
    Ok(match asked {
        Err(e) => json!({"error": format!("{e}; the stream stays live")}),
        Ok((false, false, Some(file))) => {
            let prep = finish(dir, Some(file))?;
            json!({"recording": false, "streaming": false, "ended": true, "prep": prep})
        }
        Ok((false, false, None)) => json!({
            "recording": false,
            "streaming": false,
            "warning": "OBS has stopped, but its recording folder has no file from this stream; stream_end with recording",
        }),
        Ok((recording, streaming, _)) => json!({"recording": recording, "streaming": streaming}),
    })
}

/// `stream_status`: the live stream, or the one named. Says when the live
/// file is stale.
pub(crate) fn stream_status(a: &Args, _: Via) -> Result<Value> {
    if a.opt("project").is_none() {
        match live_path() {
            Some(dir) if missing(&dir) => {
                return Ok(json!({"live": null, "stale": dir, "error": stale_why(&dir)}));
            }
            None => return Ok(json!({"live": null, "held": held()})),
            Some(_) => {}
        }
    }
    let dir = project(a)?;
    let live = get::<Live>(&read(&dir)?, "live")?.filter(|l| l.state == LiveState::Live);
    let studio = live.as_ref().is_some_and(on_studio);
    // Studio's encoder never ends the stream by itself, and OBS isn't asked.
    let obs = match &live {
        Some(l) if !studio => watch(&dir, since(l))?,
        _ => Value::Null,
    };
    let mut v = view_of(&dir)?;
    if !obs.is_null() {
        v["obs"] = obs;
    }
    if studio {
        let mut e = crate::encoder::report();
        v["record_only"] = e["record_only"].take();
        v["encoder"] = e;
    }
    Ok(v)
}

/// `mark`: a marker for the last 1, 3 or 5 minutes, with the clock time.
pub(crate) fn mark(a: &Args, via: Via) -> Result<Value> {
    let minutes = a.number("minutes").unwrap_or_default() as u64;
    if !LENGTHS.contains(&minutes) {
        return Err(format!("a marker is 1, 3 or 5 minutes, not {minutes}"));
    }
    let label = a
        .opt("label")
        .map(|l| one_line("a label", &l))
        .transpose()?;
    let dir = project(a)?;
    let live = started(&read(&dir)?)?;
    if live.state != LiveState::Live {
        return Err(ENDED.into());
    }
    let at = Timestamp::now();
    let (timecode, warning) = if on_studio(&live) {
        // Studio's clock: OBS isn't asked.
        match live
            .record_zero
            .or_else(|| crate::encoder::record_zero(&dir))
        {
            Some(zero) => (Some((at - zero).as_secs_f64()), None),
            None => (None, Some("Studio's recording hasn't started".to_string())),
        }
    } else {
        match Obs::connect().and_then(|mut o| o.record()) {
            Ok((true, secs)) => (Some(secs), None),
            Ok((false, _)) => (None, Some("OBS isn't recording".to_string())),
            Err(e) => (None, Some(e)),
        }
    };
    let marker = store::update_project(&dir, |p| {
        let mut live = started(p)?;
        if live.state != LiveState::Live {
            return Err(ENDED.into());
        }
        // ponytail: `at` is taken before connecting, so record_zero lands
        // the connect time early (about 30 ms), nothing next to the 20 s pad.
        if let (None, Some(secs)) = (live.record_zero, timecode) {
            live.record_zero = Some(ago(at, secs));
        }
        let m = Marker {
            id: live.next_marker,
            at,
            timecode,
            minutes,
            label,
            via,
            rest: Default::default(),
        };
        live.next_marker += 1;
        let mut markers: Vec<Marker> = list(p, "marker")?;
        markers.push(m.clone());
        put(p, "live", &live)?;
        put_list(p, "marker", &markers)?;
        Ok(m)
    })?;
    let mut v = json!({"project": dir, "marker": marker});
    if let Some(w) = warning {
        v["warning"] = json!(format!("{w}: this marker has the clock time only"));
    }
    Ok(v)
}

/// Runs `f` on the stream's markers while its cuts aren't made yet, and
/// not while a prep job is cutting them. Then removes the marker's cut and
/// transcript, so the next prep job makes them again.
fn edit_markers(a: &Args, f: impl FnOnce(&mut Vec<Marker>, u64) -> Result<()>) -> Result<Value> {
    let dir = project(a)?;
    let id = a.number("id").unwrap_or_default() as u64;
    store::update_project(&dir, |p| {
        let live = started(p)?;
        if p.step(CUTS)?.state != State::Todo {
            return Err("the cuts are made; markers can't change now".into());
        }
        if live.state == LiveState::Ended
            && let Some(j) = crate::prep::busy(&dir)
        {
            return Err(format!(
                "the prep job {} is cutting the markers; wait for it or job_cancel it",
                j.id
            ));
        }
        let mut markers: Vec<Marker> = list(p, "marker")?;
        if !markers.iter().any(|m| m.id == id) {
            return Err(format!("no marker {id}"));
        }
        f(&mut markers, id)?;
        put_list(p, "marker", &markers)
    })?;
    let (video, text) = crate::prep::cut_files(&dir, id);
    for file in [video, text] {
        match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("can't remove {}: {e}", file.display()));
            }
            _ => {}
        }
    }
    view_of(&dir)
}

/// `marker_set`: a marker's length or label. An empty label clears it.
pub(crate) fn marker_set(a: &Args, _: Via) -> Result<Value> {
    let minutes = a.number("minutes").map(|n| n as u64);
    if let Some(n) = minutes.filter(|n| !LENGTHS.contains(n)) {
        return Err(format!("a marker is 1, 3 or 5 minutes, not {n}"));
    }
    let label = match a.opt("label") {
        Some(l) if l.trim().is_empty() => Some(None),
        Some(l) => Some(Some(one_line("a label", &l)?)),
        None => None,
    };
    edit_markers(a, |markers, id| {
        let m = markers.iter_mut().find(|m| m.id == id).unwrap();
        if let Some(n) = minutes {
            m.minutes = n;
        }
        if let Some(l) = label {
            m.label = l;
        }
        Ok(())
    })
}

/// `marker_remove`: a marker pressed by mistake.
pub(crate) fn marker_remove(a: &Args, _: Via) -> Result<Value> {
    edit_markers(a, |markers, id| {
        markers.retain(|m| m.id != id);
        Ok(())
    })
}

/// `suggest`: one line for the stream page.
pub(crate) fn suggest(a: &Args, _: Via) -> Result<Value> {
    let text = one_line("a suggestion", &a.text("text"))?;
    if text.chars().count() > SUGGESTION_MAX {
        return Err(format!(
            "a suggestion is {SUGGESTION_MAX} characters at most"
        ));
    }
    let dir = project(a)?;
    store::update_project(&dir, |p| {
        started(p)?;
        let mut all: Vec<Suggestion> = list(p, "suggestion")?;
        all.push(Suggestion {
            at: Timestamp::now(),
            text,
            rest: Default::default(),
        });
        put_list(p, "suggestion", &all)
    })?;
    view_of(&dir)
}

/// For the encoder: its recording of the stream in `dir` stopped early, at
/// `at`, because `why`. The first stop is kept.
pub fn recording_stopped(dir: &Path, at: Timestamp, why: &str) -> Result<()> {
    store::update_project(dir, |p| {
        let mut live = started(p)?;
        if live.record_stopped.is_none() {
            live.record_stopped = Some(at);
            live.record_stopped_why = Some(why.into());
            put(p, "live", &live)?;
        }
        Ok(())
    })
}

/// `stream_end`: ends the stream, records the recording and removes the
/// live file. On a live file whose project has gone, only clears the file;
/// on a stream already ended whose file is still there, only removes it.
pub(crate) fn stream_end(a: &Args, _: Via) -> Result<Value> {
    let arg = a.text("project");
    let file = live_file();
    let stale = live_path().filter(|d| missing(d) && *d == Path::new(&arg));
    if let Some(stale) = stale {
        store::locked(&file, remove_live_file)?;
        return Ok(json!({"cleared": file, "project": stale, "live": null}));
    }
    let dir = ops::project_dir(&arg)?;
    // A start or a restart under way goes first, and one that comes while
    // the stream ends finds it ended.
    if on_studio(&started(&read(&dir)?)?) {
        crate::recordings::one_at_a_time(|| end_now(a, &dir))
    } else {
        end_now(a, &dir)
    }
}

fn end_now(a: &Args, dir: &Path) -> Result<Value> {
    let dir = dir.to_path_buf();
    let live = started(&read(&dir)?)?;
    let mut encoder = None;
    let recording = match live.state {
        LiveState::Live if on_studio(&live) => {
            let named = a.opt("recording");
            if let Some(r) = &named {
                a_file(r)?;
                if !crate::recordings::files(&read(&dir)?)?.is_empty() {
                    return Err("recording: this stream was recorded in several files, listed in [[recording]]; stream_end takes them from there, so leave recording out".into());
                }
            }
            // Stopped, or dead: its file as it stands either way.
            let mut last = crate::encoder::end();
            // The stream ends all the same: a stream is never left live on
            // a note it couldn't write.
            if let Err(e) = crate::recordings::ended(&dir, &last) {
                let note = format!("can't note where the last file ended: {e}");
                last["warning"] = json!(match last["warning"].as_str() {
                    Some(w) => format!("{w}; {note}"),
                    None => note,
                });
            }
            encoder = Some(last);
            if live.record_zero.is_none()
                && let Some(zero) = crate::encoder::record_zero(&dir)
            {
                store::update_project(&dir, |p| {
                    let mut l = started(p)?;
                    l.record_zero = Some(zero);
                    put(p, "live", &l)
                })?;
            }
            named
                .or_else(|| crate::encoder::recording_path(&dir))
                .or(live.recording.clone())
        }
        LiveState::Live => Some(recording_of(a.opt("recording"), since(&live))?),
        LiveState::Ended => None,
    };
    let prep = finish(&dir, recording)?;
    let mut v = view_of(&dir)?;
    v["prep"] = prep;
    if let Some(e) = encoder {
        v["encoder"] = e;
    }
    Ok(v)
}

fn a_file(r: &str) -> Result<()> {
    let rec = Path::new(r);
    if !rec.is_absolute() || !rec.is_file() {
        return Err(format!("recording: {r} is not a file's full path"));
    }
    Ok(())
}

/// The stream's recording, for `stream_end`. Refused while OBS broadcasts.
/// If OBS is recording, stops it and takes the file from its reply; if it
/// has stopped, takes the newest file in its recording folder changed since
/// `since`. `named` wins, and is needed when OBS doesn't answer.
fn recording_of(named: Option<String>, since: Option<Timestamp>) -> Result<String> {
    if let Some(r) = &named {
        a_file(r)?;
    }
    let mut broadcasting = false;
    let asked = Obs::connect().and_then(|mut obs| {
        if obs.streaming()? {
            broadcasting = true;
            return Ok(None);
        }
        if obs.record()?.0 {
            return obs.stop_record().map(Some);
        }
        newest_file(&mut obs, since)
    });
    if broadcasting {
        return Err("OBS is still broadcasting: stop the stream in OBS first".into());
    }
    let r = match (named, asked) {
        (Some(r), _) | (None, Ok(Some(r))) => r,
        (None, Ok(None)) => {
            return Err("OBS's recording folder has no file from this stream; give recording: the file OBS wrote".into());
        }
        (None, Err(e)) => return Err(format!("{e}; give recording: the file OBS wrote")),
    };
    a_file(&r)?;
    Ok(r)
}

/// Writes the end of the stream and removes the live file, under its lock,
/// then queues the prep job. Answers the job, or why it wasn't queued.
fn finish(dir: &Path, recording: Option<String>) -> Result<Value> {
    let file = live_file();
    store::locked(&file, || {
        let ours = live_path().is_some_and(|d| d == dir);
        store::update_project(dir, |p| {
            let mut live = started(p)?;
            match live.state {
                // A crash between the two writes left the file behind.
                LiveState::Ended if ours => return Ok(()),
                LiveState::Ended => return Err("this stream has already ended".into()),
                LiveState::Live => {}
            }
            live.recording.clone_from(&recording);
            live.state = LiveState::Ended;
            live.ended = Some(Timestamp::now());
            // The stream ends all the same on polls that can't be read.
            if let Err(e) = crate::poll::settle(p, dir, Timestamp::now()) {
                eprintln!("the polls weren't closed and counted: {e}");
            }
            put(p, "live", &live)
        })?;
        if ours {
            remove_live_file()?;
        }
        Ok(())
    })?;
    // The stream has ended either way: a prep job that can't be queued is
    // said in the reply, and job_start with kind prep tries again.
    Ok(crate::prep::start(dir.to_path_buf()).map_or_else(|e| json!({"error": e}), |j| json!(j)))
}

/// The keys when `[live] keys` doesn't set them: the three mark keys by
/// minutes, then the card's next section and hide or show, then the poll:
/// open the next planned one, or close the open one.
const KEYS: [(&str, &str); 6] = [
    ("1", "Control+Alt+1"),
    ("3", "Control+Alt+3"),
    ("5", "Control+Alt+5"),
    ("next", "Control+Alt+Right"),
    ("card", "Control+Alt+0"),
    ("poll", "Control+Alt+P"),
];

/// Every key as `[live] keys` sets it, defaults filled in, the first key
/// macOS would refuse, and the first key given twice.
fn keys_of(live: Option<&toml::Value>) -> Keys {
    let (mut error, mut twice, mut left_out) = (None, None, None);
    let mut keys = Map::new();
    let mut seen: Vec<(u32, &str)> = vec![];
    for (m, default) in KEYS {
        let set = live.and_then(|l| l.get("keys")).and_then(|k| k.get(m));
        let text = match set {
            None => default,
            Some(v) => v.as_str().unwrap_or_default(),
        };
        match key(text) {
            Err(e) => drop(error.get_or_insert(format!("[live] keys \"{m}\" = {text:?}: {e}"))),
            Ok(k) => match seen.iter().find(|(id, _)| *id == k.id()) {
                // A default that a key set before it was added already
                // has: it's left off, and the others keep working.
                Some((_, other)) if set.is_none() => {
                    left_out.get_or_insert(format!(
                        "The {m} key is off: its default, {text}, is the \"{other}\" key in [live] keys. Give one of them another key in Settings."
                    ));
                    keys.insert(m.into(), "".into());
                    continue;
                }
                Some((_, other)) => drop(twice.get_or_insert(format!(
                    "[live] keys \"{m}\" = {text:?} is the same key as \"{other}\""
                ))),
                None => seen.push((k.id(), m)),
            },
        }
        keys.insert(m.into(), text.into());
    }
    Keys {
        keys,
        error,
        twice,
        left_out,
    }
}

/// `[live] keys` as read: every key's text (empty for one left off), the
/// first key macOS would refuse, the first given twice, and the first
/// default left off because a key set by hand has it.
struct Keys {
    keys: Map<String, Value>,
    error: Option<String>,
    twice: Option<String>,
    left_out: Option<String>,
}

/// The `[live]` fields `live_settings` writes as text.
const TEXTS: [&str; 4] = ["folder", "language", "model", "instructions"];

/// A mark key's text, read the way the window registers it. macOS refuses
/// a key whose only modifiers are Option and Shift.
pub fn key(text: &str) -> Result<HotKey> {
    let key: HotKey = text.parse().map_err(|e| format!("{e}"))?;
    if !key.mods.intersects(Modifiers::CONTROL | Modifiers::SUPER) {
        return Err("macOS refuses a shortcut whose only modifiers are Option and Shift; add Control or Command".into());
    }
    Ok(key)
}

/// `live_settings`: writes the fields given to `[live]` in config.toml,
/// once every one checks, then reads `[live]` back with the render backend.
pub(crate) fn live_settings(a: &Args, _: Via) -> Result<Value> {
    let keys: Option<Map<String, Value>> = a
        .opt("keys")
        .map(|t| serde_json::from_str(&t).map_err(|e| format!("keys isn't a JSON object: {e}")))
        .transpose()?;
    for (m, v) in keys.iter().flatten() {
        if !KEYS.iter().any(|(k, _)| k == m) {
            return Err(format!(
                "keys: {m:?} isn't a key: 1, 3 or 5 minutes, next, card or poll"
            ));
        }
        let text = v.as_str().ok_or(format!("keys \"{m}\" isn't text"))?;
        // Empty puts the key back to its default.
        if text.is_empty() {
            continue;
        }
        key(text).map_err(|e| format!("keys \"{m}\" = {text:?}: {e}"))?;
    }
    let pad = a.number("pad_seconds");
    if pad.is_some_and(|p| p < 0.0) {
        return Err("pad_seconds is 0 or more".into());
    }
    if a.opt("folder")
        .is_some_and(|f| !f.is_empty() && !Path::new(&f).is_absolute())
    {
        return Err("folder: write the full path, starting with /".into());
    }
    let encoder = a.opt("encoder");
    match encoder.as_deref() {
        None | Some("obs" | STUDIO) => {}
        Some(e) => return Err(format!("encoder should be obs or studio, not {e:?}")),
    }
    let card = match a.opt("card").as_deref() {
        None => None,
        Some("on") => Some(Some(true)),
        Some("off") => Some(Some(false)),
        Some("") => Some(None),
        Some(c) => return Err(format!("card should be on or off, not {c:?}")),
    };
    let popups = a.opt("popups");
    match popups.as_deref() {
        None | Some("" | "all" | "picked" | "off") => {}
        Some(p) => return Err(format!("popups should be all, picked or off, not {p:?}")),
    }
    let upload = a.number("upload_mbps");
    if upload.is_some_and(|u| u <= 0.0) {
        return Err("upload_mbps is more than 0".into());
    }
    if keys.is_some()
        || pad.is_some()
        || encoder.is_some()
        || upload.is_some()
        || card.is_some()
        || popups.is_some()
        || TEXTS.iter().any(|k| a.opt(k).is_some())
    {
        store::update_config(|c| {
            let not_table = |t: &str| format!("{t} in config.toml isn't a table");
            if let Some(p) = &popups {
                let chat = c
                    .rest
                    .entry("chat")
                    .or_insert(toml::Table::new().into())
                    .as_table_mut()
                    .ok_or_else(|| not_table("[chat]"))?;
                match p.as_str() {
                    "" => drop(chat.remove("popups")),
                    p => drop(chat.insert("popups".into(), p.into())),
                }
            }
            let live = c
                .rest
                .entry("live")
                .or_insert(toml::Table::new().into())
                .as_table_mut()
                .ok_or_else(|| not_table("[live]"))?;
            // Empty text clears the field.
            for k in TEXTS {
                match a.opt(k) {
                    Some(v) if v.is_empty() => drop(live.remove(k)),
                    Some(v) => drop(live.insert(k.into(), v.into())),
                    None => {}
                }
            }
            if let Some(p) = pad {
                live.insert("pad_seconds".into(), p.into());
            }
            if let Some(e) = &encoder {
                live.insert("encoder".into(), e.as_str().into());
            }
            if let Some(u) = upload {
                live.insert("upload_mbps".into(), u.into());
            }
            match card {
                Some(Some(on)) => drop(live.insert("card".into(), on.into())),
                Some(None) => drop(live.remove("card")),
                None => {}
            }
            if let Some(keys) = keys {
                let table = live
                    .entry("keys")
                    .or_insert(toml::Table::new().into())
                    .as_table_mut()
                    .ok_or_else(|| not_table("[live] keys"))?;
                for (m, v) in keys {
                    match v.as_str().unwrap_or_default() {
                        "" => drop(table.remove(&m)),
                        text => drop(table.insert(m, text.into())),
                    }
                }
                // Refused before it's written: a key given twice. A key
                // macOS refuses that was already there doesn't block it.
                if let Some(e) = keys_of(Some(&live.clone().into())).twice {
                    return Err(e);
                }
            }
            Ok(())
        })?;
    }
    let config = store::read_config()?;
    let live = config.rest.get("live");
    let field = |k: &str| live.and_then(|l| l.get(k)).and_then(|v| v.as_str());
    let Keys {
        keys,
        error,
        twice,
        left_out,
    } = keys_of(live);
    let error = error.or(twice);
    let mut v = json!({
        "folder": field("folder"),
        "keys": keys,
        "pad_seconds": crate::prep::settings().0,
        "language": field("language"),
        "model": field("model"),
        "instructions": field("instructions"),
        "encoder": field("encoder").unwrap_or("obs"),
        // Unset, the card is on with Studio's encoder only: OBS's capture
        // can't leave it out (docs/ENCODER.md, "The plan card").
        "card": live
            .and_then(|l| l.get("card"))
            .and_then(|v| v.as_bool())
            .unwrap_or(field("encoder") == Some("studio")),
        "upload_mbps": live
            .and_then(|l| l.get("upload_mbps"))
            .and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64))),
        "popups": crate::chat::Popups::of(&config).show,
        "error": error,
        "keys_off": left_out,
    });
    match crate::render::RenderBackend::from_config() {
        Ok(b) => v["backend"] = b.name().into(),
        Err(e) => v["backend_error"] = e.into(),
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #147: the encoder writes the first early stop, and only that.
    #[test]
    fn the_first_early_stop_of_the_recording_is_kept() {
        let t = tempfile::tempdir().unwrap();
        let mut p = Project::new("S", None, "live", Timestamp::now()).unwrap();
        let none = |p: &mut Project| {
            put(
                p,
                "live",
                &Live {
                    state: LiveState::Live,
                    started: "2026-12-01T14:00:05Z".parse().unwrap(),
                    record_zero: None,
                    ended: None,
                    recording: None,
                    record_stopped: None,
                    record_stopped_why: None,
                    encoder: None,
                    platforms: vec![],
                    next_marker: 1,
                    rest: Default::default(),
                },
            )
        };
        assert!(recording_stopped(t.path(), Timestamp::now(), "x").is_err());
        none(&mut p).unwrap();
        store::create_project(t.path(), &p).unwrap();
        let first: Timestamp = "2026-12-01T15:00:00Z".parse().unwrap();
        recording_stopped(t.path(), first, "the disk was nearly full").unwrap();
        recording_stopped(t.path(), Timestamp::now(), "later").unwrap();
        let live = started(&read(t.path()).unwrap()).unwrap();
        assert_eq!(live.record_stopped, Some(first));
        assert_eq!(
            live.record_stopped_why.as_deref(),
            Some("the disk was nearly full")
        );
    }

    #[test]
    fn the_tables_round_trip_through_project_toml() {
        let mut p = Project::new("S", None, "live", Timestamp::now()).unwrap();
        let live = Live {
            state: LiveState::Live,
            started: "2026-12-01T14:00:05Z".parse().unwrap(),
            record_zero: None,
            ended: None,
            recording: None,
            record_stopped: Some("2026-12-01T15:10:00Z".parse().unwrap()),
            record_stopped_why: Some("the disk was nearly full".into()),
            encoder: Some("studio".into()),
            platforms: vec![],
            next_marker: 2,
            rest: Default::default(),
        };
        put(&mut p, "live", &live).unwrap();
        let m = Marker {
            id: 1,
            at: "2026-12-01T14:41:07Z".parse().unwrap(),
            timecode: Some(2467.2),
            minutes: 3,
            label: Some("the demo worked".into()),
            via: Via::Window,
            rest: Default::default(),
        };
        put_list(&mut p, "marker", std::slice::from_ref(&m)).unwrap();
        let text = toml::to_string(&p).unwrap();
        let back: Project = toml::from_str(&text).unwrap();
        assert_eq!(get::<Live>(&back, "live").unwrap(), Some(live));
        assert_eq!(list::<Marker>(&back, "marker").unwrap(), vec![m]);
        // A TOML datetime, as a person might type it, reads too.
        let typed: Project = toml::from_str(
            &text.replace("at = \"2026-12-01T14:41:07Z\"", "at = 2026-12-01T14:41:07Z"),
        )
        .unwrap();
        assert_eq!(
            list::<Marker>(&typed, "marker").unwrap()[0].at,
            back_at(&back)
        );
    }

    fn back_at(p: &Project) -> Timestamp {
        list::<Marker>(p, "marker").unwrap()[0].at
    }

    #[test]
    fn the_current_section() {
        // 10, 20 and 5 minutes: starts at 0, 600 and 1800 seconds.
        let starts = [Some(0), Some(600), Some(1800)];
        let none = [None; 3];
        // The time before the first start, and the first second.
        assert_eq!(current(&starts, &none, -5), Some((0, 0)));
        assert_eq!(current(&starts, &none, 0), Some((0, 0)));
        // The clock reaching a start.
        assert_eq!(current(&starts, &none, 599), Some((0, 599)));
        assert_eq!(current(&starts, &none, 600), Some((1, 0)));
        assert_eq!(current(&starts, &none, 1900), Some((2, 100)));
        // A tick moving on early: the second section began at the tick.
        let ticked = [Some(300), None, None];
        assert_eq!(current(&starts, &ticked, 400), Some((1, 100)));
        // A late tick doesn't hold the clock back.
        assert_eq!(
            current(&starts, &[Some(700), None, None], 800),
            Some((1, 200))
        );
        // A later section ticked out of order: the first unticked shows.
        assert_eq!(
            current(&starts, &[None, None, Some(100)], 200),
            Some((0, 200))
        );
        assert_eq!(
            current(&starts, &[Some(50), None, Some(100)], 200),
            Some((1, 150))
        );
        // A 0-minute section is passed straight away.
        assert_eq!(
            current(&[Some(0), Some(0), Some(60)], &[None; 3], 0),
            Some((1, 0))
        );
        // Every section ticked.
        assert_eq!(current(&starts, &[Some(1); 3], 2), None);
        assert_eq!(current(&[], &[], 0), None);
    }

    #[test]
    fn a_section_with_no_minutes_waits_for_its_tick() {
        let plan: Vec<PlanItem> = [Some(10), None, Some(5)]
            .into_iter()
            .enumerate()
            .map(|(i, minutes)| PlanItem {
                id: i as u64 + 1,
                title: format!("s{i}"),
                minutes,
                points: vec![],
                done: None,
                rest: Default::default(),
            })
            .collect();
        let starts = starts(&plan);
        assert_eq!(starts, [Some(0), Some(600), None]);
        assert_eq!(current(&starts, &[None; 3], 99_999), Some((1, 99_399)));
        assert_eq!(
            current(&starts, &[None, Some(5000), None], 5100),
            Some((2, 100))
        );
    }

    #[test]
    fn a_tick_before_going_live_counts_from_the_start() {
        let now = Timestamp::now();
        let started = now - jiff::SignedDuration::from_secs(100);
        let live = Live {
            state: LiveState::Live,
            started,
            record_zero: None,
            ended: None,
            recording: None,
            record_stopped: None,
            record_stopped_why: None,
            encoder: None,
            platforms: vec![],
            next_marker: 1,
            rest: Default::default(),
        };
        let item = |id, done| PlanItem {
            id,
            title: format!("s{id}"),
            minutes: Some(10),
            points: vec![],
            done,
            rest: Default::default(),
        };
        let early = started - jiff::SignedDuration::from_secs(500);
        let s = section(&[item(1, Some(early)), item(2, None)], &live, now);
        assert_eq!(
            (s["id"].as_u64(), s["spent"].as_i64()),
            (Some(2), Some(100))
        );
    }

    #[test]
    fn one_line_only() {
        assert!(one_line("x", " ok ").is_ok());
        assert!(one_line("x", "two\nlines").is_err());
        assert!(one_line("x", "  ").is_err());
    }
}

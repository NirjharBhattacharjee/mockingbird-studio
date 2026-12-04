//! The picture maker: from the shots (`plan.json`), video over the passed
//! mix, in a new try (`attempts/<n>/`). The agent builds the picture as a
//! mockingbird project with mockingbird's tools; Studio then renders it and
//! lays the mix under it. The mix is never changed: the render's own sound
//! is dropped, and `mix.wav` is checked before the run, after it and at the
//! end.
//!
//! The look: mockingbird won't render graphics until a project's look is
//! approved or skipped, and only the user decides that. The one way Studio
//! skips it is the user's own setting, "Studio picks the look", saved with
//! its time outside the video's folder, where the agent can't write. Nothing
//! in the video's folder counts, whatever it says. With the setting off,
//! nothing is made.
//!
//! Made fresh, the shots are split into parts, up to the agent's `at_once`,
//! each made by its own run at the same time in `attempts/<n>/parts/<k>/`,
//! then joined into the try's one project. A redo is one run on the last
//! try's project.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::{Agent, Cancel, Outcome, Step, outside, run, run_shared, strings};
use crate::mix::{Tools, rendered};
use crate::picture::{Plan, Shot};
use crate::review::Judged;
use crate::sound::SoundMap;
use crate::story::{Brief, brand_data};
use crate::video::{ATTEMPTS, Error, MIX, Result, State, Video};
use crate::write_atomic;

/// The progress logged once mockingbird has rendered a try's picture.
pub const PICTURE_RENDERED: &str = "picture rendered";
/// The made video, in its try's folder.
pub const VIDEO: &str = "video.mp4";
/// The agent's mockingbird project, in its try's folder.
pub const PROJECT: &str = "project.json";
/// The parts a try was made in, each in its own folder: `parts/<k>/`.
pub const PARTS: &str = "parts";

/// The user's "Studio picks the look" setting and when they set it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookSetting {
    pub studio_picks: bool,
    /// Milliseconds since 1970, UTC.
    pub at_ms: u64,
    /// Where the user switched it: the window, the command line or their
    /// MCP client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// The user's words, when they switched it through their MCP client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl LookSetting {
    /// Saves the user's choice at `path`, in Studio's own settings, with the
    /// time.
    pub fn save(path: &Path, studio_picks: bool) -> Result<LookSetting> {
        LookSetting::save_by(path, studio_picks, None, None)
    }

    /// [`LookSetting::save`], recording where the user switched it and
    /// their words, as an approval is.
    pub fn save_by(
        path: &Path,
        studio_picks: bool,
        via: Option<&str>,
        note: Option<&str>,
    ) -> Result<LookSetting> {
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let setting = LookSetting {
            studio_picks,
            at_ms,
            via: via.map(str::to_string),
            note: note.map(str::to_string),
        };
        let json = serde_json::to_vec_pretty(&setting).expect("a setting always serialises");
        write_atomic(path, &json).map_err(|e| {
            Error(format!(
                "Couldn't save the look setting at {}: {e}. Check the folder can be written, then switch it again.",
                path.display()
            ))
        })?;
        Ok(setting)
    }

    /// The setting at `path`, if it's on. Refuses a file in the video's
    /// folder: the agent can write there.
    pub fn on(path: &Path, video: &Video) -> Result<LookSetting> {
        let off = Error(
            "\"Studio picks the look\" is off, and only you approve a video's look, so nothing was made. Switch on \"Studio picks the look\" in Studio's settings, then make the video again."
                .into(),
        );
        if !path.is_absolute() {
            return Err(Error(format!(
                "The look setting {} isn't a full path. Give the full path of Studio's own settings file, then make the video again.",
                path.display()
            )));
        }
        // Both where it's named and, through any link, where it really is.
        let dir = video.dir().canonicalize().ok();
        let named = path.parent().and_then(|p| p.canonicalize().ok());
        let real = path.canonicalize().ok();
        if let Some(dir) = &dir
            && [named, real].iter().flatten().any(|p| p.starts_with(dir))
        {
            return Err(Error(format!(
                "The look setting {} is in the video's folder, where the agent can write, so it doesn't count. Keep it in Studio's own settings, then make the video again.",
                path.display()
            )));
        }
        let Ok(bytes) = fs::read(path) else {
            return Err(off);
        };
        match serde_json::from_slice::<LookSetting>(&bytes) {
            Ok(s) if s.studio_picks => Ok(s),
            Ok(_) => Err(off),
            Err(e) => Err(Error(format!(
                "The look setting {} can't be read ({e}). Switch \"Studio picks the look\" again in Studio's settings.",
                path.display()
            ))),
        }
    }
}

/// The making step's agent: build the picture, never the sound, never the
/// render.
pub const STEP: Step = Step {
    role: "making",
    task: include_str!("../prompts/making.md"),
    files: &["Read", "Write", "Edit", "Glob", "Grep"],
    mockingbird: &["guide", "status", "frames", "edit", "motion"],
};

/// Makes the video in a new try once the shots are planned on a passed mix,
/// and only with "Studio picks the look" on in the setting at `setting`. The
/// agent builds the picture; Studio skips the look, renders with `tools` and
/// lays the mix under it. With shots to `redo`, the try starts from the last
/// try's project and the agent changes only those. Returns the made video;
/// the video stays in the making step, for the checks. `None` if it was
/// cancelled.
pub fn make(
    agent: &Agent,
    tools: &mut dyn Tools,
    setting: &Path,
    video: &mut Video,
    cancel: &Cancel,
    redo: &[Judged],
) -> Result<Option<PathBuf>> {
    let state = video.state();
    if !matches!(state, State::Shots | State::Making) {
        return Err(Error(format!(
            "The video is made once its shots are planned: it is in the {state} step."
        )));
    }
    LookSetting::on(setting, video)?;
    video.mix_ok()?;
    let brief = Brief::read(video)?;
    let map = SoundMap::read(video)?;
    let plan = Plan::read(video)?;
    plan.check(&map).map_err(|why| {
        Error(format!(
            "The shots in plan.json can't be used: {why}. Plan the shots again."
        ))
    })?;
    if state == State::Shots {
        video.go(State::Making)?;
    }
    let dir = video.new_try()?;
    let project = dir.join(PROJECT);
    if !redo.is_empty()
        && let Some(last) = (1..video.tries())
            .rev()
            // A fix that was put back isn't built on.
            .filter(|n| !video.undone(*n))
            .map(|n| video.dir().join(ATTEMPTS).join(n.to_string()).join(PROJECT))
            .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
    {
        fs::copy(&last, &project).map_err(|e| {
            Error(format!(
                "Couldn't copy {} to {}: {e}. Check the disk has room, then make the video again.",
                last.display(),
                project.display()
            ))
        })?;
    }
    let recording = path(&brief.recording);
    let built = path(&project);
    let again = serde_json::to_string(redo).expect("shots always serialise");
    let mut data = vec![
        ("line", brief.line.as_str()),
        ("recording", recording.as_str()),
        ("layout", brief.layout.as_str()),
    ];
    let brand = brief.brand.as_ref().map(brand_data);
    if let Some(brand) = &brand {
        data.push(("brand", brand.as_str()));
    }
    let inputs = [brief.recording.as_path()];
    let known: Vec<PathBuf> = brief.recording.canonicalize().into_iter().collect();
    // ponytail: split by count, in shots one after another, not by what a
    // shot depends on; a redo isn't split. Split by length, or redo in the
    // parts the shots are in, if the timings call for it.
    let size = plan.shots.len().div_ceil(agent.at_once.max(1));
    let parts: Vec<&[Shot]> = match redo.is_empty() {
        true => plan.shots.chunks(size).collect(),
        false => vec![],
    };
    let outcome = if parts.len() > 1 {
        in_parts(agent, video, &dir, &parts, &data, &known, cancel)?
    } else {
        let shots = serde_json::to_string(&plan.shots).expect("shots always serialise");
        data.push(("shots", shots.as_str()));
        data.push(("project", built.as_str()));
        if !redo.is_empty() {
            data.push(("redo", again.as_str()));
        }
        run(agent, video, &STEP, &data, &inputs, cancel)?
    };
    if outcome == Outcome::Cancelled {
        return Ok(None);
    }
    // The agent has file tools on the folder: the mix may have changed
    // during the run.
    video.mix_ok()?;
    built_in(&project, &dir, video, &known)?;
    // It may have been switched off during the run.
    let look = LookSetting::on(setting, video)?;
    video.decision(
        "Studio picks the look",
        &format!(
            "the user switched \"Studio picks the look\" on at {} ms",
            look.at_ms
        ),
    )?;
    tools
        .tool(
            "edit",
            json!({"project": built, "ops": [{"op": "set", "look": {"skipped": true}}]}),
        )
        .map_err(failed)?;
    let answer = tools
        .tool("render", json!({"project": built}))
        .map_err(failed)?;
    let picture = rendered(&answer, &dir)
        .ok_or_else(|| failed(format!("mockingbird's render answered {answer:?}")))?;
    video.progress(State::Making, PICTURE_RENDERED, None)?;
    let out = dir.join(VIDEO);
    tools
        .ffmpeg(&[
            "-hide_banner".into(),
            "-nostdin".into(),
            "-y".into(),
            "-loglevel".into(),
            "error".into(),
            "-i".into(),
            path(&picture),
            "-i".into(),
            path(&video.dir().join(MIX)),
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            "1:a:0".into(),
            "-c:v".into(),
            "copy".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "256k".into(),
            "-shortest".into(),
            path(&out),
        ])
        .map_err(failed)?;
    video.mix_ok()?;
    Ok(Some(out))
}

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn failed(why: String) -> Error {
    Error(format!(
        "The video couldn't be made: {why}. Make the video again."
    ))
}

/// The project the agent built at `project`, refused unless it's a plain
/// file of JSON naming nothing outside the video's folder but the `known`
/// inputs. Relative paths are taken from `dir`, the project's folder.
fn built_in(project: &Path, dir: &Path, video: &Video, known: &[PathBuf]) -> Result<Value> {
    let built = path(project);
    // Not a link: Studio's own edit would follow it out of the folder.
    if !fs::symlink_metadata(project).is_ok_and(|m| m.is_file()) {
        return Err(failed(format!("the agent built no project at {built}")));
    }
    // Every path in the project, JSON escapes undone, must be in the folder
    // or the recording: mockingbird renders whatever the project names.
    let names: Value = fs::read(project)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(Value::is_object)
        .ok_or_else(|| failed(format!("the agent's project at {built} isn't JSON")))?;
    let unopened = |e: std::io::Error| failed(format!("can't open {}: {e}", dir.display()));
    let base = std::path::absolute(dir).map_err(unopened)?;
    let folder = video.dir().canonicalize().map_err(unopened)?;
    if let Some(name) = strings(&names)
        .into_iter()
        .find(|s| outside(&base, &folder, known, s))
    {
        return Err(failed(format!(
            "the agent's project at {built} names {name}, outside the video's folder"
        )));
    }
    Ok(names)
}

/// Makes each part's shots with its own run, all at the same time, each in
/// its own folder with its own project, then joins the projects into the
/// try's own. A part's shots are timed from its start. Any run that fails
/// or is cancelled stops the others.
fn in_parts(
    agent: &Agent,
    video: &mut Video,
    dir: &Path,
    parts: &[&[Shot]],
    data: &[(&str, &str)],
    known: &[PathBuf],
    cancel: &Cancel,
) -> Result<Outcome> {
    let n = parts.len();
    let mut jobs = vec![];
    for (k, shots) in parts.iter().enumerate() {
        let folder = dir.join(PARTS).join((k + 1).to_string());
        fs::create_dir_all(&folder).map_err(|e| {
            Error(format!(
                "Couldn't make {}: {e}. Check the disk has room, then make the video again.",
                folder.display()
            ))
        })?;
        let start = shots[0].from;
        let end = shots[shots.len() - 1].to;
        let from_start: Vec<Shot> = shots
            .iter()
            .map(|s| Shot {
                from: s.from - start,
                to: s.to - start,
                lands_on: s.lands_on - start,
                ..s.clone()
            })
            .collect();
        let shots = serde_json::to_string(&from_start).expect("shots always serialise");
        let part = format!(
            "{} of {n}, from {start} s to {end} s of the finished video",
            k + 1
        );
        jobs.push((folder, shots, part));
    }
    let inputs: Vec<&Path> = known.iter().map(PathBuf::as_path).collect();
    let stop = cancel.child();
    // The lock lives only in this block: the video is used again after it.
    let ended: Vec<_> = {
        let shared = Mutex::new(&mut *video);
        thread::scope(|s| {
            let runs: Vec<_> = jobs
                .iter()
                .map(|(folder, shots, part)| {
                    let project = path(&folder.join(PROJECT));
                    let (shared, stop, inputs) = (&shared, &stop, &inputs);
                    s.spawn(move || {
                        let mut data = data.to_vec();
                        data.extend([
                            ("shots", shots.as_str()),
                            ("project", project.as_str()),
                            ("part", part.as_str()),
                        ]);
                        let out = run_shared(agent, shared, folder, &STEP, &data, inputs, stop);
                        if !matches!(out, Ok(Outcome::Done(_))) {
                            stop.cancel();
                        }
                        out
                    })
                })
                .collect();
            runs.into_iter().map(|r| r.join()).collect()
        })
    };
    let mut cancelled = false;
    for out in ended {
        match out.unwrap_or_else(|p| std::panic::resume_unwind(p))? {
            Outcome::Cancelled => cancelled = true,
            Outcome::Done(_) => {}
        }
    }
    if cancelled {
        return Ok(Outcome::Cancelled);
    }
    let mut projects = vec![];
    for (folder, ..) in &jobs {
        let mut p = built_in(&folder.join(PROJECT), folder, video, known)?;
        let base = std::path::absolute(folder)
            .map_err(|e| failed(format!("can't open {}: {e}", folder.display())))?;
        rebase(&mut p, &base);
        projects.push(p);
    }
    let joined = serde_json::to_vec_pretty(&join(projects)).expect("JSON always serialises");
    let project = dir.join(PROJECT);
    write_atomic(&project, &joined).map_err(|e| {
        Error(format!(
            "Couldn't write {}: {e}. Check the disk has room, then make the video again.",
            project.display()
        ))
    })?;
    Ok(Outcome::Done(format!("made in {n} parts")))
}

/// Makes every relative file in a project, a `path` or `file` such as a
/// clip's or an effect's, a full path from `base`, its folder.
fn rebase(v: &mut Value, base: &Path) {
    match v {
        Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                match v.as_str() {
                    Some(s) if (k == "path" || k == "file") && !Path::new(s).is_absolute() => {
                        *v = json!(path(&base.join(s)));
                    }
                    _ => rebase(v, base),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| rebase(v, base)),
        _ => {}
    }
}

/// The lists laid over the clips in a project.
const OVER: [&str; 4] = ["texts", "inserts", "audio", "adjust"];

/// The parts' projects, in order, as one: the first part's settings, every
/// part's clips one after another, and what's laid over them with its part.
/// Ids get their part's number, so none clash; what isn't tied to a clip
/// moves to where its part's clips start. The first clip has nothing to
/// come in over, so its transition is dropped.
fn join(parts: Vec<Value>) -> Value {
    let mut out = parts[0].clone();
    let mut clips = vec![];
    let mut over: [Vec<Value>; 4] = Default::default();
    let mut start = 0.0;
    for (k, mut p) in parts.into_iter().enumerate() {
        let tag = |v: &mut Value, key: &str| {
            if let Some(s) = v[key].as_str() {
                v[key] = json!(format!("{}-{s}", k + 1));
            }
        };
        let list = |v: &mut Value| match v.take() {
            Value::Array(a) => a,
            _ => vec![],
        };
        // A part's first clip starts its transition's length before the
        // clips before it end; the whole join's first clip starts at 0.
        let first = p["clips"].get_mut(0).filter(|c| c.is_object());
        let lead = match (k, first) {
            (0, Some(c)) => {
                c.as_object_mut().map(|c| c.remove("transition"));
                0.0
            }
            (_, Some(c)) => c["transition"]["duration"].as_f64().unwrap_or(0.0),
            _ => 0.0,
        };
        let shift = start - lead;
        for (i, name) in OVER.iter().enumerate() {
            for mut o in list(&mut p[name]) {
                tag(&mut o, "id");
                if o.get("clip").is_some() {
                    tag(&mut o, "clip");
                } else {
                    for t in ["from", "to", "at"] {
                        if let Some(x) = o[t].as_f64() {
                            o[t] = json!(x + shift);
                        }
                    }
                }
                over[i].push(o);
            }
        }
        for mut c in list(&mut p["clips"]) {
            tag(&mut c, "id");
            // As long as it plays, less the transition it comes in over the
            // clip before with.
            let n = |k: &str| c[k].as_f64().unwrap_or(0.0);
            start += (n("to") - n("from")) / c["speed"].as_f64().unwrap_or(1.0)
                - c["transition"]["duration"].as_f64().unwrap_or(0.0);
            clips.push(c);
        }
    }
    out["clips"] = json!(clips);
    for (name, list) in OVER.iter().zip(over) {
        out[*name] = json!(list);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::fake;
    use crate::sound::tests::{at_sound, done, map};
    use crate::video::tests::check_mix;
    use crate::video::{Event, LOG, PLAN, SOUND, read_log};
    use serde_json::Value;
    use std::time::Duration;

    /// mockingbird and ffmpeg as far as the maker sees them.
    #[derive(Default)]
    struct Fake {
        calls: Vec<(String, Value)>,
    }

    impl Tools for Fake {
        fn tool(&mut self, name: &str, args: Value) -> std::result::Result<String, String> {
            self.calls.push((name.into(), args.clone()));
            match name {
                "edit" => Ok("set the look".into()),
                "render" => {
                    let project = Path::new(args["project"].as_str().unwrap());
                    let out = project.with_file_name("project-1.mp4");
                    fs::write(&out, b"mp4").unwrap();
                    Ok(format!("{} (00:23.00)", out.display()))
                }
                _ => Err(format!("no tool {name}")),
            }
        }

        fn ffmpeg(&mut self, args: &[String]) -> std::result::Result<(), String> {
            self.calls.push(("ffmpeg".into(), json!(args)));
            fs::write(args.last().unwrap(), b"mp4 with the mix").unwrap();
            Ok(())
        }
    }

    /// A video with its shots planned on a passed mix, whose fake agent
    /// writes the file named in `touch`.
    fn planned(test: &str, touch: &str) -> (Video, PathBuf, PathBuf) {
        let (mut v, recording) = at_sound(&format!("making-{test}"), "made the picture");
        v.write(SOUND, map().to_string().as_bytes()).unwrap();
        v.write(MIX, b"RIFF").unwrap();
        check_mix(&mut v, true);
        v.go(State::Shots).unwrap();
        let shots = json!({"shots": [
            {"from": 0.0, "to": 5.1, "picture": "the red build badge", "done_when": "the badge fills the frame", "lands_on": 0.5},
            {"from": 5.1, "to": 23.0, "picture": "the cache diagram", "done_when": "the stale entry is circled", "lands_on": 5.1},
        ]});
        v.write(PLAN, shots.to_string().as_bytes()).unwrap();
        fs::write(v.dir().join("touch.txt"), touch).unwrap();
        let setting = v.dir().with_extension("look.json");
        let _ = fs::remove_file(&setting);
        (v, recording, setting)
    }

    fn agent() -> Agent {
        fake("reply", Duration::from_secs(60))
    }

    #[test]
    fn the_shots_become_video_over_the_unchanged_mix() {
        let (mut v, recording, setting) = planned("ok", "");
        // A project naming the recording and a page in its own folder.
        let project = json!({"clips": [{"path": recording}], "inserts": [{"path": "page.html"}]});
        fs::write(
            v.dir().join("touch.txt"),
            format!("attempts/1/project.json\n{project}"),
        )
        .unwrap();
        LookSetting::save(&setting, true).unwrap();
        let mut tools = Fake::default();
        let out = make(
            &agent(),
            &mut tools,
            &setting,
            &mut v,
            &Cancel::default(),
            &[],
        )
        .unwrap()
        .unwrap();
        assert_eq!(out, v.dir().join("attempts").join("1").join(VIDEO));
        assert_eq!(fs::read(&out).unwrap(), b"mp4 with the mix");
        assert_eq!(fs::read(v.dir().join(MIX)).unwrap(), b"RIFF");
        assert_eq!((v.state(), v.tries()), (State::Making, 1));

        // Studio skipped the look itself, rendered, and laid the mix under
        // the picture in place of the render's own sound.
        let project = v.dir().join("attempts").join("1").join(PROJECT);
        let names: Vec<&str> = tools.calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["edit", "render", "ffmpeg"]);
        assert_eq!(
            tools.calls[0].1,
            json!({"project": project, "ops": [{"op": "set", "look": {"skipped": true}}]})
        );
        let mux: Vec<String> = serde_json::from_value(tools.calls[2].1.clone()).unwrap();
        let mix = v.dir().join(MIX).to_string_lossy().into_owned();
        for word in ["0:v:0", "1:a:0", "copy", mix.as_str()] {
            assert!(mux.iter().any(|a| a == word), "{word}: {mux:?}");
        }
        // The setting it went on is in the log, with its time.
        let (entries, _) = read_log(&v.dir().join(LOG)).unwrap();
        assert!(entries.iter().any(|e| matches!(&e.event,
            Event::Decision { what, .. } if what == "Studio picks the look")));
        // The shots went in as data, with the making step's tools.
        let seen: Value =
            serde_json::from_slice(&fs::read(v.dir().join("seen.json")).unwrap()).unwrap();
        let prompt = seen["prompt"].as_str().unwrap();
        assert!(prompt.starts_with(STEP.task));
        assert!(prompt.contains("the cache diagram"));
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }

    #[test]
    fn a_look_flag_the_agent_could_write_is_ignored() {
        let (mut v, recording, setting) = planned("look", "attempts/1/project.json");
        // Flags in files the agent can write: none of them counts.
        fs::write(v.dir().join("project.toml"), "[look]\napproved = true\n").unwrap();
        fs::write(v.dir().join("look.json"), r#"{"skipped": true}"#).unwrap();
        let inside = v.dir().join("setting.json");
        fs::write(
            &inside,
            json!({"studio_picks": true, "at_ms": 1}).to_string(),
        )
        .unwrap();
        LookSetting::save(&setting, false).unwrap();
        let off = "\"Studio picks the look\" is off";
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut cases = vec![
            (v.dir().with_extension("never-set.json"), off),
            (setting.clone(), off),
            (inside.clone(), "is in the video's folder"),
            (PathBuf::from("setting.json"), "isn't a full path"),
        ];
        // A link outside the folder to the agent's file counts no more.
        #[cfg(unix)]
        {
            let link = v.dir().with_extension("link.json");
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink(&inside, &link).unwrap();
            cases.push((link, "is in the video's folder"));
        }
        for (path, why) in &cases {
            let mut tools = Fake::default();
            let err =
                make(&agent(), &mut tools, path, &mut v, &Cancel::default(), &[]).unwrap_err();
            assert!(err.0.contains(why), "{err}");
            // Stopped before making: no try, no agent, no tool.
            assert_eq!((v.state(), v.tries()), (State::Shots, 0));
            assert!(!v.dir().join("seen.json").exists());
            assert!(tools.calls.is_empty());
        }
        #[cfg(unix)]
        fs::remove_file(v.dir().with_extension("link.json")).unwrap();
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }

    #[test]
    fn a_project_naming_a_file_outside_the_folder_isnt_rendered() {
        let (mut v, recording, setting) = planned("outside", "");
        let secret = v.dir().parent().unwrap().join("secret.txt");
        // JSON escapes hide the path from a plain look at the text.
        let project = json!({"clips": [{"path": secret}]})
            .to_string()
            .replace('/', "\\/");
        fs::write(
            v.dir().join("touch.txt"),
            format!("attempts/1/project.json\n{project}"),
        )
        .unwrap();
        LookSetting::save(&setting, true).unwrap();
        let mut tools = Fake::default();
        let err = make(
            &agent(),
            &mut tools,
            &setting,
            &mut v,
            &Cancel::default(),
            &[],
        )
        .unwrap_err();
        assert!(err.0.contains("outside the video's folder"), "{err}");
        assert!(err.0.contains("secret.txt"), "{err}");
        assert!(tools.calls.is_empty());
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }

    /// The fake agent in `mode` for each part, two at once.
    fn in_two(mode: &str) -> Agent {
        Agent {
            at_once: 2,
            ..fake(&format!("parts-{mode}"), Duration::from_secs(600))
        }
    }

    fn part(v: &Video, k: u32) -> PathBuf {
        v.dir()
            .join("attempts")
            .join("1")
            .join(PARTS)
            .join(k.to_string())
    }

    #[test]
    fn the_shots_are_made_in_parts_at_once_and_joined() {
        let (mut v, recording, setting) = planned("parts", "page2.mp4");
        LookSetting::save(&setting, true).unwrap();
        let mut tools = Fake::default();
        let out = make(
            &in_two("ok"),
            &mut tools,
            &setting,
            &mut v,
            &Cancel::default(),
            &[],
        )
        .unwrap()
        .unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"mp4 with the mix");
        assert_eq!((v.state(), v.tries()), (State::Making, 1));
        let names: Vec<&str> = tools.calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["edit", "render", "ffmpeg"]);
        let project = v.dir().join("attempts").join("1").join(PROJECT);
        assert_eq!(tools.calls[1].1, json!({"project": project}));

        // Each part saw only its own shots, timed from its start.
        let seen = |k| -> String {
            let seen: Value =
                serde_json::from_slice(&fs::read(part(&v, k).join("seen.json")).unwrap()).unwrap();
            seen["prompt"].as_str().unwrap().to_string()
        };
        let (one, two) = (seen(1), seen(2));
        assert!(one.contains("the red build badge") && !one.contains("the cache diagram"));
        assert!(two.contains("the cache diagram") && !two.contains("the red build badge"));
        assert!(two.contains("2 of 2, from 5.1 s to 23 s"), "{two}");

        // One project: the clips in order, what's over them with its part.
        let j: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        assert_eq!(j["size"], "1920x1080");
        let ids = |list: &str| -> Vec<String> {
            j[list]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o["id"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(ids("clips"), ["1-c0", "2-c0"]);
        assert_eq!(ids("texts"), ["1-t", "2-t"]);
        assert_eq!(ids("inserts"), ["1-i", "1-x", "2-i", "2-x"]);
        assert_eq!(j["clips"][1]["to"].as_f64().unwrap(), 23.0 - 5.1);
        // A text not tied to a clip moves to where its part starts. Part
        // 2's first clip fades in over part 1's last 0.5 s: 5.1 - 0.5 + 0.5.
        let from = j["texts"][1]["from"].as_f64().unwrap();
        assert!((from - 5.1).abs() < 1e-9, "{from}");
        // The whole join's first clip has nothing to come in over.
        assert!(j["clips"][0].get("transition").is_none(), "{j}");
        assert_eq!(j["clips"][1]["transition"]["duration"], 0.5);
        // One tied to a clip keeps to it; a file is the part's own.
        let page = &j["inserts"][2];
        assert_eq!(page["clip"], "2-c0");
        assert_eq!(page["from"], 0.0);
        let own = std::path::absolute(part(&v, 2).join("page.mp4")).unwrap();
        assert_eq!(page["path"].as_str().unwrap(), own.to_string_lossy());

        // Two runs in the making step, both logged.
        let (entries, _) = read_log(&v.dir().join(LOG)).unwrap();
        let runs = entries
            .iter()
            .filter(|e| {
                matches!(&e.event,
                Event::Usage { step: State::Making, role: Some(r), .. } if r == "making")
            })
            .count();
        assert_eq!(runs, 2);
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }

    #[test]
    fn cancel_stops_every_part() {
        let (v, recording, setting) = planned("parts-cancel", "");
        LookSetting::save(&setting, true).unwrap();
        let (one, two) = (part(&v, 1), part(&v, 2));
        let cancel = Cancel::default();
        let c = cancel.clone();
        let s = setting.clone();
        let runner = std::thread::spawn(move || {
            let (mut v, mut tools) = (v, Fake::default());
            let made = make(&in_two("hang"), &mut tools, &s, &mut v, &c, &[]);
            (made, v, tools)
        });
        let mut back = None;
        crate::agent::tests::grandchild_dies(&[&one, &two], || {
            cancel.cancel();
            back = Some(runner.join().unwrap());
        });
        let (made, v, tools) = back.unwrap();
        assert!(matches!(made, Ok(None)), "{made:?}");
        assert!(tools.calls.is_empty());
        assert!(!v.dir().join("attempts").join("1").join(PROJECT).exists());
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }

    #[test]
    fn a_failed_part_stops_the_others() {
        let (mut v, recording, setting) = planned("parts-fail", "");
        LookSetting::save(&setting, true).unwrap();
        let mut tools = Fake::default();
        let start = std::time::Instant::now();
        let err = make(
            &in_two("fail"),
            &mut tools,
            &setting,
            &mut v,
            &Cancel::default(),
            &[],
        )
        .unwrap_err();
        // Part 1 hangs until it's stopped: well inside its ten minutes.
        assert!(start.elapsed() < Duration::from_secs(60));
        assert!(err.0.contains("The recording isn't there"), "{err}");
        assert!(tools.calls.is_empty());
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }

    #[test]
    fn a_part_naming_a_file_outside_the_folder_isnt_joined() {
        let secret = "../../../../../secret.txt";
        let (mut v, recording, setting) = planned("parts-outside", secret);
        LookSetting::save(&setting, true).unwrap();
        let mut tools = Fake::default();
        let err = make(
            &in_two("ok"),
            &mut tools,
            &setting,
            &mut v,
            &Cancel::default(),
            &[],
        )
        .unwrap_err();
        assert!(err.0.contains("outside the video's folder"), "{err}");
        assert!(err.0.contains(PARTS) && err.0.contains(secret), "{err}");
        assert!(!v.dir().join("attempts").join("1").join(PROJECT).exists());
        assert!(tools.calls.is_empty());
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }

    #[test]
    fn a_mix_changed_during_the_run_or_no_project_makes_nothing() {
        let (mut v, recording, setting) = planned("changed", MIX);
        LookSetting::save(&setting, true).unwrap();
        let mut tools = Fake::default();
        let err = make(
            &agent(),
            &mut tools,
            &setting,
            &mut v,
            &Cancel::default(),
            &[],
        )
        .unwrap_err();
        assert!(err.0.contains("changed after the mix passed"), "{err}");
        assert!(tools.calls.is_empty());

        // A new try from the making step, whose agent builds no project.
        fs::write(v.dir().join(MIX), b"RIFF").unwrap();
        fs::write(v.dir().join("touch.txt"), "elsewhere.txt").unwrap();
        let err = make(
            &agent(),
            &mut tools,
            &setting,
            &mut v,
            &Cancel::default(),
            &[],
        )
        .unwrap_err();
        assert!(err.0.contains("the agent built no project"), "{err}");
        assert!(tools.calls.is_empty());
        assert_eq!((v.state(), v.tries()), (State::Making, 2));
        fs::remove_file(setting).unwrap();
        done(v, recording);
    }
}

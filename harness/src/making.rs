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

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent::{Agent, Cancel, Outcome, Step, outside, run, strings};
use crate::mix::{Tools, rendered};
use crate::picture::Plan;
use crate::review::Judged;
use crate::sound::SoundMap;
use crate::story::{Brief, brand_data};
use crate::video::{ATTEMPTS, Error, MIX, Result, State, Video};
use crate::write_atomic;

/// The made video, in its try's folder.
pub const VIDEO: &str = "video.mp4";
/// The agent's mockingbird project, in its try's folder.
pub const PROJECT: &str = "project.json";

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
    fn on(path: &Path, video: &Video) -> Result<LookSetting> {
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
    task: "You make the picture of one video whose sound is already made and checked, as a \
mockingbird project. The data has the brief (`line`, what the person wants the video to be; \
`recording`, the full path of their recording; `layout`, its shape), maybe `brand`, the \
person's brand (`name`, `colours`, `tone`), whose colours and tone the graphics follow, `shots`, the planned \
shots in seconds of the finished video, each with what's on screen, when it's done and the time \
of the sound it lands on, and `project`, the path of the mockingbird project to build. Build it \
with mockingbird's edit tool: clips from the recording, motion graphics, captions, texts and \
framing, so that each shot shows its picture from its `from` to its `to`, every shot is done as \
its `done_when` says, and the whole lasts as long as the shots. The sound is laid under the \
picture afterwards: add no music, effects or voice, and change no file outside the project's \
folder. Pick a look for the graphics yourself that fits the brief; never set the look's \
`approved` or `skipped`. Don't render: Studio does. When the data has `redo`, the video was \
made before and only those shots are made again, for the reasons each gives: `project` already \
holds the last try's project, so change those shots and leave the rest as they are. Ask no one \
anything: when unsure, choose. Reply with one short sentence saying what you made.",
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
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let shots = serde_json::to_string(&plan.shots).expect("shots always serialise");
    let recording = path(&brief.recording);
    let built = path(&project);
    let again = serde_json::to_string(redo).expect("shots always serialise");
    let mut data = vec![
        ("line", brief.line.as_str()),
        ("recording", recording.as_str()),
        ("layout", brief.layout.as_str()),
        ("shots", shots.as_str()),
        ("project", built.as_str()),
    ];
    if !redo.is_empty() {
        data.push(("redo", again.as_str()));
    }
    let brand = brief.brand.as_ref().map(brand_data);
    if let Some(brand) = &brand {
        data.push(("brand", brand.as_str()));
    }
    let inputs = [brief.recording.as_path()];
    if run(agent, video, &STEP, &data, &inputs, cancel)? == Outcome::Cancelled {
        return Ok(None);
    }
    // The agent has file tools on the folder: the mix may have changed
    // during the run.
    video.mix_ok()?;
    let failed = |why: String| {
        Error(format!(
            "The video couldn't be made: {why}. Make the video again."
        ))
    };
    // Not a link: Studio's own edit below would follow it out of the folder.
    if !fs::symlink_metadata(&project).is_ok_and(|m| m.is_file()) {
        return Err(failed(format!("the agent built no project at {built}")));
    }
    // Every path in the project, JSON escapes undone, must be in the folder
    // or the recording: mockingbird renders whatever the project names.
    let names: serde_json::Value = fs::read(&project)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| failed(format!("the agent's project at {built} isn't JSON")))?;
    let unopened = |e: std::io::Error| failed(format!("can't open {}: {e}", dir.display()));
    let base = std::path::absolute(&dir).map_err(unopened)?;
    let folder = video.dir().canonicalize().map_err(unopened)?;
    let known: Vec<PathBuf> = brief.recording.canonicalize().into_iter().collect();
    if let Some(name) = strings(&names)
        .into_iter()
        .find(|s| outside(&base, &folder, &known, s))
    {
        return Err(failed(format!(
            "the agent's project names {name}, outside the video's folder"
        )));
    }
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
    video.progress(State::Making, "picture rendered")?;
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

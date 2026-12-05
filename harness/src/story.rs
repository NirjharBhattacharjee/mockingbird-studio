//! The story step: from the brief's one line, recording, length and layout,
//! the beats the video tells and the recorded words each one keeps. No
//! pictures and no sound yet.
//!
//! The agent replies with the story as JSON. The harness checks it against
//! the shape below and the brief, then writes `story.json` itself: the step
//! gives the agent no tool that writes files, and none that makes pictures
//! or sound.

use std::fs;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::agent::{Agent, Cancel, Outcome, Step, run};
use crate::checks::Kept;
use crate::video::{BRIEF, Error, Result, STORY, State, Video};

/// What the person making the video asked for: `brief.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    /// What the video should be, in their words.
    pub line: String,
    /// The recording's full path.
    pub recording: PathBuf,
    /// How long the finished video may last.
    pub length: Length,
    /// Its shape, such as "16:9" or "9:16, face above the screen".
    pub layout: String,
    /// The person's brand, as they saved it when they asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand: Option<Brand>,
    /// Choices the person turned down in earlier videos, as saved when
    /// they asked. A proposal that repeats one is refused ([`repeats`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<Rejected>,
}

/// A choice the person turned down: the role that proposed it and its text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rejected {
    pub role: String,
    pub text: String,
}

/// Who the videos are for: asked once and used in every brief.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brand {
    pub name: String,
    /// In the person's words, such as "#ff6600 and black".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub colours: String,
    /// A short note on how it should sound.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tone: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Length {
    pub min_s: f64,
    pub max_s: f64,
}

impl Brief {
    /// Reads and checks the video's `brief.json`.
    pub fn read(video: &Video) -> Result<Brief> {
        let path = video.dir().join(BRIEF);
        let fix = |why: String| {
            Error(format!(
                "{} can't be used: {why}. Fix the brief, then run the story step again.",
                path.display()
            ))
        };
        let bytes = fs::read(&path).map_err(|e| fix(e.to_string()))?;
        let brief: Brief = serde_json::from_slice(&bytes).map_err(|e| fix(e.to_string()))?;
        if let Some(why) = brief.problem() {
            return Err(fix(why));
        }
        if !brief.recording.is_absolute() || !brief.recording.is_file() {
            return Err(fix(format!(
                "its recording, {}, isn't a file's full path",
                brief.recording.display()
            )));
        }
        Ok(brief)
    }

    /// What's wrong with its line, layout or length, if anything. The
    /// recording is checked where it's read.
    pub fn problem(&self) -> Option<String> {
        let Length { min_s, max_s } = self.length;
        if self.line.trim().is_empty() {
            return Some("its line is empty".into());
        }
        if self.layout.trim().is_empty() {
            return Some("its layout is empty".into());
        }
        if !(min_s.is_finite() && max_s.is_finite() && 0.0 < min_s && min_s <= max_s) {
            return Some(format!(
                "its length, {min_s} to {max_s} seconds, isn't a range of seconds"
            ));
        }
        None
    }
}

/// `story.json`. Unknown fields are refused, so a story can't carry shots
/// or frames.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Story {
    pub title: String,
    pub beats: Vec<Beat>,
    /// The choices the agent made without asking, and why.
    #[serde(default)]
    pub decisions: Vec<Decision>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Beat {
    pub name: String,
    /// What this beat does for the viewer.
    pub purpose: String,
    /// The recorded words it keeps, in the order the video plays them.
    pub words: Vec<Words>,
}

/// Words said in the recording between two times, in seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Words {
    pub from: f64,
    pub to: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub what: String,
    pub why: String,
}

const MAX_BEATS: usize = 50;
const MAX_WORDS: usize = 200;
const MAX_TEXT: usize = 2000;

/// The brand as a step's agent gets it.
pub(crate) fn brand_data(b: &Brand) -> String {
    serde_json::to_string(b).expect("a brand always serialises")
}

/// The texts rejected for `role`, as its step's agent gets them: a JSON
/// list, or None when there are none.
pub(crate) fn rejected_data(brief: &Brief, role: &str) -> Option<String> {
    let texts: Vec<&str> = brief
        .rejected
        .iter()
        .filter(|r| r.role == role)
        .map(|r| r.text.as_str())
        .collect();
    (!texts.is_empty()).then(|| serde_json::to_string(&texts).expect("texts always serialise"))
}

/// Lower case with runs of white space made one space, trimmed.
fn normal(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Refuses a proposal by `role` that repeats a choice rejected for that
/// role: any text in it (a title, a beat's name, a feel, a generator, an
/// effect's sound, a shot's picture, a decision) equal to a rejected text,
/// ignoring case and spacing.
// ponytail: exact match after normalising; a reworded repeat gets through.
// Compare meaning (a judge run, or word overlap) if those come back.
pub(crate) fn repeats<T: Serialize>(
    brief: &Brief,
    role: &str,
    proposal: &T,
) -> std::result::Result<(), String> {
    fn texts(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::String(s) => out.push(normal(s)),
            serde_json::Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
            serde_json::Value::Object(o) => o.values().for_each(|v| texts(v, out)),
            _ => {}
        }
    }
    let mut found = vec![];
    texts(
        &serde_json::to_value(proposal).map_err(|e| e.to_string())?,
        &mut found,
    );
    match brief
        .rejected
        .iter()
        .find(|r| r.role == role && found.contains(&normal(&r.text)))
    {
        Some(r) => Err(format!(
            "it proposes {:?}, which the person rejected before",
            r.text
        )),
        None => Ok(()),
    }
}

/// Reads an agent's reply: one JSON object, alone or in a code fence.
pub(crate) fn from_reply<T: DeserializeOwned>(reply: &str) -> std::result::Result<T, String> {
    let (Some(start), Some(end)) = (reply.find('{'), reply.rfind('}')) else {
        return Err("it isn't a JSON object".into());
    };
    serde_json::from_str(&reply[start..=end]).map_err(|e| e.to_string())
}

/// A text an agent wrote: not empty, and not over `MAX_TEXT` characters.
pub(crate) fn text(what: &str, s: &str) -> std::result::Result<(), String> {
    if s.trim().is_empty() {
        Err(format!("{what} is empty"))
    } else if s.chars().count() > MAX_TEXT {
        Err(format!("{what} is over {MAX_TEXT} characters"))
    } else {
        Ok(())
    }
}

impl Story {
    /// Reads the video's `story.json`, written by the story step.
    // Not checked again: only the harness writes it, after `check`. If a
    // later step gives the agent Write, run `check` here too.
    pub fn read(video: &Video) -> Result<Story> {
        let path = video.dir().join(STORY);
        let bytes = fs::read(&path).map_err(|e| {
            Error(format!(
                "{} can't be read: {e}. Run the story step first.",
                path.display()
            ))
        })?;
        serde_json::from_slice(&bytes).map_err(|e| {
            Error(format!(
                "{} can't be used: {e}. Run the story step again.",
                path.display()
            ))
        })
    }

    /// The stretches of the recording it keeps, with their words, for the
    /// measured checks.
    pub fn kept(&self) -> Vec<Kept> {
        self.beats
            .iter()
            .flat_map(|b| &b.words)
            .map(|w| Kept {
                from: w.from,
                to: w.to,
                text: w.text.clone(),
            })
            .collect()
    }

    /// Checks the story against its rules and the brief. Says what's wrong.
    pub fn check(&self, brief: &Brief) -> std::result::Result<(), String> {
        text("the title", &self.title)?;
        if !(1..=MAX_BEATS).contains(&self.beats.len()) {
            return Err(format!(
                "it has {} beats; a story has 1 to {MAX_BEATS}",
                self.beats.len()
            ));
        }
        let mut total = 0.0;
        for (i, beat) in self.beats.iter().enumerate() {
            let n = i + 1;
            text(&format!("beat {n}'s name"), &beat.name)?;
            text(&format!("beat {n}'s purpose"), &beat.purpose)?;
            if beat.words.is_empty() {
                return Err(format!("beat {n} keeps no words"));
            }
            if beat.words.len() > MAX_WORDS {
                return Err(format!(
                    "beat {n} keeps {} stretches of words; a beat keeps {MAX_WORDS} at most",
                    beat.words.len()
                ));
            }
            for w in &beat.words {
                text(&format!("a text in beat {n}"), &w.text)?;
                if !(w.from.is_finite() && w.to.is_finite() && 0.0 <= w.from && w.from < w.to) {
                    return Err(format!(
                        "beat {n} keeps words from {} to {} seconds, which isn't a stretch of the recording",
                        w.from, w.to
                    ));
                }
                total += w.to - w.from;
            }
        }
        // No second of the recording is kept twice, or it would count twice.
        let mut kept: Vec<&Words> = self.beats.iter().flat_map(|b| &b.words).collect();
        kept.sort_by(|a, b| a.from.total_cmp(&b.from));
        if let Some(w) = kept.windows(2).find(|w| w[1].from < w[0].to) {
            return Err(format!(
                "it keeps the words from {} to {} seconds and from {} to {} seconds, which overlap",
                w[0].from, w[0].to, w[1].from, w[1].to
            ));
        }
        for d in &self.decisions {
            text("a decision", &d.what)?;
            text("a decision's reason", &d.why)?;
        }
        let Length { min_s, max_s } = brief.length;
        if total < min_s || total > max_s {
            return Err(format!(
                "its words last {total:.1} s, and the brief asks for {min_s} to {max_s} s"
            ));
        }
        Ok(())
    }
}

/// The story step's agent: its task, and tools to read the folder and the
/// recording. Nothing that writes, draws or makes sound.
// ponytail: no stills. `frames` saves them outside the video's folder, where
// the agent's Read can't reach; add it once stills can be put in the folder.
pub const STEP: Step = Step {
    role: "story",
    task: include_str!("../prompts/story.md"),
    files: &["Read", "Glob", "Grep"],
    mockingbird: &[
        "guide",
        "status",
        "transcribe",
        "pauses",
        "scenes",
        "screen_changes",
        "audio_stats",
    ],
};

/// Plans a queued video's story, or carries on a story step a restart cut
/// short. On success `story.json` is written and the video moves to the
/// sound step. `None` if it was cancelled; the video's state is then the
/// caller's to change, as it is after an error.
pub fn plan(agent: &Agent, video: &mut Video, cancel: &Cancel) -> Result<Option<Story>> {
    let state = video.state();
    if !matches!(state, State::Queued | State::Story) {
        return Err(Error(format!(
            "The story is already planned: the video is in the {state} step. Carry on from there."
        )));
    }
    let brief = Brief::read(video)?;
    if state == State::Queued {
        video.go(State::Story)?;
    }
    let length = format!("{} to {} seconds", brief.length.min_s, brief.length.max_s);
    let recording = brief.recording.display().to_string();
    let brand = brief.brand.as_ref().map(brand_data);
    let mut data = vec![
        ("line", brief.line.as_str()),
        ("recording", recording.as_str()),
        ("length", length.as_str()),
        ("layout", brief.layout.as_str()),
    ];
    if let Some(brand) = &brand {
        data.push(("brand", brand.as_str()));
    }
    let rejected = rejected_data(&brief, STEP.role);
    if let Some(r) = &rejected {
        data.push(("rejected", r.as_str()));
    }
    let inputs = [brief.recording.as_path()];
    let reply = match run(agent, video, &STEP, &data, &inputs, cancel)? {
        Outcome::Cancelled => return Ok(None),
        Outcome::Done(reply) => reply,
    };
    let story = from_reply::<Story>(&reply)
        .and_then(|s| s.check(&brief).map(|()| s))
        .and_then(|s| repeats(&brief, STEP.role, &s).map(|()| s));
    video.check(STORY, story.is_ok())?;
    let story = story.map_err(|why| {
        Error(format!(
            "The agent's story can't be used: {why}. Run the story step again."
        ))
    })?;
    let json = serde_json::to_vec_pretty(&story).expect("a story always serialises");
    video.write(STORY, &json)?;
    for d in &story.decisions {
        video.decision(&d.what, &d.why)?;
    }
    video.go(State::Sound)?;
    Ok(Some(story))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::fake;
    use crate::video::{Entry, Event, LOG, read_log};
    use serde_json::{Value, json};
    use std::path::Path;
    use std::time::Duration;

    /// A queued video whose brief names a synthetic recording, and whose
    /// fake agent replies with `reply`.
    fn queued(test: &str, brief: Value, reply: &str) -> Video {
        let dir = std::env::temp_dir().join(format!(
            "studio-harness-story-{test}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let v = Video::create(&dir, brief.to_string().as_bytes()).unwrap();
        fs::write(dir.join("reply.txt"), reply).unwrap();
        v
    }

    fn recording(dir: &Path) -> PathBuf {
        let path = dir.join("synthetic-recording.mov");
        fs::write(&path, b"not footage").unwrap();
        path
    }

    fn brief(dir: &Path) -> Value {
        json!({
            "line": "Why the build broke, in a minute.",
            "recording": recording(dir),
            "length": {"min_s": 10, "max_s": 60},
            "layout": "9:16",
        })
    }

    fn story(seconds: f64) -> Value {
        json!({
            "title": "The build that broke",
            "beats": [
                {"name": "hook", "purpose": "say what broke",
                 "words": [{"from": 30.0, "to": 34.0, "text": "it broke on a Friday"}]},
                {"name": "why", "purpose": "show the cause",
                 "words": [{"from": 2.0, "to": 2.0 + seconds - 4.0, "text": "the cache was stale"}]},
            ],
            "decisions": [{"what": "open on the Friday line", "why": "it's the surprise"}],
        })
    }

    fn agent() -> Agent {
        fake("reply", Duration::from_secs(60))
    }

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "studio-harness-story-in-{test}-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_story_is_planned_checked_written_and_the_video_moves_to_sound() {
        let input = scratch("ok");
        let reply = format!("```json\n{}\n```", story(20.0));
        let mut asked = brief(&input);
        asked["brand"] = json!({"name": "Fixture Co", "tone": "plain"});
        let mut v = queued("ok", asked, &reply);
        let planned = plan(&agent(), &mut v, &Cancel::default()).unwrap().unwrap();
        assert_eq!(serde_json::to_value(&planned).unwrap(), story(20.0));
        let written: Value =
            serde_json::from_slice(&fs::read(v.dir().join(STORY)).unwrap()).unwrap();
        assert_eq!(written, story(20.0));
        assert_eq!(v.state(), State::Sound);
        assert_eq!(Video::open(v.dir()).unwrap().state(), State::Sound);

        let (entries, _) = read_log(&v.dir().join(LOG)).unwrap();
        let events: Vec<Event> = entries.into_iter().map(|e: Entry| e.event).collect();
        assert!(events.contains(&Event::Decision {
            what: "open on the Friday line".into(),
            why: "it's the surprise".into()
        }));
        assert!(events.contains(&Event::Check {
            what: STORY.into(),
            passed: true,
            stamp: None,
            results: vec![]
        }));

        // The agent got the brief as data, and only the story's tools.
        let seen: Value =
            serde_json::from_slice(&fs::read(v.dir().join("seen.json")).unwrap()).unwrap();
        let prompt = seen["prompt"].as_str().unwrap();
        assert!(prompt.starts_with(STEP.task));
        assert!(prompt.contains(r#""line":"Why the build broke, in a minute.""#));
        assert!(prompt.contains(r#""brand":"{\"name\":\"Fixture Co\",\"tone\":\"plain\"}""#));
        let args: Vec<&str> = seen["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        let after = |flag: &str| args[args.iter().position(|a| *a == flag).unwrap() + 1];
        assert_eq!(after("--tools"), "Read,Glob,Grep");
        let allowed = after("--allowedTools");
        assert!(allowed.contains("mcp__mockingbird__transcribe"));
        for tool in ["Write", "Edit", "render", "motion", "music", "look", "edit"] {
            assert!(!allowed.split(',').any(|t| t.ends_with(tool)), "{tool}");
        }

        assert!(
            plan(&agent(), &mut v, &Cancel::default()).is_err(),
            "done once"
        );
        fs::remove_dir_all(v.dir()).unwrap();
        fs::remove_dir_all(&input).unwrap();
    }

    #[test]
    fn a_story_that_breaks_its_rules_is_refused_and_not_written() {
        let input = scratch("bad");
        let mut long = story(20.0);
        long["shots"] = json!([{"at": 0, "frame": "title card"}]);
        let mut empty = story(20.0);
        empty["beats"][1]["words"] = json!([]);
        let mut backwards = story(20.0);
        backwards["beats"][0]["words"][0]["to"] = json!(29.0);
        // 10 s kept twice must not count as 20.
        let mut twice = story(20.0);
        twice["beats"][1]["words"] = json!([
            {"from": 2.0, "to": 12.0, "text": "the cache was stale"},
            {"from": 6.0, "to": 12.0, "text": "was stale"},
        ]);
        let mut many = story(20.0);
        many["beats"][1]["words"] = (0..201)
            .map(|i| json!({"from": 40.0 + i as f64 * 0.1, "to": 40.05 + i as f64 * 0.1, "text": "a"}))
            .collect();
        let cases = [
            (
                "short",
                story(5.0).to_string(),
                "its words last 5.0 s, and the brief asks for 10 to 60 s",
            ),
            ("pictures", long.to_string(), "unknown field `shots`"),
            ("empty", empty.to_string(), "beat 2 keeps no words"),
            ("backwards", backwards.to_string(), "from 30 to 29 seconds"),
            (
                "twice",
                twice.to_string(),
                "from 2 to 12 seconds and from 6 to 12 seconds, which overlap",
            ),
            (
                "many",
                many.to_string(),
                "beat 2 keeps 201 stretches of words",
            ),
            (
                "question",
                "Which part should I use?".into(),
                "it isn't a JSON object",
            ),
        ];
        for (test, reply, why) in cases {
            let mut v = queued(test, brief(&input), &reply);
            let err = plan(&agent(), &mut v, &Cancel::default()).unwrap_err();
            assert!(
                err.0.starts_with("The agent's story can't be used: "),
                "{err}"
            );
            assert!(err.0.contains(why), "{test}: {err}");
            assert!(err.0.ends_with("Run the story step again."), "{err}");
            assert_eq!(v.state(), State::Story);
            assert!(!v.dir().join(STORY).exists());
            fs::remove_dir_all(v.dir()).unwrap();
        }
        fs::remove_dir_all(&input).unwrap();
    }

    #[test]
    fn a_story_that_repeats_a_rejected_choice_is_refused() {
        let input = scratch("rejected");
        let mut asked = brief(&input);
        asked["rejected"] = json!([
            {"role": "story", "text": "  The BUILD that\nbroke "},
            {"role": "sound", "text": "unused"},
        ]);
        let mut v = queued("rejected", asked.clone(), &story(20.0).to_string());
        let err = plan(&agent(), &mut v, &Cancel::default()).unwrap_err();
        assert!(err.0.contains("which the person rejected before"), "{err}");
        assert!(!v.dir().join(STORY).exists());
        // The agent got its own role's rejections as data, not the others'.
        let seen: Value =
            serde_json::from_slice(&fs::read(v.dir().join("seen.json")).unwrap()).unwrap();
        let prompt = seen["prompt"].as_str().unwrap();
        assert!(
            prompt.contains(r#""rejected":"[\"  The BUILD that\\nbroke \"]""#),
            "{prompt}"
        );
        assert!(!prompt.contains("unused"));
        fs::remove_dir_all(v.dir()).unwrap();

        // Another role's rejection, or a different text, doesn't refuse it.
        asked["rejected"] = json!([
            {"role": "picture", "text": "The build that broke"},
            {"role": "story", "text": "The build that broke twice"},
        ]);
        let mut v = queued("rejected", asked, &story(20.0).to_string());
        assert!(
            plan(&agent(), &mut v, &Cancel::default())
                .unwrap()
                .is_some()
        );
        fs::remove_dir_all(v.dir()).unwrap();
        fs::remove_dir_all(&input).unwrap();
    }

    #[test]
    fn a_cancelled_story_step_writes_nothing_and_stays_in_story() {
        let input = scratch("cancel");
        let mut v = queued("cancel", brief(&input), &story(20.0).to_string());
        let cancel = Cancel::default();
        cancel.cancel();
        assert_eq!(plan(&agent(), &mut v, &cancel), Ok(None));
        assert_eq!(v.state(), State::Story);
        assert!(!v.dir().join(STORY).exists());
        fs::remove_dir_all(v.dir()).unwrap();
        fs::remove_dir_all(&input).unwrap();
    }

    #[test]
    fn a_bad_brief_is_refused_before_the_agent_starts() {
        let input = scratch("brief");
        let good = brief(&input);
        let mut cases = vec![];
        for (key, value, why) in [
            ("line", json!(" "), "its line is empty"),
            ("layout", json!(""), "its layout is empty"),
            (
                "length",
                json!({"min_s": 60, "max_s": 10}),
                "isn't a range of seconds",
            ),
            (
                "recording",
                json!("recording.mov"),
                "isn't a file's full path",
            ),
            (
                "recording",
                json!(input.join("gone.mov")),
                "isn't a file's full path",
            ),
            ("shots", json!(3), "unknown field `shots`"),
        ] {
            let mut b = good.clone();
            b[key] = value;
            cases.push((b, why));
        }
        for (i, (b, why)) in cases.into_iter().enumerate() {
            let mut v = queued(&format!("brief-{i}"), b, "{}");
            let err = plan(&agent(), &mut v, &Cancel::default()).unwrap_err();
            assert!(err.0.contains(why), "{err}");
            assert!(
                err.0
                    .ends_with("Fix the brief, then run the story step again.")
            );
            assert_eq!(v.state(), State::Queued, "nothing started");
            assert!(!v.dir().join("seen.json").exists(), "the agent didn't run");
            fs::remove_dir_all(v.dir()).unwrap();
        }
        fs::remove_dir_all(&input).unwrap();
    }
}

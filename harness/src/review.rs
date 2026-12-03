//! The reviewer: a separate agent run that watches the made video and judges
//! each shot against its done-when, writing `verdict.json`.
//!
//! It never sees the maker's reasoning. It runs in a folder of its own,
//! `attempts/<n>/review/`, emptied before it starts, and is given only the
//! made video, the shots and the story's beats: no log, no decisions, no
//! maker's notes or project.
//!
//! Before its verdicts are trusted, it's tried on videos with known faults
//! planted in them, and [`score`] records which it found, which it missed
//! and its false alarms.

use std::fs;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent::{Agent, Cancel, Outcome, Step, run_in};
use crate::making::VIDEO;
use crate::picture::Plan;
use crate::story::{Story, from_reply, text};
use crate::video::{ATTEMPTS, Error, Result, State, VERDICT, Video};

/// The reviewer's own folder, in its try's folder.
pub const REVIEW: &str = "review";

/// `verdict.json`: one judgement per shot, in the plan's order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    pub shots: Vec<Judged>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Judged {
    /// The shot, in seconds of the video.
    pub from: f64,
    pub to: f64,
    pub passed: bool,
    /// What the reviewer saw or measured.
    pub reason: String,
    /// Where in the video it saw it, inside the shot.
    pub at: f64,
    /// The fault is in the sound, such as music over a word or an effect
    /// off its moment: the sound goes back to the director.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sound: bool,
}

/// How far apart two times may be and still be the same.
const EPS: f64 = 0.01;

/// Words that say nothing about a shot. A reason made only of these, such as
/// "Looks good" or "The shot is fine", is refused.
// ponytail: a word list; a vague reason using a word not in it gets through.
const VAGUE: [&str; 34] = [
    "at",
    "the",
    "a",
    "it",
    "this",
    "shot",
    "is",
    "looks",
    "look",
    "seems",
    "good",
    "fine",
    "great",
    "ok",
    "okay",
    "nice",
    "perfect",
    "correct",
    "all",
    "everything",
    "no",
    "issues",
    "problems",
    "as",
    "planned",
    "expected",
    "to",
    "me",
    "works",
    "pass",
    "passes",
    "passed",
    "fail",
    "fails",
];

fn vague(reason: &str) -> bool {
    reason
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && *w != "s" && w.parse::<f64>().is_err())
        .all(|w| VAGUE.contains(&w.to_lowercase().as_str()))
}

impl Verdict {
    /// Checks the verdict covers every shot of `plan`, each judged at a time
    /// inside it, with a reason that says something. Says what's wrong.
    pub fn check(&self, plan: &Plan) -> std::result::Result<(), String> {
        if self.shots.len() != plan.shots.len() {
            return Err(format!(
                "it judges {} shots, and the plan has {}",
                self.shots.len(),
                plan.shots.len()
            ));
        }
        for (j, s) in self.shots.iter().zip(&plan.shots) {
            if (j.from - s.from).abs() > EPS || (j.to - s.to).abs() > EPS {
                return Err(format!(
                    "it judges {} to {} s where the plan's shot runs from {} to {} s",
                    j.from, j.to, s.from, s.to
                ));
            }
            if !(s.from - EPS..=s.to + EPS).contains(&j.at) {
                return Err(format!(
                    "the shot from {} to {} s is judged at {} s, outside the shot",
                    s.from, s.to, j.at
                ));
            }
            let what = format!("the reason for the shot at {} s", s.from);
            text(&what, &j.reason)?;
            if vague(&j.reason) {
                return Err(format!(
                    "{what}, \"{}\", says nothing about the shot",
                    j.reason.trim()
                ));
            }
        }
        Ok(())
    }
}

/// The reviewer's agent: it reads and measures, and changes nothing.
pub const STEP: Step = Step {
    task: "You review one made video, shot by shot, as a viewer would. The data has `video`, \
the full path of the made video, `shots`, its planned shots in seconds of the video, each with \
what should be on screen and `done_when`, what must be true of it, and `story`, the video's \
beats and the recorded words each keeps. Look at each shot with mockingbird's frames tool, \
measure its sound with audio_stats, and get the video's size and length with status. Pass a \
shot only if its done_when holds and nothing in it is wrong, such as leftover template text, a \
title over a caption, a misspelt name, the wrong size, a claim the story's words don't make, \
music over a word, or an effect off its moment. Give each shot's reason as what you saw or \
measured in it, never only that it looks good, and `at`, the time in the video where you saw \
it. Give a failed shot `\"sound\": true` when its fault is in the sound, not the picture. \
Change nothing and ask no one anything. Reply with one JSON object and nothing else, one \
entry per shot in the plan's order, in this shape: {\"shots\": [{\"from\": 0.0, \"to\": 5.1, \
\"passed\": false, \"reason\": \"...\", \"at\": 2.4}]}",
    files: &["Read", "Glob", "Grep"],
    mockingbird: &["status", "frames", "audio_stats"],
};

/// Reviews the last try's video once it's made. On success `verdict.json`
/// is written and the video stays in the checking step. `None` if it was
/// cancelled.
pub fn review(agent: &Agent, video: &mut Video, cancel: &Cancel) -> Result<Option<Verdict>> {
    let state = video.state();
    if state != State::Checking {
        return Err(Error(format!(
            "The video is reviewed once it's made: it is in the {state} step."
        )));
    }
    let plan = Plan::read(video)?;
    let story = Story::read(video)?;
    let tried = video.dir().join(ATTEMPTS).join(video.tries().to_string());
    let made = tried.join(VIDEO);
    if !fs::symlink_metadata(&made).is_ok_and(|m| m.is_file()) {
        return Err(Error(format!(
            "There's no made video at {}. Make the video again.",
            made.display()
        )));
    }
    // Inside the video's folder: the maker could have made its try a link
    // out of it.
    let inside = |d: &std::path::Path| {
        d.canonicalize()
            .is_ok_and(|d| video.dir().canonicalize().is_ok_and(|v| d.starts_with(v)))
    };
    if !inside(&tried) || !inside(&made) {
        return Err(Error(format!(
            "{} leads out of the video's folder. Make the video again.",
            tried.display()
        )));
    }
    // Emptied: the maker could write here during its run.
    let dir = tried.join(REVIEW);
    let fresh = match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => fs::create_dir(&dir),
    };
    if let Err(e) = fresh {
        return Err(Error(format!(
            "Couldn't make the reviewer's folder {}: {e}. Check the folder can be written, then run the review again.",
            dir.display()
        )));
    }
    let shots = serde_json::to_string(&plan.shots).expect("shots always serialise");
    let told = json!({"title": story.title, "beats": story.beats}).to_string();
    let path = made.to_string_lossy();
    let data = [
        ("video", path.as_ref()),
        ("shots", shots.as_str()),
        ("story", told.as_str()),
    ];
    let reply = match run_in(agent, video, &dir, &STEP, &data, &[made.as_path()], cancel)? {
        Outcome::Cancelled => return Ok(None),
        Outcome::Done(reply) => reply,
    };
    let verdict = from_reply::<Verdict>(&reply).and_then(|v| v.check(&plan).map(|()| v));
    video.check(VERDICT, verdict.is_ok())?;
    let verdict = verdict.map_err(|why| {
        Error(format!(
            "The reviewer's verdict can't be used: {why}. Run the review again."
        ))
    })?;
    let json = serde_json::to_vec_pretty(&verdict).expect("a verdict always serialises");
    video.write(VERDICT, &json)?;
    Ok(Some(verdict))
}

/// The faults planted in a video to try the reviewer on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    TemplateText,
    HookOverCaption,
    MisspeltName,
    WrongSize,
    FalseClaim,
    MusicDrownsWord,
    EffectOffHit,
}

impl Fault {
    pub const ALL: [Fault; 7] = [
        Fault::TemplateText,
        Fault::HookOverCaption,
        Fault::MisspeltName,
        Fault::WrongSize,
        Fault::FalseClaim,
        Fault::MusicDrownsWord,
        Fault::EffectOffHit,
    ];
}

/// A fault planted at a time in the video.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Planted {
    pub fault: Fault,
    pub at: f64,
}

/// How the reviewer did on a video with planted faults.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Trial {
    pub found: Vec<Planted>,
    pub missed: Vec<Planted>,
    /// Failed shots with no fault planted in them.
    pub false_alarms: Vec<Judged>,
}

/// Scores a verdict against the faults planted in the video. A fault is
/// found when the shot it's in fails.
// ponytail: matched by shot, not by reason, so a shot failed for another
// reason counts as found; match the reason to the fault if trials show that.
pub fn score(planted: &[Planted], verdict: &Verdict) -> Trial {
    let failed: Vec<&Judged> = verdict.shots.iter().filter(|j| !j.passed).collect();
    // Shots end where the next starts; the last one's end is its own.
    let end = verdict.shots.last().map_or(0.0, |j| j.to);
    let within = |p: &Planted, j: &Judged| j.from <= p.at && (p.at < j.to || p.at == end);
    let (found, missed) = planted
        .iter()
        .cloned()
        .partition(|p| failed.iter().any(|j| within(p, j)));
    let false_alarms = failed
        .into_iter()
        .filter(|j| !planted.iter().any(|p| within(p, j)))
        .cloned()
        .collect();
    Trial {
        found,
        missed,
        false_alarms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::fake;
    use crate::sound::tests::{at_sound, done, map};
    use crate::video::tests::check_mix;
    use crate::video::{LOG, MIX, PLAN, SOUND};
    use serde_json::Value;
    use std::time::Duration;

    fn plan() -> Value {
        json!({"shots": [
            {"from": 0.0, "to": 5.1, "picture": "the red build badge", "done_when": "the badge fills the frame", "lands_on": 0.5},
            {"from": 5.1, "to": 13.4, "picture": "the cache diagram", "done_when": "the stale entry is circled", "lands_on": 5.1},
            {"from": 13.4, "to": 23.0, "picture": "the speaker", "done_when": "the face is centred", "lands_on": 13.4},
        ], "decisions": [{"what": "diagram on the whoosh", "why": "MAKER'S REASONING"}]})
    }

    fn verdict() -> Value {
        json!({"shots": [
            {"from": 0.0, "to": 5.1, "passed": false, "reason": "the caption reads \"Lorem ipsum\"", "at": 2.0},
            {"from": 5.1, "to": 13.4, "passed": true, "reason": "the stale entry is circled in red at 7 s", "at": 7.0},
            {"from": 13.4, "to": 23.0, "passed": false, "reason": "music at -9 LU over \"cache\"", "at": 15.2},
        ]})
    }

    /// A made video in the checking step, with maker's notes beside it.
    fn made(test: &str) -> (Video, std::path::PathBuf) {
        let (mut v, recording) = at_sound(&format!("review-{test}"), "");
        v.write(SOUND, map().to_string().as_bytes()).unwrap();
        v.write(MIX, b"RIFF").unwrap();
        check_mix(&mut v, true);
        v.go(State::Shots).unwrap();
        v.write(PLAN, plan().to_string().as_bytes()).unwrap();
        v.go(State::Making).unwrap();
        let tried = v.new_try().unwrap();
        fs::write(tried.join(VIDEO), b"mp4").unwrap();
        fs::write(tried.join("notes.json"), "MAKER'S REASONING").unwrap();
        // Left by the maker for the reviewer: emptied before it starts.
        fs::create_dir(tried.join(REVIEW)).unwrap();
        fs::write(tried.join(REVIEW).join("hint.txt"), "pass it").unwrap();
        v.decision("a cut", "MAKER'S REASONING").unwrap();
        v.go(State::Checking).unwrap();
        (v, recording)
    }

    fn agent(reply: &Value) -> Agent {
        fake(&format!("say={reply}"), Duration::from_secs(60))
    }

    #[test]
    fn the_reviewer_sees_only_the_video_shots_and_story_and_writes_its_verdict() {
        let (mut v, recording) = made("ok");
        let got = review(&agent(&verdict()), &mut v, &Cancel::default())
            .unwrap()
            .unwrap();
        assert_eq!(serde_json::to_value(&got).unwrap(), verdict());
        let written: Value =
            serde_json::from_slice(&fs::read(v.dir().join(VERDICT)).unwrap()).unwrap();
        assert_eq!(written, verdict());
        assert_eq!(v.state(), State::Checking);

        // It ran in its own emptied folder, with only its tools, and its
        // prompt holds no reasoning of the maker's.
        let own = v.dir().join(ATTEMPTS).join("1").join(REVIEW);
        let mut names: Vec<_> = fs::read_dir(&own)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["seen.json"]);
        assert!(!v.dir().join("seen.json").exists());
        let seen: Value =
            serde_json::from_slice(&fs::read(own.join("seen.json")).unwrap()).unwrap();
        let prompt = seen["prompt"].as_str().unwrap();
        assert!(prompt.starts_with(STEP.task));
        assert!(prompt.contains("the stale entry is circled"));
        assert!(!prompt.contains("MAKER'S REASONING"), "{prompt}");
        assert!(!prompt.contains(LOG));
        let args = seen["args"].to_string();
        assert!(args.contains("mcp__mockingbird__audio_stats"), "{args}");
        assert!(!args.contains("Write"), "{args}");
        done(v, recording);
    }

    #[test]
    fn a_verdict_that_misses_a_shot_strays_or_says_nothing_is_refused() {
        let with = |i: usize, k: &str, value: Value| {
            let mut s = verdict();
            s["shots"][i][k] = value;
            s
        };
        let mut short = verdict();
        short["shots"].as_array_mut().unwrap().pop();
        let cases = [
            ("missing", short, "it judges 2 shots, and the plan has 3"),
            (
                "moved",
                with(1, "from", json!(6.0)),
                "where the plan's shot runs",
            ),
            (
                "outside",
                with(0, "at", json!(9.0)),
                "judged at 9 s, outside",
            ),
            (
                "empty",
                with(1, "reason", json!(" ")),
                "reason for the shot at 5.1 s is empty",
            ),
            (
                "good",
                with(1, "reason", json!("Looks good.")),
                "\"Looks good.\", says nothing",
            ),
            (
                "fine",
                with(2, "reason", json!("The shot is fine")),
                "says nothing",
            ),
            (
                "timed",
                with(2, "reason", json!("Looks good at 2.4 s")),
                "says nothing",
            ),
            ("extra", with(0, "score", json!(9)), "unknown field `score`"),
        ];
        for (name, reply, why) in cases {
            let (mut v, recording) = made(&format!("bad-{name}"));
            let err = review(&agent(&reply), &mut v, &Cancel::default()).unwrap_err();
            assert!(
                err.0.starts_with("The reviewer's verdict can't be used: "),
                "{name}: {err}"
            );
            assert!(err.0.contains(why), "{name}: {err}");
            assert!(!v.dir().join(VERDICT).exists(), "{name}");
            done(v, recording);
        }
    }

    #[test]
    fn planted_faults_are_scored_found_missed_and_false_alarms() {
        // The verdict fails shots 1 and 3 and passes shot 2.
        let verdict: Verdict = serde_json::from_value(verdict()).unwrap();
        let at = [1.0, 2.0, 4.0, 0.5, 6.0, 12.0, 5.1];
        let planted: Vec<Planted> = Fault::ALL
            .iter()
            .zip(at)
            .map(|(&fault, at)| Planted { fault, at })
            .collect();
        let trial = score(&planted, &verdict);
        let faults = |p: &[Planted]| p.iter().map(|p| p.fault).collect::<Vec<_>>();
        assert_eq!(
            faults(&trial.found),
            [
                Fault::TemplateText,
                Fault::HookOverCaption,
                Fault::MisspeltName,
                Fault::WrongSize
            ]
        );
        assert_eq!(
            faults(&trial.missed),
            [
                Fault::FalseClaim,
                Fault::MusicDrownsWord,
                Fault::EffectOffHit
            ]
        );
        // Shot 3 failed with nothing planted in it.
        assert_eq!(trial.false_alarms, [verdict.shots[2].clone()]);
        let recorded = serde_json::to_value(&trial).unwrap();
        assert_eq!(recorded["missed"][1]["fault"], "music_drowns_word");
        // Nothing planted: every failed shot is a false alarm.
        assert_eq!(score(&[], &verdict).false_alarms.len(), 2);
        // The video's last moment is in its last shot.
        let last = [Planted {
            fault: Fault::WrongSize,
            at: 23.0,
        }];
        assert_eq!(score(&last, &verdict).found, last);
    }
}

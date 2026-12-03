//! The shots step: from the sound map and its passed mix, the shots
//! (`plan.json`). Sound comes first (D12): this step refuses to start until
//! the mix has passed its checks, and the shots fit the mix, never the other
//! way round. No frame is drawn here; the picture maker draws them.
//!
//! Each shot says what's on screen, when it's done, and the sound it lands
//! on: a time in the mix where a voice piece, effect, hit, silence or the
//! music starts or stops. Every hit in the sound map starts a shot.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::agent::{Agent, Cancel, Outcome, Step, run};
use crate::sound::SoundMap;
use crate::story::{Brief, Decision, Story, from_reply, text};
use crate::video::{Error, PLAN, Result, State, Video};

/// `plan.json`. Unknown fields are refused, so a plan can't carry sound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// In time order, one after another from 0 to the mix's end.
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    /// Seconds of the finished video.
    pub from: f64,
    pub to: f64,
    /// What's on screen.
    pub picture: String,
    /// What must be true of the drawn shot for it to be done.
    pub done_when: String,
    /// The time of the sound in the mix the shot lands on, from `from` to
    /// `to`.
    pub lands_on: f64,
}

/// How far apart two times may be and still be the same.
const EPS: f64 = 0.01;
const MAX_SHOTS: usize = 2000;

impl Plan {
    /// Reads the video's `plan.json`, written by the shots step after its
    /// check.
    pub fn read(video: &Video) -> Result<Plan> {
        let path = video.dir().join(PLAN);
        let bytes = fs::read(&path).map_err(|e| {
            Error(format!(
                "{} can't be read: {e}. Plan the shots first.",
                path.display()
            ))
        })?;
        serde_json::from_slice(&bytes).map_err(|e| {
            Error(format!(
                "{} can't be used: {e}. Plan the shots again.",
                path.display()
            ))
        })
    }

    /// Checks the shots against the sound map. Says what's wrong.
    pub fn check(&self, map: &SoundMap) -> std::result::Result<(), String> {
        let n = self.shots.len();
        if n == 0 {
            return Err("it has no shots".into());
        }
        if n > MAX_SHOTS || self.decisions.len() > MAX_SHOTS {
            return Err(format!("a plan has {MAX_SHOTS} shots or decisions at most"));
        }
        let sounds = sounds(map);
        let mut end = 0.0;
        for s in &self.shots {
            if !(s.from.is_finite() && s.to.is_finite() && s.from < s.to) {
                return Err(format!(
                    "a shot from {} to {} s isn't a stretch of time",
                    s.from, s.to
                ));
            }
            if (s.from - end).abs() > EPS {
                return Err(format!(
                    "the shot from {} s doesn't start where the last one ends, at {end} s",
                    s.from
                ));
            }
            text(&format!("the shot at {} s's picture", s.from), &s.picture)?;
            text(
                &format!("the shot at {} s's done-when", s.from),
                &s.done_when,
            )?;
            if !(s.from - EPS..=s.to + EPS).contains(&s.lands_on) {
                return Err(format!(
                    "the shot from {} to {} s lands on {} s, outside the shot",
                    s.from, s.to, s.lands_on
                ));
            }
            if !sounds.iter().any(|t| (t - s.lands_on).abs() <= EPS) {
                return Err(format!(
                    "the shot from {} to {} s lands on {} s, and no sound starts or stops there",
                    s.from, s.to, s.lands_on
                ));
            }
            end = s.to;
        }
        if (end - map.length).abs() > EPS {
            return Err(format!(
                "the shots end at {end} s, and the mix at {} s",
                map.length
            ));
        }
        for h in &map.hits {
            if !self
                .shots
                .iter()
                .any(|s| (s.from - h.at).abs() <= EPS && (s.lands_on - h.at).abs() <= EPS)
            {
                return Err(format!(
                    "no shot starts on the hit at {} s ({})",
                    h.at, h.what
                ));
            }
        }
        for d in &self.decisions {
            text("a decision", &d.what)?;
            text("a decision's reason", &d.why)?;
        }
        Ok(())
    }
}

/// Every time in the mix where a sound starts or stops.
pub(crate) fn sounds(map: &SoundMap) -> Vec<f64> {
    let m = &map.music;
    let mut t = vec![m.start, m.stop];
    for v in &map.voice {
        t.extend([v.at, v.at + v.to - v.from]);
    }
    t.extend(map.effects.iter().map(|e| e.at));
    t.extend(map.hits.iter().map(|h| h.at));
    for s in &map.silence {
        t.extend([s.from, s.to]);
    }
    t
}

/// The shots step's agent: its task, and tools to read the folder and look
/// at the recording. Nothing that writes, draws or makes sound.
pub const STEP: Step = Step {
    task: "You plan the shots of one video whose sound is already made and checked. The data \
has the brief (`line`, what the person wants the video to be; `recording`, the full path of \
their recording; `length`, how long it may last; `layout`, its shape), `story`, its beats and \
the recorded words each keeps, and `sound`, the sound map the mix was made from, in seconds of \
the finished video: the voice pieces (`at` is when each plays), the music, the effects, the \
silences and the hits a picture must land on. The sound is fixed: fit the pictures to it. Plan \
the shots one after another from 0 to the sound's `length`, each with what's on screen, when \
it's done (something a person or a measurement can check in the drawn shot), and `lands_on`, \
the time within the shot of the sound it lands on: when a voice piece, effect, hit, silence or \
the music starts or stops. Start a shot on every hit, landing on it. When the data has `keep`, \
those shots are already made: keep each exactly as it is and plan the rest around them. You may look at stills \
from the recording with mockingbird's frames tool. Draw nothing, make no sound, and ask no one \
anything: when unsure, choose, and give the reason in `decisions`. Reply with one JSON object \
and nothing else, in this shape: {\"shots\": [{\"from\": 0.0, \"to\": 5.1, \"picture\": \
\"...\", \"done_when\": \"...\", \"lands_on\": 0.5}], \"decisions\": [{\"what\": \"...\", \
\"why\": \"...\"}]}",
    files: &["Read", "Glob", "Grep"],
    mockingbird: &["guide", "status", "frames"],
};

/// Plans the shots once the mix has passed its checks. On success
/// `plan.json` is written and the video stays in the shots step, for the
/// picture maker. A plan without every shot in `keep`, unchanged, is
/// refused: those are already made. `None` if it was cancelled; the video's
/// state is then the caller's to change, as it is after an error.
pub fn plan(
    agent: &Agent,
    video: &mut Video,
    cancel: &Cancel,
    keep: &[Shot],
) -> Result<Option<Plan>> {
    let state = video.state();
    if state != State::Shots {
        return Err(Error(format!(
            "The shots are planned after the mix passes its checks: the video is in the {state} step."
        )));
    }
    // The mix may have changed since the video moved here.
    video.mix_ok()?;
    let brief = Brief::read(video)?;
    let story = Story::read(video)?;
    let map = SoundMap::read(video)?;
    let length = format!("{} to {} seconds", brief.length.min_s, brief.length.max_s);
    let recording = brief.recording.display().to_string();
    let told = serde_json::to_string(&story).expect("a story always serialises");
    let sound = serde_json::to_string(&map).expect("a sound map always serialises");
    let kept = serde_json::to_string(keep).expect("shots always serialise");
    let mut data = vec![
        ("line", brief.line.as_str()),
        ("recording", recording.as_str()),
        ("length", length.as_str()),
        ("layout", brief.layout.as_str()),
        ("story", told.as_str()),
        ("sound", sound.as_str()),
    ];
    if !keep.is_empty() {
        data.push(("keep", kept.as_str()));
    }
    let inputs = [brief.recording.as_path()];
    let reply = match run(agent, video, &STEP, &data, &inputs, cancel)? {
        Outcome::Cancelled => return Ok(None),
        Outcome::Done(reply) => reply,
    };
    // The agent has file tools on the folder: the mix may have changed
    // during the run.
    video.mix_ok()?;
    let shots = from_reply::<Plan>(&reply)
        .and_then(|p| p.check(&map).map(|()| p))
        .and_then(|p| match keep.iter().find(|k| !p.shots.contains(k)) {
            Some(k) => Err(format!(
                "it changes the shot from {} to {} s, which is already made and kept",
                k.from, k.to
            )),
            None => Ok(p),
        });
    video.check(PLAN, shots.is_ok())?;
    let shots = shots.map_err(|why| {
        Error(format!(
            "The agent's shots can't be used: {why}. Run the shots step again."
        ))
    })?;
    let json = serde_json::to_vec_pretty(&shots).expect("a plan always serialises");
    video.write(PLAN, &json)?;
    for d in &shots.decisions {
        video.decision(&d.what, &d.why)?;
    }
    Ok(Some(shots))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::fake;
    use crate::sound::tests::{at_sound, done, map};
    use crate::video::tests::check_mix;
    use crate::video::{MIX, SOUND};
    use serde_json::{Value, json};
    use std::time::Duration;

    /// Three shots over the sound map's 23 s, one starting on its hit at
    /// 5.1 s.
    fn shots() -> Value {
        json!({
            "shots": [
                {"from": 0.0, "to": 5.1, "picture": "the red build badge", "done_when": "the badge fills the frame", "lands_on": 0.5},
                {"from": 5.1, "to": 13.4, "picture": "the cache diagram", "done_when": "the stale entry is circled", "lands_on": 5.1},
                {"from": 13.4, "to": 23.0, "picture": "the speaker", "done_when": "the face is centred", "lands_on": 13.4},
            ],
            "decisions": [{"what": "diagram on the whoosh", "why": "the turn to the cause"}],
        })
    }

    /// A video in the sound step with its map and mix written, whose fake
    /// agent replies with `reply`.
    fn at_mix(test: &str, reply: &str) -> (Video, std::path::PathBuf) {
        let (v, recording) = at_sound(&format!("picture-{test}"), reply);
        v.write(SOUND, map().to_string().as_bytes()).unwrap();
        v.write(MIX, b"RIFF").unwrap();
        (v, recording)
    }

    fn agent() -> Agent {
        fake("reply", Duration::from_secs(60))
    }

    #[test]
    fn shots_are_planned_only_on_a_passed_mix_and_written() {
        let (mut v, recording) = at_mix("ok", &shots().to_string());
        // Still in the sound step, and the mix not passed.
        let err = plan(&agent(), &mut v, &Cancel::default(), &[]).unwrap_err();
        assert!(err.0.contains("the video is in the sound step"), "{err}");
        check_mix(&mut v, true);
        v.go(State::Shots).unwrap();
        // The mix changed behind the harness after the video moved on.
        fs::write(v.dir().join(MIX), b"RIFF2").unwrap();
        let err = plan(&agent(), &mut v, &Cancel::default(), &[]).unwrap_err();
        assert!(err.0.contains("changed after the mix passed"), "{err}");
        assert!(!v.dir().join(PLAN).exists());
        fs::write(v.dir().join(MIX), b"RIFF").unwrap();

        let planned = plan(&agent(), &mut v, &Cancel::default(), &[])
            .unwrap()
            .unwrap();
        assert_eq!(serde_json::to_value(&planned).unwrap(), shots());
        fs::remove_file(v.dir().join(PLAN)).unwrap();

        // The mix changed during the run: no plan.
        fs::write(v.dir().join("touch.txt"), MIX).unwrap();
        let err = plan(&agent(), &mut v, &Cancel::default(), &[]).unwrap_err();
        assert!(err.0.contains("changed after the mix passed"), "{err}");
        assert!(!v.dir().join(PLAN).exists());
        fs::remove_file(v.dir().join("touch.txt")).unwrap();
        fs::write(v.dir().join(MIX), b"RIFF").unwrap();
        let planned = plan(&agent(), &mut v, &Cancel::default(), &[])
            .unwrap()
            .unwrap();
        assert_eq!(Plan::read(&v).unwrap(), planned);
        assert_eq!(planned.shots[1].done_when, "the stale entry is circled");
        // The sound map went in as data, with only this step's tools.
        let seen: Value =
            serde_json::from_slice(&fs::read(v.dir().join("seen.json")).unwrap()).unwrap();
        let prompt = seen["prompt"].as_str().unwrap();
        assert!(prompt.starts_with(STEP.task));
        assert!(prompt.contains("cut to the cache diagram"));
        v.go(State::Making).unwrap();
        done(v, recording);
    }

    #[test]
    fn shots_that_miss_the_sound_are_refused_and_not_written() {
        let with = |i: usize, k: &str, value: Value| {
            let mut s = shots();
            s["shots"][i][k] = value;
            s.to_string()
        };
        let cases = [
            ("gap", with(1, "from", json!(6.0)), "doesn't start where"),
            ("short", with(2, "to", json!(20.0)), "the shots end at 20 s"),
            (
                "off",
                with(2, "lands_on", json!(15.0)),
                "no sound starts or stops there",
            ),
            (
                "outside",
                with(0, "lands_on", json!(13.4)),
                "lands on 13.4 s, outside the shot",
            ),
            ("hit", with(1, "lands_on", json!(13.1)), "the hit at 5.1 s"),
            (
                "vague",
                with(0, "done_when", json!(" ")),
                "done-when is empty",
            ),
            (
                "sound",
                {
                    let mut s = shots();
                    s["music"] = json!({});
                    s.to_string()
                },
                "unknown field `music`",
            ),
            ("none", json!({"shots": []}).to_string(), "no shots"),
        ];
        for (name, reply, why) in cases {
            let (mut v, recording) = at_mix(&format!("bad-{name}"), &reply);
            check_mix(&mut v, true);
            v.go(State::Shots).unwrap();
            let err = plan(&agent(), &mut v, &Cancel::default(), &[]).unwrap_err();
            assert!(
                err.0.starts_with("The agent's shots can't be used: "),
                "{name}: {err}"
            );
            assert!(err.0.contains(why), "{name}: {err}");
            assert!(!v.dir().join(PLAN).exists(), "{name}");
            done(v, recording);
        }
    }
}

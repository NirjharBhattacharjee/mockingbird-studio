//! The sound step: from the story's beats, the sound map (`sound.json`).
//! It says, with times, what each beat should feel like, the voice with
//! where it breathes, the music's energy, each effect, the silences and the
//! hits a picture must land on. Sound comes before pictures (D12): no frame
//! is drawn here, and no sound is made either. The sound maker mixes it.
//!
//! The agent replies with the map as JSON. The harness checks it against
//! the story and the brief, then writes `sound.json` itself. Every time is
//! in seconds of the finished video, except a voice's `from` and `to`,
//! which are the recording's.
//!
//! Agents can measure sound but not hear it, so the map's `taste` is
//! always `unverified`: whether it feels right is the person's call.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::agent::{Agent, Cancel, Outcome, Step, run};
use crate::checks::{self, Planned};
use crate::story::{Brief, Decision, Story, from_reply, text};
use crate::video::{Error, Result, SOUND, State, Video};

/// `sound.json`. Unknown fields are refused, so a map can't carry shots or
/// frames.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundMap {
    /// How long the finished video lasts.
    pub length: f64,
    /// One per beat of the story, in its order.
    pub feeling: Vec<Feeling>,
    /// The story's words in order, cut where the voice breathes.
    pub voice: Vec<Voice>,
    pub music: Music,
    #[serde(default)]
    pub effects: Vec<Effect>,
    /// Where nothing plays, on purpose: no voice, no effect, and the
    /// music is cut.
    #[serde(default)]
    pub silence: Vec<Silence>,
    /// The moments a picture must land on.
    #[serde(default)]
    pub hits: Vec<Hit>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    #[serde(default)]
    pub taste: Taste,
}

/// Whether anyone has listened to the sound. Only the person making the
/// video can say it feels right; nothing here can.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Taste {
    #[default]
    Unverified,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feeling {
    /// The story beat's name.
    pub beat: String,
    pub from: f64,
    pub to: f64,
    /// What it should feel like.
    pub feel: String,
    /// How the feeling changes through it.
    pub change: String,
}

/// Recorded words, from `from` to `to` in the recording, played at `at`
/// and followed by `breath` seconds before the next.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Voice {
    pub from: f64,
    pub to: f64,
    pub at: f64,
    pub breath: f64,
}

/// Background music from one of mockingbird's generators: written as
/// code, so there's no sample to license.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Music {
    pub generator: Generator,
    /// Beats a minute, 30 to 240.
    pub tempo: f64,
    /// Such as "A minor".
    pub key: String,
    /// The track's volume under the voice, above 0 and at most 1.
    pub volume: f64,
    /// Whether it dips under speech. mockingbird's `duck` follows the
    /// video's own speech, so set `volume` as if it might not.
    pub duck: bool,
    pub start: f64,
    pub stop: f64,
    /// How busy it is: `[seconds, level]` points in time order, levels
    /// 0 to 1, between `start` and `stop`.
    pub energy: Vec<(f64, f64)>,
}

/// mockingbird's music generators.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Generator {
    Ambient,
    Cinematic,
    Corporate,
    Electronic,
    Lofi,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub at: f64,
    pub sound: Sound,
    /// Above 0 and at most 1.
    pub volume: f64,
    pub why: String,
}

/// mockingbird's seven sound effects, the only ones with a known licence.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sound {
    Click,
    Impact,
    Pop,
    Riser,
    Shimmer,
    Tick,
    Whoosh,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Silence {
    pub from: f64,
    pub to: f64,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hit {
    pub at: f64,
    /// What the picture does there.
    pub what: String,
}

/// How far apart two times may be and still be the same.
const EPS: f64 = 0.01;
/// At most this many voice pieces, effects, silences, hits or decisions.
const MAX_ITEMS: usize = 2000;

impl SoundMap {
    /// Reads the video's `sound.json`, written by the sound step after its
    /// check.
    pub fn read(video: &Video) -> Result<SoundMap> {
        let path = video.dir().join(SOUND);
        let bytes = fs::read(&path).map_err(|e| {
            Error(format!(
                "{} can't be read: {e}. Direct the sound first.",
                path.display()
            ))
        })?;
        serde_json::from_slice(&bytes).map_err(|e| {
            Error(format!(
                "{} can't be used: {e}. Direct the sound again.",
                path.display()
            ))
        })
    }

    /// What the measured checks plan against, in seconds of the mix: a cut
    /// wherever two voice pieces are joined with no breath between, each
    /// effect, each silence and each hit. A piece that starts or ends at a
    /// breath isn't a cut: the voice stops there on purpose, so the 0.4 s
    /// either side always differ (52.9 LU measured on a real mix).
    pub fn planned(&self) -> Planned {
        let cuts = self
            .voice
            .windows(2)
            .filter(|w| w[0].breath <= EPS)
            .map(|w| w[1].at)
            .collect();
        Planned {
            music: true,
            cuts,
            effects: self
                .effects
                .iter()
                .map(|e| checks::Effect {
                    at: e.at,
                    sound: name(&e.sound),
                })
                .collect(),
            silences: self.silence.iter().map(|s| (s.from, s.to)).collect(),
            hits: self.hits.iter().map(|h| h.at).collect(),
        }
    }

    /// Checks the map against its rules, the story and the brief. Says
    /// what's wrong.
    pub fn check(&self, story: &Story, brief: &Brief) -> std::result::Result<(), String> {
        let length = self.length;
        let (min_s, max_s) = (brief.length.min_s, brief.length.max_s);
        if !(length.is_finite() && min_s <= length && length <= max_s) {
            return Err(format!(
                "it lasts {length} s, and the brief asks for {min_s} to {max_s} s"
            ));
        }
        let moment = |what: &str, at: f64| {
            if at.is_finite() && (0.0..=length).contains(&at) {
                Ok(())
            } else {
                Err(format!(
                    "{what} at {at} s isn't within the video's {length} s"
                ))
            }
        };
        let span = |what: &str, from: f64, to: f64| {
            if from.is_finite() && to.is_finite() && 0.0 <= from && from < to && to <= length {
                Ok(())
            } else {
                Err(format!(
                    "{what} from {from} to {to} s isn't a stretch of the video's {length} s"
                ))
            }
        };
        let level = |what: &str, v: f64| {
            if v > 0.0 && v <= 1.0 {
                Ok(())
            } else {
                Err(format!("{what}'s volume, {v}, isn't above 0 and at most 1"))
            }
        };
        for (what, n) in [
            ("voice pieces", self.voice.len()),
            ("effects", self.effects.len()),
            ("silences", self.silence.len()),
            ("hits", self.hits.len()),
            ("decisions", self.decisions.len()),
        ] {
            if n > MAX_ITEMS {
                return Err(format!("it has {n} {what}; a map has {MAX_ITEMS} at most"));
            }
        }

        // The voice: the story's words, in order, each stretch cut into
        // pieces that follow on, and each piece played after the last one
        // and its breath.
        let mut pieces = self.voice.iter();
        for w in story.beats.iter().flat_map(|b| &b.words) {
            let mut pos = w.from;
            while pos < w.to - EPS {
                let Some(p) = pieces.next() else {
                    return Err(format!(
                        "the voice stops before the story's words from {pos} to {} s",
                        w.to
                    ));
                };
                if !(p.from.is_finite() && p.to.is_finite() && p.from < p.to)
                    || (p.from - pos).abs() > EPS
                    || p.to > w.to + EPS
                {
                    return Err(format!(
                        "the voice's words from {} to {} s aren't the story's next words, from {pos} to {} s",
                        p.from, p.to, w.to
                    ));
                }
                pos = p.to;
            }
        }
        if let Some(p) = pieces.next() {
            return Err(format!(
                "the voice keeps words from {} to {} s that the story doesn't",
                p.from, p.to
            ));
        }
        let mut next: Option<f64> = None;
        for p in &self.voice {
            if !(p.breath.is_finite() && p.breath >= 0.0) {
                return Err(format!("a breath of {} s isn't a pause", p.breath));
            }
            moment("the voice", p.at)?;
            if let Some(due) = next
                && (p.at - due).abs() > EPS
            {
                return Err(format!(
                    "the voice's words from {} s of the recording play at {} s, and the words and breath before end at {due:.2} s",
                    p.from, p.at
                ));
            }
            next = Some(p.at + (p.to - p.from) + p.breath);
        }
        let spoken: Vec<(f64, f64)> = self
            .voice
            .iter()
            .map(|p| (p.at, p.at + p.to - p.from))
            .collect();
        if let Some(&(_, end)) = spoken.last()
            && end > length + EPS
        {
            return Err(format!(
                "the voice runs to {end:.2} s, past the video's {length} s"
            ));
        }

        // One feeling per beat, in the story's order.
        let names: Vec<&str> = story.beats.iter().map(|b| b.name.as_str()).collect();
        let felt: Vec<&str> = self.feeling.iter().map(|f| f.beat.as_str()).collect();
        if names != felt {
            return Err(format!(
                "its feelings are for the beats {felt:?}, and the story's beats are {names:?}"
            ));
        }
        let mut end = 0.0;
        for f in &self.feeling {
            span(&format!("the {} beat's feeling", f.beat), f.from, f.to)?;
            text(&format!("the {} beat's feel", f.beat), &f.feel)?;
            text(&format!("the {} beat's change", f.beat), &f.change)?;
            if f.from < end - EPS {
                return Err(format!(
                    "the {} beat's feeling starts at {} s, before the last one ends at {end} s",
                    f.beat, f.from
                ));
            }
            end = f.to;
        }

        let m = &self.music;
        if !(30.0..=240.0).contains(&m.tempo) {
            return Err(format!(
                "the music's tempo, {}, isn't 30 to 240 beats a minute",
                m.tempo
            ));
        }
        text("the music's key", &m.key)?;
        level("the music", m.volume)?;
        span("the music", m.start, m.stop)?;
        if m.energy.is_empty() {
            return Err("the music has no energy curve".into());
        }
        let mut last = m.start;
        for &(at, e) in &m.energy {
            if !(at.is_finite() && last <= at && at <= m.stop) {
                return Err(format!(
                    "the music's energy point at {at} s isn't in time order between its start, {} s, and stop, {} s",
                    m.start, m.stop
                ));
            }
            if !(0.0..=1.0).contains(&e) {
                return Err(format!("the music's energy at {at} s, {e}, isn't 0 to 1"));
            }
            last = at;
        }

        for e in &self.effects {
            moment("an effect", e.at)?;
            level("an effect", e.volume)?;
            text("an effect's reason", &e.why)?;
        }
        for s in &self.silence {
            span("a silence", s.from, s.to)?;
            text("a silence's reason", &s.why)?;
            if let Some((a, b)) = spoken.iter().find(|(a, b)| *a < s.to && s.from < *b) {
                return Err(format!(
                    "the silence from {} to {} s has the voice in it, from {a:.2} to {b:.2} s",
                    s.from, s.to
                ));
            }
            if let Some(e) = self.effects.iter().find(|e| s.from < e.at && e.at < s.to) {
                return Err(format!(
                    "the silence from {} to {} s has an effect in it, at {} s",
                    s.from, s.to, e.at
                ));
            }
        }
        for h in &self.hits {
            moment("a hit", h.at)?;
            if h.at > length - EPS {
                return Err(format!(
                    "a hit at {} s leaves no time for a shot before the video ends at {length} s",
                    h.at
                ));
            }
            text("a hit's picture", &h.what)?;
        }
        for d in &self.decisions {
            text("a decision", &d.what)?;
            text("a decision's reason", &d.why)?;
        }
        Ok(())
    }
}

/// mockingbird's name for a generator or an effect, its file's name: the
/// lowercase name.
pub(crate) fn name(v: &impl Serialize) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .expect("a unit variant serialises to its name")
}

/// The sound step's agent: its task, and tools to read the folder and
/// measure the recording. Nothing that writes, draws or makes sound.
pub const STEP: Step = Step {
    task: "You direct the sound of one video, before any picture or sound is made. The data \
has the brief (`line`, what the person wants the video to be; `recording`, the full path of \
their recording; `length`, how long the finished video may last; `layout`, its shape) and \
`story`, the beats the video tells and the recorded words each keeps, by their seconds in the \
recording. Plan, in seconds of the finished video: what each beat should feel like and how \
that changes; the voice, which is the story's words in the story's order, cut where the \
speaker should breathe, each piece played when the one before it and its breath end (measure \
word times with mockingbird's transcribe tool and `words: true`, and pauses with its pauses \
tool); the music, from one of mockingbird's generators (ambient, cinematic, corporate, \
electronic, lofi), with its tempo, key, volume under the voice, whether it ducks, where it \
starts and stops, and its energy as [seconds, level] points that show where it builds and \
drops; each sound effect, only mockingbird's click, impact, pop, riser, shimmer, tick or \
whoosh, with its time, volume and why; the silences, where nothing plays on purpose; and the \
hits, the moments a picture must land on. Its guide tool explains the music generators. The \
mix is measured: between phrases the music must sit at least 18 dB under the voice (a volume \
of about 0.05 does; 0.15 doesn't), an effect under speech needs enough volume to lift the \
loudness of the 0.4 s from its time at least 3 LU over the 0.4 s before, and an impact \
shouldn't play at full volume where there's no voice, since it counts against the voice. When \
the data has `redo`, the sound was directed before and failed for the reasons it gives: direct \
it again so that it passes. Make no pictures, frames, sound or music, and ask no one anything: when unsure, choose, and give \
the reason in `decisions`. Reply with one JSON object and nothing else, in this shape: \
{\"length\": 23.0, \"feeling\": [{\"beat\": \"the story beat's name\", \"from\": 0.0, \"to\": \
5.1, \"feel\": \"...\", \"change\": \"...\"}], \"voice\": [{\"from\": 30.0, \"to\": 34.0, \
\"at\": 0.5, \"breath\": 0.6}], \"music\": {\"generator\": \"lofi\", \"tempo\": 84, \"key\": \
\"A minor\", \"volume\": 0.05, \"duck\": true, \"start\": 0.0, \"stop\": 23.0, \"energy\": \
[[0.0, 0.2], [5.0, 0.6]]}, \"effects\": [{\"at\": 5.1, \"sound\": \"whoosh\", \"volume\": \
0.5, \"why\": \"...\"}], \"silence\": [{\"from\": 4.5, \"to\": 5.0, \"why\": \"...\"}], \
\"hits\": [{\"at\": 5.1, \"what\": \"what the picture does\"}], \"decisions\": [{\"what\": \
\"...\", \"why\": \"...\"}]}",
    files: &["Read", "Glob", "Grep"],
    mockingbird: &["guide", "status", "transcribe", "pauses", "audio_stats"],
};

/// Directs a video's sound once its story is planned, or again when the
/// sound goes back to the director, with `why` it failed (empty the first
/// time). On success `sound.json` is written and
/// the video stays in the sound step, for the sound maker. `None` if it was
/// cancelled; the video's state is then the caller's to change, as it is
/// after an error.
pub fn direct(
    agent: &Agent,
    video: &mut Video,
    cancel: &Cancel,
    why: &str,
) -> Result<Option<SoundMap>> {
    let state = video.state();
    if state != State::Sound {
        return Err(Error(format!(
            "The sound is directed after the story and before the shots: the video is in the {state} step."
        )));
    }
    let brief = Brief::read(video)?;
    let story = Story::read(video)?;
    let length = format!("{} to {} seconds", brief.length.min_s, brief.length.max_s);
    let recording = brief.recording.display().to_string();
    let told = serde_json::to_string(&story).expect("a story always serialises");
    let mut data = vec![
        ("line", brief.line.as_str()),
        ("recording", recording.as_str()),
        ("length", length.as_str()),
        ("layout", brief.layout.as_str()),
        ("story", told.as_str()),
    ];
    if !why.is_empty() {
        data.push(("redo", why));
    }
    let inputs = [brief.recording.as_path()];
    let reply = match run(agent, video, &STEP, &data, &inputs, cancel)? {
        Outcome::Cancelled => return Ok(None),
        Outcome::Done(reply) => reply,
    };
    let map = from_reply::<SoundMap>(&reply).and_then(|m| m.check(&story, &brief).map(|()| m));
    video.check(SOUND, map.is_ok())?;
    let map = map.map_err(|why| {
        Error(format!(
            "The agent's sound map can't be used: {why}. Run the sound step again."
        ))
    })?;
    let json = serde_json::to_vec_pretty(&map).expect("a sound map always serialises");
    video.write(SOUND, &json)?;
    for d in &map.decisions {
        video.decision(&d.what, &d.why)?;
    }
    Ok(Some(map))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::agent::tests::fake;
    use crate::video::{Entry, Event, LOG, STORY, read_log};
    use serde_json::{Value, json};
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    /// A synthetic recording outside the video's folder, as a real one is.
    fn input(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "studio-harness-sound-in-{test}-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("synthetic-recording.mov");
        fs::write(&path, b"not footage").unwrap();
        path
    }

    pub(crate) fn story() -> Value {
        json!({
            "title": "The build that broke",
            "beats": [
                {"name": "hook", "purpose": "say what broke",
                 "words": [{"from": 30.0, "to": 34.0, "text": "it broke on a Friday"}]},
                {"name": "why", "purpose": "show the cause",
                 "words": [{"from": 2.0, "to": 18.0, "text": "the cache was stale"}]},
            ],
            "decisions": [],
        })
    }

    /// The story's 20 s of words in 23 s: a breath after the hook, and
    /// the second stretch cut in two.
    pub(crate) fn map() -> Value {
        json!({
            "length": 23.0,
            "feeling": [
                {"beat": "hook", "from": 0.0, "to": 5.1, "feel": "a shrug", "change": "tightens on Friday"},
                {"beat": "why", "from": 5.1, "to": 23.0, "feel": "curious", "change": "settles as it's explained"},
            ],
            "voice": [
                {"from": 30.0, "to": 34.0, "at": 0.5, "breath": 0.6},
                {"from": 2.0, "to": 10.0, "at": 5.1, "breath": 0.3},
                {"from": 10.0, "to": 18.0, "at": 13.4, "breath": 0.0},
            ],
            "music": {"generator": "lofi", "tempo": 84.0, "key": "A minor", "volume": 0.15,
                "duck": true, "start": 0.0, "stop": 23.0,
                "energy": [[0.0, 0.2], [5.0, 0.6], [20.0, 0.3], [23.0, 0.0]]},
            "effects": [{"at": 5.1, "sound": "whoosh", "volume": 0.5, "why": "turns to the cause"}],
            "silence": [{"from": 4.5, "to": 5.0, "why": "lets the Friday line land"}],
            "hits": [{"at": 5.1, "what": "cut to the cache diagram"}],
            "decisions": [{"what": "lofi at 84", "why": "calm under a debugging story"}],
            "taste": "unverified",
        })
    }

    /// A video in the sound step, with its story, whose fake agent
    /// replies with `reply`.
    pub(crate) fn at_sound(test: &str, reply: &str) -> (Video, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "studio-harness-sound-{test}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let recording = input(test);
        let brief = json!({"line": "Why the build broke, in a minute.", "recording": recording,
            "length": {"min_s": 10, "max_s": 60}, "layout": "9:16"});
        let mut v = Video::create(&dir, brief.to_string().as_bytes()).unwrap();
        v.go(State::Story).unwrap();
        v.write(STORY, story().to_string().as_bytes()).unwrap();
        v.go(State::Sound).unwrap();
        fs::write(dir.join("reply.txt"), reply).unwrap();
        (v, recording)
    }

    pub(crate) fn done(v: Video, recording: PathBuf) {
        fs::remove_dir_all(v.dir()).unwrap();
        fs::remove_dir_all(recording.parent().unwrap()).unwrap();
    }

    fn agent() -> Agent {
        fake("reply", Duration::from_secs(60))
    }

    #[test]
    fn a_sound_map_is_checked_written_and_its_taste_left_unverified() {
        let mut sent = map();
        sent.as_object_mut().unwrap().remove("taste");
        let (mut v, recording) = at_sound("ok", &format!("```json\n{sent}\n```"));
        let directed = direct(&agent(), &mut v, &Cancel::default(), "")
            .unwrap()
            .unwrap();
        assert_eq!(serde_json::to_value(&directed).unwrap(), map());
        let written: Value =
            serde_json::from_slice(&fs::read(v.dir().join(SOUND)).unwrap()).unwrap();
        assert_eq!(written, map());
        assert_eq!(written["taste"], "unverified");
        // The sound maker carries on from here.
        assert_eq!(Video::open(v.dir()).unwrap().state(), State::Sound);

        let (entries, _) = read_log(&v.dir().join(LOG)).unwrap();
        let events: Vec<Event> = entries.into_iter().map(|e: Entry| e.event).collect();
        assert!(events.contains(&Event::Check {
            what: SOUND.into(),
            passed: true,
            stamp: None,
            results: vec![]
        }));
        assert!(events.contains(&Event::Decision {
            what: "lofi at 84".into(),
            why: "calm under a debugging story".into()
        }));

        // The story went in as data, with only the sound step's tools.
        let seen: Value =
            serde_json::from_slice(&fs::read(v.dir().join("seen.json")).unwrap()).unwrap();
        let prompt = seen["prompt"].as_str().unwrap();
        assert!(prompt.starts_with(STEP.task));
        assert!(prompt.contains(r#"The build that broke"#));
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
        for tool in [
            "Write", "Edit", "render", "motion", "music", "look", "edit", "frames",
        ] {
            assert!(!allowed.split(',').any(|t| t.ends_with(tool)), "{tool}");
        }

        // A bad sound goes back to the director: it can run again.
        assert!(direct(&agent(), &mut v, &Cancel::default(), "").is_ok());
        done(v, recording);
    }

    #[test]
    fn a_sound_map_that_breaks_its_rules_is_refused_and_not_written() {
        let with = |path: &[&str], value: Value| {
            let mut m = map();
            let mut at = &mut m;
            for k in path {
                at = match k.parse::<usize>() {
                    Ok(i) => &mut at[i],
                    Err(_) => &mut at[*k],
                };
            }
            *at = value;
            m.to_string()
        };
        let mut skipped = map();
        skipped["voice"].as_array_mut().unwrap().remove(1);
        let mut extra = map();
        extra["voice"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from": 40.0, "to": 41.0, "at": 21.4, "breath": 0.0}));
        let mut framed = map();
        framed["frames"] = json!([{"at": 0, "image": "title card"}]);
        let cases = [
            (
                "skipped",
                skipped.to_string(),
                "the voice's words from 10 to 18 s aren't the story's next words, from 2 to 18 s",
            ),
            (
                "extra",
                extra.to_string(),
                "the voice keeps words from 40 to 41 s that the story doesn't",
            ),
            (
                "order",
                with(&["voice", "0", "from"], json!(31.0)),
                "aren't the story's next words, from 30 to 34 s",
            ),
            (
                "timing",
                with(&["voice", "1", "at"], json!(4.0)),
                "play at 4 s, and the words and breath before end at 5.10 s",
            ),
            (
                "long",
                with(&["length"], json!(90.0)),
                "it lasts 90 s, and the brief asks for 10 to 60 s",
            ),
            (
                "feelings",
                with(&["feeling", "0", "beat"], json!("why")),
                "its feelings are for the beats [\"why\", \"why\"]",
            ),
            (
                "generator",
                with(&["music", "generator"], json!("a chart hit")),
                "unknown variant `a chart hit`",
            ),
            (
                "effect",
                with(&["effects", "0", "sound"], json!("airhorn")),
                "unknown variant `airhorn`",
            ),
            (
                "energy",
                with(&["music", "energy", "1", "1"], json!(2.0)),
                "the music's energy at 5 s, 2, isn't 0 to 1",
            ),
            (
                "tempo",
                with(&["music", "tempo"], json!(400)),
                "the music's tempo, 400, isn't 30 to 240",
            ),
            (
                "loud",
                with(&["effects", "0", "volume"], json!(3)),
                "an effect's volume, 3, isn't above 0 and at most 1",
            ),
            (
                "spoken silence",
                with(&["silence", "0", "from"], json!(4.0)),
                "the silence from 4 to 5 s has the voice in it, from 0.50 to 4.50 s",
            ),
            (
                "noisy silence",
                with(
                    &["silence", "0"],
                    json!({"from": 5.0, "to": 5.2, "why": "x"}),
                ),
                "has the voice in it",
            ),
            (
                "effect in silence",
                with(&["effects", "0", "at"], json!(4.8)),
                "the silence from 4.5 to 5 s has an effect in it, at 4.8 s",
            ),
            (
                "late hit",
                with(&["hits", "0", "at"], json!(30.0)),
                "a hit at 30 s isn't within the video's 23 s",
            ),
            (
                "hit at the end",
                with(&["hits", "0", "at"], json!(23.0)),
                "a hit at 23 s leaves no time for a shot",
            ),
            ("frames", framed.to_string(), "unknown field `frames`"),
            (
                "heard",
                with(&["taste"], json!("heard")),
                "unknown variant `heard`",
            ),
            (
                "question",
                "Which music do you like?".into(),
                "isn't a JSON object",
            ),
        ];
        for (name, reply, why) in cases {
            let (mut v, recording) = at_sound(&format!("bad-{name}"), &reply);
            let err = direct(&agent(), &mut v, &Cancel::default(), "").unwrap_err();
            assert!(
                err.0.starts_with("The agent's sound map can't be used: "),
                "{name}: {err}"
            );
            assert!(err.0.contains(why), "{name}: {err}");
            assert!(!v.dir().join(SOUND).exists(), "{name}");
            assert_eq!(v.state(), State::Sound, "{name}");
            done(v, recording);
        }
    }

    #[test]
    fn the_checks_plan_against_the_maps_cuts_effects_silences_and_hits() {
        let m: SoundMap = serde_json::from_value(map()).unwrap();
        let p = m.planned();
        // Each piece has a breath after it: no joins.
        assert_eq!(p.cuts, Vec::<f64>::new());
        assert_eq!(
            p.effects,
            [checks::Effect {
                at: 5.1,
                sound: "whoosh".into()
            }]
        );
        assert_eq!((p.silences, p.hits), (vec![(4.5, 5.0)], vec![5.1]));
        // A cut where two pieces are joined with no breath.
        let mut edge = map();
        edge["voice"][0]["at"] = json!(0.0);
        edge["voice"][1]["at"] = json!(4.0);
        edge["voice"][0]["breath"] = json!(0.0);
        edge["voice"][1]["breath"] = json!(0.0);
        edge["voice"][2]["at"] = json!(12.0);
        edge["length"] = json!(20.0);
        let m: SoundMap = serde_json::from_value(edge).unwrap();
        assert_eq!(m.planned().cuts, [4.0, 12.0]);
    }

    #[test]
    fn the_sound_step_waits_for_the_story_and_a_cancel_writes_nothing() {
        let (mut v, recording) = at_sound("order", &map().to_string());
        let story_dir = v.dir().to_path_buf();
        let mut early = Video::create(&story_dir.with_extension("early"), b"{}").unwrap();
        let err = direct(&agent(), &mut early, &Cancel::default(), "").unwrap_err();
        assert!(err.0.contains("the video is in the queued step"), "{err}");
        fs::remove_dir_all(early.dir()).unwrap();

        let cancel = Cancel::default();
        cancel.cancel();
        assert_eq!(direct(&agent(), &mut v, &cancel, ""), Ok(None));
        assert_eq!(v.state(), State::Sound);
        assert!(!v.dir().join(SOUND).exists());
        done(v, recording);
    }
}

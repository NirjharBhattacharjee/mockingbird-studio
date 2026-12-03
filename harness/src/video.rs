//! One video's folder: its files, its state and its log.
//!
//! `log.jsonl` is the record of truth. Each state change is a line in it, and
//! a step counts as finished only once the change out of it is logged. Step
//! files are written with [`write_atomic`], so a crash leaves the old file or
//! the new one. On a restart, [`Video::open`] replays the log and the video
//! carries on from the step it was in; steps already logged as finished
//! aren't run again.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::write_atomic;

pub const BRIEF: &str = "brief.json";
pub const STORY: &str = "story.json";
pub const SOUND: &str = "sound.json";
pub const MIX: &str = "mix.wav";
pub const PLAN: &str = "plan.json";
pub const ATTEMPTS: &str = "attempts";
pub const VERDICT: &str = "verdict.json";
pub const NOTES: &str = "notes.json";
pub const LOG: &str = "log.jsonl";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Queued,
    Story,
    Sound,
    Shots,
    Making,
    Checking,
    Redoing,
    Ready,
    Failed,
    Cancelled,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Story => "story",
            State::Sound => "sound",
            State::Shots => "shots",
            State::Making => "making",
            State::Checking => "checking",
            State::Redoing => "redoing",
            State::Ready => "ready",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
        }
    }

    fn done(self) -> bool {
        matches!(self, State::Ready | State::Failed | State::Cancelled)
    }

    /// The states this one may move to, besides failed and cancelled.
    fn next(self) -> &'static [State] {
        use State::*;
        match self {
            Queued => &[Story],
            Story => &[Sound],
            Sound => &[Shots],
            Shots => &[Making],
            Making => &[Checking],
            Checking => &[Ready, Redoing],
            // A bad sound goes back to the sound director; a bad picture
            // goes back to the shots or the making, never to the mix.
            Redoing => &[Sound, Shots, Making],
            // The owner's notes.
            Ready => &[Redoing],
            Failed | Cancelled => &[],
        }
    }

    /// The files a step must have written before the video leaves it.
    fn writes(self) -> &'static [&'static str] {
        match self {
            State::Queued => &[BRIEF],
            State::Story => &[STORY],
            State::Sound => &[SOUND, MIX],
            State::Shots => &[PLAN],
            State::Checking => &[VERDICT],
            State::Ready => &[NOTES],
            _ => &[],
        }
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One line of `log.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Milliseconds since 1970, UTC.
    pub at_ms: u64,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Event {
    /// The video moved to a state. A failure says what to do about it.
    State {
        to: State,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fix: Option<String>,
    },
    /// A choice an agent or the harness made, and why.
    Decision { what: String, why: String },
    /// A new try, made in `attempts/<n>/`.
    Try { n: u32 },
    /// A measured check. `what` names the file it checked, such as `mix.wav`.
    Check { what: String, passed: bool },
    /// What a step cost.
    Usage {
        step: State,
        seconds: f64,
        input_tokens: u64,
        output_tokens: u64,
    },
}

/// A failure, as a plain sentence that says what to do.
#[derive(Debug, PartialEq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn io_error(path: &Path, err: io::Error) -> Error {
    Error(format!(
        "Couldn't use {}: {err}. Check the disk has room and the folder can be written, then run it again.",
        path.display()
    ))
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Video {
    dir: PathBuf,
    state: State,
    fix: Option<String>,
    tries: u32,
    /// A passed check of the mix since the sound step last started.
    mix_passed: bool,
    /// A try started since the making step last started.
    tried: bool,
}

impl Video {
    /// Makes the folder, writes the brief and queues the video.
    pub fn create(dir: &Path, brief: &[u8]) -> Result<Video> {
        if dir.join(LOG).exists() {
            return Err(Error(format!(
                "{} already holds a video. Open it to carry on, or choose an empty folder.",
                dir.display()
            )));
        }
        fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        let path = dir.join(BRIEF);
        write_atomic(&path, brief).map_err(|e| io_error(&path, e))?;
        let mut video = Video {
            dir: dir.to_path_buf(),
            state: State::Queued,
            fix: None,
            tries: 0,
            mix_passed: false,
            tried: false,
        };
        video.log(Event::State {
            to: State::Queued,
            fix: None,
        })?;
        Ok(video)
    }

    /// Opens a video after a restart: replays its log, dropping a last line a
    /// crash cut short, and carries on from the step it was in.
    pub fn open(dir: &Path) -> Result<Video> {
        let path = dir.join(LOG);
        let (entries, good) = read_log(&path)?;
        let len = fs::metadata(&path).map_err(|e| io_error(&path, e))?.len();
        if good < len {
            OpenOptions::new()
                .write(true)
                .open(&path)
                .and_then(|f| f.set_len(good))
                .map_err(|e| io_error(&path, e))?;
        }
        let mut video = Video {
            dir: dir.to_path_buf(),
            state: State::Queued,
            fix: None,
            tries: 0,
            mix_passed: false,
            tried: false,
        };
        for entry in &entries {
            video.apply(&entry.event);
        }
        if !matches!(
            entries.first(),
            Some(Entry {
                event: Event::State {
                    to: State::Queued,
                    ..
                },
                ..
            })
        ) {
            return Err(Error(format!(
                "{} doesn't start with the video being queued. Start the video again in a new folder.",
                path.display()
            )));
        }
        Ok(video)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// What to do about a failed video.
    pub fn fix(&self) -> Option<&str> {
        self.fix.as_deref()
    }

    /// The last try's number, 0 before the first.
    pub fn tries(&self) -> u32 {
        self.tries
    }

    /// Writes one of the folder's files so a crash leaves the old one or the
    /// new one.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let path = self.dir.join(name);
        write_atomic(&path, bytes).map_err(|e| io_error(&path, e))
    }

    /// Starts a new try: makes `attempts/<n>/` and logs it.
    pub fn new_try(&mut self) -> Result<PathBuf> {
        let n = self.tries + 1;
        let dir = self.dir.join(ATTEMPTS).join(n.to_string());
        fs::create_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
        self.log(Event::Try { n })?;
        Ok(dir)
    }

    /// Moves the video on. Refuses a change the steps don't allow, and leaving
    /// a step before it has written its files.
    pub fn go(&mut self, to: State) -> Result<()> {
        let from = self.state;
        if !from.next().contains(&to) {
            return Err(Error(format!(
                "A video can't go from {from} to {to}. {}",
                match from.next() {
                    [] => "Start it again in a new folder.".to_string(),
                    next => format!(
                        "From {from} it goes to {}, failed or cancelled.",
                        next.iter().map(|s| s.name()).collect::<Vec<_>>().join(", ")
                    ),
                }
            )));
        }
        for name in from.writes() {
            if !self.dir.join(name).exists() {
                return Err(Error(format!(
                    "The {from} step hasn't written {name}. Finish the {from} step first."
                )));
            }
        }
        if from == State::Making && !self.tried {
            return Err(Error(
                "The making step hasn't started a try. Make the video in a new try first."
                    .to_string(),
            ));
        }
        // D12: no frame is drawn before the mix passes its checks.
        if matches!(to, State::Shots | State::Making) && !self.mix_passed {
            return Err(Error(format!(
                "No shot is planned or drawn before the mix passes its checks. Check {MIX} and log a passed check first."
            )));
        }
        self.log(Event::State { to, fix: None })
    }

    /// Fails the video, saying what to do about it.
    pub fn fail(&mut self, fix: &str) -> Result<()> {
        let fix = fix.trim();
        if fix.is_empty() {
            return Err(Error(
                "A failure needs a sentence saying what to do. Write one.".to_string(),
            ));
        }
        self.end(State::Failed, Some(fix.to_string()))
    }

    pub fn cancel(&mut self) -> Result<()> {
        self.end(State::Cancelled, None)
    }

    fn end(&mut self, to: State, fix: Option<String>) -> Result<()> {
        if self.state.done() {
            return Err(Error(format!(
                "The video is already {}. Start it again in a new folder.",
                self.state
            )));
        }
        self.log(Event::State { to, fix })
    }

    /// Appends one line to `log.jsonl` and flushes it to disk.
    pub fn log(&mut self, event: Event) -> Result<()> {
        let path = self.dir.join(LOG);
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let entry = Entry { at_ms, event };
        let mut line = serde_json::to_vec(&entry).expect("a log entry always serialises");
        line.push(b'\n');
        // ponytail: one writer per video; a second process appending to the
        // same log would interleave. Add a lock file if that ever happens.
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| {
                f.write_all(&line)?;
                f.sync_data()
            })
            .map_err(|e| io_error(&path, e))?;
        self.apply(&entry.event);
        Ok(())
    }

    fn apply(&mut self, event: &Event) {
        match event {
            Event::State { to, fix } => {
                match to {
                    State::Sound => self.mix_passed = false,
                    State::Making => self.tried = false,
                    _ => {}
                }
                self.state = *to;
                self.fix = fix.clone();
            }
            Event::Try { n } => {
                self.tries = *n;
                self.tried = true;
            }
            Event::Check { what, passed } if what == MIX => self.mix_passed = *passed,
            _ => {}
        }
    }
}

/// Reads `log.jsonl`. Returns its entries and the length of the part that
/// ends in a whole line. A last line without its newline is a write a crash
/// cut short, and is left out; a bad line anywhere else is an error.
pub fn read_log(path: &Path) -> Result<(Vec<Entry>, u64)> {
    let bytes = fs::read(path).map_err(|e| io_error(path, e))?;
    let good = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut entries = Vec::new();
    for (i, line) in bytes[..good].split(|&b| b == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let entry = serde_json::from_slice(line).map_err(|e| {
            Error(format!(
                "Line {} of {} can't be read ({e}). Fix or remove that line, then open the video again.",
                i + 1,
                path.display()
            ))
        })?;
        entries.push(entry);
    }
    Ok((entries, good as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "studio-harness-video-{test}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn check_mix(v: &mut Video, passed: bool) {
        v.log(Event::Check {
            what: MIX.into(),
            passed,
        })
        .unwrap();
    }

    /// Takes a new video through story and sound to the shots.
    fn to_shots(dir: &Path) -> Video {
        let mut v = Video::create(dir, b"{\"line\": \"a synthetic brief\"}").unwrap();
        v.go(State::Story).unwrap();
        v.write(STORY, b"{}").unwrap();
        v.go(State::Sound).unwrap();
        v.write(SOUND, b"{}").unwrap();
        v.write(MIX, b"RIFF").unwrap();
        check_mix(&mut v, true);
        v.go(State::Shots).unwrap();
        v
    }

    #[test]
    fn a_video_goes_from_queued_to_ready_and_back_for_notes() {
        let dir = folder("ready");
        let mut v = to_shots(&dir);
        v.write(PLAN, b"{}").unwrap();
        v.go(State::Making).unwrap();
        let try_dir = v.new_try().unwrap();
        assert_eq!(try_dir, dir.join("attempts").join("1"));
        v.go(State::Checking).unwrap();
        v.write(VERDICT, b"{}").unwrap();
        v.go(State::Ready).unwrap();
        assert!(v.go(State::Redoing).is_err(), "notes come first");
        v.write(NOTES, b"[]").unwrap();
        v.go(State::Redoing).unwrap();
        v.go(State::Making).unwrap();
        assert_eq!(Video::open(&dir).unwrap().state(), State::Making);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_shots_before_a_passed_mix() {
        let dir = folder("mix");
        let mut v = Video::create(&dir, b"{}").unwrap();
        v.go(State::Story).unwrap();
        v.write(STORY, b"{}").unwrap();
        v.go(State::Sound).unwrap();
        v.write(SOUND, b"{}").unwrap();
        let err = v.go(State::Shots).unwrap_err();
        assert!(err.0.contains("mix.wav"), "{err}");
        v.write(MIX, b"RIFF").unwrap();
        let err = v.go(State::Shots).unwrap_err();
        assert!(err.0.contains("passes its checks"), "{err}");
        check_mix(&mut v, false);
        assert!(v.go(State::Shots).is_err());
        check_mix(&mut v, true);
        v.go(State::Shots).unwrap();

        // Redoing the sound needs the new mix checked again, for the shots
        // and for the making.
        v.write(PLAN, b"{}").unwrap();
        v.go(State::Making).unwrap();
        v.new_try().unwrap();
        v.go(State::Checking).unwrap();
        v.write(VERDICT, b"{}").unwrap();
        v.go(State::Redoing).unwrap();
        v.go(State::Sound).unwrap();
        assert!(v.go(State::Shots).is_err());
        let mut reopened = Video::open(&dir).unwrap();
        assert!(reopened.go(State::Shots).is_err(), "survives a restart");
        check_mix(&mut reopened, true);
        reopened.go(State::Shots).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn illegal_changes_are_refused_with_what_to_do() {
        let dir = folder("illegal");
        let mut v = Video::create(&dir, b"{}").unwrap();
        let err = v.go(State::Shots).unwrap_err();
        assert_eq!(
            err.0,
            "A video can't go from queued to shots. From queued it goes to story, failed or cancelled."
        );
        assert!(v.go(State::Failed).is_err(), "failing goes through fail()");
        v.go(State::Story).unwrap();
        let err = v.go(State::Sound).unwrap_err();
        assert_eq!(
            err.0,
            "The story step hasn't written story.json. Finish the story step first."
        );
        assert!(v.fail("  ").is_err());
        v.fail("The recording has no sound. Record again with the microphone on.")
            .unwrap();
        assert!(v.go(State::Story).is_err());
        assert!(v.cancel().is_err());
        let v = Video::open(&dir).unwrap();
        assert_eq!(v.state(), State::Failed);
        assert_eq!(
            v.fix(),
            Some("The recording has no sound. Record again with the microphone on.")
        );
        assert!(Video::create(&dir, b"{}").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_crash_between_the_temporary_write_and_the_rename_resumes_the_step() {
        let dir = folder("rename");
        let mut v = to_shots(&dir);
        v.write(PLAN, b"{\"shots\": 1}").unwrap();
        v.go(State::Making).unwrap();
        v.new_try().unwrap();
        // The process dies after writing plan.json's temporary file and
        // before renaming it: the old plan stays, whole.
        fs::write(dir.join("plan.json.tmp"), b"{\"shots\": 2, \"cut sho").unwrap();
        drop(v);

        let mut v = Video::open(&dir).unwrap();
        assert_eq!(v.state(), State::Making);
        assert_eq!(v.tries(), 1);
        assert_eq!(fs::read(dir.join(PLAN)).unwrap(), b"{\"shots\": 1}");
        v.write(PLAN, b"{\"shots\": 2}").unwrap();
        assert_eq!(fs::read(dir.join(PLAN)).unwrap(), b"{\"shots\": 2}");
        assert!(!dir.join("plan.json.tmp").exists());
        v.go(State::Checking).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_torn_last_log_line_is_dropped_and_the_log_carries_on() {
        let dir = folder("torn");
        let mut v = to_shots(&dir);
        v.log(Event::Usage {
            step: State::Sound,
            seconds: 12.5,
            input_tokens: 900,
            output_tokens: 300,
        })
        .unwrap();
        drop(v);
        // The process dies halfway through logging the move to making.
        let log = dir.join(LOG);
        let mut f = OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(b"{\"at_ms\":1,\"kind\":\"state\",\"to\":\"mak")
            .unwrap();
        drop(f);

        let mut v = Video::open(&dir).unwrap();
        assert_eq!(v.state(), State::Shots, "the torn step wasn't finished");
        v.write(PLAN, b"{}").unwrap();
        v.go(State::Making).unwrap();
        let (entries, len) = read_log(&log).unwrap();
        assert_eq!(len, fs::metadata(&log).unwrap().len());
        let kinds: Vec<_> = entries
            .iter()
            .map(|e| match &e.event {
                Event::State { to, .. } => to.name(),
                Event::Check { .. } => "check",
                Event::Usage { .. } => "usage",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "queued", "story", "sound", "check", "shots", "usage", "making"
            ]
        );

        // A bad line that isn't the last one is an error, not a silent skip.
        let mut bytes = fs::read(&log).unwrap();
        bytes.splice(0..0, b"not json\n".iter().copied());
        fs::write(&log, bytes).unwrap();
        let err = Video::open(&dir).unwrap_err();
        assert!(err.0.starts_with("Line 1 of"), "{err}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn log_lines_are_one_json_object_each() {
        let entry = Entry {
            at_ms: 5,
            event: Event::Decision {
                what: "open on the laugh".into(),
                why: "it's the loudest moment".into(),
            },
        };
        assert_eq!(
            serde_json::to_string(&entry).unwrap(),
            r#"{"at_ms":5,"kind":"decision","what":"open on the laugh","why":"it's the loudest moment"}"#
        );
    }
}

//! One video's folder: its files, its state and its log.
//!
//! `log.jsonl` is the record of truth. Each state change is a line in it, and
//! a step counts as finished only once the change out of it is logged. Step
//! files are written with [`write_atomic`], so a crash leaves the old file or
//! the new one. On a restart, [`Video::open`] replays the log and the video
//! carries on from the step it was in; steps already logged as finished
//! aren't run again.
//!
//! Replay believes the log: a hand-edited `log.jsonl` is taken at its word.
//! The rules in [`Video::go`] hold for what the harness logs, not for what
//! someone types into the file.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::checks::{self, Limits, Meter, Outcome, Planned, SOUND_CHECKS};
use crate::making::{PROJECT, VIDEO};
use crate::mix::TIMES;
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

    pub(crate) fn done(self) -> bool {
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
    /// A passed check of the mix carries the stamp of the mix and the sound
    /// map it passed with.
    Check {
        what: String,
        passed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stamp: Option<String>,
        /// What each measured check found, and its limit.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        results: Vec<Outcome>,
    },
    /// What the agent is doing in a step: a tool it called, or a few words
    /// it wrote.
    /// An agent's progress names its role and the version of its prompt
    /// ([`crate::agent::Step::version`]).
    Progress {
        step: State,
        what: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    },
    /// A fix that failed or was cancelled put the video back on try `n`,
    /// the one ready before it: its mix, sound map and plan were copied back
    /// from `attempts/<n>/`, and `stamp` is the passed check they carry
    /// again. `why` is the fix's failure.
    Restore { n: u32, stamp: String, why: String },
    /// A fix started: what try `n` was made on was kept in `attempts/<n>/`.
    /// `stamp` hashes what's kept there, so a restore puts back only those.
    Keep { n: u32, stamp: String },
    /// What one agent run in a step cost, and the agent's role and prompt
    /// version. `seconds` is the run's wall time, as the harness timed it.
    /// The rest is what the agent reported: a value it didn't report is
    /// left out, never guessed.
    Usage {
        step: State,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        seconds: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_tokens: Option<u64>,
        /// What the agent CLI said the run cost, in US dollars.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
    },
}

/// What an agent run reported it used. `None` is a value it didn't report.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spent {
    /// Every input token, cached ones included.
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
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
    /// The try the video is on: the last one, or the one a restore went
    /// back to.
    on: u32,
    /// Tries a restore undid.
    undone: Vec<std::ops::RangeInclusive<u32>>,
    /// The stamp of the mix that passed its checks since the sound step last
    /// started, if one did.
    mix_passed: Option<String>,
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
            on: 0,
            undone: vec![],
            mix_passed: None,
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
        Video::load(dir, true)
    }

    /// Reads a video another process may be writing, changing nothing: a
    /// last line still being written is left alone.
    pub fn peek(dir: &Path) -> Result<Video> {
        Video::load(dir, false)
    }

    fn load(dir: &Path, repair: bool) -> Result<Video> {
        let path = dir.join(LOG);
        if !path.exists() {
            return Err(Error(format!(
                "No video in {}. Create one, or pick the right folder.",
                dir.display()
            )));
        }
        let (entries, good) = read_log(&path)?;
        let len = fs::metadata(&path).map_err(|e| io_error(&path, e))?.len();
        if repair && good < len {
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
            on: 0,
            undone: vec![],
            mix_passed: None,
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

    /// The try the video is on: the last one, or after a restore, the one
    /// that was ready before the fix.
    pub fn on(&self) -> u32 {
        self.on
    }

    /// Whether a restore undid try `n`.
    pub fn undone(&self, n: u32) -> bool {
        self.undone.iter().any(|r| r.contains(&n))
    }

    /// Writes one of the folder's files so a crash leaves the old one or the
    /// new one. The sound map and the mix are written only in the sound step:
    /// a bad picture never changes the mix.
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        plain_name(name)?;
        if name.eq_ignore_ascii_case(LOG) {
            return Err(Error(format!(
                "{LOG} is the harness's own record and is only appended to. Write the step's file under another name."
            )));
        }
        if (name.eq_ignore_ascii_case(SOUND) || name.eq_ignore_ascii_case(MIX))
            && self.state != State::Sound
        {
            return Err(Error(format!(
                "{name} is written only in the sound step, and the video is in {}. Send the video back to the sound step to change it.",
                self.state
            )));
        }
        let path = self.dir.join(name);
        write_atomic(&path, bytes).map_err(|e| io_error(&path, e))
    }

    /// Starts a new try: makes `attempts/<n>/` and logs it.
    pub fn new_try(&mut self) -> Result<PathBuf> {
        let n = self.tries + 1;
        let dir = self.dir.join(ATTEMPTS).join(n.to_string());
        // A crash before the try was logged leaves its folder: start it empty.
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
        }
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
                        "From {from} it goes to {}; fail() or cancel() stops it.",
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
        // A fix starts: keep what the ready video was made on with it, so a
        // fix that fails can put it back.
        if from == State::Ready {
            let dir = self.dir.join(ATTEMPTS).join(self.on.to_string());
            for name in [MIX, SOUND, PLAN, TIMES] {
                let from = self.dir.join(name);
                let to = dir.join(name);
                if from.is_file() {
                    fs::copy(&from, &to).map_err(|e| io_error(&dir, e))?;
                } else if to.is_file() {
                    fs::remove_file(&to).map_err(|e| io_error(&to, e))?;
                }
            }
            let stamp = stamp_of(&dir, &KEPT, true)?;
            self.log(Event::Keep { n: self.on, stamp })?;
        }
        if from == State::Making && !self.tried {
            return Err(Error(
                "The making step hasn't started a try. Make the video in a new try first."
                    .to_string(),
            ));
        }
        // D12: no frame is drawn before the mix passes its checks.
        // Checked on every move past the sound step: the agent has file tools
        // on this folder, so the mix may change behind the harness's back.
        if matches!(
            to,
            State::Shots | State::Making | State::Checking | State::Ready
        ) {
            self.mix_ok()?;
        }
        self.log(Event::State { to, fix: None })
    }

    /// Refuses unless the mix passed its checks, and neither it nor the
    /// sound map has changed since.
    pub fn mix_ok(&self) -> Result<()> {
        let Some(passed) = &self.mix_passed else {
            return Err(Error(format!(
                "No shot is planned or drawn before the mix passes its checks. Check {MIX} and log a passed check first."
            )));
        };
        if *passed != self.mix_stamp()? {
            return Err(Error(format!(
                "{MIX} or {SOUND} changed after the mix passed its checks. Check {MIX} again first."
            )));
        }
        Ok(())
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

    /// Puts a fix that failed or was cancelled back on the try that was
    /// ready before it: copies its mix, sound map and plan back from
    /// `attempts/<n>/`, where [`Video::go`] kept them as the fix started, and the video is ready again, saying `why` the fix
    /// didn't go through. The mix passes again only if it's byte for byte
    /// the one that passed its checks when the video was last ready.
    pub fn restore(&mut self, why: &str) -> Result<()> {
        if !matches!(self.state, State::Failed | State::Cancelled) {
            return Err(Error(format!(
                "Only a fix that failed or was cancelled is put back, and the video is {}.",
                self.state
            )));
        }
        let (entries, _) = read_log(&self.dir.join(LOG))?;
        let mut was = Video {
            dir: self.dir.clone(),
            state: State::Queued,
            fix: None,
            tries: 0,
            on: 0,
            undone: vec![],
            mix_passed: None,
            tried: false,
        };
        let (mut ready, mut kept) = (None, None);
        for e in &entries {
            was.apply(&e.event);
            match &e.event {
                Event::State {
                    to: State::Ready, ..
                }
                | Event::Restore { .. } => kept = None,
                Event::Keep { n, stamp } => kept = Some((*n, stamp.clone())),
                _ => {}
            }
            if was.state == State::Ready {
                ready = Some((was.on, was.mix_passed.clone()));
            }
        }
        let Some((n, Some(stamp))) = ready else {
            return Err(Error(
                "The video was never ready with a passed mix, so there's nothing to go back to. Start it again with another line."
                    .into(),
            ));
        };
        let dir = self.dir.join(ATTEMPTS).join(n.to_string());
        // Everything is checked before anything is written: a refused
        // restore leaves the folder as the fix left it.
        let from = match &kept {
            // Nothing kept: the fix failed before it changed anything.
            None => &self.dir,
            Some((k, _)) if *k != n => {
                return Err(Error(format!(
                    "The fix kept try {k}, not try {n} that was ready, so the video before the fix can't be put back. Start the video again with another line."
                )));
            }
            Some((_, was)) if stamp_of(&dir, &KEPT, true)? != *was => {
                return Err(Error(format!(
                    "The files kept in {} changed after the fix started, so the video before the fix can't be put back. Start the video again with another line.",
                    dir.display()
                )));
            }
            Some(_) => &dir,
        };
        if stamp_of(from, &[MIX, SOUND], false)? != stamp {
            return Err(Error(format!(
                "The {MIX} and {SOUND} in {} aren't the ones that passed their checks. Start the video again with another line.",
                from.display()
            )));
        }
        if kept.is_some() {
            for name in [MIX, SOUND, PLAN, TIMES] {
                let (from, to) = (dir.join(name), self.dir.join(name));
                if from.is_file() {
                    let bytes = fs::read(&from).map_err(|e| io_error(&from, e))?;
                    write_atomic(&to, &bytes).map_err(|e| io_error(&to, e))?;
                } else if to.is_file() {
                    fs::remove_file(&to).map_err(|e| io_error(&to, e))?;
                }
            }
        }
        let why = match why.trim() {
            "" => "The fix was cancelled.",
            why => why,
        };
        self.log(Event::Restore {
            n,
            stamp,
            why: why.into(),
        })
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

    /// Logs a choice an agent or the harness made, and why.
    pub fn decision(&mut self, what: &str, why: &str) -> Result<()> {
        self.log(Event::Decision {
            what: what.into(),
            why: why.into(),
        })
    }

    /// Logs a check of one of the folder's files. The mix passes only
    /// through [`Video::check_mix`].
    pub fn check(&mut self, what: &str, passed: bool) -> Result<()> {
        if what == MIX && passed {
            return Err(Error(format!(
                "{MIX} passes only through its measured sound checks. Run them and log their results."
            )));
        }
        self.log(Event::Check {
            what: what.into(),
            passed,
            stamp: None,
            results: vec![],
        })
    }

    /// Logs the measured checks of one of the folder's files, numbers and
    /// all, and whether every one passed. The mix passes only through
    /// [`Video::check_mix`].
    pub fn measured(&mut self, what: &str, results: &[Outcome]) -> Result<bool> {
        if what == MIX {
            return Err(Error(format!(
                "{MIX} passes only through its measured sound checks. Run them and log their results."
            )));
        }
        let passed = results.iter().all(Outcome::passed);
        self.log(Event::Check {
            what: what.into(),
            passed,
            stamp: None,
            results: results.to_vec(),
        })?;
        Ok(passed)
    }

    /// Measures the mix with `m` against what `plan` maps, logs each sound
    /// check with its number and limit, and gives them back. The mix passes
    /// only with every one passed, and that pass holds only for the mix and
    /// sound map it was measured on.
    pub fn check_mix(
        &mut self,
        m: &mut dyn Meter,
        plan: &Planned,
        l: &Limits,
    ) -> Result<Vec<Outcome>> {
        // Stamped before measuring: a mix rewritten meanwhile doesn't pass.
        let stamp = self.mix_stamp()?;
        let results = checks::sound(m, &self.dir.join(MIX), plan, l);
        self.log_mix(&results, stamp)?;
        Ok(results)
    }

    fn log_mix(&mut self, results: &[Outcome], stamp: String) -> Result<bool> {
        let every = SOUND_CHECKS
            .iter()
            .all(|n| results.iter().any(|o| o.name() == *n));
        let passed = every && results.iter().all(Outcome::passed);
        self.log(Event::Check {
            what: MIX.into(),
            passed,
            stamp: passed.then_some(stamp),
            results: results.to_vec(),
        })?;
        Ok(passed)
    }

    /// Logs what the agent is doing in a step. `by` is the agent's role
    /// and prompt version; `None` when the harness itself is working.
    pub fn progress(&mut self, step: State, what: &str, by: Option<(&str, &str)>) -> Result<()> {
        self.log(Event::Progress {
            step,
            what: what.into(),
            role: by.map(|b| b.0.into()),
            prompt: by.map(|b| b.1.into()),
        })
    }

    /// Logs what an agent run in a step cost, and `by`, the agent's role and
    /// prompt version. `None` is a value the agent didn't report.
    pub fn usage(
        &mut self,
        step: State,
        by: Option<(&str, &str)>,
        seconds: f64,
        spent: Spent,
    ) -> Result<()> {
        self.log(Event::Usage {
            step,
            role: by.map(|b| b.0.into()),
            prompt: by.map(|b| b.1.into()),
            seconds,
            input_tokens: spent.input_tokens,
            output_tokens: spent.output_tokens,
            cost_usd: spent.cost_usd,
        })
    }

    /// The SHA-256 of the mix and of the sound map: any change to either
    /// changes it, whoever made it and whatever its file times say.
    // ponytail: hashes the whole mix on a passed mix check and each move past
    // the sound step (0.3 s for 120 MB in release). If mixes grow long enough
    // for that to hurt, use a faster hash; file times can't stand in for it.
    fn mix_stamp(&self) -> Result<String> {
        stamp_of(&self.dir, &[MIX, SOUND], false)
    }

    /// Appends one line to `log.jsonl` and flushes it to disk. Private: state
    /// changes and tries go through [`Video::go`] and [`Video::new_try`].
    fn log(&mut self, event: Event) -> Result<()> {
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
                    State::Sound => self.mix_passed = None,
                    State::Making => self.tried = false,
                    _ => {}
                }
                self.state = *to;
                self.fix = fix.clone();
            }
            Event::Try { n } => {
                self.tries = *n;
                self.on = *n;
                self.tried = true;
            }
            Event::Restore { n, stamp, why } => {
                self.undone.push(n + 1..=self.tries);
                self.on = *n;
                self.state = State::Ready;
                self.fix = Some(why.clone());
                self.mix_passed = Some(stamp.clone());
            }
            Event::Check {
                what,
                passed,
                stamp,
                ..
            } if what == MIX => self.mix_passed = stamp.clone().filter(|_| *passed),
            _ => {}
        }
    }
}

/// What a fix keeps of the ready try: what it was made on, and the video
/// and project it made.
const KEPT: [&str; 6] = [MIX, SOUND, PLAN, TIMES, VIDEO, PROJECT];

/// The SHA-256 of each of `names` in `dir`. A missing file is an error, or
/// with `missing_ok`, part of the stamp.
fn stamp_of(dir: &Path, names: &[&str], missing_ok: bool) -> Result<String> {
    let mut stamp = String::new();
    for name in names {
        let path = dir.join(name);
        if missing_ok && !path.exists() {
            stamp += &format!("{name} none;");
            continue;
        }
        let mut hash = Sha256::new();
        File::open(&path)
            .and_then(|mut f| io::copy(&mut f, &mut hash))
            .map_err(|e| io_error(&path, e))?;
        let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        stamp += &format!("{name} sha256 {hex};");
    }
    Ok(stamp)
}

/// Refuses a name that isn't one plain file in the video's folder: no
/// folder, no `..`, no absolute path, nothing a file system could read as
/// another name (Windows drops a trailing dot, APFS folds Unicode case). A
/// Windows device name is refused on every system: writing to it saves nothing.
/// COM¹ and the like fail the ASCII rule.
fn plain_name(name: &str) -> Result<()> {
    let plain = !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !plain {
        return Err(Error(format!(
            "{name:?} isn't a plain file name. Name a file in the video's folder with letters, digits, dots, dashes and underscores only."
        )));
    }
    let stem = name
        .split_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
        )
    {
        return Err(Error(format!(
            "{name:?} is a device name on Windows, so nothing would be saved. Choose another file name."
        )));
    }
    Ok(())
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
pub(crate) mod tests {
    use super::*;

    fn folder(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "studio-harness-video-{test}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    pub(crate) fn check_mix(v: &mut Video, passed: bool) {
        let results: Vec<Outcome> = SOUND_CHECKS
            .iter()
            .map(|n| Outcome {
                name: n.to_string(),
                passed,
                measured: Some(0.0),
                limit: Some(0.0),
                detail: String::new(),
            })
            .collect();
        let stamp = v.mix_stamp().unwrap();
        assert_eq!(v.log_mix(&results, stamp).unwrap(), passed);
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

    /// B7: a failed or missing sound check blocks the mix pass, the mix
    /// can't be passed by hand, and the numbers are in the log.
    #[test]
    fn only_every_measured_sound_check_passed_passes_the_mix() {
        let dir = folder("measured");
        let mut v = Video::create(&dir, b"{}").unwrap();
        v.go(State::Story).unwrap();
        v.write(STORY, b"{}").unwrap();
        v.go(State::Sound).unwrap();
        v.write(SOUND, b"{}").unwrap();
        v.write(MIX, b"RIFF").unwrap();
        let err = v.check(MIX, true).unwrap_err();
        assert!(err.0.contains("measured sound checks"), "{err}");
        let pass = |name: &str, passed: bool| Outcome {
            name: name.into(),
            passed,
            measured: Some(-14.2),
            limit: Some(-14.0),
            detail: "within 1 LU".into(),
        };
        let mut all: Vec<Outcome> = SOUND_CHECKS.iter().map(|n| pass(n, true)).collect();
        all[1].passed = false;
        let stamp = v.mix_stamp().unwrap();
        assert!(!v.log_mix(&all, stamp.clone()).unwrap());
        // One left out, the rest passed: still not a pass.
        all.remove(1);
        assert!(!v.log_mix(&all, stamp.clone()).unwrap());
        assert!(v.go(State::Shots).is_err());
        all.insert(1, pass("clipping", true));
        // Measured on a mix since rewritten: not a pass for the new one.
        v.write(MIX, b"RIFF2").unwrap();
        assert!(v.log_mix(&all, stamp).unwrap());
        assert!(v.go(State::Shots).is_err());
        let stamp = v.mix_stamp().unwrap();
        assert!(v.log_mix(&all, stamp).unwrap());
        // Replayed from the log, numbers and all.
        let mut v = Video::open(&dir).unwrap();
        v.go(State::Shots).unwrap();
        let log = fs::read_to_string(dir.join(LOG)).unwrap();
        assert!(log.contains("\"measured\":-14.2"), "{log}");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// C5a: a fix that fails or is cancelled puts back the mix, sound map
    /// and plan of the try that was ready, with the pass they had, and says
    /// why. Kept files that aren't the passed ones aren't put back.
    #[test]
    fn a_fix_that_doesnt_go_through_puts_the_ready_try_back() {
        let dir = folder("restore");
        let mut v = to_shots(&dir);
        v.write(PLAN, b"{\"shots\": 1}").unwrap();
        v.go(State::Making).unwrap();
        let tried = v.new_try().unwrap();
        fs::write(tried.join(VIDEO), b"mp4").unwrap();
        v.go(State::Checking).unwrap();
        v.write(VERDICT, b"{}").unwrap();
        v.go(State::Ready).unwrap();
        assert!(v.restore("").is_err(), "only a fix that didn't go through");
        v.write(NOTES, b"[]").unwrap();
        // The fix gets a new sound, passes it, and is cancelled.
        v.go(State::Redoing).unwrap();
        v.go(State::Sound).unwrap();
        v.new_try().unwrap();
        v.write(SOUND, b"{\"new\": 1}").unwrap();
        v.write(MIX, b"RIFF2").unwrap();
        check_mix(&mut v, true);
        v.go(State::Shots).unwrap();
        v.write(PLAN, b"{\"shots\": 2}").unwrap();
        v.cancel().unwrap();
        v.restore("").unwrap();
        let read = |name: &str| fs::read(dir.join(name)).unwrap();
        assert_eq!(read(MIX), b"RIFF");
        assert_eq!(read(SOUND), b"{}");
        assert_eq!(read(PLAN), b"{\"shots\": 1}");
        for v in [&v, &Video::open(&dir).unwrap()] {
            assert_eq!((v.state(), v.on(), v.tries()), (State::Ready, 1, 2));
            assert_eq!(v.fix(), Some("The fix was cancelled."));
            assert!(v.undone(2) && !v.undone(1));
            v.mix_ok().unwrap();
        }
        let log = fs::read_to_string(dir.join(LOG)).unwrap();
        assert!(log.contains("\"kind\":\"restore\",\"n\":1"), "{log}");
        // Kept files changed after the fix started aren't put back, and the
        // folder is left as the fix left it.
        v.go(State::Redoing).unwrap();
        v.write(PLAN, b"{\"shots\": 3}").unwrap();
        v.fail("The fix failed.").unwrap();
        for name in [MIX, PLAN, VIDEO] {
            let kept = tried.join(name);
            let was = fs::read(&kept).unwrap();
            fs::write(&kept, b"tampered").unwrap();
            let err = v.restore("The fix failed.").unwrap_err();
            assert!(
                err.0.contains("changed after the fix started"),
                "{name}: {err}"
            );
            assert_eq!(v.state(), State::Failed);
            assert_eq!(read(PLAN), b"{\"shots\": 3}", "{name}");
            assert_eq!(read(MIX), b"RIFF", "{name}");
            fs::write(&kept, was).unwrap();
        }
        v.restore("The fix failed.").unwrap();
        assert_eq!(read(PLAN), b"{\"shots\": 1}");
        fs::remove_dir_all(&dir).unwrap();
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
    fn a_passed_check_holds_only_for_the_mix_it_checked() {
        for name in [MIX, SOUND] {
            let dir = folder("stamp");
            let mut v = Video::create(&dir, b"{}").unwrap();
            v.go(State::Story).unwrap();
            v.write(STORY, b"{}").unwrap();
            v.go(State::Sound).unwrap();
            v.write(SOUND, b"{}").unwrap();
            v.write(MIX, b"RIFF").unwrap();
            check_mix(&mut v, true);
            v.write(name, b"RIFF, made again").unwrap();
            let err = v.go(State::Shots).unwrap_err();
            assert_eq!(
                err.0,
                "mix.wav or sound.json changed after the mix passed its checks. Check mix.wav again first."
            );
            assert!(Video::open(&dir).unwrap().go(State::Shots).is_err());
            check_mix(&mut v, true);
            v.go(State::Shots).unwrap();
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_mix_changed_behind_the_harness_stops_the_video_after_sound() {
        let dir = folder("behind");
        let mut v = to_shots(&dir);
        v.write(PLAN, b"{}").unwrap();
        v.go(State::Making).unwrap();
        v.new_try().unwrap();
        // The agent overwrites the mix with its file tools: same size, and
        // its old modified time put back.
        let mix = dir.join(MIX);
        let modified = fs::metadata(&mix).unwrap().modified().unwrap();
        fs::write(&mix, b"RIFX").unwrap();
        File::options()
            .write(true)
            .open(&mix)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let err = v.go(State::Checking).unwrap_err();
        assert!(err.0.contains("changed after the mix passed"), "{err}");
        // The checked mix, put back byte for byte, passes again.
        fs::write(&mix, b"RIFF").unwrap();
        v.go(State::Checking).unwrap();
        v.write(VERDICT, b"{}").unwrap();
        fs::write(&mix, b"RIFX").unwrap();
        assert!(v.go(State::Ready).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_takes_only_a_plain_name_in_the_folder() {
        let dir = folder("names");
        let mut v = to_shots(&dir);
        let outside = std::env::temp_dir().join("studio-harness-escape.json");
        let outside = outside.to_str().unwrap();
        for name in [
            "./mix.wav",
            "Mix.wav",
            "MIX.WAV",
            "Sound.JSON",
            "\u{17f}ound.json",
            "mix.wav.",
            outside,
            "../plan.json",
            "attempts/1/plan.json",
            "attempts\\1\\plan.json",
            "C:plan.json",
            "mix.wav:stream",
            "..",
            ".",
            "",
            "log.jsonl",
            "LOG.jsonl",
        ] {
            assert!(v.write(name, b"bad").is_err(), "{name:?} was written");
        }
        assert_eq!(fs::read(dir.join(MIX)).unwrap(), b"RIFF");
        assert!(!Path::new(outside).exists());
        v.write(PLAN, b"{}").unwrap();
        v.go(State::Making).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_refuses_windows_device_names() {
        let dir = folder("devices");
        let v = Video::create(&dir, b"{}").unwrap();
        for name in [
            "CON",
            "prn",
            "Aux.json",
            "nul.tar.gz",
            "com0",
            "LPT0.txt",
            "COM1",
            "com9.txt",
            "LPT1.wav",
            "lpt9",
        ] {
            let err = v.write(name, b"lost").unwrap_err();
            assert!(err.0.contains("device name on Windows"), "{name}: {err}");
        }
        for name in ["COM\u{b9}", "com\u{b2}.txt", "LPT\u{b3}"] {
            assert!(v.write(name, b"lost").is_err(), "{name:?} was written");
        }
        for name in ["console.json", "com10", "lpt", "null.txt", "a.con"] {
            v.write(name, b"kept").unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_mix_and_sound_map_are_written_only_in_the_sound_step() {
        let dir = folder("sound-only");
        let mut v = Video::create(&dir, b"{}").unwrap();
        v.go(State::Story).unwrap();
        let err = v.write(SOUND, b"{}").unwrap_err();
        assert_eq!(
            err.0,
            "sound.json is written only in the sound step, and the video is in story. Send the video back to the sound step to change it."
        );
        drop(v);
        let mut v = to_shots(&folder("sound-only-2"));
        assert!(v.write(MIX, b"RIFF").is_err());
        assert!(v.write(SOUND, b"{}").is_err());
        v.write(PLAN, b"{}").unwrap();
        v.go(State::Making).unwrap();
        assert!(v.write(MIX, b"RIFF").is_err());
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(v.dir()).unwrap();
    }

    #[test]
    fn a_try_left_by_a_crash_starts_empty() {
        let dir = folder("try");
        let mut v = to_shots(&dir);
        v.write(PLAN, b"{}").unwrap();
        v.go(State::Making).unwrap();
        // The process died after making attempts/1/ and before logging it.
        let left = dir.join(ATTEMPTS).join("1");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join("half.mp4"), b"cut sh").unwrap();
        assert_eq!(v.new_try().unwrap(), left);
        assert_eq!(fs::read_dir(&left).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opening_a_folder_with_no_video_says_so() {
        let dir = folder("none");
        let err = Video::open(&dir).unwrap_err();
        assert_eq!(
            err.0,
            format!(
                "No video in {}. Create one, or pick the right folder.",
                dir.display()
            )
        );
    }

    #[test]
    fn illegal_changes_are_refused_with_what_to_do() {
        let dir = folder("illegal");
        let mut v = Video::create(&dir, b"{}").unwrap();
        let err = v.go(State::Shots).unwrap_err();
        assert_eq!(
            err.0,
            "A video can't go from queued to shots. From queued it goes to story; fail() or cancel() stops it."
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
        v.usage(State::Sound, None, 12.5, Spent::default()).unwrap();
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

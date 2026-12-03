//! Measured checks, as code (DECEMBER.md B7): each one measures the mix or
//! the video through mockingbird's tools, or reads a file, and compares the
//! number with a limit. None asks a model what it thinks.
//!
//! The sound checks come first. They run on `mix.wav` before any frame is
//! drawn, and a mix passes only when every one of them passes
//! ([`Video::check_mix`](crate::video::Video::check_mix)). The
//! hit check needs the picture, so it runs with the picture checks.
//!
//! Measuring goes through [`Meter`]. [`Mockingbird`] is the real one: it runs
//! `mockingbird mcp` as a subprocess and calls `measure`, `audio_stats`,
//! `scenes` and `transcribe`, and runs ffmpeg for black and frozen frames.
//! Tests use a fake that answers synthetic measurements, so the checks build
//! and run on Linux and Windows with no Apple code and no mockingbird.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Every limit the checks use, in one place. Those marked provisional
/// aren't settled: measure them on real videos and record the result here.
/// The others come from a published target or from what a check means.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Integrated loudness to aim for, in LUFS: YouTube's and mockingbird's
    /// render target.
    pub lufs: f64,
    /// How far from `lufs` still counts as near, in LU. Provisional, measure
    /// on real videos.
    pub lufs_within: f64,
    /// The highest true peak, in dBTP: above it, a platform's encoder may
    /// clip. EBU R128's limit for delivery.
    pub true_peak: f64,
    /// How far under the voice the music must sit between phrases, in dB.
    /// Provisional, measure on real videos (mockingbird's playbook aims for
    /// 18 to 24).
    pub voice_over_music: f64,
    /// The most the loudness may change across a cut, in LU, comparing the
    /// 0.4 s before with the 0.4 s after. Provisional, measure on real videos.
    pub cut_jump: f64,
    /// The most the peak of the 0.1 s around a cut may rise over the peaks
    /// either side, in dB: more is a click. Provisional, measure on real
    /// videos.
    pub cut_click: f64,
    /// The least an effect must lift the loudness of the 0.4 s from its time
    /// over the 0.4 s before, in LU. Provisional, measure on real videos.
    pub effect_rise: f64,
    /// The loudest a planned silence may peak, in dBFS. Provisional, measure
    /// on real videos.
    pub silence_peak: f64,
    /// How many frames a hit may be from its picture's cut. Provisional,
    /// measure on real videos.
    pub hit_frames: f64,
    /// The quietest a video may be and still have sound, in LUFS.
    /// Provisional, measure on real videos.
    pub sound_floor: f64,
    /// The share of a kept stretch's words that must be heard in it, from 0
    /// to 1: speech recognition misses some. Provisional, measure on real
    /// videos.
    pub words_heard: f64,
    /// The longest black or frozen stretch allowed, in seconds. ffmpeg reports
    /// stretches of half a second and longer. Provisional, measure on real
    /// videos.
    pub blank_seconds: f64,
    /// The least a frame outside the notes may look like the same frame
    /// before a fix, as SSIM in percent: re-encoding moves it a little, a
    /// changed picture a lot. Provisional, measure on real videos.
    pub same_picture: f64,
    /// The most the loudness or true peak of a stretch outside the notes may
    /// move in a fix, in dB. Provisional, measure on real videos.
    pub same_sound: f64,
    /// The most a fix may change the video's length, in seconds: about
    /// three frames.
    pub same_seconds: f64,
}

pub const LIMITS: Limits = Limits {
    lufs: -14.0,
    lufs_within: 1.0,
    true_peak: -1.0,
    voice_over_music: 18.0,
    cut_jump: 6.0,
    cut_click: 6.0,
    effect_rise: 3.0,
    silence_peak: -50.0,
    hit_frames: 2.0,
    sound_floor: -50.0,
    words_heard: 0.8,
    blank_seconds: 0.0,
    same_picture: 98.0,
    same_sound: 0.5,
    same_seconds: 0.1,
};

/// One check's result: whether it passed, what was measured and the limit
/// it was held to. `detail` says where, such as the time of the worst cut.
/// `measured` is None when nothing could be measured, or nothing was planned.
/// Only this crate makes one, so a pass is always measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub(crate) name: String,
    pub(crate) passed: bool,
    pub(crate) measured: Option<f64>,
    pub(crate) limit: Option<f64>,
    pub(crate) detail: String,
}

impl Outcome {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn passed(&self) -> bool {
        self.passed
    }
    pub fn measured(&self) -> Option<f64> {
        self.measured
    }
    pub fn limit(&self) -> Option<f64> {
        self.limit
    }
    pub fn detail(&self) -> &str {
        &self.detail
    }

    fn new(name: &str, passed: bool, measured: f64, limit: f64, detail: String) -> Outcome {
        Outcome {
            name: name.into(),
            passed,
            measured: Some(measured),
            limit: Some(limit),
            detail,
        }
    }

    /// A check that couldn't measure fails, and says why.
    fn unmeasured(name: &str, why: String) -> Outcome {
        Outcome {
            name: name.into(),
            passed: false,
            measured: None,
            limit: None,
            detail: why,
        }
    }
}

/// The sound checks, by name: a mix passes only with each of them passed.
pub const SOUND_CHECKS: [&str; 6] = [
    "loudness",
    "clipping",
    "voice over music",
    "cuts",
    "effects",
    "silences",
];

/// What `audio_stats` measures of a file, or a stretch of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sound {
    /// Integrated loudness in LUFS; None when there's too little to measure.
    pub lufs: Option<f64>,
    pub true_peak: f64,
    pub sample_peak: f64,
    /// How far under the voice the sound between phrases sits, in dB:
    /// infinite with nothing between phrases, NaN with no pause between
    /// phrases to measure, None with no speech.
    pub under_voice: Option<f64>,
}

/// What `measure` gives of a finished video.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub seconds: f64,
    pub lufs: Option<f64>,
}

/// A word `transcribe` heard, with its times in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub from: f64,
    pub to: f64,
    pub text: String,
}

/// A black or frozen stretch, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Blank {
    pub black: bool,
    pub from: f64,
    pub seconds: f64,
}

/// Measures files. Every answer is a measurement; an error says why there's
/// none.
pub trait Meter {
    /// `audio_stats` of `path`, or of the stretch `from`..`to` in seconds.
    fn sound(&mut self, path: &Path, span: Option<(f64, f64)>) -> Result<Sound, String>;
    /// `measure` of a video.
    fn picture(&mut self, path: &Path) -> Result<Picture, String>;
    /// The times of the cuts `scenes` finds, in seconds.
    fn cuts(&mut self, path: &Path) -> Result<Vec<f64>, String>;
    /// Each word heard from `from` to `to` seconds, with its times.
    fn words(&mut self, path: &Path, from: f64, to: f64) -> Result<Vec<Word>, String>;
    /// The black and frozen stretches of a video.
    fn blanks(&mut self, path: &Path) -> Result<Vec<Blank>, String>;
    /// How alike the frames of `a` and `b` are from `from` to `to` seconds:
    /// the lowest SSIM of any frame, in percent.
    fn alike(&mut self, a: &Path, b: &Path, from: f64, to: f64) -> Result<f64, String> {
        let _ = (a, b, from, to);
        Err("this meter can't compare frames".into())
    }
}

/// What the sound map plans, as far as the checks need it: the times the
/// voice is cut, each effect's time and sound, the planned silences and the
/// hits a picture must land on, and whether music plays under the voice.
/// All in seconds of the mix.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Planned {
    #[serde(default)]
    pub music: bool,
    #[serde(default)]
    pub cuts: Vec<f64>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub silences: Vec<(f64, f64)>,
    #[serde(default)]
    pub hits: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub at: f64,
    pub sound: String,
}

/// The 0.4 s windows either side of a time: integrated loudness needs at
/// least 0.4 s.
const WINDOW: f64 = 0.4;

fn lufs_of(m: &mut dyn Meter, path: &Path, from: f64, to: f64) -> Result<f64, String> {
    m.sound(path, Some((from.max(0.0), to)))?
        .lufs
        .ok_or_else(|| format!("no loudness from {from:.2} to {to:.2} s"))
}

/// The worst of `items`: each a measurement, whether it passed, and where.
/// None passes: an empty plan has nothing to fail.
fn worst(
    name: &str,
    limit: f64,
    items: Vec<Result<(f64, bool, String), String>>,
    higher_is_worse: bool,
) -> Outcome {
    let mut out = Outcome {
        measured: None,
        ..Outcome::new(name, true, 0.0, limit, "nothing planned".into())
    };
    for item in items {
        let (measured, passed, at) = match item {
            Ok(i) => i,
            Err(why) => return Outcome::unmeasured(name, why),
        };
        let worse = out.measured.is_none_or(|was| {
            (!passed && out.passed)
                || (passed == out.passed
                    && if higher_is_worse {
                        measured > was
                    } else {
                        measured < was
                    })
        });
        if worse {
            out = Outcome::new(name, passed, measured, limit, at);
        }
    }
    out
}

fn loudness(name: &str, lufs: Option<f64>, l: &Limits) -> Outcome {
    match lufs {
        Some(v) => Outcome::new(
            name,
            (v - l.lufs).abs() <= l.lufs_within,
            v,
            l.lufs,
            format!("within {} LU", l.lufs_within),
        ),
        None => Outcome::unmeasured(name, "no loudness measured".into()),
    }
}

/// The sound checks of a mix, in [`SOUND_CHECKS`]'s order. One outcome each,
/// carrying the worst cut, effect or silence.
pub fn sound(m: &mut dyn Meter, mix: &Path, plan: &Planned, l: &Limits) -> Vec<Outcome> {
    let whole = match m.sound(mix, None) {
        Ok(s) => s,
        Err(why) => {
            return SOUND_CHECKS
                .iter()
                .map(|n| Outcome::unmeasured(n, why.clone()))
                .collect();
        }
    };
    let clipping = Outcome::new(
        "clipping",
        whole.true_peak <= l.true_peak && whole.sample_peak < 0.0,
        whole.true_peak,
        l.true_peak,
        format!("true peak in dBTP; sample peak {} dBFS", whole.sample_peak),
    );
    let voice = match whole.under_voice {
        // A voice-only mix: nothing sits between phrases to cover it.
        Some(d) if d.is_infinite() => Outcome {
            measured: None,
            ..Outcome::new(
                "voice over music",
                true,
                0.0,
                l.voice_over_music,
                "nothing between phrases".into(),
            )
        },
        // Nonstop talk: no pause to hear the music in.
        Some(d) if d.is_nan() => {
            if plan.music {
                Outcome::unmeasured(
                    "voice over music",
                    "no pause between phrases to hear the music in".into(),
                )
            } else {
                Outcome {
                    measured: None,
                    ..Outcome::new(
                        "voice over music",
                        true,
                        0.0,
                        l.voice_over_music,
                        "no music planned".into(),
                    )
                }
            }
        }
        Some(d) => Outcome::new(
            "voice over music",
            d >= l.voice_over_music,
            d,
            l.voice_over_music,
            "dB under the voice between phrases".into(),
        ),
        None => Outcome::unmeasured("voice over music", "no speech heard in the mix".into()),
    };
    let cuts = plan
        .cuts
        .iter()
        .map(|&t| {
            let before = lufs_of(m, mix, t - WINDOW, t)?;
            let after = lufs_of(m, mix, t, t + WINDOW)?;
            let peak = |m: &mut dyn Meter, a: f64, b: f64| {
                m.sound(mix, Some((a.max(0.0), b))).map(|s| s.sample_peak)
            };
            let around = peak(m, t - 0.05, t + 0.05)?;
            let either = peak(m, t - WINDOW, t - 0.05)?.max(peak(m, t + 0.05, t + WINDOW)?);
            let (jump, click) = ((after - before).abs(), around - either);
            // Measured as the jump; a click fails it all the same.
            let passed = jump <= l.cut_jump && click <= l.cut_click;
            Ok((
                jump,
                passed,
                format!("cut at {t:.2} s: click {click:.1} dB"),
            ))
        })
        .collect();
    let effects = plan
        .effects
        .iter()
        .map(|e| {
            let rise =
                lufs_of(m, mix, e.at, e.at + WINDOW)? - lufs_of(m, mix, e.at - WINDOW, e.at)?;
            let at = format!("{} at {:.2} s", e.sound, e.at);
            Ok((rise, rise >= l.effect_rise, at))
        })
        .collect();
    let silences = plan
        .silences
        .iter()
        .map(|&(from, to)| {
            let peak = m.sound(mix, Some((from, to)))?.sample_peak;
            let at = format!("{from:.2} to {to:.2} s");
            Ok((peak, peak <= l.silence_peak, at))
        })
        .collect();
    vec![
        loudness("loudness", whole.lufs, l),
        clipping,
        voice,
        worst("cuts", l.cut_jump, cuts, true),
        worst("effects", l.effect_rise, effects, false),
        worst("silences", l.silence_peak, silences, true),
    ]
}

/// Each hit against the nearest cut in the video, in frames at `fps`.
pub fn hits(m: &mut dyn Meter, video: &Path, plan: &Planned, fps: f64, l: &Limits) -> Outcome {
    let cuts = match m.cuts(video) {
        Ok(c) => c,
        Err(why) => return Outcome::unmeasured("hits", why),
    };
    let items = plan
        .hits
        .iter()
        .map(|&h| {
            let off = cuts
                .iter()
                .map(|c| (c - h).abs() * fps)
                .fold(f64::INFINITY, f64::min);
            Ok((off, off <= l.hit_frames, format!("hit at {h:.2} s")))
        })
        .collect();
    worst("hits", l.hit_frames, items, true)
}

/// A stretch of the recording the story keeps, and the words it says are
/// said in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub from: f64,
    pub to: f64,
    pub text: String,
}

/// Lowercase letters and digits only: what's compared between a story's
/// text and what was heard.
fn words_of(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Each kept stretch inside the recording, and its words said there: the
/// share of the story's words heard in it, the lowest of all stretches. A
/// made-up line fails it.
pub fn kept_words(m: &mut dyn Meter, recording: &Path, kept: &[Kept], l: &Limits) -> Outcome {
    let length = match m.picture(recording) {
        Ok(p) => p.seconds,
        Err(why) => return Outcome::unmeasured("kept words", why),
    };
    let items = kept
        .iter()
        .map(|k| {
            let at = format!("{:.2} to {:.2} s", k.from, k.to);
            if !(0.0 <= k.from && k.from < k.to && k.to <= length) {
                return Ok((
                    0.0,
                    false,
                    format!("{at} isn't within the recording's {length:.2} s"),
                ));
            }
            let heard: Vec<String> = m
                .words(recording, k.from, k.to)?
                .iter()
                .flat_map(|w| words_of(&w.text))
                .collect();
            let said = words_of(&k.text);
            // ponytail: each word looked for anywhere in the stretch, order
            // ignored; a word error rate (L9) is the stricter measure.
            let found = said.iter().filter(|w| heard.contains(w)).count();
            let share = found as f64 / said.len().max(1) as f64;
            Ok((share, share >= l.words_heard, at))
        })
        .collect();
    worst("kept words", l.words_heard, items, false)
}

/// What the video was asked to be.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub width: u32,
    pub height: u32,
    pub min_s: f64,
    pub max_s: f64,
}

/// Size, length, loudness, black or frozen frames and missing sound.
pub fn picture(m: &mut dyn Meter, video: &Path, asked: &Asked, l: &Limits) -> Vec<Outcome> {
    let p = match m.picture(video) {
        Ok(p) => p,
        Err(why) => {
            return ["size", "length", "video loudness"]
                .iter()
                .map(|n| Outcome::unmeasured(n, why.clone()))
                .collect();
        }
    };
    let size = Outcome::new(
        "size",
        (p.width, p.height) == (asked.width, asked.height),
        f64::from(p.width) * f64::from(p.height),
        f64::from(asked.width) * f64::from(asked.height),
        format!(
            "{}x{} against {}x{} asked",
            p.width, p.height, asked.width, asked.height
        ),
    );
    let length = Outcome::new(
        "length",
        (asked.min_s..=asked.max_s).contains(&p.seconds),
        p.seconds,
        asked.max_s,
        format!("asked {} to {} s", asked.min_s, asked.max_s),
    );
    let blanks = match m.blanks(video) {
        Ok(b) => {
            let longest = b.iter().max_by(|a, b| a.seconds.total_cmp(&b.seconds));
            let detail = longest.map_or("none".into(), |b| {
                let kind = if b.black { "black" } else { "frozen" };
                format!("{kind} from {:.2} s", b.from)
            });
            let s = longest.map_or(0.0, |b| b.seconds);
            Outcome::new(
                "blank frames",
                s <= l.blank_seconds,
                s,
                l.blank_seconds,
                detail,
            )
        }
        Err(why) => Outcome::unmeasured("blank frames", why),
    };
    let sound = match p.lufs {
        Some(v) => Outcome::new("sound", v > l.sound_floor, v, l.sound_floor, "LUFS".into()),
        None => Outcome::unmeasured("sound", "no sound".into()),
    };
    vec![
        size,
        length,
        loudness("video loudness", p.lufs, l),
        blanks,
        sound,
    ]
}

/// Text a template leaves when nothing replaced it.
const TEMPLATE: [&str; 7] = [
    "{{",
    "}}",
    "lorem ipsum",
    "your text here",
    "placeholder",
    "todo",
    "title goes here",
];

/// Leftover template text in `texts` (each a name and its text, such as an
/// attempt's caption and motion files): how many are found.
pub fn template_text(texts: &[(&str, &str)]) -> Outcome {
    let found: Vec<String> = texts
        .iter()
        .flat_map(|(name, text)| {
            let lower = text.to_lowercase();
            TEMPLATE
                .iter()
                .filter(move |t| lower.contains(*t))
                .map(move |t| format!("{t:?} in {name}"))
        })
        .collect();
    Outcome::new(
        "template text",
        found.is_empty(),
        found.len() as f64,
        0.0,
        found.join(", "),
    )
}

/// The numbers written in `text`: digits, with a decimal point or commas
/// inside, such as "1,200" or "2.5".
fn numbers(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let inside = (*c == '.' || *c == ',')
            && !cur.is_empty()
            && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if c.is_ascii_digit() || inside {
            cur.push(*c);
        } else if !cur.is_empty() {
            out.push(cur.replace(',', ""));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(cur.replace(',', ""));
    }
    out
}

/// Every number in the script is in the transcript or the brief: a number
/// found in neither was made up. Measured as how many weren't found.
// ponytail: digits only; "three" in the script against "3" said isn't matched.
pub fn script_numbers(script: &str, transcript: &str, brief: &str) -> Outcome {
    let known: Vec<String> = numbers(transcript)
        .into_iter()
        .chain(numbers(brief))
        .collect();
    let missing: Vec<String> = numbers(script)
        .into_iter()
        .filter(|n| !known.contains(n))
        .collect();
    Outcome::new(
        "script numbers",
        missing.is_empty(),
        missing.len() as f64,
        0.0,
        missing.join(", "),
    )
}

/// Whether `after` lasts as long as `before`, and each stretch of it looks
/// and sounds as it did: the frames by SSIM, the sound by its loudness and
/// true peak. A fix changes only the noted moments; these are the rest.
// ponytail: the sound is integrated over each whole stretch, so a short
// change inside a long one may not move it; measure per shot if real fixes
// slip through.
pub fn unchanged(
    m: &mut dyn Meter,
    before: &Path,
    after: &Path,
    stretches: &[(f64, f64)],
    l: &Limits,
) -> Vec<Outcome> {
    // A shorter after would compare its last frame, repeated, and pass.
    let mut out = vec![match (m.picture(before), m.picture(after)) {
        (Ok(a), Ok(b)) => {
            let moved = (a.seconds - b.seconds).abs();
            Outcome::new(
                "unchanged length",
                moved <= l.same_seconds,
                moved,
                l.same_seconds,
                format!("{:.2} s against {:.2} s before", b.seconds, a.seconds),
            )
        }
        (Err(e), _) | (_, Err(e)) => Outcome::unmeasured("unchanged length", e),
    }];
    for &(from, to) in stretches {
        let at = format!("from {from:.2} to {to:.2} s");
        out.push(match m.alike(before, after, from, to) {
            Ok(alike) => Outcome::new(
                "unchanged picture",
                alike >= l.same_picture,
                alike,
                l.same_picture,
                at.clone(),
            ),
            Err(e) => Outcome::unmeasured("unchanged picture", format!("{at}: {e}")),
        });
        let span = Some((from, to));
        out.push(match (m.sound(before, span), m.sound(after, span)) {
            (Ok(a), Ok(b)) => {
                let lufs = match (a.lufs, b.lufs) {
                    (Some(x), Some(y)) => (x - y).abs(),
                    (None, None) => 0.0,
                    _ => f64::INFINITY,
                };
                let moved = lufs.max((a.true_peak - b.true_peak).abs());
                Outcome::new(
                    "unchanged sound",
                    moved <= l.same_sound,
                    moved,
                    l.same_sound,
                    at,
                )
            }
            (Err(e), _) | (_, Err(e)) => {
                Outcome::unmeasured("unchanged sound", format!("{at}: {e}"))
            }
        });
    }
    out
}

/// mockingbird's tools over MCP, from `mockingbird mcp` on this machine,
/// and ffmpeg for black and frozen frames.
pub struct Mockingbird {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
    pub(crate) ffmpeg: PathBuf,
}

impl Mockingbird {
    /// Starts `program mcp` and greets it.
    pub fn start(program: &Path, ffmpeg: &Path) -> Result<Mockingbird, String> {
        let mut child = Command::new(program)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| missing(program, "mockingbird", e))?;
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let mut m = Mockingbird {
            child,
            input: input.expect("piped"),
            output: BufReader::new(output.expect("piped")),
            next: 0,
            ffmpeg: ffmpeg.into(),
        };
        m.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "studio-harness", "version": env!("CARGO_PKG_VERSION")}}),
        )?;
        m.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(m)
    }

    fn send(&mut self, v: &Value) -> Result<(), String> {
        writeln!(self.input, "{v}")
            .and_then(|()| self.input.flush())
            .map_err(|e| format!("mockingbird stopped: {e}"))
    }

    // ponytail: no read timeout; a hung mockingbird hangs the check until the
    // step's job time limit (B10) stops it. Add one here if checks run alone.
    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let mut line = String::new();
        loop {
            line.clear();
            let n = self
                .output
                .read_line(&mut line)
                .map_err(|e| format!("mockingbird stopped: {e}"))?;
            if n == 0 {
                return Err("mockingbird stopped without answering".into());
            }
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            // Notifications and log lines come between.
            if v["id"] != id {
                continue;
            }
            if let Some(e) = v.get("error") {
                return Err(format!("mockingbird refused {method}: {e}"));
            }
            return Ok(v["result"].clone());
        }
    }

    /// A tool's text answer.
    pub(crate) fn tool(&mut self, name: &str, args: Value) -> Result<String, String> {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}))?;
        let text = r["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        match r["isError"] == true {
            true => Err(format!("{name}: {text}")),
            false => Ok(text),
        }
    }
}

impl Drop for Mockingbird {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A plain sentence when a program can't be started.
fn missing(program: &Path, name: &str, e: std::io::Error) -> String {
    let at = program.display();
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            let how = match name {
                "ffmpeg" => " (brew install ffmpeg)",
                _ => "",
            };
            format!("{name} isn't installed at {at}. Install it{how}, then run the checks again.")
        }
        _ => format!("{name} at {at} didn't start: {e}. Fix that, then run the checks again."),
    }
}

fn path_arg(p: &Path) -> Value {
    json!(p.to_string_lossy())
}

impl Meter for Mockingbird {
    fn sound(&mut self, path: &Path, span: Option<(f64, f64)>) -> Result<Sound, String> {
        let mut args = json!({"path": path_arg(path)});
        if let Some((from, to)) = span {
            (args["from"], args["to"]) = (json!(from), json!(to));
        }
        parse_sound(&self.tool("audio_stats", args)?)
    }

    fn picture(&mut self, path: &Path) -> Result<Picture, String> {
        parse_picture(&self.tool("measure", json!({"path": path_arg(path)}))?)
    }

    fn cuts(&mut self, path: &Path) -> Result<Vec<f64>, String> {
        Ok(parse_cuts(
            &self.tool("scenes", json!({"path": path_arg(path)}))?,
        ))
    }

    fn words(&mut self, path: &Path, from: f64, to: f64) -> Result<Vec<Word>, String> {
        let args = json!({"path": path_arg(path), "from": from, "to": to, "words": true});
        // Its times are from the start of the file.
        Ok(parse_words(&self.tool("transcribe", args)?))
    }

    fn blanks(&mut self, path: &Path) -> Result<Vec<Blank>, String> {
        // file: so a name starting with a protocol or a dash stays a file.
        let mut input = std::ffi::OsString::from("file:");
        input.push(path);
        let out = Command::new(&self.ffmpeg)
            .args(["-hide_banner", "-nostats", "-i"])
            .arg(input)
            .args([
                "-vf",
                "blackdetect=d=0.5,freezedetect=d=0.5",
                "-an",
                "-f",
                "null",
                "-",
            ])
            .output()
            .map_err(|e| missing(&self.ffmpeg, "ffmpeg", e))?;
        if !out.status.success() {
            return Err(format!("ffmpeg couldn't read {}", path.display()));
        }
        Ok(parse_blanks(&String::from_utf8_lossy(&out.stderr)))
    }

    fn alike(&mut self, a: &Path, b: &Path, from: f64, to: f64) -> Result<f64, String> {
        let (from, length) = (from.to_string(), (to - from).to_string());
        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args(["-hide_banner", "-nostats", "-loglevel", "error"]);
        for p in [a, b] {
            let mut input = std::ffi::OsString::from("file:");
            input.push(p);
            cmd.args(["-ss", &from, "-t", &length, "-i"]).arg(input);
        }
        let out = cmd
            .args(["-lavfi", "[0:v][1:v]ssim=stats_file=-", "-f", "null", "-"])
            .output()
            .map_err(|e| missing(&self.ffmpeg, "ffmpeg", e))?;
        if !out.status.success() {
            return Err(format!(
                "ffmpeg couldn't compare {} with {}",
                a.display(),
                b.display()
            ));
        }
        parse_alike(&String::from_utf8_lossy(&out.stdout))
            .ok_or_else(|| format!("no frames from {from} s to compare"))
    }
}

/// The lowest `All:` of ffmpeg's per-frame SSIM lines, in percent.
fn parse_alike(text: &str) -> Option<f64> {
    text.lines()
        .filter_map(|l| after(l, "All:"))
        .map(|x| x * 100.0)
        .reduce(f64::min)
}

/// The number right after `key` in `text`, such as -19.5 after "loudness: ".
fn after(text: &str, key: &str) -> Option<f64> {
    let rest = &text[text.find(key)? + key.len()..];
    let n: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '.'))
        .collect();
    n.parse().ok()
}

/// "mm:ss.cc" or "h:mm:ss.cc" in seconds.
fn clock(t: &str) -> Option<f64> {
    t.split(':').try_fold(0.0, |acc, part| {
        Some(acc * 60.0 + part.parse::<f64>().ok()?)
    })
}

fn parse_sound(text: &str) -> Result<Sound, String> {
    let lufs = after(text, "loudness:");
    let true_peak = after(text, "true peak").ok_or_else(|| format!("no true peak in: {text}"))?;
    Ok(Sound {
        lufs,
        true_peak,
        sample_peak: after(text, "sample peak:").unwrap_or(true_peak),
        // With speech: "far under" means nothing sits between phrases; no
        // "between phrases" line means no pause to measure.
        under_voice: text.contains("% of it").then(|| {
            text.lines()
                .find(|l| l.starts_with("between phrases:"))
                .map_or(f64::NAN, |l| after(l, ",").unwrap_or(f64::INFINITY))
        }),
    })
}

fn parse_picture(text: &str) -> Result<Picture, String> {
    let size = text
        .lines()
        .find_map(|l| l.strip_prefix("size "))
        .and_then(|s| s.trim().split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .ok_or_else(|| format!("no size in: {text}"))?;
    Ok(Picture {
        width: size.0,
        height: size.1,
        seconds: after(text, "length").ok_or_else(|| format!("no length in: {text}"))?,
        lufs: after(text, "loudness"),
    })
}

/// "[00:02.00] 41.9" lines.
fn parse_cuts(text: &str) -> Vec<f64> {
    text.lines()
        .filter_map(|l| clock(l.strip_prefix('[')?.split_once(']')?.0))
        .collect()
}

/// "[00:00.02-00:00.21] Three" lines.
fn parse_words(text: &str) -> Vec<Word> {
    text.lines()
        .filter_map(|l| {
            let (times, word) = l.strip_prefix('[')?.split_once("] ")?;
            let (from, to) = times.split_once('-')?;
            Some(Word {
                from: clock(from)?,
                to: clock(to)?,
                text: word.trim().into(),
            })
        })
        .collect()
}

/// ffmpeg's blackdetect and freezedetect lines.
fn parse_blanks(text: &str) -> Vec<Blank> {
    let mut out = vec![];
    let mut frozen_from = None;
    for l in text.lines() {
        if let (Some(from), Some(seconds)) = (after(l, "black_start:"), after(l, "black_duration:"))
        {
            out.push(Blank {
                black: true,
                from,
                seconds,
            });
        }
        if let Some(from) = after(l, "freeze_start:") {
            frozen_from = Some(from);
        }
        if let Some(seconds) = after(l, "freeze_duration:") {
            out.push(Blank {
                black: false,
                from: frozen_from.take().unwrap_or(0.0),
                seconds,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers synthetic measurements: loudness by stretch, as a function
    /// of its start, and fixed answers for the rest.
    struct Fake {
        whole: Sound,
        /// (from, to, lufs, sample peak) of stretches; anything else is -20
        /// LUFS peaking at -10.
        spans: Vec<(f64, f64, f64, f64)>,
        picture: Picture,
        cuts: Vec<f64>,
        words: Vec<Word>,
        blanks: Vec<Blank>,
    }

    impl Default for Fake {
        fn default() -> Fake {
            Fake {
                whole: Sound {
                    lufs: Some(-14.2),
                    true_peak: -1.5,
                    sample_peak: -1.6,
                    under_voice: Some(21.0),
                },
                spans: vec![],
                picture: Picture {
                    width: 1920,
                    height: 1080,
                    seconds: 60.0,
                    lufs: Some(-14.0),
                },
                cuts: vec![],
                words: vec![],
                blanks: vec![],
            }
        }
    }

    impl Meter for Fake {
        fn sound(&mut self, _: &Path, span: Option<(f64, f64)>) -> Result<Sound, String> {
            let Some((from, to)) = span else {
                return Ok(self.whole.clone());
            };
            let (lufs, peak) = self
                .spans
                .iter()
                .find(|s| from >= s.0 - 1e-9 && to <= s.1 + 1e-9)
                .map_or((-20.0, -10.0), |s| (s.2, s.3));
            Ok(Sound {
                lufs: Some(lufs),
                true_peak: peak,
                sample_peak: peak,
                under_voice: None,
            })
        }
        fn picture(&mut self, _: &Path) -> Result<Picture, String> {
            Ok(self.picture.clone())
        }
        fn cuts(&mut self, _: &Path) -> Result<Vec<f64>, String> {
            Ok(self.cuts.clone())
        }
        fn words(&mut self, _: &Path, from: f64, to: f64) -> Result<Vec<Word>, String> {
            Ok(self
                .words
                .iter()
                .filter(|w| w.from >= from && w.to <= to)
                .cloned()
                .collect())
        }
        fn blanks(&mut self, _: &Path) -> Result<Vec<Blank>, String> {
            Ok(self.blanks.clone())
        }
    }

    fn by_name<'a>(all: &'a [Outcome], name: &str) -> &'a Outcome {
        all.iter().find(|o| o.name == name).unwrap()
    }

    const MIX: &str = "mix.wav";

    #[test]
    fn the_rest_is_unchanged_only_when_it_looks_and_sounds_the_same() {
        let lines = "n:1 Y:0.999 U:0.998 V:0.997 All:0.995000 (23.0)\nn:2 Y:0.9 U:0.9 V:0.9 All:0.971234 (15.4)\n";
        assert!((parse_alike(lines).unwrap() - 97.1234).abs() < 1e-9);
        assert_eq!(parse_alike(""), None);
        // The fake hears -20 LUFS everywhere but where a span says.
        let mut f = Fake {
            spans: vec![(5.0, 8.0, -12.0, -10.0)],
            ..Fake::default()
        };
        let all = unchanged(
            &mut f,
            Path::new("a.mp4"),
            Path::new("b.mp4"),
            &[(0.0, 5.0)],
            &LIMITS,
        );
        let names: Vec<&str> = all.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            ["unchanged length", "unchanged picture", "unchanged sound"]
        );
        assert!(all[0].passed, "{all:?}");
        // This fake can't compare frames, so the picture fails unmeasured.
        assert!(!all[1].passed && all[1].measured.is_none(), "{all:?}");
        assert!(all[2].passed && all[2].measured == Some(0.0), "{all:?}");
    }

    #[test]
    fn a_good_mix_passes_every_sound_check() {
        let plan = Planned {
            cuts: vec![10.0],
            effects: vec![Effect {
                at: 20.0,
                sound: "whoosh".into(),
            }],
            silences: vec![(30.0, 31.0)],
            hits: vec![],
            music: true,
        };
        let mut f = Fake {
            spans: vec![(20.0, 20.4, -15.0, -6.0), (30.0, 31.0, -70.0, -65.0)],
            ..Fake::default()
        };
        let all = sound(&mut f, Path::new(MIX), &plan, &LIMITS);
        let names: Vec<&str> = all.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, SOUND_CHECKS);
        assert!(all.iter().all(|o| o.passed), "{all:#?}");
        assert_eq!(by_name(&all, "effects").measured, Some(5.0));
    }

    #[test]
    fn each_sound_fault_fails_its_check_with_the_number_and_the_limit() {
        let plan = Planned {
            cuts: vec![5.0, 10.0],
            effects: vec![Effect {
                at: 20.0,
                sound: "impact".into(),
            }],
            silences: vec![(30.0, 31.0)],
            hits: vec![],
            music: true,
        };
        let mut f = Fake {
            whole: Sound {
                lufs: Some(-9.0),
                true_peak: 0.4,
                sample_peak: 0.0,
                under_voice: Some(9.0),
            },
            // A jump at 10 s, a click at 5 s, an effect that isn't heard and
            // music playing through a silence.
            spans: vec![
                (10.0, 10.4, -8.0, -5.0),
                (4.95, 5.05, -20.0, 0.0),
                (30.0, 31.0, -30.0, -20.0),
            ],
            ..Fake::default()
        };
        let all = sound(&mut f, Path::new(MIX), &plan, &LIMITS);
        assert!(all.iter().all(|o| !o.passed), "{all:#?}");
        let l = by_name(&all, "loudness");
        assert_eq!((l.measured, l.limit), (Some(-9.0), Some(-14.0)));
        assert_eq!(by_name(&all, "clipping").measured, Some(0.4));
        assert_eq!(by_name(&all, "voice over music").measured, Some(9.0));
        let cuts = by_name(&all, "cuts");
        assert_eq!(cuts.measured, Some(12.0));
        assert!(cuts.detail.contains("10.00 s"), "{cuts:?}");
        assert_eq!(by_name(&all, "effects").measured, Some(0.0));
        assert!(
            by_name(&all, "effects")
                .detail
                .contains("impact at 20.00 s")
        );
        assert_eq!(by_name(&all, "silences").measured, Some(-20.0));
        // A click alone fails the cuts.
        let plan = Planned {
            cuts: vec![5.0],
            ..Planned::default()
        };
        let cuts = &sound(&mut f, Path::new(MIX), &plan, &LIMITS)[3];
        assert!(
            !cuts.passed && cuts.detail.contains("click 10.0 dB"),
            "{cuts:?}"
        );
    }

    #[test]
    fn a_mix_that_cant_be_measured_fails_every_sound_check() {
        struct Broken;
        impl Meter for Broken {
            fn sound(&mut self, _: &Path, _: Option<(f64, f64)>) -> Result<Sound, String> {
                Err("mockingbird isn't installed".into())
            }
            fn picture(&mut self, _: &Path) -> Result<Picture, String> {
                Err("no".into())
            }
            fn cuts(&mut self, _: &Path) -> Result<Vec<f64>, String> {
                Err("no".into())
            }
            fn words(&mut self, _: &Path, _: f64, _: f64) -> Result<Vec<Word>, String> {
                Err("no".into())
            }
            fn blanks(&mut self, _: &Path) -> Result<Vec<Blank>, String> {
                Err("no".into())
            }
        }
        let all = sound(&mut Broken, Path::new(MIX), &Planned::default(), &LIMITS);
        assert_eq!(all.len(), SOUND_CHECKS.len());
        assert!(
            all.iter()
                .all(|o| !o.passed && o.detail.contains("isn't installed"))
        );
    }

    #[test]
    fn a_hit_off_its_cut_by_more_than_the_frames_fails() {
        let plan = Planned {
            hits: vec![2.0, 8.0],
            ..Planned::default()
        };
        let mut f = Fake {
            cuts: vec![2.03, 8.2],
            ..Fake::default()
        };
        let h = hits(&mut f, Path::new("v.mp4"), &plan, 30.0, &LIMITS);
        assert!(!h.passed);
        assert!((h.measured.unwrap() - 6.0).abs() < 1e-6, "{h:?}");
        assert!(h.detail.contains("8.00"));
        f.cuts = vec![2.03, 8.05];
        assert!(hits(&mut f, Path::new("v.mp4"), &plan, 30.0, &LIMITS).passed);
    }

    #[test]
    fn kept_words_must_be_said_there_and_inside_the_recording() {
        let w = |from: f64, text: &str| Word {
            from,
            to: from + 0.2,
            text: text.into(),
        };
        let mut f = Fake {
            words: vec![w(1.0, "Three"), w(1.3, "things"), w(1.6, "changed.")],
            ..Fake::default()
        };
        let k = |from: f64, to: f64, text: &str| Kept {
            from,
            to,
            text: text.into(),
        };
        let r = Path::new("recording.mov");
        let o = kept_words(&mut f, r, &[k(0.9, 2.0, "three things CHANGED")], &LIMITS);
        assert!(o.passed && o.measured == Some(1.0), "{o:?}");
        // A line the agent made up.
        let o = kept_words(
            &mut f,
            r,
            &[k(0.9, 2.0, "we shipped the new editor")],
            &LIMITS,
        );
        assert!(!o.passed && o.measured == Some(0.0), "{o:?}");
        // Past the recording's 60 s.
        let o = kept_words(&mut f, r, &[k(59.0, 61.0, "three")], &LIMITS);
        assert!(!o.passed && o.detail.contains("isn't within"), "{o:?}");
    }

    #[test]
    fn the_picture_checks_measure_size_length_blanks_and_sound() {
        let asked = Asked {
            width: 1920,
            height: 1080,
            min_s: 45.0,
            max_s: 75.0,
        };
        let v = Path::new("v.mp4");
        let all = picture(&mut Fake::default(), v, &asked, &LIMITS);
        assert!(all.iter().all(|o| o.passed), "{all:#?}");
        let mut f = Fake {
            picture: Picture {
                width: 1080,
                height: 1920,
                seconds: 90.0,
                lufs: None,
            },
            blanks: vec![Blank {
                black: false,
                from: 12.0,
                seconds: 1.5,
            }],
            ..Fake::default()
        };
        let all = picture(&mut f, v, &asked, &LIMITS);
        assert!(all.iter().all(|o| !o.passed), "{all:#?}");
        assert!(by_name(&all, "size").detail.starts_with("1080x1920"));
        assert_eq!(by_name(&all, "length").measured, Some(90.0));
        let b = by_name(&all, "blank frames");
        assert_eq!(
            (b.measured, b.detail.as_str()),
            (Some(1.5), "frozen from 12.00 s")
        );
    }

    #[test]
    fn template_text_and_made_up_numbers_are_found() {
        assert!(template_text(&[("captions.srt", "Three things changed")]).passed);
        let o = template_text(&[
            ("title.html", "<h1>{{TITLE}}</h1>"),
            ("c.srt", "Lorem ipsum"),
        ]);
        assert_eq!(o.measured, Some(3.0), "{o:?}");
        assert!(o.detail.contains("in title.html"));

        let brief = "Our launch: 1,200 users in 3 weeks";
        let said = "it takes 2.5 seconds now";
        assert!(script_numbers("2.5 s, 1200 users, 3 weeks.", said, brief).passed);
        let o = script_numbers("10x faster and 2.5 s", said, brief);
        assert_eq!(
            (o.passed, o.measured, o.detail.as_str()),
            (false, Some(1.0), "10")
        );
    }

    #[test]
    fn mockingbirds_answers_are_read() {
        let s = parse_sound(
            "/v.wav, 0:00.0 to 0:06.3\nloudness: -19.5 LUFS integrated, range 2.7 LU, true peak -2.5 dBTP\nsample peak: -2.6 dBFS\nnoise floor: -48.8 dBFS (the quietest tenth; under -60 is clean)\nspeech: 89% of it, at -19.6 dBFS\nbetween phrases: -55.1 dBFS, 35.5 dB under the voice (music under speech: aim for 18 to 24)\n",
        )
        .unwrap();
        assert_eq!(
            s,
            Sound {
                lufs: Some(-19.5),
                true_peak: -2.5,
                sample_peak: -2.6,
                under_voice: Some(35.5),
            }
        );
        let s = parse_sound("loudness: -16.0 LUFS integrated, range 3.1 LU, true peak -1.5 dBTP\nsample peak: -1.6 dBFS\nspeech: 92% of it, at -18.0 dBFS\nbetween phrases: -inf dBFS, far under the voice (music under speech: aim for 18 to 24)\n").unwrap();
        assert_eq!(s.under_voice, Some(f64::INFINITY));
        let mut voice_only = Fake {
            whole: s,
            ..Fake::default()
        };
        let v = &sound(
            &mut voice_only,
            Path::new(MIX),
            &Planned::default(),
            &LIMITS,
        )[2];
        assert!(v.passed && v.measured.is_none(), "{v:?}");
        assert_eq!(v.detail, "nothing between phrases");
        // Nonstop talk: no pause, so music under it can't be heard.
        let s = parse_sound("loudness: -14.0 LUFS integrated, range 2.0 LU, true peak -1.5 dBTP\nsample peak: -1.6 dBFS\nspeech: 100% of it, at -16.0 dBFS\n").unwrap();
        assert!(s.under_voice.unwrap().is_nan());
        let mut nonstop = Fake {
            whole: s,
            ..Fake::default()
        };
        let music = Planned {
            music: true,
            ..Planned::default()
        };
        let v = &sound(&mut nonstop, Path::new(MIX), &music, &LIMITS)[2];
        assert!(!v.passed && v.measured.is_none(), "{v:?}");
        let v = &sound(&mut nonstop, Path::new(MIX), &Planned::default(), &LIMITS)[2];
        assert!(v.passed, "{v:?}");
        let s = parse_sound("loudness: -32.2 LUFS integrated, range 0.0 LU, true peak -28.5 dBTP\nsample peak: -28.5 dBFS\nspeech: none\n").unwrap();
        assert_eq!(s.under_voice, None);
        assert!(parse_sound("no such file").is_err());

        let p = parse_picture("size 320x240\nlength 3.0s\nloudness -21.8 LUFS, true peak -17.7 dBTP\ncuts: call `scenes` on the same file").unwrap();
        assert_eq!(
            p,
            Picture {
                width: 320,
                height: 240,
                seconds: 3.0,
                lufs: Some(-21.8),
            }
        );
        assert_eq!(
            parse_cuts(
                "/v.mp4: 2 cuts from 00:00.00 to 01:03.00\n[00:02.00] 41.9\n[01:01.50] 12.0"
            ),
            [2.0, 61.5]
        );
        let w = parse_words(
            "/v.wav (00:00-00:03, 2 words)\n\n[00:00.02-00:00.21] Three\n[00:01.34-00:01.60] build.",
        );
        assert_eq!(w[1].text, "build.");
        assert!((w[1].from - 1.34).abs() < 1e-9);
        let b = parse_blanks(
            "[blackdetect @ 0x1] black_start:2 black_end:3 black_duration:1\n[freezedetect @ 0x2] lavfi.freezedetect.freeze_start: 4.5\n[freezedetect @ 0x2] lavfi.freezedetect.freeze_duration: 1.25\n[freezedetect @ 0x2] lavfi.freezedetect.freeze_end: 5.75",
        );
        assert_eq!(
            b,
            [
                Blank {
                    black: true,
                    from: 2.0,
                    seconds: 1.0
                },
                Blank {
                    black: false,
                    from: 4.5,
                    seconds: 1.25
                }
            ]
        );
    }

    /// The real meter on a synthetic video ffmpeg makes: two seconds of test
    /// pattern, one of black, and a tone. Needs mockingbird and ffmpeg.
    #[test]
    #[ignore]
    fn mockingbird_measures_a_synthetic_video() {
        let dir = std::env::temp_dir().join(format!("harness-checks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("v.mp4");
        let made = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=30:duration=2",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "color=black:size=320x240:rate=30:duration=1",
            ])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
            .args([
                "-filter_complex",
                "[0][1]concat=n=2:v=1:a=0[v]",
                "-map",
                "[v]",
                "-map",
                "2:a",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        let mut m = Mockingbird::start(Path::new("mockingbird"), Path::new("ffmpeg")).unwrap();
        let asked = Asked {
            width: 320,
            height: 240,
            min_s: 2.5,
            max_s: 3.5,
        };
        let all = picture(&mut m, &video, &asked, &LIMITS);
        eprintln!("{all:#?}");
        assert!(by_name(&all, "size").passed && by_name(&all, "length").passed);
        // The black second is found; the tone is too quiet for -14 LUFS.
        let b = by_name(&all, "blank frames");
        assert!(!b.passed && b.detail.contains("from 2.0"), "{b:?}");
        assert!(by_name(&all, "sound").passed);
        assert!(!by_name(&all, "video loudness").passed);
        let plan = Planned {
            hits: vec![2.0],
            ..Planned::default()
        };
        assert!(hits(&mut m, &video, &plan, 30.0, &LIMITS).passed);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! The sound maker: from `sound.json`, the mix (`mix.wav`) and the exact
//! times of what's in it (`times.json`), made with mockingbird's tools. No
//! agent: the map already says everything, so the mix is code.
//!
//! - Music: mockingbird's `music` tool, one bed for each stretch between
//!   the map's silences, so the music is cut over each silence. Its energy
//!   curve is cut to match.
//! - Voice: the recording's pieces on the main track of an `edit` project,
//!   in order, with silent clips for the lead-in, the breaths and the
//!   tail. `render` won't take a clip without a picture, so those come
//!   from a black, silent video ffmpeg makes. The render below is
//!   `sound: true`, so no picture is made from it (D12).
//! - Effects: mockingbird's own, at their times and volumes.
//! - The mix: `render` with `sound: true` (-14 LUFS), turned into a WAV by
//!   ffmpeg.
//!
//! Levels are the map's: the music's and each effect's volume. `duck` is
//! passed on, but mockingbird's follows the video's own speech, so the mix
//! is measured rather than trusted to it. Whether the mix passes is for the
//! measured checks alone.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::checks::{LIMITS, Meter, Mockingbird, Outcome, Planned};
use crate::sound::{Effect, SoundMap, Voice, name};
use crate::story::Brief;
use crate::video::{Error, MIX, Result, State, Video};

/// `times.json`: where mockingbird placed everything, in seconds of the mix.
pub const TIMES: &str = "times.json";
/// mockingbird's scratch for the mix: the project, the beds, the render.
pub const WORK: &str = "mix-work";
/// The progress logged once mockingbird has rendered the mix.
pub const MIX_RENDERED: &str = "mix rendered";

/// What the maker runs. The real one is mockingbird over MCP and ffmpeg;
/// tests use a fake.
pub trait Tools {
    /// One of mockingbird's tools, by name, and its text answer.
    fn tool(&mut self, name: &str, args: Value) -> std::result::Result<String, String>;
    /// ffmpeg with these arguments.
    fn ffmpeg(&mut self, args: &[String]) -> std::result::Result<(), String>;
}

/// The exact times of what's in the mix, as mockingbird placed it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Times {
    pub length: f64,
    /// Each voice piece: the recording's `from` and `to`, and where it
    /// starts in the mix.
    pub voice: Vec<Voice>,
    /// The music's stretches.
    pub music: Vec<(f64, f64)>,
    pub effects: Vec<Effect>,
    pub silences: Vec<(f64, f64)>,
    pub hits: Vec<f64>,
}

/// How far mockingbird's placing may be from the map's: its outline gives
/// hundredths.
const PLACED_WITHIN: f64 = 0.02;
/// mockingbird's `music` makes at least a second.
const SHORTEST_BED: f64 = 1.0;

impl Tools for Mockingbird {
    fn tool(&mut self, name: &str, args: Value) -> std::result::Result<String, String> {
        Mockingbird::tool(self, name, args)
    }

    fn ffmpeg(&mut self, args: &[String]) -> std::result::Result<(), String> {
        let out = std::process::Command::new(&self.ffmpeg)
            .args(args)
            .output()
            .map_err(|e| format!("can't run {}: {e}", self.ffmpeg.display()))?;
        match out.status.success() {
            true => Ok(()),
            false => Err(format!(
                "ffmpeg failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
        }
    }
}

/// Makes the mix of a video in the sound step from its `sound.json`, with
/// mockingbird's generators and effects from its plugin folder `plugin`,
/// then measures it with `meter`. `mix.wav` and `times.json` are written,
/// and the mix passes only if every measured sound check passes; the
/// numbers are logged either way. The video stays in the sound step. On an
/// error before the mix is written, nothing is written but `mix-work`.
pub fn make(
    tools: &mut dyn Tools,
    meter: &mut dyn Meter,
    plugin: &Path,
    video: &mut Video,
) -> Result<Times> {
    let state = video.state();
    if state != State::Sound {
        return Err(Error(format!(
            "The mix is made in the sound step: the video is in the {state} step."
        )));
    }
    let map = SoundMap::read(video)?;
    let brief = Brief::read(video)?;
    let failed = |why: String| {
        Error(format!(
            "The mix couldn't be made: {why}. Run the sound maker again."
        ))
    };
    let work = video.dir().join(WORK);
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| failed(format!("can't make {}: {e}", work.display())))?;
    let path = |p: &Path| p.to_string_lossy().into_owned();

    // A black, silent clip as long as the video, cut for each gap.
    let gap = work.join("gap.mov");
    tools.ffmpeg(&gap_args(map.length, &gap)).map_err(failed)?;

    let m = &map.music;
    let script = plugin
        .join("skills/music/generators")
        .join(format!("{}.js", name(&m.generator)));
    let mut audio = vec![];
    let mut music = vec![];
    for (i, (a, b)) in beds(m.start, m.stop, &map.silence).into_iter().enumerate() {
        let out = work.join(format!("music-{}.wav", i + 1));
        tools
            .tool(
                "music",
                json!({"script": path(&script), "duration": b - a, "tempo": m.tempo,
                    "key": m.key, "energy": energy(&m.energy, a, b), "out": path(&out)}),
            )
            .map_err(failed)?;
        video.progress(
            State::Sound,
            &format!("music from {a:.2} to {b:.2} s made"),
            None,
        )?;
        audio.push(
            json!({"op": "add", "type": "audio", "path": path(&out), "at": a,
            "volume": m.volume, "duck": m.duck}),
        );
        music.push((a, b));
    }
    for e in &map.effects {
        let wav = plugin
            .join("skills/motion-graphics/assets/sfx")
            .join(format!("{}.wav", name(&e.sound)));
        audio.push(
            json!({"op": "add", "type": "audio", "path": path(&wav), "at": e.at,
            "volume": e.volume}),
        );
    }

    // The voice in order, a gap clip wherever nothing is said.
    let mut ops = vec![];
    let mut spans = vec![];
    let clip = |ops: &mut Vec<Value>, source: &Path, from: f64, to: f64| {
        ops.push(
            json!({"op": "add", "type": "clip", "path": path(source), "from": from, "to": to}),
        );
    };
    let mut now = 0.0;
    for p in &map.voice {
        if p.at - now > PLACED_WITHIN {
            clip(&mut ops, &gap, 0.0, p.at - now);
            spans.push(None);
        }
        clip(&mut ops, &brief.recording, p.from, p.to);
        spans.push(Some(p));
        now = p.at + (p.to - p.from);
    }
    if map.length - now > PLACED_WITHIN {
        clip(&mut ops, &gap, 0.0, map.length - now);
        spans.push(None);
    }
    ops.extend(audio);

    let project = work.join("project.json");
    let outline = tools
        .tool("edit", json!({"project": path(&project), "ops": ops}))
        .map_err(failed)?;
    let placed = placed(&outline);
    let voice = placed_voice(&placed, &spans, &map).map_err(failed)?;
    let sounds: Vec<f64> = placed.iter().filter(|p| p.0 == 'a').map(|p| p.1).collect();
    let wanted: Vec<f64> = music
        .iter()
        .map(|m| m.0)
        .chain(map.effects.iter().map(|e| e.at))
        .collect();
    if sounds.len() != wanted.len()
        || sounds
            .iter()
            .zip(&wanted)
            .any(|(g, w)| (g - w).abs() > PLACED_WITHIN)
    {
        return Err(failed(format!(
            "mockingbird placed the music and effects at {sounds:?} s, and the map at {wanted:?} s"
        )));
    }

    let answer = tools
        .tool("render", json!({"project": path(&project), "sound": true}))
        .map_err(failed)?;
    let rendered = rendered(&answer, &work)
        .ok_or_else(|| failed(format!("mockingbird's render answered {answer:?}")))?;
    video.progress(State::Sound, MIX_RENDERED, None)?;
    let wav = work.join("mix.wav");
    tools
        .ffmpeg(&[
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-i".into(),
            path(&rendered),
            "-c:a".into(),
            "pcm_s16le".into(),
            path(&wav),
        ])
        .map_err(failed)?;
    // ponytail: the whole mix in memory for the crash-safe write, about
    // 11 MB a minute; stream it if mixes get long.
    let bytes = fs::read(&wav).map_err(|e| failed(format!("can't read {}: {e}", wav.display())))?;

    // Music dropped everywhere (each stretch under a second) isn't measured
    // against the voice.
    let planned = Planned {
        music: !music.is_empty(),
        ..map.planned()
    };
    let times = Times {
        length: map.length,
        voice,
        music,
        effects: map.effects.clone(),
        silences: map.silence.iter().map(|s| (s.from, s.to)).collect(),
        hits: map.hits.iter().map(|h| h.at).collect(),
    };
    let json = serde_json::to_vec_pretty(&times).expect("times always serialise");
    video.write(TIMES, &json)?;
    video.write(MIX, &bytes)?;

    let results = video.check_mix(meter, &planned, &LIMITS)?;
    let failed: Vec<String> = results.iter().filter(|o| !o.passed()).map(said).collect();
    if !failed.is_empty() {
        return Err(Error(format!(
            "The mix failed its sound checks: {}. Direct the sound again, or make the mix again.",
            failed.join("; ")
        )));
    }
    Ok(times)
}

/// The file mockingbird's `render` answered with, if it's one inside
/// `within`: its answer is the path, then the length in brackets.
pub(crate) fn rendered(answer: &str, within: &Path) -> Option<PathBuf> {
    answer
        .split(" (")
        .next()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.starts_with(within) && p.is_file())
}

/// A check's result in a sentence's words: its name, number, limit and
/// where.
pub(crate) fn said(o: &Outcome) -> String {
    let number = |v: Option<f64>| v.map_or("not measured".to_string(), |v| format!("{v:.1}"));
    format!(
        "{} {} against {} ({})",
        o.name(),
        number(o.measured()),
        number(o.limit()),
        o.detail()
    )
}

/// ffmpeg's arguments for a black, silent video `seconds` long.
fn gap_args(seconds: f64, out: &Path) -> Vec<String> {
    [
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=black:size=320x180:rate=30",
        "-f",
        "lavfi",
        "-i",
        "anullsrc=r=48000:cl=stereo",
        "-t",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([format!("{:.3}", seconds + 1.0)])
    .chain(
        [
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ]
        .iter()
        .map(|s| s.to_string()),
    )
    .chain([out.to_string_lossy().into_owned()])
    .collect()
}

/// The music's stretches: from `start` to `stop`, cut out over each
/// silence. One shorter than mockingbird makes is left silent.
fn beds(start: f64, stop: f64, silences: &[crate::sound::Silence]) -> Vec<(f64, f64)> {
    let mut cuts: Vec<(f64, f64)> = silences.iter().map(|s| (s.from, s.to)).collect();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = vec![];
    let mut from = start;
    for (a, b) in cuts {
        if a > from {
            out.push((from, a.min(stop)));
        }
        from = from.max(b);
    }
    if stop > from {
        out.push((from, stop));
    }
    out.retain(|(a, b)| b - a >= SHORTEST_BED);
    out
}

/// The energy curve from `a` to `b`, in seconds of that bed: the points
/// inside it, and the level at each end.
fn energy(curve: &[(f64, f64)], a: f64, b: f64) -> Vec<(f64, f64)> {
    let at = |t: f64| {
        let after = curve.iter().position(|p| p.0 >= t);
        match after {
            None => curve.last().map_or(0.0, |p| p.1),
            Some(0) => curve[0].1,
            Some(i) => {
                let (p, q) = (curve[i - 1], curve[i]);
                p.1 + (q.1 - p.1) * (t - p.0) / (q.0 - p.0)
            }
        }
    };
    let mut out = vec![(0.0, at(a))];
    out.extend(
        curve
            .iter()
            .filter(|p| a < p.0 && p.0 < b)
            .map(|p| (p.0 - a, p.1)),
    );
    out.push((b - a, at(b)));
    out
}

/// Each item in `edit`'s outline: 'c' for a clip with its start and end,
/// 'a' for a sound with its start, in seconds of the video.
fn placed(outline: &str) -> Vec<(char, f64, f64)> {
    let secs = |t: &str| -> Option<f64> {
        t.split(':').try_fold(0.0, |acc, part| {
            part.parse::<f64>().ok().map(|v| acc * 60.0 + v)
        })
    };
    outline
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let id = words.next()?;
            let kind = id.chars().next()?;
            if !matches!(kind, 'a' | 'c')
                || !id[1..].chars().all(|c| c.is_ascii_digit())
                || id.len() < 2
            {
                return None;
            }
            let when = words.next()?;
            match when.split_once('-') {
                Some((a, b)) => Some((kind, secs(a)?, secs(b)?)),
                None => secs(when).map(|a| (kind, a, a)),
            }
        })
        .collect()
}

/// The voice pieces as placed, checked against the map's.
fn placed_voice(
    placed: &[(char, f64, f64)],
    spans: &[Option<&Voice>],
    map: &SoundMap,
) -> std::result::Result<Vec<Voice>, String> {
    let clips: Vec<(f64, f64)> = placed
        .iter()
        .filter(|p| p.0 == 'c')
        .map(|p| (p.1, p.2))
        .collect();
    if clips.len() != spans.len() {
        return Err(format!(
            "mockingbird's project has {} clips, and the mix needs {}",
            clips.len(),
            spans.len()
        ));
    }
    if let Some(&(_, end)) = clips.last()
        && (end - map.length).abs() > PLACED_WITHIN
    {
        return Err(format!(
            "mockingbird's project lasts {end} s, and the map {} s",
            map.length
        ));
    }
    let mut out = vec![];
    for (&(start, _), span) in clips.iter().zip(spans) {
        if let Some(p) = span {
            if (start - p.at).abs() > PLACED_WITHIN {
                return Err(format!(
                    "mockingbird placed the words from {} s of the recording at {start} s, and the map at {} s",
                    p.from, p.at
                ));
            }
            out.push(Voice {
                at: start,
                ..(*p).clone()
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::checks::{Blank, Picture, Sound, Word};
    use crate::sound::tests::{at_sound, done, map};
    use crate::video::{Event, LOG, SOUND, STORY, read_log};

    /// A mix that measures clean: -14 LUFS (or `lufs`), the voice 20 dB
    /// over the music, 4 LU louder in the 0.4 s from each effect, and quiet
    /// in each silence. It measures only sound.
    struct Clean {
        lufs: f64,
        effects: Vec<f64>,
        silences: Vec<(f64, f64)>,
    }

    impl Clean {
        fn of(lufs: f64) -> Clean {
            let m: SoundMap = serde_json::from_value(map()).unwrap();
            Clean {
                lufs,
                effects: m.effects.iter().map(|e| e.at).collect(),
                silences: m.silence.iter().map(|s| (s.from, s.to)).collect(),
            }
        }
    }

    impl Meter for Clean {
        fn sound(
            &mut self,
            _: &Path,
            span: Option<(f64, f64)>,
        ) -> std::result::Result<Sound, String> {
            let Some((from, to)) = span else {
                return Ok(Sound {
                    lufs: Some(self.lufs),
                    true_peak: -2.0,
                    sample_peak: -2.5,
                    under_voice: Some(20.0),
                });
            };
            let quiet = self
                .silences
                .iter()
                .any(|&(a, b)| a <= from + 0.01 && to <= b + 0.01);
            let effect = self.effects.iter().any(|&e| (e - from).abs() < 0.01);
            Ok(Sound {
                lufs: Some(if effect { -10.0 } else { -14.0 }),
                true_peak: -2.0,
                sample_peak: if quiet { -80.0 } else { -3.0 },
                under_voice: Some(20.0),
            })
        }
        fn picture(&mut self, _: &Path) -> std::result::Result<Picture, String> {
            Err("no picture in a mix".into())
        }
        fn cuts(&mut self, _: &Path) -> std::result::Result<Vec<f64>, String> {
            Err("no picture in a mix".into())
        }
        fn words(&mut self, _: &Path, _: f64, _: f64) -> std::result::Result<Vec<Word>, String> {
            Err("not asked".into())
        }
        fn blanks(&mut self, _: &Path) -> std::result::Result<Vec<Blank>, String> {
            Err("no picture in a mix".into())
        }
    }

    /// The results of the last mix check in the video's log.
    fn last_mix_check(v: &Video) -> (bool, Vec<Outcome>) {
        let (entries, _) = read_log(&v.dir().join(LOG)).unwrap();
        entries
            .into_iter()
            .rev()
            .find_map(|e| match e.event {
                Event::Check {
                    what,
                    passed,
                    results,
                    ..
                } if what == MIX => Some((passed, results)),
                _ => None,
            })
            .expect("a mix check")
    }

    /// mockingbird and ffmpeg as far as the maker sees them: each writes
    /// the file it's asked for and answers as the real one does.
    #[derive(Default)]
    pub(crate) struct Fake {
        calls: Vec<(String, Value)>,
        /// Seconds added to where `edit` says the second clip starts.
        shift: f64,
        /// A tool that fails.
        pub(crate) fail: Option<&'static str>,
    }

    fn clock(t: f64) -> String {
        format!("{}:{:05.2}", (t / 60.0).floor(), t % 60.0)
    }

    impl Tools for Fake {
        fn tool(&mut self, name: &str, args: Value) -> std::result::Result<String, String> {
            self.calls.push((name.into(), args.clone()));
            if self.fail == Some(name) {
                return Err(format!("{name}: mockingbird isn't installed"));
            }
            match name {
                "music" => {
                    fs::write(args["out"].as_str().unwrap(), b"RIFF bed").unwrap();
                    Ok(format!("{} (48 kHz stereo, -14.0 LUFS)", args["out"]))
                }
                "edit" => {
                    let mut lines = vec![format!(
                        "{}: size of the first clip's source",
                        args["project"]
                    )];
                    let (mut now, mut c, mut a) = (0.0, 0, 0);
                    for op in args["ops"].as_array().unwrap() {
                        if op["type"] == "clip" {
                            c += 1;
                            let len = op["to"].as_f64().unwrap() - op["from"].as_f64().unwrap();
                            let start = now + if c == 2 { self.shift } else { 0.0 };
                            lines.push(format!(
                                "c{c}  {}-{}  x.mov 0-1",
                                clock(start),
                                clock(now + len)
                            ));
                            now += len;
                        } else {
                            a += 1;
                            lines.push(format!(
                                "a{a}  {}  audio x.wav volume 1",
                                clock(op["at"].as_f64().unwrap())
                            ));
                        }
                    }
                    Ok(lines.join("\n"))
                }
                "render" => {
                    let project = Path::new(args["project"].as_str().unwrap());
                    let out = project.with_file_name("project-sound-1.m4a");
                    fs::write(&out, b"m4a").unwrap();
                    Ok(format!("{} (00:23.00)", out.display()))
                }
                _ => Err(format!("no tool {name}")),
            }
        }

        fn ffmpeg(&mut self, args: &[String]) -> std::result::Result<(), String> {
            self.calls.push(("ffmpeg".into(), json!(args)));
            let out = args.last().unwrap();
            let body: &[u8] = if out.ends_with(".wav") {
                b"RIFF mix"
            } else {
                b"gap"
            };
            fs::write(out, body).unwrap();
            Ok(())
        }
    }

    /// A video in the sound step with the shared test map as its sound.json.
    fn mapped(test: &str) -> (Video, PathBuf) {
        let (v, recording) = at_sound(&format!("mix-{test}"), "");
        v.write(SOUND, map().to_string().as_bytes()).unwrap();
        (v, recording)
    }

    const PLUGIN: &str = "/opt/mockingbird/plugin";

    fn round(v: &Value) -> f64 {
        (v.as_f64().unwrap() * 100.0).round() / 100.0
    }

    #[test]
    fn a_mix_is_made_from_the_map_with_mockingbirds_tools() {
        let (mut v, recording) = mapped("ok");
        let mut fake = Fake::default();
        let times = make(&mut fake, &mut Clean::of(-14.0), Path::new(PLUGIN), &mut v).unwrap();
        assert_eq!(fs::read(v.dir().join(MIX)).unwrap(), b"RIFF mix");
        let written: Times =
            serde_json::from_slice(&fs::read(v.dir().join(TIMES)).unwrap()).unwrap();
        assert_eq!(written, times);
        assert_eq!(Video::open(v.dir()).unwrap().state(), State::Sound);
        // Passed on the measured checks, and only on them: the effect's
        // outcome was measured, not assumed.
        let (passed, results) = last_mix_check(&v);
        assert!(passed, "{results:?}");
        let effects = results.iter().find(|o| o.name() == "effects").unwrap();
        assert_eq!(effects.measured(), Some(4.0), "{effects:?}");
        assert!(effects.detail().contains("whoosh at 5.10 s"), "{effects:?}");
        v.go(State::Shots).unwrap();

        // The music is cut over the silence from 4.5 to 5 s: two beds, each
        // with its stretch of the energy curve.
        assert_eq!(times.music, [(0.0, 4.5), (5.0, 23.0)]);
        let beds: Vec<&Value> = fake
            .calls
            .iter()
            .filter(|c| c.0 == "music")
            .map(|c| &c.1)
            .collect();
        assert_eq!(beds.len(), 2);
        // Compared as a path, so Windows' separators match.
        assert!(
            Path::new(beds[0]["script"].as_str().unwrap())
                .ends_with("skills/music/generators/lofi.js")
        );
        assert_eq!(
            (beds[0]["tempo"].clone(), beds[0]["key"].clone()),
            (json!(84.0), json!("A minor"))
        );
        assert_eq!(round(&beds[0]["duration"]), 4.5);
        let curve = |b: &Value| -> Vec<(f64, f64)> {
            b["energy"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (round(&p[0]), round(&p[1])))
                .collect()
        };
        assert_eq!(curve(beds[0]), [(0.0, 0.2), (4.5, 0.56)]);
        assert_eq!(curve(beds[1]), [(0.0, 0.6), (15.0, 0.3), (18.0, 0.0)]);

        // The voice in order with a silent clip for each gap, then the beds
        // and the effect at the map's levels.
        let edit = &fake.calls.iter().find(|c| c.0 == "edit").unwrap().1;
        let ops = edit["ops"].as_array().unwrap();
        let rec = recording.to_string_lossy();
        let clips: Vec<(bool, f64, f64)> = ops
            .iter()
            .filter(|o| o["type"] == "clip")
            .map(|o| (o["path"] == *rec, round(&o["from"]), round(&o["to"])))
            .collect();
        assert_eq!(
            clips,
            [
                (false, 0.0, 0.5),
                (true, 30.0, 34.0),
                (false, 0.0, 0.6),
                (true, 2.0, 10.0),
                (false, 0.0, 0.3),
                (true, 10.0, 18.0),
                (false, 0.0, 1.6)
            ]
        );
        let sounds: Vec<&Value> = ops.iter().filter(|o| o["type"] == "audio").collect();
        assert_eq!(sounds.len(), 3);
        assert_eq!(
            (sounds[0]["volume"].clone(), sounds[0]["duck"].clone()),
            (json!(0.15), json!(true))
        );
        assert_eq!(sounds[1]["at"], json!(5.0));
        assert!(
            Path::new(sounds[2]["path"].as_str().unwrap())
                .ends_with("skills/motion-graphics/assets/sfx/whoosh.wav")
        );
        assert_eq!(
            (sounds[2]["at"].clone(), sounds[2]["volume"].clone()),
            (json!(5.1), json!(0.5))
        );
        let render = &fake.calls.iter().find(|c| c.0 == "render").unwrap().1;
        assert_eq!(render["sound"], true, "the sound alone: no picture");
        assert_eq!(
            times.voice.iter().map(|p| p.at).collect::<Vec<_>>(),
            [0.5, 5.1, 13.4]
        );
        done(v, recording);
    }

    #[test]
    fn mockingbird_misplacing_or_failing_writes_no_mix() {
        for (name, fake, why) in [
            (
                "shift",
                Fake {
                    shift: 0.5,
                    ..Fake::default()
                },
                "mockingbird placed the words from 30 s of the recording at 1 s, and the map at 0.5 s",
            ),
            (
                "render",
                Fake {
                    fail: Some("render"),
                    ..Fake::default()
                },
                "render: mockingbird isn't installed",
            ),
            (
                "music",
                Fake {
                    fail: Some("music"),
                    ..Fake::default()
                },
                "music: mockingbird isn't installed",
            ),
        ] {
            let (mut v, recording) = mapped(name);
            let mut fake = fake;
            let err =
                make(&mut fake, &mut Clean::of(-14.0), Path::new(PLUGIN), &mut v).unwrap_err();
            assert!(
                err.0.starts_with("The mix couldn't be made: "),
                "{name}: {err}"
            );
            assert!(err.0.contains(why), "{name}: {err}");
            assert!(!v.dir().join(MIX).exists(), "{name}");
            assert!(!v.dir().join(TIMES).exists(), "{name}");
            assert_eq!(v.state(), State::Sound);
            done(v, recording);
        }
    }

    #[test]
    fn a_mix_that_fails_a_check_stays_in_sound_with_its_numbers() {
        let (mut v, recording) = mapped("loud");
        let err = make(
            &mut Fake::default(),
            &mut Clean::of(-9.0),
            Path::new(PLUGIN),
            &mut v,
        )
        .unwrap_err();
        assert!(
            err.0
                .starts_with("The mix failed its sound checks: loudness -9.0 against -14.0"),
            "{err}"
        );
        assert!(v.dir().join(MIX).exists(), "kept, to listen to");
        let (passed, results) = last_mix_check(&v);
        assert!(!passed);
        let loudness = results.iter().find(|o| o.name() == "loudness").unwrap();
        assert_eq!(
            (loudness.measured(), loudness.limit()),
            (Some(-9.0), Some(-14.0))
        );
        assert_eq!(v.state(), State::Sound);
        assert!(v.go(State::Shots).is_err(), "no shot before the mix passes");
        done(v, recording);
    }

    #[test]
    fn the_mix_waits_for_the_sound_map() {
        let (mut v, recording) = at_sound("mix-unmapped", "");
        let err = make(
            &mut Fake::default(),
            &mut Clean::of(-14.0),
            Path::new(PLUGIN),
            &mut v,
        )
        .unwrap_err();
        assert!(err.0.contains("Direct the sound first"), "{err}");
        done(v, recording);

        let dir =
            std::env::temp_dir().join(format!("studio-harness-mix-story-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut early = Video::create(&dir, b"{}").unwrap();
        early.go(State::Story).unwrap();
        early.write(STORY, b"{}").unwrap();
        let err = make(
            &mut Fake::default(),
            &mut Clean::of(-14.0),
            Path::new(PLUGIN),
            &mut early,
        )
        .unwrap_err();
        assert!(err.0.contains("the video is in the story step"), "{err}");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The real thing: mockingbird and ffmpeg on synthetic speech from
    /// macOS's `say`. Needs both on the PATH, and MOCKINGBIRD_PLUGIN set to
    /// mockingbird's plugin folder. No footage, no network.
    #[test]
    #[ignore]
    fn mockingbird_makes_and_measures_a_synthetic_mix() {
        let plugin =
            PathBuf::from(std::env::var("MOCKINGBIRD_PLUGIN").expect("MOCKINGBIRD_PLUGIN"));
        let dir =
            std::env::temp_dir().join(format!("studio-harness-mix-real-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let input = dir.with_extension("in");
        fs::create_dir_all(&input).unwrap();
        let speech = input.join("speech.aiff");
        let said = std::process::Command::new("say")
            .arg("-o")
            .arg(&speech)
            .arg("The build broke on a Friday. The cache was stale, and nobody noticed.")
            .status()
            .unwrap();
        assert!(said.success());
        let recording = input.join("recording.mov");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=640x360:rate=30",
                "-i",
            ])
            .arg(&speech)
            .args([
                "-shortest",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&recording)
            .status()
            .unwrap();
        assert!(made.success());

        let brief = json!({"line": "Why the build broke.", "recording": recording,
            "length": {"min_s": 1, "max_s": 60}, "layout": "16:9"});
        let mut v = Video::create(&dir, brief.to_string().as_bytes()).unwrap();
        v.go(State::Story).unwrap();
        let story = json!({"title": "t", "beats": [{"name": "all", "purpose": "p",
            "words": [{"from": 0.0, "to": 4.0, "text": "the build broke on a friday"}]}]});
        v.write(STORY, story.to_string().as_bytes()).unwrap();
        v.go(State::Sound).unwrap();
        let sound = json!({
            "length": 6.5,
            "feeling": [{"beat": "all", "from": 0.0, "to": 6.5, "feel": "calm", "change": "none"}],
            "voice": [{"from": 0.0, "to": 1.0, "at": 1.5, "breath": 0.0},
                      {"from": 1.0, "to": 2.0, "at": 2.5, "breath": 0.5},
                      {"from": 2.0, "to": 4.0, "at": 4.0, "breath": 0.0}],
            "music": {"generator": "lofi", "tempo": 84.0, "key": "A minor", "volume": 0.05,
                "duck": true, "start": 0.0, "stop": 6.5, "energy": [[0.0, 0.3], [6.5, 0.5]]},
            "effects": [{"at": 0.6, "sound": "tick", "volume": 0.1, "why": "opens it"}],
            "silence": [{"from": 3.55, "to": 3.95, "why": "a breath"}],
        });
        v.write(SOUND, sound.to_string().as_bytes()).unwrap();

        let mut m = Mockingbird::start(Path::new("mockingbird"), Path::new("ffmpeg")).unwrap();
        let made = make_with(&mut m, &plugin, &mut v);
        let (passed, results) = last_mix_check(&v);
        for o in &results {
            eprintln!(
                "{} {} {:?} {:?} {}",
                o.name(),
                o.passed(),
                o.measured(),
                o.limit(),
                o.detail()
            );
        }
        let times: Times = serde_json::from_slice(&fs::read(dir.join(TIMES)).unwrap()).unwrap();
        assert_eq!(times.music, [(0.0, 3.55), (3.95, 6.5)]);
        assert!(fs::metadata(dir.join(MIX)).unwrap().len() > 100_000);
        // Every check was measured on the real mix.
        assert_eq!(results.len(), 6);
        assert!(
            results.iter().all(|o| o.measured().is_some()),
            "{results:?}"
        );
        assert_eq!(made.is_ok(), passed, "{made:?}");
        // Measured on this Mac: -14.1 LUFS, -1.9 dBTP, the voice 23.2 dB
        // over the music, a 1.5 LU join, the tick up 4.9 LU, the silence
        // at -90 dBFS. At volume 0.15 the music sat only 13.6 dB under.
        assert!(passed, "{results:?}");
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&input).unwrap();
    }

    /// `make` with one MCP session as both the tools and the meter.
    fn make_with(m: &mut Mockingbird, plugin: &Path, v: &mut Video) -> Result<Times> {
        // ponytail: one session can't be lent twice at once, so the meter
        // is a second session.
        let mut meter = Mockingbird::start(Path::new("mockingbird"), Path::new("ffmpeg")).unwrap();
        make(m, &mut meter, plugin, v)
    }

    #[test]
    fn beds_skip_silences_and_the_outline_is_read() {
        let s = |from: f64, to: f64| crate::sound::Silence {
            from,
            to,
            why: "x".into(),
        };
        assert_eq!(
            beds(0.0, 10.0, &[s(4.0, 5.0), s(0.0, 0.5)]),
            [(0.5, 4.0), (5.0, 10.0)]
        );
        // A stretch under a second is left silent.
        assert_eq!(beds(0.0, 10.0, &[s(1.5, 9.5)]), [(0.0, 1.5)]);
        assert_eq!(beds(2.0, 8.0, &[s(0.0, 9.0)]), []);
        let outline = "/x/project.json: size of the first clip's source, 1:03.00\nc1  0:00.00-1:02.50  rec.mov 0-62.5\nc2  1:02.50-1:03.00  gap.mov 0-0.5\na1  1:00.25  audio whoosh.wav volume 0.5";
        assert_eq!(
            placed(outline),
            [('c', 0.0, 62.5), ('c', 62.5, 63.0), ('a', 60.25, 60.25)]
        );
    }
}

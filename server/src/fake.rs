//! `fake-agent`: the fake AI (docs/CLOUD.md, "The fake AI"). Built only
//! with the `fake-ai` feature, for tests. It takes the flags the harness
//! gives the agent CLI, reads the prompt on stdin, works out the step from
//! Studio's own task at its start, calls mockingbird's real tools through
//! the MCP server it was given, and prints the CLI's stream of events.
//!
//! It always makes the same small video: the recording's words in two
//! beats, a lofi bed under them, a title page drawn in Chrome over the
//! lead-in, and the words as captions. No model, no network, no clock and
//! no randomness.
//!
//! It makes the picture in one run: `[make] at_once` must stay 1.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use studio_harness::checks::{Meter, Mockingbird, Word};
use studio_harness::mix::Tools;
use studio_harness::picture::{Plan, Shot};
use studio_harness::review::{Judged, Verdict};
use studio_harness::sound::{Feeling, Generator, Music, SoundMap, Taste, Voice};
use studio_harness::story::{Beat, Story, Words};
use studio_harness::video::{SOUND, STORY};
use studio_harness::{making, picture, review, sound, story};

/// Seconds of music before the voice, under the title page.
const LEAD: f64 = 1.5;
/// Seconds between the two beats: a pause the music is measured in.
const BREATH: f64 = 0.6;
/// Seconds of music after the voice.
const TAIL: f64 = 0.5;
/// Words on screen at once.
const PER_CUE: usize = 3;

/// Plays one step. Studio's flags are `args`.
pub fn main(args: &[&str]) -> ExitCode {
    let flag = |name: &str| {
        args.iter()
            .position(|a| *a == name)
            .and_then(|i| args.get(i + 1))
            .copied()
            .unwrap_or_default()
    };
    let tools: Vec<&str> = flag("--allowedTools")
        .split(',')
        .filter(|t| !t.is_empty())
        .collect();
    say(json!({"type": "system", "subtype": "init", "tools": tools,
        "mcp_servers": [{"name": "mockingbird", "status": "connected"}]}));
    let reply = play(flag("--mcp-config"));
    let (failed, text) = match &reply {
        Ok(t) => (false, t.as_str()),
        Err(e) => (true, e.as_str()),
    };
    say(
        json!({"type": "result", "subtype": "success", "is_error": failed, "result": text,
        "usage": {"input_tokens": 0, "output_tokens": 0}, "total_cost_usd": 0.0}),
    );
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn say(v: Value) {
    println!("{v}");
}

/// Logs a tool call as the CLI would, before it's made.
fn uses(name: &str, input: &Value) {
    say(json!({"type": "assistant", "message": {"content": [
        {"type": "tool_use", "name": name, "input": input}]}}));
}

/// The step's reply, from the prompt on stdin.
fn play(mcp: &str) -> Result<String, String> {
    let mut prompt = String::new();
    std::io::stdin()
        .read_to_string(&mut prompt)
        .map_err(|e| format!("couldn't read the prompt: {e}"))?;
    let data = prompt
        .split_once("<data>\n")
        .and_then(|(_, d)| d.rsplit_once("\n</data>"))
        .ok_or("the prompt has no data")?
        .0;
    let data: Value = serde_json::from_str(data).map_err(|e| format!("the data: {e}"))?;
    let field = |k: &str| data[k].as_str().ok_or(format!("the data has no {k}"));
    let start = || {
        let config: Value =
            serde_json::from_str(mcp).map_err(|e| format!("the MCP config: {e}"))?;
        let program = config["mcpServers"]["mockingbird"]["command"]
            .as_str()
            .ok_or("the MCP config names no mockingbird")?;
        Mockingbird::start(Path::new(program), Path::new("ffmpeg"))
    };
    let is = |task: &str| prompt.starts_with(task);
    let reply = if is(story::STEP.task) {
        let path = PathBuf::from(field("recording")?);
        let args = json!({"path": path, "from": 0.0, "to": 3600.0, "words": true});
        uses("mcp__mockingbird__transcribe", &args);
        let words = start()?.words(&path, 0.0, 3600.0)?;
        json!(tell(&words)?)
    } else if is(sound::STEP.task) {
        json!(direct(&parse::<Story>(field("story")?)?))
    } else if is(picture::STEP.task) {
        json!(shots(&parse::<SoundMap>(field("sound")?)?))
    } else if is(making::STEP.task) {
        // Checked before mockingbird starts or any tool runs.
        if data.get("part").is_some() {
            return Err("the fake AI makes the picture in one run: set [make] at_once = 1".into());
        }
        make(&mut start()?, &data)?
    } else if is(review::STEP.task) {
        json!(judge(&parse::<Vec<Shot>>(field("shots")?)?))
    } else {
        return Err("the fake AI doesn't know this step".into());
    };
    Ok(reply.to_string())
}

fn parse<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, String> {
    serde_json::from_str(s).map_err(|e| e.to_string())
}

/// The story: the words in two beats, cut at the sentence end nearest the
/// middle.
fn tell(words: &[Word]) -> Result<Story, String> {
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return Err("the recording has no words".into());
    };
    let middle = (first.from + last.to) / 2.0;
    let k = (0..words.len() - 1)
        .filter(|&i| words[i].text.ends_with('.'))
        .min_by(|&a, &b| {
            (words[a].to - middle)
                .abs()
                .total_cmp(&(words[b].to - middle).abs())
        })
        .ok_or("the recording needs two sentences")?;
    let cut = (words[k].to + words[k + 1].from) / 2.0;
    let text = |w: &[Word]| {
        w.iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let beat = |name: &str, purpose: &str, from: f64, to: f64, w: &[Word]| Beat {
        name: name.into(),
        purpose: purpose.into(),
        words: vec![Words {
            from,
            to,
            text: text(w),
        }],
    };
    Ok(Story {
        title: "A generated recording".into(),
        beats: vec![
            beat(
                "opening",
                "says what the video is",
                first.from,
                cut,
                &words[..=k],
            ),
            beat("rest", "says the rest", cut, last.to, &words[k + 1..]),
        ],
        decisions: vec![],
    })
}

/// The sound map: the words after a lead-in, a breath between beats, a
/// quiet lofi bed under all of it.
fn direct(story: &Story) -> SoundMap {
    let mut voice: Vec<Voice> = vec![];
    let mut feeling = vec![];
    let mut at = LEAD;
    for b in &story.beats {
        let from = if feeling.is_empty() { 0.0 } else { at };
        for w in &b.words {
            voice.push(Voice {
                from: w.from,
                to: w.to,
                at,
                breath: 0.0,
            });
            at += w.to - w.from;
        }
        if let Some(v) = voice.last_mut() {
            v.breath = BREATH;
        }
        at += BREATH;
        feeling.push(Feeling {
            beat: b.name.clone(),
            from,
            to: at,
            feel: "plain".into(),
            change: "stays even".into(),
        });
    }
    // The last breath is the tail.
    if let Some(v) = voice.last_mut() {
        v.breath = 0.0;
    }
    let length = at - BREATH + TAIL;
    if let Some(f) = feeling.last_mut() {
        f.to = length;
    }
    SoundMap {
        length,
        feeling,
        voice,
        music: Music {
            generator: Generator::Lofi,
            tempo: 84.0,
            key: "A minor".into(),
            // Measured on a real mix: 0.05 sits 23 dB under the voice.
            volume: 0.05,
            duck: true,
            start: 0.0,
            stop: length,
            energy: vec![(0.0, 0.3), (length, 0.5)],
        },
        effects: vec![],
        silence: vec![],
        hits: vec![],
        decisions: vec![],
        taste: Taste::Unverified,
    }
}

/// The shots: the title page over the lead-in, then the recording.
fn shots(map: &SoundMap) -> Plan {
    let lead = map.voice.first().map_or(0.0, |v| v.at);
    let mut shots = vec![];
    if lead > 0.0 {
        shots.push(Shot {
            from: 0.0,
            to: lead,
            picture: "the title page".into(),
            done_when: "the title is on screen".into(),
            lands_on: map.music.start,
        });
    }
    shots.push(Shot {
        from: lead,
        to: map.length,
        picture: "the recording with its words as captions".into(),
        done_when: "the captions follow the voice".into(),
        lands_on: lead,
    });
    Plan {
        shots,
        decisions: vec![],
    }
}

/// The verdict: every shot passes. The fake AI watches nothing, and says so.
fn judge(shots: &[Shot]) -> Verdict {
    Verdict {
        shots: shots
            .iter()
            .map(|s| Judged {
                from: s.from,
                to: s.to,
                passed: true,
                reason: format!("the fake AI made {} and passes it unwatched", s.picture),
                at: (s.from + s.to) / 2.0,
                sound: false,
            })
            .collect(),
    }
}

/// The picture: the title page drawn by `motion`, laid over the recording,
/// which plays as long as the mix, and the words as captions.
fn make(m: &mut Mockingbird, data: &Value) -> Result<Value, String> {
    let field = |k: &str| data[k].as_str().ok_or(format!("the data has no {k}"));
    let read = |name: &str| {
        uses("Read", &json!({"file_path": name}));
        fs::read_to_string(name).map_err(|e| format!("couldn't read {name}: {e}"))
    };
    let story: Story = parse(&read(STORY)?)?;
    let map: SoundMap = parse(&read(SOUND)?)?;
    let project = PathBuf::from(field("project")?);
    let dir = project.parent().ok_or("the project has no folder")?;
    let (w, h) = studio_harness::make::size(field("layout")?)?;
    let size = format!("{w}x{h}");
    let lead = map.voice.first().map_or(0.0, |v| v.at);

    let mut ops = vec![json!({"op": "set", "size": size})];
    let (Some(first), Some(last)) = (map.voice.first(), map.voice.last()) else {
        return Err("the sound map has no voice".into());
    };
    // The picture lasts as long as the mix; its own sound is dropped.
    let speed = (last.to - first.from) / map.length;
    ops.push(
        json!({"op": "add", "type": "clip", "path": field("recording")?,
        "from": first.from, "to": last.to, "speed": speed}),
    );
    if lead > 0.0 {
        let page = dir.join("title.html");
        let html = title(field("line")?, lead);
        uses("Write", &json!({"file_path": page, "content": html}));
        fs::write(&page, &html).map_err(|e| format!("couldn't write the title page: {e}"))?;
        let out = dir.join("title.mp4");
        let args = json!({"script": page, "size": size, "duration": lead, "out": out});
        uses("mcp__mockingbird__motion", &args);
        Tools::tool(m, "motion", args)?;
        ops.push(json!({"op": "add", "type": "insert", "path": out, "from": 0.0, "to": lead}));
    }
    let said = story.beats.iter().flat_map(|b| &b.words);
    for (v, w) in map.voice.iter().zip(said) {
        for (text, from, to) in cues(&w.text, v.at, v.at + v.to - v.from) {
            ops.push(json!({"op": "add", "type": "text", "text": text, "from": from, "to": to}));
        }
    }
    let args = json!({"project": project, "ops": ops});
    uses("mcp__mockingbird__edit", &args);
    Tools::tool(m, "edit", args)?;
    Ok(json!(format!("Built {}.", project.display())))
}

/// The words between `from` and `to` in cues of a few words, each as long
/// as its share of the letters.
fn cues(text: &str, from: f64, to: f64) -> Vec<(String, f64, f64)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let letters = words.iter().map(|w| w.len()).sum::<usize>().max(1) as f64;
    let mut at = from;
    words
        .chunks(PER_CUE)
        .map(|c| {
            let start = at;
            at += (to - from) * c.iter().map(|w| w.len()).sum::<usize>() as f64 / letters;
            (c.join(" "), start, at)
        })
        .collect()
}

/// The title page: the line on a coloured ground, moving all through.
fn title(line: &str, seconds: f64) -> String {
    let line = line
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html>\n<html><head><style>\n\
         html, body {{ margin: 0; width: 100%; height: 100%; background: #2a6f97; overflow: hidden; }}\n\
         h1 {{ position: absolute; top: 40%; left: 5%; right: 5%; margin: 0; text-align: center;\n\
           color: #fff; font: bold 6vw sans-serif; animation: rise {seconds}s linear both; }}\n\
         @keyframes rise {{ from {{ transform: translateY(10%); letter-spacing: 0; }}\n\
           to {{ transform: translateY(-10%); letter-spacing: 0.08em; }} }}\n\
         </style></head><body><h1>{line}</h1></body></html>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_harness::story::{Brief, Length};

    fn word(from: f64, to: f64, text: &str) -> Word {
        Word {
            from,
            to,
            text: text.into(),
        }
    }

    /// Each step's answer passes the harness's own check of it.
    #[test]
    fn every_answer_passes_the_harness_checks() {
        let words = [
            word(0.0, 0.4, "One"),
            word(0.4, 1.0, "sentence."),
            word(1.1, 1.5, "And"),
            word(1.5, 2.2, "another."),
            word(2.2, 2.6, "Then"),
            word(2.6, 3.0, "more."),
        ];
        let brief = Brief {
            line: "a test".into(),
            recording: "/in/recording.mov".into(),
            length: Length {
                min_s: 1.0,
                max_s: 60.0,
            },
            layout: "16:9".into(),
            brand: None,
            rejected: vec![],
        };
        let story = tell(&words).unwrap();
        story.check(&brief).unwrap();
        assert_eq!(story.beats[0].words[0].text, "One sentence.");
        // Cut in the gap after the sentence ending nearest the middle.
        assert_eq!(story.beats[0].words[0].to, 1.05);
        let map = direct(&story);
        map.check(&story, &brief).unwrap();
        assert!((map.length - (LEAD + 3.0 + BREATH + TAIL)).abs() < 1e-9);
        let plan = shots(&map);
        plan.check(&map).unwrap();
        assert_eq!(plan.shots.len(), 2);
        judge(&plan.shots).check(&plan).unwrap();
        // One sentence can't be cut in two beats.
        assert!(tell(&words[..2]).is_err());
        let c = cues("aa bb cc dddd", 1.0, 2.0);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].1, c[1].2), (1.0, 2.0));
        assert!(title("a <b> & c", 1.5).contains("a &lt;b&gt; &amp; c"));
    }
}

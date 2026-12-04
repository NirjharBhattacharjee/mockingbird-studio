//! `run-job` with the fake AI and real mockingbird on a recording made here
//! with a speech synthesiser: no footage, no account, no network.
//!
//! Needs mockingbird, ffmpeg and ffprobe on the PATH, MOCKINGBIRD_PLUGIN set
//! to mockingbird's plugin folder, and `say` (macOS) or `espeak-ng`. Run
//! with `cargo test -p studio-server --features fake-ai -- --ignored`. With
//! STUDIO_KEEP_VIDEO set, the video is copied there.

#![cfg(feature = "fake-ai")]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use studio_harness::making::LookSetting;
use studio_harness::video::{State, Video};

const SENTENCE: &str = "This is a short test of the cloud worker. It makes one small video \
    from a generated recording. The voice you hear was made by a speech synthesiser. A fake \
    agent plans the story, the sound and the shots. Then mockingbird renders the picture and \
    the mix. If you can hear this, the video was made.";

/// About 20 seconds of speech over ffmpeg's test pattern, at `out`.
fn record(out: &Path) {
    let speech = out.with_file_name("speech.wav");
    let said = if cfg!(target_os = "macos") {
        Command::new("say")
            .args(["--file-format=WAVE", "--data-format=LEI16@22050", "-o"])
            .arg(&speech)
            .arg(SENTENCE)
            .status()
    } else {
        Command::new("espeak-ng")
            .arg("-w")
            .arg(&speech)
            .arg(SENTENCE)
            .status()
    };
    assert!(said.unwrap().success(), "no speech synthesiser");
    let made = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc=size=640x360:rate=30", "-i"])
        .arg(&speech)
        .args(["-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac"])
        .arg(out)
        .status()
        .unwrap();
    assert!(made.success());
    fs::remove_file(speech).unwrap();
}

#[test]
#[ignore]
fn the_fake_ai_makes_a_generated_recordings_video() {
    let plugin = std::env::var("MOCKINGBIRD_PLUGIN").expect("MOCKINGBIRD_PLUGIN");
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let job = root.join("job");
    fs::create_dir_all(job.join("own")).unwrap();
    fs::create_dir_all(job.join("in")).unwrap();
    let recording = job.join("in").join("recording.mov");
    record(&recording);
    let brief = serde_json::json!({"line": "A short test of the cloud worker",
        "recording": recording, "length": {"min_s": 10.0, "max_s": 40.0}, "layout": "16:9"});
    fs::write(job.join("own/brief.json"), brief.to_string()).unwrap();
    LookSetting::save(&job.join("own/look.json"), true).unwrap();
    let server = env!("CARGO_BIN_EXE_mockingbird-studio-server");
    let conf = format!(
        "[make]\nagent = [{server:?}, \"fake-agent\"]\nplugin = {plugin:?}\nminutes = 10\n"
    );
    fs::write(root.join("server.toml"), conf).unwrap();

    let started = Instant::now();
    let out = Command::new(server)
        .arg("run-job")
        .arg(&job)
        .arg("--config")
        .arg(root.join("server.toml"))
        .output()
        .unwrap();
    let took = started.elapsed();
    let (said, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    eprintln!("run-job took {:.1} s\n{said}{err}", took.as_secs_f64());
    let video = Video::open(&job.join("video")).unwrap();
    // The measured checks' numbers, or the whole log when it failed.
    let log = fs::read_to_string(job.join("video/log.jsonl")).unwrap_or_default();
    for line in log.lines() {
        if !out.status.success() || line.contains("\"results\"") {
            eprintln!("{line}");
        }
    }
    assert!(out.status.success());
    assert_eq!(video.state(), State::Ready);

    let made = said
        .trim()
        .strip_prefix("Made ")
        .unwrap()
        .trim_end_matches('.');
    // CI uploads it (cloud.yml); the temporary folder goes with the test.
    if let Ok(keep) = std::env::var("STUDIO_KEEP_VIDEO") {
        fs::copy(made, keep).unwrap();
    }
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-of", "json", "-show_entries"])
        .args(["stream=codec_type,width,height:format=duration", made])
        .output()
        .unwrap();
    let probe: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    eprintln!("{probe}");
    let streams = probe["streams"].as_array().unwrap();
    let of = |kind: &str| {
        streams
            .iter()
            .filter(|s| s["codec_type"] == kind)
            .collect::<Vec<_>>()
    };
    let (pictures, sounds) = (of("video"), of("audio"));
    assert_eq!((pictures.len(), sounds.len()), (1, 1));
    assert_eq!(
        (
            pictures[0]["width"].as_u64(),
            pictures[0]["height"].as_u64()
        ),
        (Some(1920), Some(1080))
    );
    let seconds: f64 = probe["format"]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((10.0..=40.0).contains(&seconds), "{seconds} s");
}

#[test]
fn a_part_of_the_picture_is_refused_before_any_tool_runs() {
    use std::io::Write;
    use std::process::Stdio;
    let prompt = studio_harness::agent::prompt(
        studio_harness::making::STEP.task,
        &[("part", "1 of 2"), ("project", "/nowhere/project.json")],
    );
    // A mockingbird that doesn't exist: starting it would fail differently.
    let mut run = Command::new(env!("CARGO_BIN_EXE_mockingbird-studio-server"))
        .args(["fake-agent", "--mcp-config"])
        .arg(r#"{"mcpServers": {"mockingbird": {"command": "/nowhere/mockingbird"}}}"#)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    run.stdin
        .take()
        .unwrap()
        .write_all(prompt.as_bytes())
        .unwrap();
    let out = run.wait_with_output().unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stdout);
    let result: serde_json::Value = serde_json::from_str(said.lines().last().unwrap()).unwrap();
    assert_eq!(result["is_error"], true);
    assert_eq!(
        result["result"],
        "the fake AI makes the picture in one run: set [make] at_once = 1"
    );
    assert!(!said.contains("tool_use"), "{said}");
}

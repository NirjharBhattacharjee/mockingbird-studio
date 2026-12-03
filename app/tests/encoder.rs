//! The encoder process, driven through its files. It runs with no capture
//! and no encoder (`MOCKINGBIRD_STUDIO_CAPTURE=none`, debug builds only), so
//! these need no permission and no GPU.

mod common;
#[path = "common/google.rs"]
mod google;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{BIN, Client};
use serde_json::{Value, json};

const NONE: (&str, &str) = ("MOCKINGBIRD_STUDIO_CAPTURE", "none");

/// Kills a test's encoder however the test ends, so a failure leaves
/// nothing running.
struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        // Only while the lock is held, so the pid is still the encoder's.
        if !lock_free(&self.0)
            && let Ok(pid) = fs::read_to_string(self.0.join("encoder/lock"))
        {
            let _ = Command::new("kill")
                .args(["-9", pid.trim()])
                .stderr(Stdio::null())
                .status();
            // Not `wait_for`: a panic in here would abort the other tests.
            let began = Instant::now();
            while !lock_free(&self.0) && began.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(50));
            }
            if !lock_free(&self.0) {
                eprintln!("the encoder (pid {}) outlived kill -9", pid.trim());
            }
        }
    }
}

fn home(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("encoder-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("config.toml"),
        "[tool.nap]\ncommand = [\"/bin/sh\", \"-c\", \"sleep {secs}\"]\n",
    )
    .unwrap();
    root
}

fn run(home: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .envs([NONE].iter().chain(env).copied())
        .output()
        .unwrap()
}

fn cli(home: &Path, args: &[&str]) -> Result<Value, String> {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run(home, &args, &[]);
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn status(home: &Path) -> Value {
    cli(home, &["preview"]).unwrap()
}

fn wait_for(what: &str, secs: u64, mut ready: impl FnMut() -> bool) -> Duration {
    let began = Instant::now();
    while !ready() {
        assert!(
            began.elapsed() < Duration::from_secs(secs),
            "{what} took over {secs} s"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    began.elapsed()
}

/// Waits for the prep job `stream_end` queued to end, and answers it. Its
/// runner is a detached process writing into `home` (`runner.lock`, the
/// job's files, the cuts) until then, so a test that removes `home` sooner
/// races it (issue #230). Idle, the runner writes nothing more.
fn prep_ended(home: &Path, end: &Value, secs: u64) -> Value {
    let id = end["prep"]["id"].as_str().expect("stream_end queued prep");
    let job = || cli(home, &["job", "--id", id]).unwrap();
    wait_for("the prep job", secs, || {
        !matches!(job()["state"].as_str(), Some("queued" | "running"))
    });
    job()
}

fn alive(pid: u64) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn signal(sig: &str, pid: u64) {
    Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()
        .unwrap();
}

fn lock_free(home: &Path) -> bool {
    let lock = home.join("encoder/lock");
    !lock.exists() || File::open(lock).is_ok_and(|f| f.try_lock().is_ok())
}

#[test]
fn a_preview_starts_draws_and_stops() {
    let home = home("preview");
    let _cleanup = Cleanup(home.clone());
    // Two platforms on one layout: one encode for both, beside the recorded one.
    let mut config = fs::read_to_string(home.join("config.toml")).unwrap();
    for name in ["tiktok", "instagram"] {
        config += &format!(
            "[[platform]]\nname = \"{name}\"\nurl = \"rtmps://{name}.example/live\"\nlayout = \"vertical\"\n"
        );
    }
    fs::write(home.join("config.toml"), config).unwrap();
    let began = Instant::now();
    let s = cli(&home, &["preview", "--on", "yes"]).unwrap();
    let took = began.elapsed();
    eprintln!("preview state after {took:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(s["state"], "preview", "{s}");
    let pid = s["pid"].as_u64().unwrap();

    // A picture per layout in use, and it changes.
    let names: Vec<_> = s["layouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| &l["name"])
        .collect();
    assert_eq!(names, ["horizontal", "vertical"], "{s}");
    let picture = home.join("encoder/preview-horizontal.jpg");
    assert_eq!(s["layouts"][0]["preview"], json!(picture));
    let mut first = None;
    wait_for("a first picture", 2, || {
        first = fs::read(&picture).ok();
        first.is_some()
    });
    wait_for("the picture to change", 2, || {
        fs::read(&picture).ok() != first
    });
    assert!(home.join("encoder/preview-vertical.jpg").is_file());

    // Jobs wait, and say why.
    let jobs = cli(&home, &["jobs"]).unwrap();
    assert!(
        jobs["held"].as_str().unwrap().contains("encoder runs"),
        "{jobs}"
    );

    // One encoder at a time.
    let second = run(&home, &["encoder"], &[]);
    assert!(!second.status.success());
    let e = String::from_utf8_lossy(&second.stderr);
    assert!(
        e.contains(&format!("another encoder is running (pid {pid})")),
        "{e}"
    );

    // It's not an app: the window server has no entry for it.
    let app = Command::new("lsappinfo")
        .args(["find", &format!("pid={pid}")])
        .output()
        .unwrap();
    assert!(app.stdout.trim_ascii().is_empty(), "{app:?}");

    // A second `on` renews it.
    assert_eq!(cli(&home, &["preview", "--on", "yes"]).unwrap()["pid"], pid);

    let s = cli(&home, &["preview", "--on", "no"]).unwrap();
    assert_eq!(s["state"], "stopped", "{s}");
    assert!(!alive(pid));
    assert!(lock_free(&home));
    assert_eq!(cli(&home, &["jobs"]).unwrap()["held"], Value::Null);
}

#[test]
fn the_encoder_outlives_its_starter_and_its_death_is_noticed() {
    let home = home("outlive");
    let _cleanup = Cleanup(home.clone());
    let mut c = Client::start_env(&home, &[NONE]);
    let (s, _) = c.call("preview", json!({"on": "yes"}));
    let pid = s["pid"].as_u64().unwrap();
    // Claude Desktop quitting: the MCP server is killed outright.
    c.child.kill().unwrap();
    c.child.wait().unwrap();
    let before = status(&home)["updated"].clone();
    wait_for("a newer status", 3, || status(&home)["updated"] != before);
    assert_eq!(status(&home)["state"], "preview");

    // Stopped but not gone: noticed once its status is 5 seconds old.
    signal("-STOP", pid);
    let took = wait_for("a stalled encoder to be noticed", 8, || {
        status(&home)["state"] == "failed"
    });
    eprintln!("stalled encoder noticed after {took:?}");
    let e = status(&home)["error"].as_str().unwrap().to_string();
    assert!(e.contains("hasn't written its status"), "{e}");

    // Killed: noticed at once, and jobs no longer wait.
    signal("-KILL", pid);
    let took = wait_for("a killed encoder to be noticed", 5, || {
        !status(&home)["error"]
            .as_str()
            .unwrap_or_default()
            .contains("hasn't written")
    });
    eprintln!("killed encoder noticed after {took:?}");
    let s = status(&home);
    assert_eq!(s["state"], "failed", "{s}");
    assert!(
        s["error"].as_str().unwrap().contains("stopped without"),
        "{s}"
    );
    assert_eq!(cli(&home, &["jobs"]).unwrap()["held"], Value::Null);
}

#[test]
fn a_preview_waits_for_a_post_or_a_command_render() {
    let home = home("refused");
    let _cleanup = Cleanup(home.clone());
    for (kind, tool) in [("youtube", "upload"), ("render", "command")] {
        let id = "20261202-140000-0001";
        let job = home.join("jobs").join(id);
        fs::create_dir_all(&job).unwrap();
        fs::write(
            job.join("job.toml"),
            format!(
                "id = \"{id}\"\nkind = \"{kind}\"\ntool = \"{tool}\"\ncommand = []\n\
                 state = \"running\"\ncreated = \"2026-12-02T14:00:00Z\"\n"
            ),
        )
        .unwrap();
        let e = cli(&home, &["preview", "--on", "yes"]).unwrap_err();
        assert!(
            e.contains(&format!("the {kind} job {id} is running")),
            "{e}"
        );
        assert!(lock_free(&home), "{kind}");
        assert_eq!(status(&home)["state"], "stopped");
        fs::remove_dir_all(&job).unwrap();
    }
}

#[test]
fn a_job_queued_during_a_preview_starts_once_it_stops() {
    let home = home("queued");
    let _cleanup = Cleanup(home.clone());
    cli(&home, &["preview", "--on", "yes"]).unwrap();
    let job = cli(
        &home,
        &[
            "job-start",
            "--kind",
            "tool",
            "--tool",
            "nap",
            "--values",
            "secs=0",
        ],
    )
    .unwrap();
    let id = job["id"].as_str().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(cli(&home, &["job", "--id", id]).unwrap()["state"], "queued");

    cli(&home, &["preview", "--on", "no"]).unwrap();
    wait_for("the job to run", 10, || {
        cli(&home, &["job", "--id", id]).unwrap()["state"] == "done"
    });
}

#[test]
fn a_preview_nobody_renews_stops_by_itself() {
    let home = home("lapse");
    let _cleanup = Cleanup(home.clone());
    let out = run(
        &home,
        &["preview", "--on", "yes", "--json"],
        &[("MOCKINGBIRD_STUDIO_PREVIEW_SECONDS", "1")],
    );
    assert!(out.status.success(), "{out:?}");
    let took = wait_for("the preview to stop", 4, || lock_free(&home));
    eprintln!("preview stopped itself after {took:?}");
    assert!(took >= Duration::from_millis(500), "{took:?}");
    assert_eq!(status(&home)["state"], "stopped");
    let log = fs::read_to_string(home.join("encoder/log.txt")).unwrap();
    assert!(log.contains("no preview call for 1 s"), "{log}");
}

#[test]
fn a_stream_waits_for_a_preview_to_stop() {
    let home = home("stream");
    let _cleanup = Cleanup(home.clone());
    let d = home.join("s");
    let d = d.to_str().unwrap();
    let args = [
        "project-new",
        "--dir",
        d,
        "--title",
        "s",
        "--workflow",
        "live",
    ];
    cli(&home, &args).unwrap();
    let pid = cli(&home, &["preview", "--on", "yes"]).unwrap()["pid"].clone();

    let e = cli(&home, &["stream-start", "--project", d]).unwrap_err();
    assert!(
        e.contains(&format!("encoder is running (pid {pid})")),
        "{e}"
    );
    assert!(!home.join("live").exists());

    cli(&home, &["preview", "--on", "no"]).unwrap();
    let out = run(
        &home,
        &["stream-start", "--project", d, "--json"],
        &[(
            "MOCKINGBIRD_STUDIO_OBS",
            home.join("no-obs.json").to_str().unwrap(),
        )],
    );
    assert!(out.status.success(), "{out:?}");
}

/// Issue #145: no microphone chosen, or one macOS hasn't allowed, is said
/// in the status and the preview carries on. The permission answer is
/// faked, so no prompt can appear.
#[test]
fn a_missing_microphone_is_reported_and_the_preview_carries_on() {
    let home = home("mic");
    let _cleanup = Cleanup(home.clone());
    let s = cli(&home, &["preview", "--on", "yes"]).unwrap();
    assert_eq!(s["state"], "preview", "{s}");
    let mic = &s["sources"]["mic"];
    assert_eq!(mic["ok"], false, "{s}");
    assert!(
        mic["error"]
            .as_str()
            .unwrap()
            .contains("No microphone is chosen"),
        "{s}"
    );
    assert_eq!(s["sources"]["system_sound"]["on"], false, "{s}");
    cli(&home, &["preview", "--on", "no"]).unwrap();

    let config = home.join("config.toml");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("\n[sources]\nmic = \"Studio Test Mic\"\nsystem_sound = true\n");
    fs::write(&config, text).unwrap();
    for (answer, says) in [
        ("refused", "Privacy & Security, Microphone"),
        ("unasked", "hasn't been asked"),
    ] {
        let out = run(
            &home,
            &["preview", "--on", "yes", "--json"],
            &[("MOCKINGBIRD_STUDIO_MIC_PERMISSION", answer)],
        );
        assert!(out.status.success(), "{out:?}");
        let s: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mic = &s["sources"]["mic"];
        assert_eq!(mic["name"], "Studio Test Mic", "{s}");
        assert_eq!(mic["ok"], false, "{s}");
        assert!(
            mic["error"].as_str().unwrap().contains(says),
            "{answer}: {s}"
        );
        let before = status(&home)["updated"].clone();
        wait_for("a newer status", 3, || status(&home)["updated"] != before);
        assert_eq!(status(&home)["state"], "preview");
        cli(&home, &["preview", "--on", "no"]).unwrap();
    }
}

/// Issue #145: the test source's tick is mixed and encoded, and its level
/// moves in the status. Needs the GPU and VideoToolbox.
#[test]
#[ignore]
fn the_test_sources_level_moves() {
    let home = home("level");
    let _cleanup = Cleanup(home.clone());
    let out = run(
        &home,
        &["preview", "--on", "yes", "--json"],
        &[("MOCKINGBIRD_STUDIO_CAPTURE", "test")],
    );
    assert!(out.status.success(), "{out:?}");
    let mut levels = vec![];
    while levels.len() < 4 {
        let before = status(&home)["updated"].clone();
        wait_for("a newer status", 3, || status(&home)["updated"] != before);
        let s = status(&home);
        assert_eq!(s["sources"]["mic"]["name"], "the test source", "{s}");
        levels.push(s["sources"]["mic"]["level"].as_f64().unwrap());
    }
    eprintln!("mic levels, a second apart: {levels:?}");
    assert!(levels.iter().all(|&l| l > 0.2), "{levels:?}");
    assert!(levels.windows(2).any(|w| w[0] != w[1]), "{levels:?}");
    cli(&home, &["preview", "--on", "no"]).unwrap();
}

/// A config.toml that can't be read is said as the microphone's error, not
/// as "no microphone is chosen".
#[test]
fn an_unreadable_config_is_the_microphones_error() {
    let home = home("badconfig");
    let _cleanup = Cleanup(home.clone());
    fs::write(home.join("config.toml"), "[sources\nmic = \"x\"\n").unwrap();
    let out = run(&home, &["preview", "--on", "yes", "--json"], &[]);
    assert!(out.status.success(), "{out:?}");
    let s: Value = serde_json::from_slice(&out.stdout).unwrap();
    let e = s["sources"]["mic"]["error"].as_str().unwrap();
    assert!(e.contains("config.toml can't be read"), "{s}");
    // The preview runs regardless; stop it by its command file.
    fs::write(home.join("encoder/commands/0-stop.json"), "{}").unwrap();
    wait_for("the preview to stop", 5, || lock_free(&home));
}

/// Leaves a command for the encoder, as core's `command_with` does:
/// through a temp file and a rename, so it's never read half written.
fn command(home: &Path, name: &str, body: Value) {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = home.join(format!("encoder/commands/{n:020}-{name}.json"));
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, body.to_string()).unwrap();
    fs::rename(tmp, path).unwrap();
}

fn newer_status(home: &Path) -> Value {
    let before = status(home)["updated"].clone();
    wait_for("a newer status", 3, || status(home)["updated"] != before);
    status(home)
}

/// Issue #147: `record` makes the encoder live. With nothing captured
/// there's no file, but it stays live past the preview's lapse, and only
/// stream_end (its `stop` command) ends it.
#[test]
fn record_makes_the_encoder_live_until_stopped() {
    let home = home("record");
    let _cleanup = Cleanup(home.clone());
    let out = run(
        &home,
        &["preview", "--on", "yes", "--json"],
        &[("MOCKINGBIRD_STUDIO_PREVIEW_SECONDS", "1")],
    );
    assert!(out.status.success(), "{out:?}");
    command(&home, "record", json!({"folder": home}));
    wait_for("the live state", 2, || status(&home)["state"] == "live");
    std::thread::sleep(Duration::from_secs(2));
    let s = newer_status(&home);
    assert_eq!(s["state"], "live", "{s}");
    assert_eq!(s["until"], Value::Null, "{s}");
    fs::write(home.join("live"), home.to_str().unwrap()).unwrap();
    let e = cli(&home, &["preview", "--on", "no"]).unwrap_err();
    assert!(e.contains("stream_end stops it"), "{e}");
    command(&home, "stop", json!({}));
    wait_for("the encoder to stop", 5, || lock_free(&home));
    assert_eq!(status(&home)["state"], "stopped");
}

fn ffprobe(args: &[&str], file: &Path) -> String {
    let out = Command::new("ffprobe")
        .args(["-v", "error"])
        .args(args)
        .args(["-of", "csv=p=0"])
        .arg(file)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The test source's frame number, read from the strip at the bottom left
/// of the frame `t` seconds into `file`.
fn frame_number(file: &Path, t: f64) -> u64 {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &t.to_string(), "-i"])
        .arg(file)
        .args(["-frames:v", "1", "-vf", "crop=640:40:0:1040"])
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    (0..16)
        .filter(|i| out.stdout[20 * 640 + i * 40 + 20] > 128)
        .map(|i| 1 << i)
        .sum()
}

fn seconds_between(from: &Value, to: &Value) -> f64 {
    let t = |v: &Value| v.as_str().unwrap().parse::<jiff::Timestamp>().unwrap();
    (t(to) - t(from)).as_secs_f64()
}

/// Starts the test source recording into `<home>/s`, and answers the
/// folder once the recording has `secs` seconds.
fn record_test_source(home: &Path, secs: f64, env: &[(&str, &str)]) -> PathBuf {
    let folder = home.join("s");
    fs::create_dir_all(&folder).unwrap();
    let mut env = env.to_vec();
    env.push(("MOCKINGBIRD_STUDIO_CAPTURE", "test"));
    let out = run(home, &["preview", "--on", "yes", "--json"], &env);
    assert!(out.status.success(), "{out:?}");
    command(home, "record", json!({"folder": folder}));
    wait_for("the recording", secs as u64 + 10, || {
        status(home)["recording"]["seconds"].as_f64().unwrap_or(0.0) >= secs
            || !status(home)["recording"]["stopped"].is_null()
    });
    folder
}

/// Issue #147: 30 seconds of the test source make a file with both tracks
/// and the right length, and the frame at a time into it shows that time
/// on the test source's clock. Needs the GPU and VideoToolbox.
#[test]
#[ignore]
fn thirty_seconds_of_the_test_source_make_a_recording() {
    let home = home("recording");
    let _cleanup = Cleanup(home.clone());
    let folder = record_test_source(&home, 30.0, &[]);
    command(&home, "stop", json!({}));
    wait_for("the encoder to stop", 15, || lock_free(&home));
    let s = status(&home);
    let r = &s["recording"];
    eprintln!("{r}");
    let file = folder.join("recording.mov");
    assert_eq!(r["path"], json!(file));
    assert_eq!(r["writing"], false, "{r}");
    assert_eq!(r["bytes"], fs::metadata(&file).unwrap().len(), "{r}");

    let streams = ffprobe(&["-show_entries", "stream=codec_name"], &file);
    assert_eq!(
        streams.split_whitespace().collect::<Vec<_>>(),
        ["h264", "aac"]
    );
    let length: f64 = ffprobe(&["-show_entries", "format=duration"], &file)
        .trim()
        .parse()
        .unwrap();
    let said = r["seconds"].as_f64().unwrap();
    eprintln!("ffprobe says {length:.2} s, the status {said} s");
    assert!(said >= 30.0, "{r}");
    assert!((length - said).abs() < 0.5, "{length} against {said}");

    // The test source's clock counts from frame 0; the file from record_zero.
    let offset = seconds_between(&r["frame_zero"], &r["record_zero"]);
    for t in [0.0, 1.5, 10.0, 20.2, 29.0] {
        let shown = frame_number(&file, t) as f64 / 30.0;
        eprintln!(
            "{t:>5.1} s into the file shows {shown:.3} s, expected {:.3}",
            offset + t
        );
        assert!((shown - (offset + t)).abs() < 0.1, "at {t}: {shown}");
    }
    fs::remove_dir_all(&home).unwrap();
}

/// The mean grey of the horizontal layout's chat rectangle, bottom third,
/// where a lone pop-up sits, in the frame `t` seconds into `file`.
fn chat_grey(file: &Path, t: f64) -> f64 {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &t.to_string(), "-i"])
        .arg(file)
        .args(["-frames:v", "1", "-vf", "crop=200:40:32:1000"])
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    out.stdout.iter().map(|b| f64::from(*b)).sum::<f64>() / out.stdout.len() as f64
}

/// Issue #159: a message that arrives while recording pops up in the
/// recording's chat rectangle for its seconds; one there before the start,
/// and one with a hidden word, don't. Needs the GPU, VideoToolbox and
/// ffmpeg.
#[test]
#[ignore]
fn chat_pops_up_in_the_recording() {
    let home = home("popups");
    let _cleanup = Cleanup(home.clone());
    let config = home.join("config.toml");
    let was = fs::read_to_string(&config).unwrap_or_default();
    fs::write(
        &config,
        format!("{was}\n[chat]\nseconds = 4\nhide = [\"spam\"]\n"),
    )
    .unwrap();
    let folder = home.join("s");
    fs::create_dir_all(&folder).unwrap();
    let line = |id: &str, text: &str| {
        format!("{{\"id\":\"{id}\",\"author\":\"rifat\",\"text\":\"{text}\"}}\n")
    };
    let mut chat = line("old", "before the start");
    fs::write(folder.join("chat.jsonl"), &chat).unwrap();
    record_test_source(&home, 4.0, &[]);
    let recorded = || status(&home)["recording"]["seconds"].as_f64().unwrap();
    let mut add = |id: &str, text: &str| {
        chat.push_str(&line(id, text));
        fs::write(folder.join("chat.jsonl"), &chat).unwrap();
    };
    add("bad", "buy SPAMcoin now, buy it now");
    wait_for("the hidden one to be passed over", 10, || recorded() >= 7.0);
    add("new", "ভাই এটা কিভাবে করলেন, স্ক্রিপ্ট দেখান");
    wait_for("the pop-up to come and go", 20, || recorded() >= 14.0);
    command(&home, "stop", json!({}));
    wait_for("the encoder to stop", 15, || lock_free(&home));

    let file = folder.join("recording.mov");
    let grey: Vec<f64> = (0..13).map(|t| chat_grey(&file, f64::from(t))).collect();
    eprintln!("the chat rectangle's grey, a second at a time: {grey:.0?}");
    let clear = grey[0];
    let up: Vec<usize> = (0..13).filter(|&t| grey[t] < clear * 0.75).collect();
    assert!(!up.is_empty() && up.len() <= 5, "up at {up:?}: {grey:?}");
    assert!(up[0] >= 7, "up before it arrived, at {up:?}: {grey:?}");
    fs::remove_dir_all(&home).unwrap();
}

/// Issue #147: an encoder killed mid-recording leaves a file that plays to
/// within 5 seconds of the kill. Needs the GPU and VideoToolbox.
#[test]
#[ignore]
fn a_killed_encoder_leaves_a_playable_recording() {
    let home = home("killed");
    let _cleanup = Cleanup(home.clone());
    let folder = record_test_source(&home, 12.0, &[]);
    let s = newer_status(&home);
    signal("-KILL", s["pid"].as_u64().unwrap());
    // At most a second after this status.
    let killed = s["recording"]["seconds"].as_f64().unwrap() + 1.0;
    wait_for("the encoder to die", 5, || lock_free(&home));
    let file = folder.join("recording.mov");
    let last: f64 = ffprobe(
        &["-select_streams", "v:0", "-show_entries", "packet=pts_time"],
        &file,
    )
    .lines()
    .filter_map(|l| l.trim().parse().ok())
    .fold(0.0, f64::max);
    eprintln!("killed at about {killed:.1} s; the file plays to {last:.2} s");
    assert!(last >= killed - 5.0, "{last} against {killed}");
    fs::remove_dir_all(&home).unwrap();
}

/// Issue #147: a nearly full disk (a small quota here) stops the recording
/// cleanly, the encoder carries on, and the stop goes to `[live]`. Needs the
/// GPU and VideoToolbox.
#[test]
#[ignore]
fn a_full_disk_stops_the_recording_and_the_encoder_carries_on() {
    let home = home("full");
    let _cleanup = Cleanup(home.clone());
    let folder = home.join("s");
    let d = folder.to_str().unwrap();
    cli(
        &home,
        &[
            "project-new",
            "--dir",
            d,
            "--title",
            "s",
            "--workflow",
            "live",
        ],
    )
    .unwrap();
    let toml = folder.join("project.toml");
    let mut text = fs::read_to_string(&toml).unwrap();
    text.push_str(
        "\n[live]\nstate = \"live\"\nstarted = \"2026-12-02T14:00:00Z\"\nnext_marker = 1\n",
    );
    fs::write(&toml, text).unwrap();
    record_test_source(
        &home,
        60.0,
        &[("MOCKINGBIRD_STUDIO_RECORD_QUOTA", "400000")],
    );
    let s = newer_status(&home);
    let r = &s["recording"];
    eprintln!("{r}");
    assert_eq!(s["state"], "live", "{s}");
    assert!(s["layouts"][0]["fps"].as_f64().unwrap() > 20.0, "{s}");
    assert_eq!(r["writing"], false, "{r}");
    assert!(
        r["stopped"]["why"]
            .as_str()
            .unwrap()
            .contains("disk was nearly full"),
        "{r}"
    );
    let text = fs::read_to_string(&toml).unwrap();
    let line = text
        .lines()
        .find(|l| l.starts_with("record_stopped ="))
        .unwrap();
    assert!(
        line.contains(r["stopped"]["at"].as_str().unwrap()),
        "{text}"
    );
    // Finished cleanly: ffprobe reads its length.
    let file = folder.join("recording.mov");
    let length: f64 = ffprobe(&["-show_entries", "format=duration"], &file)
        .trim()
        .parse()
        .unwrap();
    let said = r["seconds"].as_f64().unwrap();
    assert!((length - said).abs() < 0.5, "{length} against {said}");
    command(&home, "stop", json!({}));
    wait_for("the encoder to stop", 15, || lock_free(&home));
    fs::remove_dir_all(&home).unwrap();
}

/// Killed and reaped however the test ends.
struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Turns on the platforms, as (name, URL, key), and answers the Keychain's
/// stand-in that holds their keys.
fn platforms(home: &Path, list: &[(&str, &str, &str)]) -> String {
    let mut config = fs::read_to_string(home.join("config.toml")).unwrap();
    let keychain = home.join("keychain");
    let keys = keychain.join("mockingbird-studio-stream-key");
    fs::create_dir_all(&keys).unwrap();
    for (name, url, key) in list {
        config += &format!("\n[[platform]]\nname = \"{name}\"\nurl = \"{url}\"\n");
        fs::write(keys.join(name), key).unwrap();
    }
    fs::write(home.join("config.toml"), config).unwrap();
    keychain.to_str().unwrap().into()
}

/// `ffmpeg -listen 1` on a free port of 127.0.0.1, copying what it's sent
/// under `key` into `out`. Answers the platform's URL and the process,
/// once it's listening; a port taken meanwhile is tried again on another.
fn ffmpeg_ingest(key: &str, out: &Path) -> (String, Kill) {
    for _ in 0..5 {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("rtmp://127.0.0.1:{port}/live");
        let mut child = Kill(
            Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-listen", "1", "-i"])
                .arg(format!("{url}/{key}"))
                .args(["-c", "copy", "-f", "flv"])
                .arg(out)
                .spawn()
                .unwrap(),
        );
        let (pid, at) = (child.0.id().to_string(), format!("-iTCP:{port}"));
        let mut listening = false;
        // Asked of lsof: connecting would use up the one connection it takes.
        wait_for("ffmpeg to listen or end", 10, || {
            let lsof = Command::new("lsof")
                .args(["-a", "-nP", "-p", &pid, &at, "-sTCP:LISTEN"])
                .output()
                .unwrap();
            listening = lsof.status.success();
            listening || child.0.try_wait().unwrap().is_some()
        });
        if listening {
            return (url, child);
        }
    }
    panic!("ffmpeg found no port to listen on");
}

/// Issue #154: the test source sent to two `ffmpeg -listen 1` ingests for
/// 60 seconds. The second is stopped (SIGSTOP) a third of the way in: its
/// output drops frames, while the first and the recording carry on. The
/// first's file has both tracks and the length. No key is in the status
/// or the log. Needs the GPU, VideoToolbox and ffmpeg.
#[test]
#[ignore]
fn the_test_source_is_sent_to_ffmpeg_while_a_stalled_ingest_drops() {
    let home = home("send");
    let _cleanup = Cleanup(home.clone());
    let (ka, kb) = ("key-one-SECRET", "key-two-SECRET");
    let (fa, fb) = (home.join("a.flv"), home.join("b.flv"));
    let ((ua, mut a), (ub, b)) = (ffmpeg_ingest(ka, &fa), ffmpeg_ingest(kb, &fb));
    let keychain = platforms(&home, &[("youtube", &ua, ka), ("x", &ub, kb)]);
    let env = [
        ("MOCKINGBIRD_STUDIO_CAPTURE", "test"),
        ("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keychain.as_str()),
    ];
    let folder = home.join("s");
    fs::create_dir_all(&folder).unwrap();
    let out = run(&home, &["preview", "--on", "yes", "--json"], &env);
    assert!(out.status.success(), "{out:?}");
    command(
        &home,
        "record",
        json!({"folder": folder, "platforms": ["youtube", "x"]}),
    );
    let live = |s: &Value, i: usize| s["outputs"][i]["state"] == "live";
    wait_for("both outputs live", 15, || {
        let s = status(&home);
        live(&s, 0) && live(&s, 1)
    });
    std::thread::sleep(Duration::from_secs(20));
    signal("-STOP", b.0.id().into());
    wait_for("60 seconds recorded", 60, || {
        status(&home)["recording"]["seconds"]
            .as_f64()
            .unwrap_or(0.0)
            >= 60.0
    });
    let s = status(&home);
    eprintln!("{}", s["outputs"]);
    let (oa, ob) = (&s["outputs"][0], &s["outputs"][1]);
    assert_eq!(oa["state"], "live", "{oa}");
    assert_eq!(oa["dropped_frames"], 0, "{oa}");
    // The test source compresses well below the layout's bitrate.
    assert!(oa["kbps"].as_f64().unwrap() > 100.0, "{oa}");
    assert!(ob["dropped_frames"].as_u64().unwrap() > 0, "{ob}");
    assert!(s["recording"]["writing"] == true, "{s}");
    assert_eq!(s["recording"]["dropped"], 0, "{s}");

    command(&home, "stop", json!({}));
    wait_for("the encoder to stop", 30, || lock_free(&home));
    assert!(a.0.wait().unwrap().success(), "ffmpeg ended badly");
    drop(b);
    for f in ["encoder/status.json", "encoder/log.txt"] {
        let text = fs::read_to_string(home.join(f)).unwrap();
        assert!(!text.contains("SECRET"), "a key in {f}");
    }
    let codecs = ffprobe(&["-show_entries", "stream=codec_name"], &fa);
    assert!(
        codecs.contains("h264") && codecs.contains("aac"),
        "{codecs}"
    );
    let length: f64 = ffprobe(&["-show_entries", "format=duration"], &fa)
        .trim()
        .parse()
        .unwrap();
    let said = status(&home)["recording"]["seconds"].as_f64().unwrap();
    assert!((length - said).abs() < 2.0, "{length} against {said}");
    fs::remove_dir_all(&home).unwrap();
}

/// Issue #154: the stream ends while one ingest has stopped reading and
/// another answers the handshake a byte a second, which no timeout of the
/// connection ends. The recording is finished without waiting for them,
/// and the last status is written well inside `stream_end`'s 30 seconds.
/// Needs the GPU, VideoToolbox and ffmpeg.
#[test]
#[ignore]
fn a_stuck_output_doesnt_hold_up_the_recordings_end() {
    let home = home("stuck");
    let _cleanup = Cleanup(home.clone());
    let (url, ffmpeg) = ffmpeg_ingest("key-one", &home.join("a.flv"));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let slow = format!("rtmp://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    std::thread::spawn(move || {
        use std::io::Write;
        let mut s = l.accept().unwrap().0;
        while s.write_all(&[3]).is_ok() {
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    let keychain = platforms(
        &home,
        &[("youtube", &url, "key-one"), ("x", &slow, "key-two")],
    );
    let env = [
        ("MOCKINGBIRD_STUDIO_CAPTURE", "test"),
        ("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keychain.as_str()),
    ];
    let folder = home.join("s");
    fs::create_dir_all(&folder).unwrap();
    let out = run(&home, &["preview", "--on", "yes", "--json"], &env);
    assert!(out.status.success(), "{out:?}");
    command(
        &home,
        "record",
        json!({"folder": folder, "platforms": ["youtube", "x"]}),
    );
    wait_for("the first output live", 15, || {
        status(&home)["outputs"][0]["state"] == "live"
    });
    signal("-STOP", ffmpeg.0.id().into());
    wait_for("15 seconds recorded", 30, || {
        status(&home)["recording"]["seconds"]
            .as_f64()
            .unwrap_or(0.0)
            >= 15.0
    });
    let stopped = std::time::SystemTime::now();
    command(&home, "stop", json!({}));
    let took = wait_for("the encoder to stop", 20, || lock_free(&home));
    let s = status(&home);
    eprintln!("stopped in {took:?}: {}", s["outputs"]);
    assert_eq!(s["state"], "stopped", "{s}");
    for o in s["outputs"].as_array().unwrap() {
        assert_eq!(o["state"], "stopped", "{o}");
    }
    let (r, file) = (&s["recording"], folder.join("recording.mov"));
    let meta = fs::metadata(&file).unwrap();
    assert_eq!(r["writing"], false, "{r}");
    assert_eq!(r["bytes"], meta.len(), "{r}");
    // Before the outputs are given up on, not after.
    let after = meta.modified().unwrap().duration_since(stopped).unwrap();
    assert!(after < Duration::from_secs(5), "finished after {after:?}");
    let length: f64 = ffprobe(&["-show_entries", "format=duration"], &file)
        .trim()
        .parse()
        .unwrap();
    let said = r["seconds"].as_f64().unwrap();
    assert!((length - said).abs() < 0.5, "{length} against {said}");
    fs::remove_dir_all(&home).unwrap();
}

/// A stand-in OBS that only listens: a stream on Studio's encoder must
/// never connect to it. Its settings file goes in `MOCKINGBIRD_STUDIO_OBS`.
struct NoObs(std::net::TcpListener, PathBuf);

impl NoObs {
    fn new(home: &Path) -> NoObs {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let file = home.join("obs.json");
        let port = l.local_addr().unwrap().port();
        fs::write(
            &file,
            json!({"server_enabled": true, "server_port": port, "server_password": "x"})
                .to_string(),
        )
        .unwrap();
        NoObs(l, file)
    }

    fn env(&self) -> (&'static str, &str) {
        ("MOCKINGBIRD_STUDIO_OBS", self.1.to_str().unwrap())
    }

    fn untouched(&self) -> bool {
        matches!(self.0.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
    }
}

/// `cli` with more environment.
fn cli_env(home: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Value, String> {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run(home, &args, env);
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// A home whose config chooses Studio's encoder, and a stream's project in it.
fn studio_stream(name: &str, more: &str) -> (PathBuf, String) {
    let home = home(name);
    let config = home.join("config.toml");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("\n[live]\nencoder = \"studio\"\n");
    text.push_str(more);
    fs::write(&config, text).unwrap();
    let d = home.join("s").to_str().unwrap().to_string();
    let args = [
        "project-new",
        "--dir",
        &d,
        "--title",
        "s",
        "--workflow",
        "live",
    ];
    cli(&home, &args).unwrap();
    (home, d)
}

fn time(v: &Value) -> jiff::Timestamp {
    v.as_str().unwrap().parse().unwrap()
}

/// Issue #148: a stream on Studio's encoder takes over the preview, marks
/// against Studio's clock, reports the encoder, and ends by stopping it,
/// all without a word to OBS.
#[test]
fn a_stream_on_studios_encoder_starts_marks_and_ends() {
    let (home, d) = studio_stream("studio", "");
    let _cleanup = Cleanup(home.clone());
    let obs = NoObs::new(&home);
    let env = [obs.env()];
    let pid = cli(&home, &["preview", "--on", "yes"]).unwrap()["pid"].clone();

    let v = cli_env(&home, &["stream-start", "--project", &d], &env).unwrap();
    assert_eq!(v["encoder"]["state"], "live", "{v}");
    assert_eq!(v["encoder"]["pid"], pid, "took over the preview: {v}");
    assert!(v["record_only"].is_string(), "{v}");
    assert!(v["obs"].is_null(), "{v}");
    let live = &v["live"];
    assert_eq!(live["encoder"], "studio", "{v}");
    let zero = time(&live["record_zero"]);
    assert_eq!(fs::read_to_string(home.join("live")).unwrap(), d);
    let toml = fs::read_to_string(Path::new(&d).join("project.toml")).unwrap();
    assert!(toml.contains("encoder = \"studio\""), "{toml}");

    for minutes in ["1", "3", "5"] {
        let m = cli_env(&home, &["mark", "--minutes", minutes], &env).unwrap();
        assert!(m["warning"].is_null(), "{m}");
        let marker = &m["marker"];
        let expected = (time(&marker["at"]) - zero).as_secs_f64();
        let timecode = marker["timecode"].as_f64().unwrap();
        assert!(
            (timecode - expected).abs() < 1e-3,
            "{timecode} against {expected}"
        );
    }

    let s = cli_env(&home, &["stream-status"], &env).unwrap();
    assert_eq!(s["encoder"]["state"], "live", "{s}");
    assert!(s["obs"].is_null(), "{s}");
    assert_eq!(s["markers"].as_array().unwrap().len(), 3, "{s}");
    assert!(
        cli(&home, &["jobs"]).unwrap()["held"]
            .as_str()
            .unwrap()
            .contains("is live"),
    );

    let v = cli_env(&home, &["stream-end", "--project", &d], &env).unwrap();
    assert_eq!(v["encoder"]["state"], "stopped", "{v}");
    assert!(v["prep"]["id"].is_string(), "{v}");
    assert_eq!(v["live"]["state"], "ended", "{v}");
    assert!(lock_free(&home));
    assert!(!home.join("live").exists());
    assert!(obs.untouched(), "OBS was contacted");
}

/// Issue #148: a go_live_check problem refuses the start before anything
/// starts; a refusal after the encoder started stops it again.
#[test]
fn a_start_with_a_problem_leaves_no_live_file() {
    let platform = "\n[[platform]]\nname = \"yt\"\nurl = \"rtmps://a.rtmps.youtube.com/live2\"\nlayout = \"nope\"\n";
    let (home, d) = studio_stream("problem", platform);
    let _cleanup = Cleanup(home.clone());
    let keys = home.join("keys");
    fs::create_dir_all(keys.join("mockingbird-studio-stream-key")).unwrap();
    fs::write(keys.join("mockingbird-studio-stream-key/yt"), "key").unwrap();
    let env = [("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keys.to_str().unwrap())];
    let e = cli_env(&home, &["stream-start", "--project", &d], &env).unwrap_err();
    assert!(e.contains("yt uses no layout"), "{e}");
    assert!(!home.join("live").exists());
    assert!(lock_free(&home), "no encoder was started");

    // Not a stream's project: refused once the encoder is up, and it's
    // stopped again.
    let other = home.join("film");
    let o = other.to_str().unwrap();
    let args = [
        "project-new",
        "--dir",
        o,
        "--title",
        "f",
        "--workflow",
        "explainer",
    ];
    cli(&home, &args).unwrap();
    fs::write(home.join("config.toml"), "[live]\nencoder = \"studio\"\n").unwrap();
    let e = cli(&home, &["stream-start", "--project", o]).unwrap_err();
    assert!(e.contains("needs a cuts step"), "{e}");
    assert!(!home.join("live").exists());
    assert!(lock_free(&home), "the encoder it started is stopped");
}

/// Issue #148: an encoder that dies mid-stream is reported with its last
/// log line, and the stream stays live. stream_end still queues prep.
#[test]
fn a_dead_encoder_is_reported_and_the_stream_still_ends() {
    let (home, d) = studio_stream("dead", "");
    let _cleanup = Cleanup(home.clone());
    let obs = NoObs::new(&home);
    let env = [obs.env()];
    let v = cli_env(&home, &["stream-start", "--project", &d], &env).unwrap();
    signal("-KILL", v["encoder"]["pid"].as_u64().unwrap());
    wait_for("the encoder to die", 5, || lock_free(&home));

    let s = cli_env(&home, &["stream-status"], &env).unwrap();
    assert_eq!(s["encoder"]["state"], "failed", "{s}");
    assert!(
        s["encoder"]["log"].as_str().unwrap().contains("live"),
        "{s}"
    );
    assert_eq!(s["live"]["state"], "live", "{s}");
    assert!(home.join("live").exists());
    // Marks still have a timecode from the clock.
    let m = cli_env(&home, &["mark", "--minutes", "1"], &env).unwrap();
    assert!(m["marker"]["timecode"].is_number(), "{m}");

    let v = cli_env(&home, &["stream-end", "--project", &d], &env).unwrap();
    assert!(v["prep"]["id"].is_string(), "{v}");
    assert_eq!(v["live"]["state"], "ended", "{v}");
    assert!(!home.join("live").exists());
    assert!(obs.untouched(), "OBS was contacted");
}

/// Issue #153: stream_start on a stream whose encoder died starts it again.
/// `[[recording]]` lists both files, the first ended where the dead
/// encoder last said, with why; stream_end ends the second. A second start
/// while the encoder runs is refused, and so is the second of two restarts
/// at once.
#[test]
fn a_dead_encoder_starts_again_and_both_files_are_listed() {
    let (home, d) = studio_stream("restart", "");
    let _cleanup = Cleanup(home.clone());
    let obs = NoObs::new(&home);
    let env = [obs.env()];
    let v = cli_env(&home, &["stream-start", "--project", &d], &env).unwrap();
    let first = v["encoder"]["pid"].as_u64().unwrap();
    let e = cli_env(&home, &["stream-start", "--project", &d], &env).unwrap_err();
    assert!(e.contains("already live"), "{e}");
    signal("-KILL", first);
    wait_for("the encoder to die", 5, || lock_free(&home));

    // Two restarts at once: one starts it, the other waits and is refused.
    let both: Vec<Result<Value, String>> = std::thread::scope(|t| {
        let start = || cli_env(&home, &["stream-start", "--project", &d], &env);
        let (a, b) = (t.spawn(start), t.spawn(start));
        vec![a.join().unwrap(), b.join().unwrap()]
    });
    let refused: Vec<&String> = both.iter().filter_map(|r| r.as_ref().err()).collect();
    assert_eq!(refused.len(), 1, "{both:?}");
    assert!(refused[0].contains("already live"), "{both:?}");
    let v = both.into_iter().find_map(Result::ok).unwrap();
    assert_eq!(v["restarted"], true, "{v}");
    assert_eq!(v["encoder"]["state"], "live", "{v}");
    assert_ne!(v["encoder"]["pid"].as_u64().unwrap(), first, "{v}");
    assert_eq!(v["live"]["state"], "live", "{v}");
    let list = v["recordings"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{v}");
    let (a, b) = (&list[0], &list[1]);
    assert!(time(&a["start"]) <= time(&a["end"]), "{v}");
    assert!(time(&a["end"]) <= time(&b["start"]), "{v}");
    assert!(a["why"].as_str().unwrap().contains("stopped"), "{v}");
    assert!(b["end"].is_null(), "{v}");
    // Marks keep the first file's clock.
    let m = cli_env(&home, &["mark", "--minutes", "1"], &env).unwrap();
    let zero = time(&v["live"]["record_zero"]);
    let expected = (time(&m["marker"]["at"]) - zero).as_secs_f64();
    assert!((m["marker"]["timecode"].as_f64().unwrap() - expected).abs() < 1e-3);

    let v = cli_env(&home, &["stream-end", "--project", &d], &env).unwrap();
    assert_eq!(v["live"]["state"], "ended", "{v}");
    let list = v["recordings"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{v}");
    assert!(time(&list[1]["start"]) <= time(&list[1]["end"]), "{v}");
    assert!(list[1]["why"].is_null(), "{v}");
    assert!(lock_free(&home));
    assert!(obs.untouched(), "OBS was contacted");
}

/// Issue #153: a live file naming a project that has gone is said as stale
/// on Studio's encoder too, before anything starts.
#[test]
fn a_stale_live_file_is_said_on_studios_encoder() {
    let (home, d) = studio_stream("stale", "");
    let _cleanup = Cleanup(home.clone());
    let gone = home.join("gone");
    fs::write(home.join("live"), gone.to_str().unwrap()).unwrap();
    let e = cli(&home, &["stream-start", "--project", &d]).unwrap_err();
    assert!(e.contains("which has no project.toml"), "{e}");
    assert!(lock_free(&home), "no encoder was started");
}

/// Issue #153: the test source, its encoder killed and started again, and
/// a marker in the first file, one across the gap, one inside it and one in
/// the second file: three cuts, the second short, and the third not cut
/// with its reason. Needs the GPU, VideoToolbox, ffmpeg and mockingbird on
/// the PATH, and about three minutes.
#[test]
#[ignore]
fn a_restarted_encoder_gives_cuts_from_both_files() {
    let (home, d) = studio_stream("restart-cuts", "pad_seconds = 2\n");
    let _cleanup = Cleanup(home.clone());
    let test = [("MOCKINGBIRD_STUDIO_CAPTURE", "test")];
    let v = cli_env(&home, &["stream-start", "--project", &d], &test).unwrap();
    let mark = || cli(&home, &["mark", "--minutes", "1"]).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    mark(); // In the first file.
    signal("-KILL", v["encoder"]["pid"].as_u64().unwrap());
    wait_for("the encoder to die", 5, || lock_free(&home));
    std::thread::sleep(Duration::from_secs(1));
    mark(); // Across the gap: its minute reaches back into the first file.
    std::thread::sleep(Duration::from_secs(62));
    mark(); // Inside the gap: its whole minute came after the kill.
    let v = cli_env(&home, &["stream-start", "--project", &d], &test).unwrap();
    assert_eq!(v["restarted"], true, "{v}");
    std::thread::sleep(Duration::from_secs(64));
    mark(); // In the second file.
    std::thread::sleep(Duration::from_secs(3));
    let v = cli(&home, &["stream-end", "--project", &d]).unwrap();
    assert!(Path::new(&d).join("recording-2.mov").is_file(), "{v}");
    let j = prep_ended(&home, &v, 600);
    assert_eq!(j["state"], "done", "{j}");
    let cuts = Path::new(&d).join("cuts");
    for (n, cut) in [("01", true), ("02", true), ("03", false), ("04", true)] {
        assert_eq!(cuts.join(format!("{n}.mp4")).is_file(), cut, "{n}.mp4");
    }
    let s = cli(&home, &["status", "--project", &d]).unwrap();
    let step = &s["steps"][0];
    let text = step.to_string();
    assert!(
        text.contains("Marker 3: made while no encoder ran"),
        "{text}"
    );
    assert!(text.contains("marked, short"), "{text}");
    fs::remove_dir_all(&home).unwrap();
}

/// Issue #148: from the test source through three marks and stream_end to
/// three cuts with their transcripts. Needs the GPU, VideoToolbox, ffmpeg
/// and mockingbird on the PATH.
#[test]
#[ignore]
fn the_test_source_through_three_marks_to_three_cuts() {
    let (home, d) = studio_stream("cuts", "pad_seconds = 2\n");
    let _cleanup = Cleanup(home.clone());
    let test = [("MOCKINGBIRD_STUDIO_CAPTURE", "test")];
    let v = cli_env(&home, &["stream-start", "--project", &d], &test).unwrap();
    assert!(v["live"]["record_zero"].is_string(), "{v}");
    for minutes in ["1", "3", "5"] {
        std::thread::sleep(Duration::from_secs(4));
        cli(&home, &["mark", "--minutes", minutes]).unwrap();
    }
    std::thread::sleep(Duration::from_secs(2));
    let v = cli(&home, &["stream-end", "--project", &d]).unwrap();
    let file = Path::new(&d).join("recording.mov");
    assert_eq!(v["live"]["recording"], json!(file), "{v}");
    let j = prep_ended(&home, &v, 600);
    assert_eq!(j["state"], "done", "{j}");
    let cuts = Path::new(&d).join("cuts");
    for n in ["01", "02", "03"] {
        assert!(cuts.join(format!("{n}.mp4")).is_file(), "{n}.mp4");
        // The test source says nothing, so a transcript may be empty.
        assert!(cuts.join(format!("{n}.txt")).is_file(), "{n}.txt");
    }
    let s = cli(&home, &["status", "--project", &d]).unwrap();
    assert_eq!(s["steps"][0]["state"], "done", "{s}");
    fs::remove_dir_all(&home).unwrap();
}

/// Issue #158: chat is read only while the stream is sent to YouTube. A
/// stream whose YouTube output never connects (no build sends yet), one
/// started over MCP (record only), one with the YouTube platform off and
/// one whose channel can't read chat each make no request to Google, and
/// stream_status has the chat's state and count, never a message.
#[test]
fn chat_asks_google_nothing_without_a_youtube_output() {
    let fake = google::serve(|f| f.live_chat = Some("chat1".into()));
    let base = fake.lock().unwrap().base.clone();
    const BOTH: &str = "[\"https://www.googleapis.com/auth/youtube.upload\", \"https://www.googleapis.com/auth/youtube.readonly\"]";
    let platform = |on: bool| {
        format!(
            "\n[[platform]]\nname = \"yt\"\nurl = \"rtmps://a.rtmps.youtube.com/live2\"\non = {on}\nchat = \"youtube\"\n"
        )
    };
    let channel = |scopes: &str| format!("\n[[channel]]\nlabel = \"main\"\nscopes = {scopes}\n");
    let upload_only = "[\"https://www.googleapis.com/auth/youtube.upload\"]";
    let cases = [
        (
            "chat-cli",
            platform(true) + &channel(BOTH),
            false,
            "stopped",
            "",
        ),
        (
            "chat-mcp",
            platform(true) + &channel(BOTH),
            true,
            "off",
            "records only",
        ),
        (
            "chat-off",
            platform(false) + &channel(BOTH),
            false,
            "off",
            "no platform",
        ),
        (
            "chat-scope",
            platform(true) + &channel(upload_only),
            false,
            "off",
            "isn't signed in to read chat",
        ),
    ];
    for (name, config, mcp, state, why) in cases {
        let (home, d) = studio_stream(name, &config);
        let _cleanup = Cleanup(home.clone());
        let keys = home.join("keys");
        fs::create_dir_all(keys.join("mockingbird-studio-stream-key")).unwrap();
        fs::write(keys.join("mockingbird-studio-stream-key/yt"), "key").unwrap();
        let secret = json!({"client_id": "id", "client_secret": "s", "refresh_token": "r"});
        fs::write(keys.join("main"), secret.to_string()).unwrap();
        let env = [
            NONE,
            ("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keys.to_str().unwrap()),
            ("MOCKINGBIRD_STUDIO_GOOGLE", base.as_str()),
        ];
        let v = if mcp {
            let mut c = Client::start_env(&home, &env);
            c.call("stream_start", json!({"project": d})).0
        } else {
            cli_env(&home, &["stream-start", "--project", &d], &env).unwrap()
        };
        assert_eq!(v["encoder"]["state"], "live", "{name}: {v}");
        // Two of the encoder's status seconds, for the reader to ask if it would.
        std::thread::sleep(Duration::from_millis(2500));
        let s = cli_env(&home, &["stream-status"], &env).unwrap();
        let chat = &s["encoder"]["chat"];
        assert_eq!(chat["state"], state, "{name}: {chat}");
        assert_eq!(chat["count"], 0, "{name}: {chat}");
        if why.is_empty() {
            assert!(chat["error"].is_null(), "{name}: {chat}");
        } else {
            assert!(
                chat["error"].as_str().unwrap().contains(why),
                "{name}: {chat}"
            );
        }
        assert_eq!(
            chat.as_object().unwrap().len(),
            3,
            "state, count, error only: {chat}"
        );
        let v = cli_env(&home, &["stream-end", "--project", &d], &env).unwrap();
        assert_eq!(v["encoder"]["chat"]["state"], state, "{name}: {v}");
        let paths = fake.lock().unwrap().paths.clone();
        assert!(paths.is_empty(), "{name} asked Google: {paths:?}");
        prep_ended(&home, &v, 60);
        fs::remove_dir_all(&home).unwrap();
    }
}

/// How late each tick sounds against where it shows, in seconds, over the
/// `secs` seconds of `file` from `from`: positive is sound behind picture.
/// The picture's tick is the first frame whose white square is lit (the
/// test source's, a pixel inside it); the sound's is where the 1 kHz burst
/// ends the silence. Both are the file's own times.
fn tick_offsets(file: &Path, from: f64, secs: f64) -> Vec<f64> {
    let ffmpeg = |filter: [&str; 3]| {
        let out = Command::new("ffmpeg")
            .args([
                "-v",
                "info",
                "-nostats",
                "-copyts",
                "-ss",
                &from.to_string(),
            ])
            .args(["-t", &secs.to_string(), "-i"])
            .arg(file)
            .args(filter)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    let field = |line: &str, key: &str| {
        let rest = &line[line.find(key).unwrap() + key.len()..];
        rest.trim_start_matches([' ', '['])
            .split([' ', ']'])
            .next()
            .unwrap()
            .to_owned()
    };
    let mut was_lit = true;
    let mut shown = vec![];
    for line in ffmpeg(["-an", "-vf", "crop=2:2:120:120,showinfo"])
        .lines()
        .filter(|l| l.contains("pts_time:"))
    {
        let lit = field(line, "mean:").parse::<f64>().unwrap() > 220.0;
        if lit && !was_lit {
            shown.push(field(line, "pts_time:").parse::<f64>().unwrap());
        }
        was_lit = lit;
    }
    let heard: Vec<f64> = ffmpeg(["-vn", "-af", "silencedetect=n=-30dB:d=0.5"])
        .lines()
        .filter(|l| l.contains("silence_end:"))
        .map(|l| field(l, "silence_end:").parse().unwrap())
        .collect();
    shown
        .iter()
        .filter_map(|s| heard.iter().map(|h| h - s).find(|d| d.abs() < 0.4))
        .collect()
}

/// Prints, then asserts, that sound and picture line up within 10 ms over
/// the minute after the first two seconds of `file` and the minute before
/// the last two. `file` holds `secs` seconds.
fn assert_in_step(file: &Path, secs: f64) {
    let length: f64 = ffprobe(&["-show_entries", "format=duration"], file)
        .trim()
        .parse()
        .unwrap();
    eprintln!("recorded {length:.3} s of {secs} in {}", file.display());
    // The median, so one tick the filter caught early doesn't move it.
    let median = |v: &[f64]| {
        let mut v = v.to_vec();
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
    };
    let mut at = vec![];
    for (name, from) in [("start", 2.0), ("end", (length - 62.0).max(0.0))] {
        let v = tick_offsets(file, from, 60.0);
        let (lo, hi) = v
            .iter()
            .fold((f64::NAN, f64::NAN), |(l, h), &d| (l.min(d), h.max(d)));
        eprintln!(
            "{name}: {} ticks from {from:.0} s, sound is a median {:.1} ms behind (min {:.1}, max {:.1})",
            v.len(),
            median(&v) * 1e3,
            lo * 1e3,
            hi * 1e3,
        );
        at.push((name, v.len(), median(&v)));
    }
    eprintln!(
        "drift over {length:.0} s: {:.1} ms",
        (at[1].2 - at[0].2) * 1e3
    );
    assert!(length >= secs - 1.0, "only {length:.3} s of {secs}");
    for (name, ticks, a) in at {
        assert!(ticks >= 50, "{name}: only {ticks} ticks matched");
        assert!(a.abs() < 0.010, "{name}: sound is {:.1} ms behind", a * 1e3);
    }
}

/// Issues #149 (E-S6) and #198: the test source recorded for two hours
/// (`MOCKINGBIRD_STUDIO_DRIFT_SECONDS` shortens it; at least 70 s), then how
/// late the tick sounds against where it shows, over the minute after the
/// first two seconds and the minute before the last two. Sound and picture
/// must line up within 10 ms at both ends, so the AAC priming has to be
/// trimmed from the file's times. Both ends are printed before anything is
/// asserted of them, and a run that fails keeps its recording.
#[test]
#[ignore]
fn sound_and_picture_stay_together_over_two_hours() {
    let secs: f64 =
        std::env::var("MOCKINGBIRD_STUDIO_DRIFT_SECONDS").map_or(7200.0, |s| s.parse().unwrap());
    let home = home("drift");
    let _cleanup = Cleanup(home.clone());
    let folder = record_test_source(&home, secs, &[]);
    command(&home, "stop", json!({}));
    wait_for("the encoder to stop", 60, || lock_free(&home));
    let file = folder.join("recording.mov");
    assert_in_step(&file, secs);
    fs::remove_dir_all(&home).unwrap();
}

/// Issue #201: the same of what's sent. ffmpeg's ingest on 127.0.0.1
/// copies it to a file, so the file's times are the stream's. Needs the
/// GPU, VideoToolbox and ffmpeg.
#[test]
#[ignore]
fn the_sent_sound_and_picture_stay_together() {
    let secs = 102.0;
    let home = home("sent");
    let _cleanup = Cleanup(home.clone());
    let file = home.join("sent.flv");
    let (url, mut ingest) = ffmpeg_ingest("key", &file);
    let keychain = platforms(&home, &[("youtube", &url, "key")]);
    let env = [
        ("MOCKINGBIRD_STUDIO_CAPTURE", "test"),
        ("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keychain.as_str()),
    ];
    let folder = home.join("s");
    fs::create_dir_all(&folder).unwrap();
    let out = run(&home, &["preview", "--on", "yes", "--json"], &env);
    assert!(out.status.success(), "{out:?}");
    command(
        &home,
        "record",
        json!({"folder": folder, "platforms": ["youtube"]}),
    );
    wait_for("the output live", 15, || {
        status(&home)["outputs"][0]["state"] == "live"
    });
    let mut s = Value::Null;
    wait_for("the recording", secs as u64 + 20, || {
        s = status(&home);
        let r = &s["recording"];
        r["seconds"].as_f64().unwrap_or(0.0) >= secs || !r["stopped"].is_null()
    });
    assert!(s["recording"]["stopped"].is_null(), "{s}");
    // A frame left out, or a reconnect, and the file isn't the stream.
    assert_eq!(s["outputs"][0]["state"], "live", "{s}");
    assert_eq!(s["outputs"][0]["dropped_frames"], 0, "{s}");
    command(&home, "stop", json!({}));
    wait_for("the encoder to stop", 30, || lock_free(&home));
    let mut ended = None;
    wait_for("ffmpeg to end", 30, || {
        ended = ingest.0.try_wait().unwrap();
        ended.is_some()
    });
    assert!(ended.unwrap().success(), "ffmpeg ended badly");
    assert_in_step(&file, secs);
    fs::remove_dir_all(&home).unwrap();
}

/// Issue #225: an encoder that stops answering while it closes isn't said to
/// be closing: it can't finish, and it's failed.
#[test]
fn a_hung_encoder_isnt_said_to_be_closing() {
    let home = home("hung-closing");
    let dir = home.join("encoder");
    fs::create_dir_all(&dir).unwrap();
    // This test holds the lock, as a hung encoder would.
    let lock = File::create(dir.join("lock")).unwrap();
    lock.lock().unwrap();
    fs::write(dir.join("lock"), std::process::id().to_string()).unwrap();
    let old = jiff::Timestamp::now() - jiff::SignedDuration::from_secs(60);
    let s = json!({"state": "live", "closing": true, "pid": std::process::id(), "updated": old});
    fs::write(dir.join("status.json"), s.to_string()).unwrap();
    let s = status(&home);
    assert_eq!(s["state"], "failed", "{s}");
    assert_eq!(s["closing"], false, "{s}");
}

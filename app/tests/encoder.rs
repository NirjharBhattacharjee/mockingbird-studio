//! The encoder process, driven through its files. It runs with no capture
//! and no encoder (`MOCKINGBIRD_STUDIO_CAPTURE=none`, debug builds only), so
//! these need no permission and no GPU.

mod common;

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
    let began = Instant::now();
    let s = cli(&home, &["preview", "--on", "yes"]).unwrap();
    let took = began.elapsed();
    eprintln!("preview state after {took:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(s["state"], "preview", "{s}");
    let pid = s["pid"].as_u64().unwrap();

    // A picture per layout, and it changes.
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
    assert!(e.contains(&format!("encoder runs (pid {pid})")), "{e}");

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

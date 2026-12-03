//! Issue #216: `make` from the command line and MCP, the look switch, and a
//! make job against the stream in both directions. A fake agent and a fake
//! mockingbird, as shell scripts: no model, no footage, no network.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::{BIN, Client};
use serde_json::{Value, json};

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A home whose agent and mockingbird are scripts: mockingbird answers the
/// greeting, and both then wait to be stopped.
fn home(name: &str) -> PathBuf {
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("make-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    script(&root.join("agent"), "exec sleep 600");
    script(
        &root.join("mockingbird"),
        r#"read line; echo '{"jsonrpc":"2.0","id":1,"result":{}}'; exec sleep 600"#,
    );
    fs::write(root.join("rec.mov"), "not video").unwrap();
    fs::write(
        root.join("config.toml"),
        format!(
            "mockingbird = {:?}\n[make]\nagent = [{:?}]\nplugin = \"/nowhere/plugin\"\n",
            root.join("mockingbird"),
            root.join("agent")
        ),
    )
    .unwrap();
    root
}

fn cli(home: &Path, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(BIN)
        .args(args)
        .arg("--json")
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .env("MOCKINGBIRD_STUDIO_OBS", home.join("no-obs.json"))
        .output()
        .unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn ok(home: &Path, args: &[&str]) -> Value {
    cli(home, args).unwrap_or_else(|e| panic!("{args:?}: {e}"))
}

fn err(home: &Path, args: &[&str]) -> String {
    cli(home, args).expect_err(&format!("{args:?} should fail"))
}

fn rec(home: &Path) -> String {
    home.join("rec.mov").to_str().unwrap().to_string()
}

/// The make's status once `done` holds, or a panic after 20 seconds.
fn wait(home: &Path, id: &str, done: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let s = ok(home, &["make-status", "--id", id]);
        if done(&s) {
            return s;
        }
        assert!(Instant::now() < end, "{s}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_look_switch_is_the_persons_and_make_waits_for_it() {
    let home = home("look");
    let line = "Why the build broke";
    let e = err(&home, &["make", &rec(&home), line]);
    assert!(e.contains("Studio picks the look"), "{e}");

    let v = ok(&home, &["look-setting", "--on", "yes"]);
    assert_eq!(
        (v["studio_picks"].clone(), v["via"].clone()),
        (json!(true), json!("cli"))
    );
    assert!(v["at_ms"].as_u64().unwrap() > 0);

    // Over MCP it's the person's approval: their words, or nothing changes.
    ok(&home, &["look-setting", "--on", "no"]);
    let mut c = Client::start(&home);
    let r = c.request(
        "tools/call",
        json!({"name": "look_setting", "arguments": {"on": "yes"}}),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert_eq!(ok(&home, &["look-setting"])["studio_picks"], false);
    let (v, _) = c.call(
        "look_setting",
        json!({"on": "yes", "note": "yes, pick the look yourself"}),
    );
    assert_eq!(v["via"], "mcp");
    assert_eq!(v["note"], "yes, pick the look yourself");
    // Saved in Studio's own settings, outside every video's folder.
    let saved: Value = serde_json::from_slice(&fs::read(home.join("look.json")).unwrap()).unwrap();
    assert_eq!(saved, v);

    for (flag, value) in [("--layout", "wide"), ("--length", "60-30")] {
        let e = err(&home, &["make", &rec(&home), line, flag, value]);
        assert!(e.contains(&flag[2..]), "{e}");
    }
    let e = err(&home, &["make", "/nowhere.mov", line]);
    assert!(e.contains("isn't a file"), "{e}");
    for blank in ["", "   "] {
        let e = err(&home, &["make", &rec(&home), blank]);
        assert!(e.contains("needs line"), "{e}");
    }

    // Over MCP a make is the person's ask: their words, or no job.
    let r = c.request(
        "tools/call",
        json!({"name": "make", "arguments": {"recording": rec(&home), "line": line}}),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(!home.join("jobs").exists());
}

#[test]
fn a_make_runs_as_a_job_and_cancels() {
    let home = home("cancel");
    ok(&home, &["look-setting", "--on", "yes"]);
    let v = ok(
        &home,
        &[
            "make",
            &rec(&home),
            "Why the build broke",
            "--layout",
            "9:16",
            "--length",
            "20-40",
        ],
    );
    let id = v["job"]["id"].as_str().unwrap().to_string();
    let folder = PathBuf::from(v["folder"].as_str().unwrap());
    assert_eq!(v["job"]["kind"], "make");

    // The fake agent is in the story step until it's stopped.
    let s = wait(&home, &id, |s| s["state"] == "story");
    assert_eq!(s["job"]["state"], "running");
    let brief: Value =
        serde_json::from_slice(&fs::read(folder.join("brief.json")).unwrap()).unwrap();
    assert_eq!(brief["layout"], "9:16");
    assert_eq!(brief["length"], json!({"min_s": 20.0, "max_s": 40.0}));
    let asked = s["recent"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["what"] == "asked for this video");
    assert!(
        asked.unwrap()["why"]
            .as_str()
            .unwrap()
            .contains("\"via\":\"cli\""),
        "{s}"
    );

    // A stream doesn't start while it runs.
    let d = home.join("s");
    let d = d.to_str().unwrap();
    ok(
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
    );
    let e = err(&home, &["stream-start", "--project", d]);
    assert!(e.contains(&format!("make job {id}")), "{e}");
    assert!(!home.join("live").exists());

    ok(&home, &["job-cancel", "--id", &id]);
    let s = wait(&home, &id, |s| s["job"]["state"] == "cancelled");
    assert_eq!(s["state"], "cancelled");
    assert!(s["video"].is_null());
}

#[test]
fn no_make_starts_while_live() {
    let home = home("live");
    ok(&home, &["look-setting", "--on", "yes"]);
    let d = home.join("s");
    let d = d.to_str().unwrap();
    ok(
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
    );
    ok(&home, &["stream-start", "--project", d]);
    let e = err(&home, &["make", &rec(&home), "Why the build broke"]);
    assert!(e.contains("no video is made during a stream"), "{e}");
    assert!(!home.join("videos").exists());
}

#[test]
fn a_make_that_cant_start_mockingbird_fails_saying_so() {
    let home = home("fail");
    fs::remove_file(home.join("mockingbird")).unwrap();
    ok(&home, &["look-setting", "--on", "yes"]);
    let v = ok(&home, &["make", &rec(&home), "Why the build broke"]);
    let id = v["job"]["id"].as_str().unwrap().to_string();
    let s = wait(&home, &id, |s| s["job"]["state"] == "failed");
    assert_eq!(s["state"], "failed");
    assert!(
        s["fix"]
            .as_str()
            .unwrap()
            .contains("mockingbird isn't installed"),
        "{s}"
    );
}

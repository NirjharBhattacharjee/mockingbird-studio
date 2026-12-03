//! A stream from the command line and MCP: the plan, markers, suggestions,
//! one live stream at a time, and the runner holding jobs while it's live.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::{BIN, Client};
use serde_json::{Value, json};

fn home(name: &str) -> PathBuf {
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("live-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("config.toml"),
        "[tool.nap]\ncommand = [\"/bin/sh\", \"-c\", \"sleep {secs}\"]\n",
    )
    .unwrap();
    root
}

/// An OBS settings file that isn't there, so no test reaches a real OBS.
fn no_obs(home: &Path) -> PathBuf {
    home.join("no-obs.json")
}

fn cli(home: &Path, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(BIN)
        .args(args)
        .arg("--json")
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .env("MOCKINGBIRD_STUDIO_OBS", no_obs(home))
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

fn new_stream(home: &Path, name: &str) -> String {
    let dir = home.join(name);
    let d = dir.to_str().unwrap();
    ok(
        home,
        &[
            "project-new",
            "--dir",
            d,
            "--title",
            name,
            "--workflow",
            "live",
        ],
    );
    d.to_string()
}

fn recording(home: &Path) -> String {
    let rec = home.join("rec.mkv");
    fs::write(&rec, "not video").unwrap();
    rec.to_str().unwrap().to_string()
}

#[test]
fn a_stream_from_plan_to_end() {
    let home = home("stream");
    let d = new_stream(&home, "s1");

    // The plan, set twice: the item sent with its id keeps its tick.
    let items = r#"[{"title": "Show the build", "minutes": 15}, {"title": "Questions"}]"#;
    let v = ok(&home, &["plan-set", "--project", &d, "--items", items]);
    assert_eq!(v["plan"][1]["id"], 2);
    let e = err(
        &home,
        &[
            "plan-set",
            "--project",
            &d,
            "--items",
            r#"[{"title": "Long", "minutes": 1441}]"#,
        ],
    );
    assert!(e.contains("at most 1440 minutes"), "{e}");
    ok(&home, &["plan-tick", "--project", &d, "--id", "1"]);
    let items = r#"[{"id": 1, "title": "Show the new build"}, {"title": "Wrap up"}]"#;
    let v = ok(&home, &["plan-set", "--project", &d, "--items", items]);
    assert_eq!(v["plan"][0]["title"], "Show the new build");
    assert!(v["plan"][0]["done"].is_string(), "{v}");
    assert_eq!(v["plan"][1]["id"], 3);
    assert!(v["plan"][1]["done"].is_null());
    let v = ok(
        &home,
        &["plan-tick", "--project", &d, "--id", "1", "--undo"],
    );
    assert!(v["plan"][0]["done"].is_null());

    // Nothing is marked before the stream starts.
    assert!(err(&home, &["mark", "--minutes", "3", "--project", &d]).contains("stream_start"));
    ok(&home, &["stream-start", "--project", &d]);
    assert_eq!(fs::read_to_string(home.join("live")).unwrap(), d);

    // A second stream is refused while one is live.
    let d2 = new_stream(&home, "s2");
    let e = err(&home, &["stream-start", "--project", &d2]);
    assert!(e.contains("is live"), "{e}");

    // mark with no project finds the live stream; via is the layer's.
    let m = ok(
        &home,
        &["mark", "--minutes", "3", "--label", "the demo worked"],
    );
    assert_eq!(m["marker"]["id"], 1);
    assert_eq!(m["marker"]["via"], "cli");
    assert_eq!(m["project"], d);
    let obs = no_obs(&home);
    let mut c = Client::start_env(&home, &[("MOCKINGBIRD_STUDIO_OBS", obs.to_str().unwrap())]);
    let (m, _) = c.call("mark", json!({"minutes": 1}));
    assert_eq!(m["marker"]["via"], "mcp");
    assert!(m["marker"]["at"].is_string());
    for bad in ["2", "0", "10"] {
        let e = err(&home, &["mark", "--minutes", bad]);
        assert!(e.contains("1, 3 or 5"), "{bad}: {e}");
    }

    // A marker changed, then one removed.
    let v = ok(
        &home,
        &[
            "marker-set",
            "--id",
            "2",
            "--minutes",
            "5",
            "--label",
            "late",
        ],
    );
    assert_eq!(v["markers"][1]["minutes"], 5);
    assert_eq!(v["markers"][1]["label"], "late");
    assert!(err(&home, &["marker-set", "--id", "2", "--minutes", "4"]).contains("1, 3 or 5"));
    let v = ok(&home, &["marker-remove", "--id", "1"]);
    assert_eq!(v["markers"].as_array().unwrap().len(), 1);
    assert_eq!(v["markers"][0]["id"], 2);
    assert!(err(&home, &["marker-remove", "--id", "1"]).contains("no marker 1"));
    // The next marker never reuses a removed id.
    assert_eq!(ok(&home, &["mark", "--minutes", "1"])["marker"]["id"], 3);

    // Suggestions: one line, 200 characters at most.
    let (v, _) = c.call(
        "suggest",
        json!({"text": "25 minutes on item 2, planned 10."}),
    );
    assert_eq!(
        v["suggestions"][0]["text"],
        "25 minutes on item 2, planned 10."
    );
    for bad in ["two\nlines", &"x".repeat(201), " "] {
        assert!(cli(&home, &["suggest", "--text", bad]).is_err(), "{bad:?}");
    }

    // status shows the stream's state, plan and markers.
    let s = ok(&home, &["status", "--project", &d]);
    assert_eq!(s["stream"]["live"]["state"], "live");
    assert_eq!(s["stream"]["plan"].as_array().unwrap().len(), 2);
    assert_eq!(s["stream"]["markers"].as_array().unwrap().len(), 2);
    let st = ok(&home, &["stream-status"]);
    assert_eq!(st["project"], d);
    assert!(st["seconds"].is_number());

    // stream_end needs the recording, then frees the live file.
    assert!(err(&home, &["stream-end", "--project", &d]).contains("recording"));
    let rec = recording(&home);
    let v = ok(&home, &["stream-end", "--project", &d, "--recording", &rec]);
    assert_eq!(v["live"]["state"], "ended");
    assert_eq!(v["live"]["recording"], rec.as_str());
    assert!(!home.join("live").exists());
    assert!(err(&home, &["mark", "--minutes", "1"]).contains("no stream is live"));
    assert!(err(&home, &["mark", "--minutes", "1", "--project", &d]).contains("ended"));
    assert!(err(&home, &["stream-start", "--project", &d]).contains("ended"));
    // Markers still change until the cuts are made, once no prep job is
    // cutting them. The runner may have failed it already: it's no video.
    let prep = v["prep"]["id"].as_str().unwrap().to_string();
    let _ = cli(&home, &["job-cancel", "--id", &prep]);
    let end = Instant::now() + Duration::from_secs(10);
    while ["queued", "running"].contains(&job_state(&home, &prep).as_str()) {
        assert!(Instant::now() < end, "the prep job never stopped");
        std::thread::sleep(Duration::from_millis(100));
    }
    ok(
        &home,
        &["marker-set", "--project", &d, "--id", "3", "--label", ""],
    );

    // Now the other stream can start. A project without cuts can't.
    ok(&home, &["stream-start", "--project", &d2]);
    ok(
        &home,
        &["stream-end", "--project", &d2, "--recording", &rec],
    );
    let film = home.join("film");
    let f = film.to_str().unwrap();
    ok(&home, &["project-new", "--dir", f, "--title", "Film"]);
    assert!(err(&home, &["stream-start", "--project", f]).contains("cuts"));
}

#[test]
fn a_stale_live_file_is_reported_and_cleared() {
    let home = home("stale");
    let d = new_stream(&home, "gone");
    ok(&home, &["stream-start", "--project", &d]);
    fs::remove_dir_all(&d).unwrap();

    let st = ok(&home, &["stream-status"]);
    assert_eq!(st["stale"], d.as_str());
    let j = ok(&home, &["jobs"]);
    assert!(
        j["held"].as_str().unwrap().contains("no project.toml"),
        "{j}"
    );
    let other = new_stream(&home, "next");
    assert!(err(&home, &["stream-start", "--project", &other]).contains("stream_end"));

    // The folder's name alone doesn't clear it: the full path does.
    assert!(cli(&home, &["stream-end", "--project", "gone"]).is_err());
    assert!(home.join("live").exists());
    let v = ok(&home, &["stream-end", "--project", &d]);
    assert!(v["cleared"].is_string(), "{v}");
    assert!(!home.join("live").exists());
    assert!(ok(&home, &["jobs"])["held"].is_null());
}

fn job_state(home: &Path, id: &str) -> String {
    ok(home, &["job", "--id", id])["state"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn the_runner_holds_jobs_while_a_stream_is_live() {
    let home = home("hold");
    let d = new_stream(&home, "s");
    ok(&home, &["stream-start", "--project", &d]);
    let args = [
        "job-start",
        "--kind",
        "tool",
        "--tool",
        "nap",
        "--values",
        "secs=0",
    ];
    let id = ok(&home, &args)["id"].as_str().unwrap().to_string();

    // Long enough for a free runner to have started and finished it.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(job_state(&home, &id), "queued");
    let j = ok(&home, &["jobs"]);
    assert!(j["held"].as_str().unwrap().contains("is live"), "{j}");

    ok(
        &home,
        &[
            "stream-end",
            "--project",
            &d,
            "--recording",
            &recording(&home),
        ],
    );
    let end = Instant::now() + Duration::from_secs(20);
    while job_state(&home, &id) != "done" {
        assert!(
            Instant::now() < end,
            "the job never started after the stream ended"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn stream_start_waits_for_a_running_post() {
    let home = home("post");
    let d = new_stream(&home, "s");
    // A youtube job as the runner would leave it while it posts.
    let job = home.join("jobs/20261201-140000-0001");
    fs::create_dir_all(&job).unwrap();
    fs::write(
        job.join("job.toml"),
        "id = \"20261201-140000-0001\"\nkind = \"youtube\"\ntool = \"upload\"\ncommand = []\n\
         state = \"running\"\ncreated = \"2026-12-01T14:00:00Z\"\n",
    )
    .unwrap();
    let e = err(&home, &["stream-start", "--project", &d]);
    assert!(e.contains("youtube job 20261201-140000-0001"), "{e}");
    assert!(!home.join("live").exists());
}

#[test]
fn stream_end_after_a_crash_only_removes_the_file() {
    let home = home("crash");
    let d = new_stream(&home, "s");
    ok(&home, &["stream-start", "--project", &d]);
    ok(
        &home,
        &[
            "stream-end",
            "--project",
            &d,
            "--recording",
            &recording(&home),
        ],
    );
    // As if stream_end died between writing [live] and removing the file.
    fs::write(home.join("live"), &d).unwrap();
    let v = ok(&home, &["stream-end", "--project", &d]);
    assert_eq!(v["live"]["state"], "ended");
    assert!(!home.join("live").exists());
    assert!(err(&home, &["stream-end", "--project", &d]).contains("already ended"));
}

#[test]
fn stream_start_names_the_jobs_still_running() {
    let home = home("running");
    let d = new_stream(&home, "s");
    let args = [
        "job-start",
        "--kind",
        "tool",
        "--tool",
        "nap",
        "--values",
        "secs=30",
    ];
    let id = ok(&home, &args)["id"].as_str().unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(20);
    while job_state(&home, &id) != "running" {
        assert!(Instant::now() < end, "the job never started");
        std::thread::sleep(Duration::from_millis(100));
    }
    let v = ok(&home, &["stream-start", "--project", &d]);
    assert_eq!(v["running"], json!([{"kind": "tool", "id": id}]));
    ok(&home, &["job-cancel", "--id", &id]);
}

#[test]
fn the_runner_checks_the_live_file_under_its_lock() {
    let home = home("lock");
    // Hold the lock stream_start holds, so the runner waits on it.
    let lock = fs::File::create(home.join("live.lock")).unwrap();
    lock.lock().unwrap();
    let args = [
        "job-start",
        "--kind",
        "tool",
        "--tool",
        "nap",
        "--values",
        "secs=0",
    ];
    let id = ok(&home, &args)["id"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(job_state(&home, &id), "queued");

    // The file is written while the runner waits: once it gets the lock, it
    // sees the file and starts nothing.
    fs::write(home.join("live"), home.join("s").to_str().unwrap()).unwrap();
    drop(lock);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(job_state(&home, &id), "queued");

    fs::remove_file(home.join("live")).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while job_state(&home, &id) != "done" {
        assert!(Instant::now() < end, "the job never started");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_encoder_bench_waits_while_live() {
    let home = home("encoder");
    fs::write(home.join("live"), home.join("s").to_str().unwrap()).unwrap();
    let out = Command::new(BIN)
        .args(["encoder", "--bench", "1", "--source", "test"])
        .env("MOCKINGBIRD_STUDIO_HOME", &home)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(e.contains("can't start now"), "{e}");
    // The encoder process itself, as `preview` starts it, waits too.
    let out = Command::new(BIN)
        .arg("encoder")
        .env("MOCKINGBIRD_STUDIO_HOME", &home)
        .env("MOCKINGBIRD_STUDIO_CAPTURE", "none")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(e.contains("can't start now"), "{e}");
    assert!(!home.join("encoder/status.json").exists());
}

#[test]
fn a_poll_planned_on_the_cli_runs_over_mcp() {
    let home = home("poll");
    let d = new_stream(&home, "p1");
    ok(
        &home,
        &[
            "plan-set",
            "--project",
            &d,
            "--items",
            r#"[{"title": "Q&A"}]"#,
        ],
    );
    let set = |polls: &str| cli(&home, &["poll-set", "--project", &d, "--polls", polls]);
    let e = set(r#"[{"question": "What next?", "options": ["Shorts"]}]"#).unwrap_err();
    assert!(e.contains("2 to 4 options, not 1"), "{e}");
    let e = set(r#"[{"question": "Q", "options": ["A", "B"], "section": 9}]"#).unwrap_err();
    assert!(e.contains("no plan item 9"), "{e}");
    let v = set(
        r#"[{"question": "What next?", "options": ["Shorts", "Chat replay", "Thumbnails"],
            "section": 1, "seconds": 60}, {"question": "Gone?", "options": ["y", "n"]}]"#,
    )
    .unwrap();
    assert_eq!(v["polls"][1]["id"], 2);
    // Set again: poll 2 is dropped, poll 1 kept.
    let v = set(r#"[{"id": 1, "question": "What next?", "options": ["Shorts", "Chat replay", "Thumbnails"], "section": 1}]"#)
        .unwrap();
    assert_eq!(v["polls"].as_array().unwrap().len(), 1);
    assert_eq!(v["polls"][0]["id"], 1);
    assert_eq!(v["polls"][0]["options"][2], "Thumbnails");

    let e = err(&home, &["poll-start", "--project", &d, "--id", "1"]);
    assert!(e.contains("only while the stream is live"), "{e}");
    ok(&home, &["stream-start", "--project", &d]);

    let obs = no_obs(&home);
    let both = [
        "poll-start",
        "--id",
        "1",
        "--question",
        "Q",
        "--options",
        "a",
        "b",
    ];
    let e = err(&home, &both);
    assert!(e.contains("not both"), "{e}");
    let mut c = Client::start_env(&home, &[("MOCKINGBIRD_STUDIO_OBS", obs.to_str().unwrap())]);
    let (v, _) = c.call("poll_start", json!({"id": 1}));
    let opened = v["poll"]["opened"].as_str().unwrap().to_string();
    let e = err(
        &home,
        &[
            "poll-start",
            "--question",
            "Another?",
            "--options",
            "y",
            "n",
        ],
    );
    assert!(e.contains("poll 1 is still open"), "{e}");

    let line = |id: &str, name: &str, text: &str| {
        json!({"at": opened, "platform": "youtube", "author_id": id, "author": name, "text": text})
            .to_string()
            + "\n"
    };
    let chat = [
        line("UCa", "Rifat", "1"),
        line("UCa", "Rifat", "2"),
        line("UCb", "Rifat", "2"),
        line("UCc", "Mim", "3"),
    ]
    .concat();
    fs::write(Path::new(&d).join("chat.jsonl"), chat).unwrap();
    let (v, _) = c.call("poll_end", json!({}));
    assert_eq!(v["poll"]["votes"], json!([0, 2, 1]));
    let e = err(&home, &["poll-end"]);
    assert!(e.contains("no poll is open"), "{e}");
    let toml = fs::read_to_string(Path::new(&d).join("project.toml")).unwrap();
    assert!(toml.contains("votes = [0, 2, 1]"), "{toml}");
    let e = set(r#"[{"id": 1, "question": "Changed", "options": ["a", "b"]}]"#).unwrap_err();
    assert!(e.contains("poll 1 has already run"), "{e}");
    // Set with none: the result stays.
    let v = set("[]").unwrap();
    assert_eq!(v["polls"][0]["votes"], json!([0, 2, 1]));

    // An ad hoc poll from the CLI, then the stream ends.
    let v = ok(
        &home,
        &["poll-start", "--question", "Again?", "--options", "y", "n"],
    );
    assert_eq!(v["poll"]["id"], 2);
    ok(&home, &["poll-end"]);
    // One left open is closed and counted by the stream's end.
    ok(
        &home,
        &["poll-start", "--question", "Last?", "--options", "y", "n"],
    );
    let rec = recording(&home);
    ok(&home, &["stream-end", "--project", &d, "--recording", &rec]);
    let toml = fs::read_to_string(Path::new(&d).join("project.toml")).unwrap();
    assert_eq!(toml.matches("closed = ").count(), 3, "{toml}");
}

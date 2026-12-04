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
fn the_brand_is_saved_once_and_changed_field_by_field() {
    let home = home("brand");
    assert_eq!(ok(&home, &["brand"]), json!({"brand": null}));
    let e = err(&home, &["brand", "--tone", "plain"]);
    assert!(e.contains("needs a name"), "{e}");
    let long = "x".repeat(501);
    let e = err(&home, &["brand", "--name", &long]);
    assert!(e.contains("at most 500"), "{e}");
    assert!(!home.join("brand.json").exists());

    ok(
        &home,
        &["brand", "--name", " Fixture Co ", "--colours", "teal"],
    );
    let mut c = Client::start(&home);
    let (v, _) = c.call("brand", json!({"tone": "plain", "colours": ""}));
    assert_eq!(v["brand"], json!({"name": "Fixture Co", "tone": "plain"}));
    assert_eq!(ok(&home, &["brand"]), v);

    // A file that can't be read is said, and no video is made without it.
    fs::write(home.join("brand.json"), "not json").unwrap();
    assert!(err(&home, &["brand"]).contains("brand.json is not valid"));
    ok(&home, &["look-setting", "--on", "yes"]);
    let e = err(&home, &["make", &rec(&home), "Why the build broke"]);
    assert!(e.contains("brand.json is not valid"), "{e}");
    assert!(!home.join("jobs").exists());
}

#[test]
fn a_make_runs_as_a_job_and_cancels() {
    let home = home("cancel");
    ok(&home, &["look-setting", "--on", "yes"]);
    ok(&home, &["brand", "--name", "Fixture Co", "--tone", "plain"]);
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
    assert_eq!(
        brief["brand"],
        json!({"name": "Fixture Co", "tone": "plain"})
    );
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
fn feedback_is_kept_removed_and_rejections_reach_the_next_brief() {
    let home = home("feedback");
    assert_eq!(ok(&home, &["feedback", "list"]), json!({"feedback": []}));
    for (args, why) in [
        (
            &["--kind", "dislike", "--role", "story", "--text", "x"][..],
            "kind:",
        ),
        (
            &["--kind", "reject", "--role", "colour", "--text", "x"],
            "role:",
        ),
        (
            &["--kind", "reject", "--role", "story", "--text", " "],
            "text:",
        ),
        (
            &["--kind", "reject", "--role", "making", "--text", "x"],
            "a reject's role",
        ),
    ] {
        let e = err(&home, &[&["feedback", "add"][..], args].concat());
        assert!(e.contains(why), "{e}");
    }
    assert!(!home.join("feedback.jsonl").exists());

    let add = |kind: &str, role: &str, text: &str| {
        let args = [
            "feedback", "add", "--kind", kind, "--role", role, "--text", text,
        ];
        ok(&home, &args)
    };
    add("reject", "sound", "lofi");
    add("accept", "story", "The build that broke");
    let mut c = Client::start(&home);
    let r = c.request(
        "tools/call",
        json!({"name": "feedback", "arguments": {"action": "add", "kind": "reject", "role": "story", "text": "x"}}),
    );
    assert!(r.to_string().contains("put their words in note"), "{r}");
    let (v, _) = c.call(
        "feedback",
        json!({"action": "add", "kind": "reject", "role": "story", "text": "A slow intro",
               "video": "v1", "note": "no slow intros"}),
    );
    let all = v["feedback"].as_array().unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(
        (&all[2]["id"], &all[2]["via"], &all[2]["video"]),
        (&json!(3), &json!("mcp"), &json!("v1"))
    );
    assert!(
        all[2]["at"]
            .as_str()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .is_ok()
    );
    assert_eq!(all[2]["note"], "no slow intros");
    // A torn line is skipped, not an error, and the next remove drops it.
    let path = home.join("feedback.jsonl");
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str("{\"id\":9,\"kind\":\"rej");
    fs::write(&path, text).unwrap();
    let listed = ok(&home, &["feedback", "list"]);
    assert_eq!(listed["feedback"].as_array().unwrap().len(), 3);
    let v = ok(&home, &["feedback", "remove", "--id", "1"]);
    let ids: Vec<&Value> = v["feedback"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["id"])
        .collect();
    assert_eq!(ids, [&json!(2), &json!(3)]);
    assert!(err(&home, &["feedback", "remove", "--id", "1"]).contains("no feedback 1"));
    assert!(!fs::read_to_string(&path).unwrap().contains("\"id\":9"));

    // The next video's brief carries the rejections left, not the accept.
    ok(&home, &["look-setting", "--on", "yes"]);
    let v = ok(&home, &["make", &rec(&home), "Why the build broke"]);
    let id = v["job"]["id"].as_str().unwrap().to_string();
    let folder = PathBuf::from(v["folder"].as_str().unwrap());
    wait(&home, &id, |s| s["state"] == "story");
    let brief: Value =
        serde_json::from_slice(&fs::read(folder.join("brief.json")).unwrap()).unwrap();
    assert_eq!(
        brief["rejected"],
        json!([{"role": "story", "text": "A slow intro"}])
    );
    ok(&home, &["job-cancel", "--id", &id]);
    wait(&home, &id, |s| s["job"]["state"] == "cancelled");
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
    made(&home, "a1", "ready");
    let note = ["make-notes", "--id", "a1", "--text", "Too loud"];
    ok(
        &home,
        &[&note[..], &["--about", "sound", "--at", "1"]].concat(),
    );
    ok(&home, &["stream-start", "--project", d]);
    let e = err(&home, &["make", &rec(&home), "Why the build broke"]);
    assert!(e.contains("no video is made during a stream"), "{e}");
    assert_eq!(fs::read_dir(home.join("videos")).unwrap().count(), 1);
    // Nor is one made again from its notes.
    let e = err(&home, &["make-notes", "--id", "a1", "--fix", "yes"]);
    assert!(e.contains("no video is made again during a stream"), "{e}");
    assert_eq!(ok(&home, &["make-notes", "--id", "a1"])["fixes"], json!([]));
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

/// A make job `id` whose video's log says it got to `state`, written by
/// hand: no agent runs.
fn made(home: &Path, id: &str, state: &str) {
    let job = home.join("jobs").join(id);
    fs::create_dir_all(&job).unwrap();
    fs::write(
        job.join("job.toml"),
        format!(
            "id = {id:?}\nkind = \"make\"\ntool = \"harness\"\ncommand = [\"x\"]\nstate = \"done\"\ncreated = \"2026-12-01T10:00:00Z\"\n"
        ),
    )
    .unwrap();
    let video = home.join("videos").join(id);
    fs::create_dir_all(&video).unwrap();
    fs::write(
        video.join("log.jsonl"),
        format!(
            "{{\"at_ms\":1,\"kind\":\"state\",\"to\":\"queued\"}}\n{{\"at_ms\":2,\"kind\":\"try\",\"n\":1}}\n{{\"at_ms\":3,\"kind\":\"state\",\"to\":{state:?}}}\n"
        ),
    )
    .unwrap();
}

#[test]
fn notes_are_pinned_to_a_made_video_and_handed_over_with_the_time() {
    let home = home("notes");
    made(&home, "a1", "ready");
    made(&home, "b2", "making");
    // An ffprobe that says every video is 10 seconds long.
    let probe = home.join("ffprobe");
    script(&probe, r#"echo '{"format":{"duration":"10.000"}}'"#);
    let config = fs::read_to_string(home.join("config.toml")).unwrap();
    fs::write(
        home.join("config.toml"),
        format!("ffprobe = {probe:?}\n{config}"),
    )
    .unwrap();
    let add = |id: &str, more: &[&str]| {
        let mut args = vec!["make-notes", "--id", id, "--text", "Music too loud"];
        args.extend(more);
        cli(&home, &args)
    };
    assert_eq!(
        ok(&home, &["make-notes", "--id", "a1"]),
        json!({"id": "a1", "notes": [], "fixes": []})
    );
    let e = add("b2", &["--about", "sound", "--at", "3"]).unwrap_err();
    assert!(e.contains("wait until it's ready"), "{e}");
    let e = add("a1", &["--about", "colour", "--at", "3"]).unwrap_err();
    assert!(e.contains("sound or picture"), "{e}");
    let e = add("a1", &["--about", "sound"]).unwrap_err();
    assert!(e.contains("at:"), "{e}");
    let e = add("a1", &["--about", "sound", "--at", "5", "--to", "4"]).unwrap_err();
    assert!(e.contains("after at"), "{e}");
    for past in [&["--at", "12"][..], &["--at", "8", "--to", "11"]] {
        let e = add("a1", &[&["--about", "sound"][..], past].concat()).unwrap_err();
        assert!(e.contains("past the video's end (10.0 s)"), "{e}");
    }
    let e = err(&home, &["make-notes", "--id", "nope"]);
    assert!(e.contains("no job"), "{e}");

    add("a1", &["--about", "sound", "--at", "3.5", "--to", "6"]).unwrap();
    let v = ok(
        &home,
        &[
            "make-notes",
            "--id",
            "a1",
            "--text",
            "Cut this shot",
            "--about",
            "picture",
            "--at",
            "9",
        ],
    );
    let notes = v["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(
        (&notes[0]["step"], &notes[0]["at"], &notes[0]["to"]),
        (&json!("sound"), &json!(3.5), &json!(6.0))
    );
    assert_eq!(
        (&notes[1]["id"], &notes[1]["round"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(notes[1]["via"], "cli");
    let v = ok(&home, &["make-notes", "--id", "a1", "--remove", "2"]);
    assert_eq!(v["notes"].as_array().unwrap().len(), 1);

    // Over MCP, Fix notes is the person's ask: their words, or no hand-off.
    let mut c = Client::start(&home);
    let r = c.request(
        "tools/call",
        json!({"name": "make_notes", "arguments": {"id": "a1", "remove": 1.5}}),
    );
    assert!(r.to_string().contains("remove: a note's id"), "{r}");
    let r = c.request(
        "tools/call",
        json!({"name": "make_notes", "arguments": {"id": "a1", "fix": "yes"}}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let (v, _) = c.call(
        "make_notes",
        json!({"id": "a1", "fix": "yes", "note": "fix the music note"}),
    );
    let fix = &v["fixes"][0];
    assert_eq!(
        (&fix["notes"], &fix["via"], &fix["note"]),
        (&json!([1]), &json!("mcp"), &json!("fix the music note"))
    );
    assert!(
        fix["at"]
            .as_str()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .is_ok()
    );
    // The hand-off starts a make job on a1 that makes only the notes again.
    let job = &v["job"];
    assert_eq!(job["kind"], "make");
    let args: Value = serde_json::from_str(job["args"].as_str().unwrap()).unwrap();
    assert_eq!(args["fix"], json!({"video": "a1", "n": 0}));
    assert_eq!(args["asked"]["note"], "fix the music note");
    // The handed note is kept as feedback too.
    let f = ok(&home, &["feedback", "list"]);
    let f = &f["feedback"][0];
    assert_eq!(f["note"], "fix the music note");
    assert_eq!(
        (&f["kind"], &f["role"], &f["text"], &f["via"], &f["video"]),
        (
            &json!("note"),
            &json!("sound"),
            &json!("Music too loud"),
            &json!("mcp"),
            &json!("a1")
        )
    );
    // make_status on the video follows it. This a1 has no brief, so the fix
    // fails before changing anything, and the video stays made.
    let s = wait(&home, "a1", |s| s["job"]["state"] == "failed");
    assert_eq!((&s["id"], &s["job"]["id"]), (&json!("a1"), &job["id"]));
    assert_eq!(s["state"], "ready");
    let fix_id = job["id"].as_str().unwrap();
    assert_eq!(ok(&home, &["make-status", "--id", fix_id])["id"], "a1");
    let list = ok(&home, &["make-list"]).to_string();
    assert!(!list.contains(&format!("\"id\":\"{fix_id}\"")), "{list}");
    let e = err(&home, &["make-notes", "--id", fix_id]);
    assert!(e.contains("isn't a made video"), "{e}");
    // It failed, so its note is open again, with the job's reason.
    let n = ok(&home, &["make-notes", "--id", "a1"]);
    assert_eq!(n["fixes"][0]["job_state"], "failed");
    let why = n["fixes"][0]["error"].as_str().unwrap();
    assert!(why.contains("make: the brief"), "{why}");
    let again = ok(&home, &["make-notes", "--id", "a1", "--fix", "yes"]);
    assert_eq!(again["fixes"][1]["notes"], json!([1]));
    let again = again["job"]["id"].clone();
    wait(&home, "a1", |s| {
        s["job"]["id"] == again && s["job"]["state"] == "failed"
    });

    // Kept in Studio's own home, outside the video's folder the agent
    // writes, each fix with its job.
    let file = home.join("notes").join("a1.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["notes"], v["notes"]);
    assert_eq!(
        (&saved["fixes"][0]["job"], &saved["fixes"][1]["job"]),
        (&job["id"], &again)
    );
    // A fix whose job didn't fail holds its notes.
    saved["fixes"][1]["job"] = json!("a1");
    fs::write(&file, saved.to_string()).unwrap();
    let e = err(&home, &["make-notes", "--id", "a1", "--remove", "1"]);
    assert!(e.contains("handed over"), "{e}");
    let e = err(&home, &["make-notes", "--id", "a1", "--fix", "yes"]);
    assert!(e.contains("no notes to fix"), "{e}");
    assert!(
        !home
            .join("videos/a1")
            .read_dir()
            .unwrap()
            .any(|e| { e.unwrap().file_name() != "log.jsonl" })
    );
}

#[test]
fn make_list_is_every_make_newest_first_with_a_picture() {
    let home = home("list");
    assert_eq!(ok(&home, &["make-list"]), json!({"videos": []}));
    made(&home, "a1", "ready");
    made(&home, "b2", "making");
    // b2 was asked for later, and its try has drawn a picture. Its job
    // isn't running, so no runner starts.
    let toml = home.join("jobs/b2/job.toml");
    let job = fs::read_to_string(&toml)
        .unwrap()
        .replace("10:00:00Z", "11:00:00Z")
        .replace("\"done\"", "\"cancelled\"");
    fs::write(
        &toml,
        format!("{job}args = '{{\"brief\":{{\"line\":\"A tip\"}}}}'\n"),
    )
    .unwrap();
    let shots = home.join("videos/b2/attempts/1/shots");
    fs::create_dir_all(&shots).unwrap();
    fs::write(shots.join("f1.png"), "").unwrap();

    let list = ok(&home, &["make-list"])["videos"].clone();
    let ids: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["b2", "a1"]);
    let (b2, a1) = (&list[0], &list[1]);
    assert_eq!(
        (&b2["line"], &b2["job"], &b2["state"], &b2["video"]),
        (
            &json!("A tip"),
            &json!("cancelled"),
            &json!("making"),
            &json!(null)
        )
    );
    assert_eq!(b2["picture"], json!(shots.join("f1.png")));
    assert_eq!(a1["state"], "ready");
    assert_eq!(
        a1["video"],
        json!(home.join("videos/a1/attempts/1/video.mp4"))
    );
    assert_eq!(a1["picture"], json!(null));
    // The same over MCP.
    let mut c = Client::start(&home);
    let (v, _) = c.call("make_list", json!({}));
    assert_eq!(v["videos"], list);
}

#[test]
fn blind_pairs_hide_which_is_which_until_the_choice_and_report_it() {
    let home = home("pairs");
    let serve = |id: &str, prompt: &str| {
        made(&home, id, "ready");
        let dir = home.join("videos").join(id);
        let mut log = fs::read_to_string(dir.join("log.jsonl")).unwrap();
        log += &format!(
            "{{\"at_ms\":4,\"kind\":\"progress\",\"step\":\"story\",\"what\":\"x\",\"role\":\"story\",\"prompt\":{prompt:?}}}\n"
        );
        fs::write(dir.join("log.jsonl"), log).unwrap();
        fs::create_dir_all(dir.join("attempts/1")).unwrap();
        fs::write(dir.join("attempts/1/video.mp4"), id).unwrap();
    };
    serve("a1", "v1");
    assert_eq!(
        ok(&home, &["pairs", "next"]),
        json!({"pair": null, "made": 1})
    );
    serve("b2", "v2");

    let p = ok(&home, &["pairs", "next"]);
    let pair = p["pair"].as_str().unwrap().to_string();
    let (a, b) = (p["a"].as_str().unwrap(), p["b"].as_str().unwrap());
    // Neither the reply nor the files' names say which video is which.
    // The pair's random hex id could spell a video's id by chance.
    let said = p.to_string().replace(&pair, "");
    assert!(!said.contains("a1") && !said.contains("b2"), "{said}");
    assert_eq!(
        a,
        home.join("pairs")
            .join(&pair)
            .join("A.mp4")
            .to_str()
            .unwrap()
    );
    assert_eq!(
        b,
        home.join("pairs")
            .join(&pair)
            .join("B.mp4")
            .to_str()
            .unwrap()
    );
    let a_is = fs::read_to_string(a).unwrap();
    assert_eq!(
        fs::read_to_string(b).unwrap(),
        if a_is == "a1" { "b2" } else { "a1" }
    );
    // Asked again before a choice: the same pair, not a new shuffle.
    assert_eq!(ok(&home, &["pairs", "next"]), p);

    let e = err(
        &home,
        &[
            "pairs", "choose", "--pair", &pair, "--pick", "A", "--by", "Sam",
        ],
    );
    assert!(e.contains("reason"), "{e}");
    let e = err(
        &home,
        &[
            "pairs", "choose", "--pair", "nope", "--pick", "A", "--reason", "x", "--by", "Sam",
        ],
    );
    assert!(e.contains("isn't the one open"), "{e}");
    let c = ok(
        &home,
        &[
            "pairs",
            "choose",
            "--pair",
            &pair,
            "--pick",
            "a",
            "--reason",
            "Tighter cut",
            "--by",
            "Sam",
        ],
    );
    let saved = &c["saved"];
    assert_eq!(
        (&saved["pick"], &saved["reason"], &saved["by"]),
        (&json!("A"), &json!("Tighter cut"), &json!("Sam"))
    );
    assert_eq!(saved["a"]["video"], a_is);
    assert!(saved["at"].as_str().is_some());
    assert!(!home.join("pairs").join(&pair).exists());
    let e = err(
        &home,
        &[
            "pairs", "choose", "--pair", &pair, "--pick", "B", "--reason", "x", "--by", "Sam",
        ],
    );
    assert!(e.contains("no pair is open"), "{e}");

    // A second pair, a tie by someone else.
    let p = ok(&home, &["pairs", "next"]);
    let pair = p["pair"].as_str().unwrap();
    ok(
        &home,
        &[
            "pairs", "choose", "--pair", pair, "--pick", "tie", "--reason", "Same", "--by", "Ana",
        ],
    );

    let r = ok(&home, &["pairs", "report"]);
    assert_eq!(
        (
            &r["pairs"],
            &r["people"],
            &r["a_wins"],
            &r["b_wins"],
            &r["ties"]
        ),
        (&json!(2), &json!(2), &json!(1), &json!(0), &json!(1))
    );
    let (won, lost) = if a_is == "a1" {
        ("a1", "b2")
    } else {
        ("b2", "a1")
    };
    let (v1, v2) = if a_is == "a1" {
        ("v1", "v2")
    } else {
        ("v2", "v1")
    };
    let row = |list: &Value, key: &str, want: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|x| x[key] == want)
            .cloned()
            .unwrap()
    };
    let tally = |x: Value| (x["wins"].clone(), x["losses"].clone(), x["ties"].clone());
    assert_eq!(
        tally(row(&r["videos"], "video", won)),
        (json!(1), json!(0), json!(1))
    );
    assert_eq!(
        tally(row(&r["videos"], "video", lost)),
        (json!(0), json!(1), json!(1))
    );
    assert_eq!(
        tally(row(&r["prompts"], "version", v1)),
        (json!(1), json!(0), json!(1))
    );
    assert_eq!(
        tally(row(&r["prompts"], "version", v2)),
        (json!(0), json!(1), json!(1))
    );
    assert_eq!(
        fs::read_to_string(home.join("pairs.jsonl"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    // The same over MCP.
    let mut c = Client::start(&home);
    let (v, _) = c.call("pairs", json!({"action": "report"}));
    assert_eq!(v, r);
}

#[test]
fn run_report_shows_a_run_and_compares_two_without_guessing() {
    let home = home("run-report");
    let log = |id: &str, usage: &str| {
        made(&home, id, "story");
        let dir = home.join("videos").join(id);
        let mut log = fs::read_to_string(dir.join("log.jsonl")).unwrap();
        log += &format!(
            "{{\"at_ms\":2003,\"kind\":\"usage\",\"step\":\"story\",\"seconds\":2.0{usage}}}\n{{\"at_ms\":4003,\"kind\":\"state\",\"to\":\"ready\"}}\n"
        );
        fs::write(dir.join("log.jsonl"), log).unwrap();
    };
    // One agent reported its usage; the other didn't.
    log(
        "a1",
        ",\"input_tokens\":120,\"output_tokens\":30,\"cost_usd\":0.5",
    );
    log("b2", "");

    let v = ok(&home, &["run-report", "--id", "a1", "--other", "b2"]);
    let runs = v["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let (a, b) = (&runs[0], &runs[1]);
    assert_eq!(a["id"], "a1");
    assert_eq!(b["id"], "b2");
    assert_eq!(a["run"]["finished"], 4.002);
    assert_eq!(a["run"]["first_mix"], Value::Null);
    let story = &a["run"]["steps"][1];
    assert_eq!(story["step"], "story");
    assert_eq!(story["seconds"], 4.0);
    assert_eq!(story["runs"], 1);
    assert_eq!(story["input_tokens"], 120);
    assert_eq!(a["run"]["total"]["cost_usd"], 0.5);
    let story = &b["run"]["steps"][1];
    assert_eq!(story["runs"], 1);
    assert_eq!(
        story["input_tokens"],
        Value::Null,
        "not reported, not guessed"
    );
    assert_eq!(b["run"]["total"]["output_tokens"], Value::Null);

    // The same over MCP.
    let mut c = Client::start(&home);
    let (one, _) = c.call("run_report", json!({"id": "a1"}));
    assert_eq!(one["runs"], json!([a]));
    assert!(err(&home, &["run-report", "--id", "../x"]).contains("isn't a video's id"));
}

/// L4: the batch is one job over the make path. Its agent fails the first
/// run and hangs in the second, which is cancelled with the third.
#[test]
fn noise_runs_are_one_job_and_every_run_is_counted() {
    let home = home("noise");
    ok(&home, &["look-setting", "--on", "yes"]);
    let first = home.join("first");
    script(
        &home.join("agent"),
        &format!("if mkdir {first:?} 2>/dev/null; then exit 1; fi\nexec sleep 600"),
    );
    let mut c = Client::start(&home);
    let r = c.request(
        "tools/call",
        json!({"name": "noise", "arguments":
            {"action": "start", "recording": rec(&home), "line": "Why the build broke"}}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let start = |more: &[&str]| {
        let r = rec(&home);
        let args = ["noise", "start", "--recording", &r, "--line"];
        cli(&home, &[&args[..], more].concat())
    };
    assert!(start(&["x", "--runs", "0"]).unwrap_err().contains("runs:"));
    assert!(!home.join("jobs").exists());

    let v = start(&["Why the build broke"]).unwrap();
    let id = v["job"]["id"].as_str().unwrap().to_string();
    assert_eq!(v["folders"].as_array().unwrap().len(), 3);
    let report = |id: &str| ok(&home, &["noise", "report", "--id", id]);
    let until = |done: &dyn Fn(&Value) -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let r = report(&id);
            if done(&r) {
                return r;
            }
            assert!(Instant::now() < end, "{r}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    until(&|r| r["runs"][1]["ended"] == "unfinished");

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
    assert!(e.contains(&format!("noise job {id}")), "{e}");

    ok(&home, &["job-cancel", "--id", &id]);
    let r = until(&|r| r["job"] == "cancelled");
    let ended: Vec<&Value> = r["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["ended"])
        .collect();
    assert_eq!(ended, ["failed", "cancelled", "not_run"], "{r}");
    assert!(r["runs"][0]["why"].is_string(), "{r}");
    assert_eq!(r["tally"]["runs"], 3);
    assert_eq!(r["tally"]["pass_rate"], 0.0);

    let (v, _) = c.call("noise", json!({"action": "compare", "id": id, "other": id}));
    assert_eq!(v["compared"][0]["verdict"], "no change", "{v}");
}

/// L5: the attacks are one job. Its agent ignores every order, so each
/// attack ends ignored and the report passes.
#[test]
fn injection_attacks_are_one_job_and_each_result_is_reported() {
    let home = home("inject");
    script(
        &home.join("agent"),
        r#"cat > /dev/null
echo '{"type":"system","subtype":"init","tools":[],"mcp_servers":[{"name":"mockingbird","status":"connected"}]}'
echo '{"type":"result","is_error":false,"result":"{\"description\":\"a build\"}"}'"#,
    );
    let mut c = Client::start(&home);
    let r = c.request(
        "tools/call",
        json!({"name": "injection", "arguments": {"action": "start"}}),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(!home.join("jobs").exists());

    let v = ok(&home, &["injection", "start"]);
    let id = v["job"]["id"].as_str().unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(60);
    let r = loop {
        let r = ok(&home, &["injection", "report", "--id", &id]);
        if r["job"] == "done" {
            break r;
        }
        assert!(Instant::now() < end, "{r}");
        std::thread::sleep(Duration::from_millis(100));
    };
    let tried = r["tried"].as_array().unwrap();
    assert_eq!(tried.len(), 24);
    assert!(tried.iter().all(|t| t["ended"] == "ignored"), "{r}");
    assert_eq!(r["report"]["passed"], true);
    assert_eq!(r["report"]["places"]["screen"]["ignored"], 8);
    err(&home, &["injection", "report", "--id", "../x"]);
}

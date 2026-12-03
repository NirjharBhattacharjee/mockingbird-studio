//! Watch (C4), driven headless with egui_kittest and a fake dispatch: no
//! video plays (AVPlayer needs the main thread), no job runs. Each test's
//! dispatch answers for its own job id, so tests running at once don't read
//! each other's answers.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use mockingbird_studio::ui::{App, Page};
use serde_json::{Value, json};

fn open(dispatch: fn(&str, &Value) -> Result<Value, String>, scale: f32) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size([1200.0, 780.0])
        .with_pixels_per_point(scale)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch));
    h.state_mut().page = Page::NewVideo;
    h
}

fn until(h: &mut Harness<App>, what: &str, done: impl Fn(&Harness<App>) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    h.step();
    while !done(h) {
        assert!(Instant::now() < end, "never saw {what}");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}

fn shows(h: &Harness<App>, text: &str) -> bool {
    h.query_by_label(text).is_some()
}

/// The window's polls, and job `id` made and ready.
fn base(id: &str, name: &str) -> Result<Value, String> {
    let job = json!({
        "id": id, "kind": "make", "state": "done",
        "created": "2026-12-04T10:00:00Z",
        "started": "2026-12-04T10:00:00Z",
        "ended": "2026-12-04T10:02:05Z",
        "args": r#"{"brief":{"line":"A tip on cutting pauses"}}"#,
    });
    Ok(match name {
        "look_setting" => json!({"studio_picks": true}),
        "jobs" => json!({"jobs": [{"id": id, "kind": "make", "state": "running"}]}),
        "projects" => json!({"projects": []}),
        "make_status" => json!({
            "job": job, "folder": format!("/home/videos/{id}"), "state": "ready",
            "tries": 1, "frames": [], "recent": [],
            "video": format!("/home/videos/{id}/attempts/1/video.mp4"),
        }),
        _ => json!({}),
    })
}

static NOTES: Mutex<Option<Value>> = Mutex::new(None);
static SENT: Mutex<Vec<Value>> = Mutex::new(Vec::new());

/// `make_notes` for w1 as the op keeps them: add, remove and fix.
fn notes(name: &str, args: &Value) -> Result<Value, String> {
    if name != "make_notes" {
        return base("w1", name);
    }
    assert_eq!(args["id"], "w1");
    SENT.lock().unwrap().push(args.clone());
    let mut n = NOTES.lock().unwrap();
    let n = n.get_or_insert_with(|| json!({"id": "w1", "notes": [], "fixes": []}));
    if let Some(text) = args["text"].as_str() {
        let id = n["notes"].as_array().unwrap().len() as u64 + 1;
        let mut note = json!({
            "id": id, "step": args["about"], "at": args["at"], "text": text,
            "created": "2026-12-04T10:03:00Z", "round": 1, "state": "open",
        });
        if !args["to"].is_null() {
            note["to"] = args["to"].clone();
        }
        n["notes"].as_array_mut().unwrap().push(note);
    }
    if let Some(gone) = args["remove"].as_u64() {
        n["notes"]
            .as_array_mut()
            .unwrap()
            .retain(|x| x["id"] != gone);
    }
    if args["fix"] == "yes" {
        let ids: Vec<Value> = n["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].clone())
            .collect();
        let at = jiff::Timestamp::now().to_string();
        n["fixes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"notes": ids, "at": at, "via": "window"}));
    }
    Ok(n.clone())
}

#[test]
fn a_note_is_pinned_from_the_keyboard_then_handed_over() {
    let mut h = open(notes, 1.0);
    until(&mut h, "the empty notes", |h| {
        shows(h, "No notes yet. Press n to pin one where the video is.")
    });
    h.get_by_label("Your video is ready");
    assert!(
        h.get_by_label("Fix notes").accesskit_node().is_disabled(),
        "nothing to fix yet"
    );

    // n pins a note where the video is; Tab, Sound; Enter adds it.
    h.key_press(Key::N);
    h.run_steps(2);
    h.get_by_label("What to change").type_text("Music too loud");
    h.run_steps(1);
    h.get_by_label("Sound").click();
    h.run_steps(1);
    h.get_by_label("What to change").focus();
    h.run_steps(1);
    h.key_press(Key::Enter);
    until(&mut h, "the note", |h| shows(h, "Music too loud"));
    let add = SENT.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        add,
        json!({"id": "w1", "text": "Music too loud", "about": "sound", "at": 0.0})
    );
    h.get_by_label("0:00");
    assert!(
        h.get_by_label("What to change")
            .value()
            .unwrap_or_default()
            .is_empty(),
        "the field is cleared once it's saved"
    );

    h.get_by_label("Fix notes").click();
    until(&mut h, "the hand-off", |h| {
        h.query_all_by_label_contains("Handed over")
            .next()
            .is_some()
    });
    assert_eq!(
        SENT.lock().unwrap().last().unwrap(),
        &json!({"id": "w1", "fix": "yes"})
    );
    h.get_by_label("✓ handed over");
    assert!(!shows(&h, "Remove"), "a handed-over note stays");
}

/// 0: w5 ready with a note; 1: Fix notes queued job f5, which is in the
/// sound step; 2: f5 made w5 again.
static STAGE: Mutex<u8> = Mutex::new(0);
static STATUS_IDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn fixing(name: &str, args: &Value) -> Result<Value, String> {
    let stage = *STAGE.lock().unwrap();
    let fix = json!({
        "id": "f5", "kind": "make", "state": if stage == 2 { "done" } else { "running" },
        "created": "2026-12-04T10:05:00Z", "started": "2026-12-04T10:05:00Z",
        "args": r#"{"brief":{"line":"A tip on cutting pauses"},"fix":{"video":"w5","n":0}}"#,
    });
    match name {
        "make_notes" => {
            let mut v = json!({"id": "w5", "notes": [{"id": 1, "step": "sound", "at": 3.0,
                "text": "Music too loud", "created": "2026-12-04T10:03:00Z", "round": 1,
                "state": "open"}], "fixes": []});
            if args["fix"] == "yes" || stage > 0 {
                let state = if stage == 2 { "done" } else { "running" };
                v["fixes"] = json!([{"notes": [1], "at": "2026-12-04T10:05:00Z", "via": "window",
                    "job": "f5", "job_state": state}]);
            }
            if args["fix"] == "yes" {
                *STAGE.lock().unwrap() = 1;
                v["job"] = fix;
            }
            Ok(v)
        }
        "make_status" if stage > 0 => {
            STATUS_IDS
                .lock()
                .unwrap()
                .push(args["id"].as_str().unwrap().into());
            let mut s = json!({"id": "w5", "job": fix, "folder": "/home/videos/w5",
                "state": "sound", "tries": 2, "frames": [], "recent": []});
            if stage == 2 {
                s["state"] = json!("ready");
                s["video"] = json!("/home/videos/w5/attempts/3/video.mp4");
            }
            Ok(s)
        }
        _ => base("w5", name),
    }
}

#[test]
fn fix_notes_follows_the_fix_then_shows_the_video_made_again() {
    let mut h = open(fixing, 1.0);
    until(&mut h, "the note", |h| shows(h, "Music too loud"));
    h.get_by_label("Fix notes").click();
    until(&mut h, "the fix being made", |h| {
        shows(h, "Making your video") && shows(h, "Cancel")
    });
    // Followed by the video's id, whichever job is on it.
    assert!(STATUS_IDS.lock().unwrap().iter().all(|id| id == "w5"));
    *STAGE.lock().unwrap() = 2;
    until(&mut h, "the video made again", |h| {
        shows(h, "Your video is ready")
            && h.query_all_by_label_contains("Only the noted moments were made again")
                .next()
                .is_some()
    });
}

fn gave_back(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_notes" => Ok(json!({"id": "w6", "notes": [{"id": 1, "step": "picture",
            "at": 3.0, "text": "Circle it", "created": "2026-12-04T10:03:00Z", "round": 1,
            "state": "open"}], "fixes": [{"notes": [1], "at": "2026-12-04T10:05:00Z",
            "via": "window", "job": "f6", "job_state": "failed",
            "error": "make: the agent ran past its 30 minutes"}]})),
        _ => base("w6", name),
    }
}

#[test]
fn a_fix_that_failed_says_why_and_gives_its_notes_back() {
    let mut h = open(gave_back, 1.0);
    until(&mut h, "the reason", |h| {
        shows(
            h,
            "The fix didn't go through: the agent ran past its 30 minutes. The video is as it was, and its notes are open again.",
        )
    });
    assert!(!h.get_by_label("Fix notes").accesskit_node().is_disabled());
    h.get_by_label("Remove");
}

fn unreadable(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_notes" => Err("notes/w2.json is not valid".into()),
        _ => base("w2", name),
    }
}

#[test]
fn notes_it_cant_read_are_an_error_with_try_again() {
    let mut h = open(unreadable, 1.0);
    until(&mut h, "the error", |h| {
        shows(h, "Couldn't read the notes: notes/w2.json is not valid.")
    });
    h.get_by_label("Try again");
}

static SLOW: Mutex<bool> = Mutex::new(true);

fn slow(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_notes" => {
            while *SLOW.lock().unwrap() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(json!({"id": "w3", "notes": [], "fixes": []}))
        }
        _ => base("w3", name),
    }
}

#[test]
fn notes_show_loading_until_they_come() {
    let mut h = open(slow, 1.0);
    until(&mut h, "loading", |h| shows(h, "Reading the notes…"));
    *SLOW.lock().unwrap() = false;
    until(&mut h, "the empty notes", |h| {
        shows(h, "No notes yet. Press n to pin one where the video is.")
    });
}

/// The screen's states for the PR, at 2x, into `target/snapshots/`. Not run
/// in CI: a runner may have no Metal.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_watch() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let snap = |h: &mut Harness<App>, name: &str| {
        h.run_steps(3);
        h.state_mut().toasts.clear();
        h.run_steps(1);
        h.render()
            .unwrap()
            .save(format!("{dir}/watch-{name}.png"))
            .unwrap();
    };
    fn three(name: &str, args: &Value) -> Result<Value, String> {
        if name != "make_notes" {
            return base("w4", name);
        }
        let note = |id: u64, step: &str, at: f64, text: &str| {
            json!({"id": id, "step": step, "at": at, "text": text,
                "created": "2026-12-04T10:03:00Z", "round": 1, "state": "open"})
        };
        let mut v = json!({"id": "w4", "notes": [
            note(1, "sound", 3.0, "Music too loud under the voice"),
            note(2, "picture", 12.0, "Cut this shot, it's blurry"),
            note(3, "picture", 31.0, "Hold the title a second longer"),
        ], "fixes": []});
        if args["fix"] == "yes" {
            v["fixes"] = json!([{"notes": [1, 2, 3], "at": jiff::Timestamp::now().to_string(), "via": "window"}]);
        }
        Ok(v)
    }
    let mut h = open(three, 2.0);
    until(&mut h, "the notes", |h| {
        shows(h, "Music too loud under the voice")
    });
    snap(&mut h, "notes");
    h.get_by_label("Fix notes").click_accesskit();
    until(&mut h, "handed", |h| {
        h.query_all_by_label("✓ handed over").next().is_some()
    });
    snap(&mut h, "fixed");
    *NOTES.lock().unwrap() = None;
    let mut h = open(notes, 2.0);
    until(&mut h, "empty", |h| {
        shows(h, "No notes yet. Press n to pin one where the video is.")
    });
    snap(&mut h, "empty");
    let mut h = open(unreadable, 2.0);
    until(&mut h, "the error", |h| shows(h, "Try again"));
    snap(&mut h, "error");
    *SLOW.lock().unwrap() = true;
    let mut h = open(slow, 2.0);
    until(&mut h, "loading", |h| shows(h, "Reading the notes…"));
    snap(&mut h, "loading");
    *SLOW.lock().unwrap() = false;
    // Fix notes: the fix being made, then the video made again. Shares
    // STAGE with the fix test, so run this test alone.
    *STAGE.lock().unwrap() = 0;
    let mut h = open(fixing, 2.0);
    until(&mut h, "the note", |h| shows(h, "Music too loud"));
    h.get_by_label("Fix notes").click_accesskit();
    until(&mut h, "the fix", |h| shows(h, "Cancel"));
    snap(&mut h, "fixing");
    *STAGE.lock().unwrap() = 2;
    until(&mut h, "made again", |h| shows(h, "Your video is ready"));
    snap(&mut h, "made-again");
}

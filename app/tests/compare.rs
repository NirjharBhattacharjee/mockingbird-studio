//! Compare (L2), driven headless with egui_kittest and a fake `pairs`: no
//! video plays (AVPlayer needs the main thread), and nothing on the page
//! says which video A or B is before the choice.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mockingbird_studio::ui::{App, Page};
use serde_json::{Value, json};

fn open(dispatch: fn(&str, &Value) -> Result<Value, String>, scale: f32) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size([1200.0, 780.0])
        .with_pixels_per_point(scale)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch));
    h.state_mut().page = Page::Compare;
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

/// Types `text` into the field labelled `label`.
fn type_in(h: &mut Harness<App>, label: &str, text: &str) {
    h.get_by_label(label).focus();
    h.run_steps(1);
    h.get_by_label(label).type_text(text);
    h.run_steps(1);
}

fn shows(h: &Harness<App>, text: &str) -> bool {
    h.query_by_label(text).is_some()
}

static SENT: Mutex<Vec<Value>> = Mutex::new(Vec::new());

/// A pair of two hidden videos, and a choice that says which was which.
fn pair(name: &str, args: &Value) -> Result<Value, String> {
    if name != "pairs" {
        return Ok(json!({"projects": [], "jobs": []}));
    }
    Ok(match args["action"].as_str() {
        Some("next") => json!({
            "pair": "p1",
            "a": "/home/pairs/p1/A.mp4",
            "b": "/home/pairs/p1/B.mp4",
        }),
        _ => {
            SENT.lock().unwrap().push(args.clone());
            json!({"saved": {
                "pick": args["pick"], "reason": args["reason"], "by": args["by"],
                "a": {"video": "secret-two"}, "b": {"video": "secret-one"},
            }})
        }
    })
}

#[test]
fn a_pair_hides_which_is_which_until_the_choice() {
    let mut h = open(pair, 1.0);
    until(&mut h, "the pair", |h| shows(h, "▶ Watch B"));
    assert!(shows(&h, "Video A") && shows(&h, "Video B"));
    // Nothing says which video is which.
    assert!(h.query_by_label_contains("secret").is_none());
    assert!(h.query_by_label_contains("p1").is_none());
    // Choose waits for a pick, a reason and a name.
    h.get_by_label("Choose").click();
    h.run_steps(2);
    assert!(SENT.lock().unwrap().is_empty());
    h.get_by_label("A").click();
    h.run_steps(1);
    type_in(&mut h, "Why", "Tighter cut");
    type_in(&mut h, "Your name", "Sam");
    h.run_steps(2);
    h.get_by_label("Choose").click();
    until(&mut h, "the reveal", |h| shows(h, "A was video secret-two"));
    assert!(shows(&h, "Saved: A is better."));
    assert_eq!(
        SENT.lock().unwrap()[0],
        json!({"action": "choose", "pair": "p1", "pick": "A", "reason": "Tighter cut", "by": "Sam"})
    );
    h.get_by_label("Next pair").click();
    until(&mut h, "the next pair", |h| shows(h, "▶ Watch B"));
}

#[test]
fn fewer_than_two_videos_is_the_empty_state_and_a_failure_can_be_tried_again() {
    fn none(name: &str, _: &Value) -> Result<Value, String> {
        match name {
            "pairs" => Ok(json!({"pair": null, "made": 1})),
            _ => Ok(json!({"projects": [], "jobs": []})),
        }
    }
    let mut h = open(none, 1.0);
    until(&mut h, "the empty state", |h| {
        shows(h, "Two made videos are needed to compare")
    });
    fn broken(name: &str, _: &Value) -> Result<Value, String> {
        match name {
            "pairs" => Err("can't read pairs.jsonl".into()),
            _ => Ok(json!({"projects": [], "jobs": []})),
        }
    }
    let mut h = open(broken, 1.0);
    until(&mut h, "the failure", |h| shows(h, "Try again"));
    assert!(h.query_by_label_contains("Couldn't pick a pair").is_some());
}

/// The page's states for the PR, at 2x, into `target/snapshots/`. Not run
/// in CI: a runner may have no Metal.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_compare() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let snap = |h: &mut Harness<App>, name: &str| {
        h.run_steps(3);
        h.state_mut().toasts.clear();
        h.run_steps(1);
        h.render()
            .unwrap()
            .save(format!("{dir}/compare-{name}.png"))
            .unwrap();
    };
    fn slow(name: &str, args: &Value) -> Result<Value, String> {
        if name == "pairs" && args["action"] == "next" {
            std::thread::sleep(Duration::from_secs(3));
        }
        pair(name, args)
    }
    let mut h = open(slow, 2.0);
    h.run_steps(2);
    snap(&mut h, "loading");
    let mut h = open(pair, 2.0);
    until(&mut h, "the pair", |h| shows(h, "▶ Watch B"));
    // At 2x a click lands off the label, so B is picked from the keyboard.
    h.get_by_label("B").focus();
    h.run_steps(1);
    h.key_press(eframe::egui::Key::Enter);
    h.run_steps(1);
    type_in(&mut h, "Why", "Clearer sound");
    type_in(&mut h, "Your name", "Sam");
    snap(&mut h, "pair");
    h.get_by_label("Choose").focus();
    h.run_steps(1);
    h.key_press(eframe::egui::Key::Enter);
    until(&mut h, "the reveal", |h| shows(h, "Saved: B is better."));
    snap(&mut h, "done");
    fn none(name: &str, _: &Value) -> Result<Value, String> {
        match name {
            "pairs" => Ok(json!({"pair": null, "made": 0})),
            _ => Ok(json!({"projects": [], "jobs": []})),
        }
    }
    let mut h = open(none, 2.0);
    until(&mut h, "empty", |h| {
        shows(h, "Two made videos are needed to compare")
    });
    snap(&mut h, "empty");
    fn broken(name: &str, _: &Value) -> Result<Value, String> {
        match name {
            "pairs" => Err("can't read pairs.jsonl".into()),
            _ => Ok(json!({"projects": [], "jobs": []})),
        }
    }
    let mut h = open(broken, 2.0);
    until(&mut h, "the failure", |h| shows(h, "Try again"));
    snap(&mut h, "error");
}

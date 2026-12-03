//! The New video page (C2), driven headless with egui_kittest and a fake
//! dispatch: no recording, no agent, no job is run.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::DroppedFile;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mockingbird_studio::ui::{App, PAGES, Page, backend};
use serde_json::{Value, json};

fn open(dispatch: backend::Dispatch, scale: f32) -> Harness<'static, App> {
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

/// The window's own polls and checks, answered empty.
fn poll(name: &str) -> Result<Value, String> {
    Ok(match name {
        "projects" => json!({"projects": []}),
        "jobs" => json!({"jobs": []}),
        _ => json!({}),
    })
}

fn started() -> Value {
    json!({"job": {"id": "j9", "kind": "make", "state": "queued"}, "folder": "/home/videos/j9"})
}

/// Fills the form: the line typed, the recording dropped on the window.
fn fill(h: &mut Harness<App>) {
    let line = h.get_by_label("What should it be?");
    line.focus();
    line.type_text("A tip on cutting pauses");
    h.run_steps(2);
    h.input_mut().dropped_files.push(DroppedFile {
        path: Some("/fake/recording.mov".into()),
        ..Default::default()
    });
    h.run_steps(2);
}

static LOOK_ON: Mutex<Option<Value>> = Mutex::new(None);

fn look_off(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "look_setting" if args["on"] == "yes" => {
            *LOOK_ON.lock().unwrap() = Some(args.clone());
            Ok(json!({"studio_picks": true}))
        }
        "look_setting" => Ok(json!({"studio_picks": false})),
        "make" => panic!("make sent with the look switch off"),
        _ => poll(name),
    }
}

#[test]
fn the_look_switch_off_is_offered_on_the_page_and_holds_make() {
    let mut h = open(look_off, 1.0);
    until(&mut h, "the look switch", |h| {
        shows(h, "Let Studio pick the look")
    });
    fill(&mut h);
    h.get_by_label("Make").click();
    h.run_steps(2);
    h.get_by_label("Let Studio pick the look").click();
    until(&mut h, "the switch on", |h| {
        !shows(h, "Let Studio pick the look")
    });
    assert_eq!(*LOOK_ON.lock().unwrap(), Some(json!({"on": "yes"})));
    assert!(h.state().toasts.is_empty(), "{:?}", h.state().toasts);
}

static MADE: Mutex<Option<Value>> = Mutex::new(None);

fn makes(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "look_setting" => Ok(json!({"studio_picks": true})),
        "make" => {
            *MADE.lock().unwrap() = Some(args.clone());
            Ok(started())
        }
        _ => poll(name),
    }
}

#[test]
fn make_sends_the_form_and_shows_where_the_job_is() {
    let mut h = open(makes, 1.0);
    h.run_steps(2);
    // Nothing to make yet: Make does nothing.
    h.get_by_label("Make").click();
    h.run_steps(2);
    assert!(MADE.lock().unwrap().is_none());
    fill(&mut h);
    assert_eq!(
        h.get_by_label("The recording").value().as_deref(),
        Some("/fake/recording.mov")
    );
    h.get_by_label("Tall 9:16").click();
    h.get_by_label("1 to 3 minutes").click();
    h.run_steps(2);
    h.get_by_label("Make").click();
    until(&mut h, "the job started", |h| {
        shows(h, "Started. Studio is making your video.")
    });
    assert_eq!(
        MADE.lock().unwrap().clone().unwrap(),
        json!({
            "line": "A tip on cutting pauses",
            "recording": "/fake/recording.mov",
            "length": "60-180",
            "layout": "9:16",
        })
    );
    h.get_by_label("Job j9");
    h.get_by_label("/home/videos/j9");
    h.get_by_label("Follow it in Activity").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Activity);
}

fn refuses(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "look_setting" => Ok(json!({"studio_picks": true})),
        "make" => Err("no video is made during a stream or a preview: you're live".into()),
        _ => poll(name),
    }
}

#[test]
fn a_refusal_shows_under_the_form_as_a_sentence() {
    let mut h = open(refuses, 1.0);
    h.run_steps(2);
    fill(&mut h);
    h.get_by_label("Make").click();
    until(&mut h, "the refusal", |h| {
        shows(
            h,
            "No video is made during a stream or a preview: you're live.",
        )
    });
    // The form keeps what was typed, so Make can be pressed again.
    assert_eq!(
        h.get_by_label("What should it be?").value().as_deref(),
        Some("A tip on cutting pauses")
    );
}

#[test]
fn the_sidebar_has_new_video() {
    let (_, icon, name) = PAGES.iter().find(|p| p.0 == Page::NewVideo).unwrap();
    let mut h = open(makes, 1.0);
    h.state_mut().page = Page::Videos;
    h.run_steps(2);
    h.get_by_label(&format!("{icon}  {name}")).click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::NewVideo);
}

/// The page's states for the PR, at 2x, into `target/snapshots/`. Not run
/// in CI: a runner may have no Metal.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_new_video() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let snap = |h: &mut Harness<App>, name: &str| {
        h.run_steps(3);
        h.render()
            .unwrap()
            .save(format!("{dir}/new-video-{name}.png"))
            .unwrap();
    };
    let mut h = open(look_off, 2.0);
    until(&mut h, "the look switch", |h| {
        shows(h, "Let Studio pick the look")
    });
    snap(&mut h, "look-off");
    let mut h = open(refuses, 2.0);
    h.run_steps(2);
    snap(&mut h, "empty");
    fill(&mut h);
    h.get_by_label("Make").click_accesskit();
    until(&mut h, "the refusal", |h| {
        shows(
            h,
            "No video is made during a stream or a preview: you're live.",
        )
    });
    h.state_mut().toasts.clear();
    snap(&mut h, "refused");
    let mut h = open(makes, 2.0);
    h.run_steps(2);
    fill(&mut h);
    h.get_by_label("Make").click_accesskit();
    until(&mut h, "the job started", |h| {
        shows(h, "Started. Studio is making your video.")
    });
    snap(&mut h, "done");
}

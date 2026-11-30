//! The egui window, driven headless with egui_kittest.

use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mockingbird_studio::ui::{App, PAGES, backend};
use serde_json::{Value, json};
use studio_core::{ops, project::Via};

/// One empty temp home for every test in this binary, set before any test
/// reads it.
fn home() {
    static HOME: Once = Once::new();
    HOME.call_once(|| {
        let home = tempfile::tempdir().unwrap().keep();
        // SAFETY: every test calls this first, and `Once` makes the others
        // wait until it's set.
        unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home) };
    });
}

fn open(dispatch: backend::Dispatch) -> Harness<'static, App> {
    open_at(dispatch, 1.0)
}

fn open_at(dispatch: backend::Dispatch, scale: f32) -> Harness<'static, App> {
    home();
    Harness::builder()
        .with_size([1200.0, 780.0])
        .with_pixels_per_point(scale)
        // A light system appearance: the window stays dark and keeps its styles.
        .with_theme(eframe::egui::Theme::Light)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch))
}

/// Draws frames until `done`, as the replies come in from other threads.
fn until(h: &mut Harness<App>, what: &str, done: impl Fn(&Harness<App>) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    h.step();
    while !done(h) {
        assert!(Instant::now() < end, "never saw {what}");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}

fn label(name: &str) -> String {
    let (_, icon, _) = PAGES.iter().find(|p| p.2 == name).unwrap();
    format!("{icon}  {name}")
}

/// The images for a PR, drawn at 2x as on a Retina screen, into
/// `target/snapshots/`. Not run in CI: a runner may have no Metal.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let mut h = open_at(backend::window, 2.0);
    let snap = |h: &mut Harness<App>, name: &str| {
        // An area (the toasts) is measured on its first frame and drawn after.
        h.run_steps(2);
        h.render()
            .unwrap()
            .save(format!("{dir}/{name}.png"))
            .unwrap();
    };
    snap(&mut h, "shell");
    eprintln!("SF Pro loaded: {}", h.state().sf_pro);
    h.state_mut()
        .send("status", json!({"project": "/no/such/project"}));
    until(&mut h, "the toast", |h| !h.state().toasts.is_empty());
    snap(&mut h, "toast");
}

#[test]
fn every_page_shows_its_empty_state_on_an_empty_home() {
    let mut h = open(backend::window);
    let empty = [
        ("Stream", "No stream planned yet"),
        ("Clips", "No clips waiting for you"),
        ("Videos", "No videos yet"),
        (
            "Ideas",
            "Add a niche and its feeds in Settings to get ideas here.",
        ),
        ("Activity", "Nothing running"),
        ("Settings", "Nothing to set here yet"),
    ];
    assert_eq!(empty.len(), PAGES.len());
    h.step();
    for (page, text) in empty {
        h.get_by_label(&label(page)).click();
        h.run_steps(2);
        h.get_by_label(text);
    }
    assert!(h.state().toasts.is_empty(), "{:?}", h.state().toasts);
}

#[test]
fn a_refused_operation_is_a_toast() {
    let mut h = open(backend::window);
    let args = json!({"project": "/no/such/project"});
    let refusal = ops::dispatch("status", &args, Via::Window).unwrap_err();
    h.state_mut().send("status", args);
    until(&mut h, "the toast", |h| {
        h.query_by_label(&refusal).is_some()
    });
}

fn slow(name: &str, _: &Value) -> Result<Value, String> {
    if name == "slow" {
        std::thread::sleep(Duration::from_secs(3));
    }
    Ok(json!({}))
}

#[test]
fn frames_are_drawn_while_a_slow_operation_runs() {
    let mut h = open(slow);
    h.state_mut().send("slow", json!({}));
    // The first frames lay out fonts and the sidebar; time the ones after.
    h.run_steps(2);
    for _ in 0..10 {
        let start = Instant::now();
        h.step();
        assert!(start.elapsed() < Duration::from_millis(500));
    }
    h.get_by_label("Working…");
    h.get_by_label(&label("Videos")).click();
    h.run_steps(2);
    h.get_by_label("No videos yet");
    assert_eq!(h.state().working, 1, "the slow call is still running");
}

fn busy(name: &str, _: &Value) -> Result<Value, String> {
    Ok(match name {
        "projects" => json!({"projects": [
            {"project": "/a", "steps": [{"id": "clips", "state": "review"}]},
            {"project": "/b", "steps": [{"id": "clips", "state": "todo"}]},
            {"project": "/c", "steps": [{"id": "script", "state": "review"}]},
        ]}),
        "jobs" => json!({"jobs": [{"state": "running"}, {"state": "running"}, {"state": "done"}]}),
        _ => json!({}),
    })
}

#[test]
fn the_counts_come_from_the_poll() {
    let mut h = open(busy);
    until(&mut h, "the counts", |h| {
        h.state().clips == 1 && h.state().running == 2
    });
    h.step();
    h.get_by_label(&format!("{} 1", label("Clips")));
    h.get_by_label(&format!("{} 2", label("Activity")));
}

fn crashes(name: &str, _: &Value) -> Result<Value, String> {
    if name == "boom" {
        panic!("a bug in an operation");
    }
    Ok(json!({}))
}

#[test]
fn an_operation_that_panics_answers_with_an_error() {
    let mut h = open(crashes);
    h.state_mut().send("boom", json!({}));
    until(&mut h, "the toast", |h| {
        h.query_by_label("boom crashed").is_some()
    });
    assert_eq!(h.state().working, 0);
}

static JOBS_CALLS: AtomicUsize = AtomicUsize::new(0);

fn jobs_broken(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "jobs" => {
            JOBS_CALLS.fetch_add(1, Ordering::SeqCst);
            Err("jobs folder unreadable".into())
        }
        _ => Ok(json!({"projects": []})),
    }
}

#[test]
fn a_poll_failing_the_same_way_is_shown_once() {
    let mut h = open(jobs_broken);
    until(&mut h, "the toast", |h| {
        h.query_by_label("jobs folder unreadable").is_some()
    });
    // As if it expired or was closed.
    h.state_mut().toasts.clear();
    let seen = JOBS_CALLS.load(Ordering::SeqCst);
    // A poll starts only once the last one's replies are taken, so the
    // second poll after this means the first one's failure was handled.
    until(&mut h, "two more polls", |_| {
        JOBS_CALLS.load(Ordering::SeqCst) > seen + 1
    });
    assert!(h.state().toasts.is_empty(), "{:?}", h.state().toasts);
    assert_eq!(h.state().running, 0);
}

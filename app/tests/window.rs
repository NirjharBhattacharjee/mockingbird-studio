//! The egui window, driven headless with egui_kittest.

use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
#[cfg(feature = "snapshots")]
use mockingbird_studio::ui::Page;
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
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", home.join("no-obs.json"));
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home);
        }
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
    h.state_mut().page = Page::Stream;
    let snap = |h: &mut Harness<App>, name: &str| {
        // An area (the toasts) is measured on its first frame and drawn after.
        h.run_steps(2);
        h.render()
            .unwrap()
            .save(format!("{dir}/{name}.png"))
            .unwrap();
    };
    until(&mut h, "the checklist", |h| {
        mockingbird_studio::ui::settings::with(&h.ctx, |s, _| !s.obs.is_null())
    });
    snap(&mut h, "welcome");
    eprintln!("SF Pro loaded: {}", h.state().sf_pro);
    h.state_mut()
        .send("status", json!({"project": "/no/such/project"}));
    until(&mut h, "the toast", |h| !h.state().toasts.is_empty());
    snap(&mut h, "toast");
    h.state_mut().toasts.clear();
    h.state_mut().page = mockingbird_studio::ui::Page::Settings;
    snap(&mut h, "settings");
}

#[test]
fn every_page_shows_its_empty_state_on_an_empty_home() {
    let mut h = open(backend::window);
    let empty = [
        ("Home", "No videos made yet"),
        // A fresh home has no clips folder, so Welcome stands in for Stream.
        (
            "Stream",
            "Clip your live streams without leaving the stream.",
        ),
        ("Clips", "No clips waiting for you"),
        (
            "New video",
            "Say what the video should be, give it a recording, and Studio makes it.",
        ),
        ("Videos", "No videos yet"),
        (
            "Ideas",
            "Add a niche and its feeds in Settings to get ideas here.",
        ),
        ("Activity", "Nothing running"),
        ("Compare", "Two made videos are needed to compare"),
        ("Settings", "Open the setup checklist"),
    ];
    assert_eq!(empty.len(), PAGES.len());
    h.step();
    for (page, text) in empty {
        h.get_by_label(&label(page)).click();
        h.run_steps(2);
        // A page may wait for a reply from another thread.
        until(&mut h, text, |h| h.query_by_label(text).is_some());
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

// Ideas and Activity (M7-8). Each test answers the ops with its own fake and
// writes down what the page sent.

static NO_NICHES: AtomicUsize = AtomicUsize::new(0);

fn no_niches(name: &str, _: &Value) -> Result<Value, String> {
    if name == "niches" {
        NO_NICHES.fetch_add(1, Ordering::SeqCst);
    }
    Ok(json!({"niches": [], "scans": [], "errors": [], "projects": [], "jobs": []}))
}

#[test]
fn ideas_with_no_niche_says_to_add_one() {
    let mut h = open(no_niches);
    h.get_by_label(&label("Ideas")).click();
    until(&mut h, "the niches asked for", |_| {
        NO_NICHES.load(Ordering::SeqCst) > 0
    });
    h.run_steps(2);
    h.get_by_label("Add a niche and its feeds in Settings to get ideas here.");
    assert!(h.query_by_label("Scan now").is_none());
}

fn niches_broken(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "niches" => Err("config.toml can't be read".into()),
        _ => Ok(json!({"scans": [], "errors": [], "projects": [], "jobs": []})),
    }
}

#[test]
fn a_page_refusal_is_a_toast_even_on_the_empty_state() {
    let mut h = open(niches_broken);
    h.get_by_label(&label("Ideas")).click();
    until(&mut h, "the toast", |h| {
        h.query_by_label("config.toml can't be read").is_some()
    });
    h.get_by_label("Add a niche and its feeds in Settings to get ideas here.");
}

static PICKED: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn shortlist(name: &str, args: &Value) -> Result<Value, String> {
    let picked = PICKED.lock().unwrap().clone();
    let project = picked.as_ref().map(|a| a["dir"].clone());
    Ok(match name {
        "niches" => json!({"niches": [{"id": "ai", "name": "AI news"}]}),
        "projects" => json!({"projects": [{"project": "/videos/older"}]}),
        "topics" => json!({"errors": [], "scans": [{
            "niche": "ai", "day": "2026-11-30", "at": "2026-11-30T08:00:00Z",
            "feeds": [{"url": "https://example.com/feed", "entries": 1}],
            "items": [{"link": "https://example.com/a", "feed": "https://example.com/feed", "title": "A new model"}],
            "topics": [{"id": "1", "title": "A new model is out", "why": "Everyone asks about it",
                        "items": ["https://example.com/a"], "project": project}],
            "shortlist_by": "agent",
        }]}),
        "topic_pick" => {
            *PICKED.lock().unwrap() = Some(args.clone());
            json!({"project": args["dir"]})
        }
        _ => json!({"jobs": []}),
    })
}

#[test]
fn a_shortlist_item_is_made_into_a_video() {
    let mut h = open(shortlist);
    h.get_by_label(&label("Ideas")).click();
    until(&mut h, "the shortlist", |h| {
        h.query_by_label("A new model is out").is_some()
    });
    h.get_by_label("Everyone asks about it");
    h.get_by_label_contains("From: A new model");
    h.get_by_label("Make a video…").click();
    h.run_steps(2);
    // The suggested folder sits next to the newest project.
    let dir = h.query_all_by_value("/videos/a-new-model-is-out");
    assert!(dir.count() > 0, "no suggested folder");
    h.get_by_label("Make the video").click();
    until(&mut h, "the topic picked", |h| {
        h.query_by_label_contains("Made into a video").is_some()
    });
    let args = PICKED.lock().unwrap().clone().unwrap();
    assert_eq!(
        args,
        json!({"niche": "ai", "day": "2026-11-30", "topic": "1", "dir": "/videos/a-new-model-is-out"})
    );
    h.get_by_label("Made the video in /videos/a-new-model-is-out. It's under Videos.");
}

fn job(id: &str, state: &str) -> Value {
    json!({"id": id, "kind": "tool", "tool": "prep", "command": ["prep"],
           "project": "/streams/Friday", "step": "cuts", "state": state,
           "created": "2026-11-30T08:00:00Z", "started": "2026-11-30T08:00:01Z"})
}

static CANCELLED: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn running(name: &str, args: &Value) -> Result<Value, String> {
    Ok(match name {
        "jobs" => json!({"jobs": [job("j1", "running")], "held": null}),
        "job" => {
            let mut j = job("j1", "running");
            j["log"] = "cutting 1 of 6\ncutting 2 of 6".into();
            j
        }
        "job_cancel" => {
            *CANCELLED.lock().unwrap() = Some(args.clone());
            json!({"id": args["id"], "cancel": "asked"})
        }
        _ => json!({"projects": []}),
    })
}

#[test]
fn a_running_jobs_log_is_shown_and_cancel_asks_first() {
    let mut h = open(running);
    // Its count may already follow the name.
    h.get_by_label_contains(&label("Activity")).click();
    until(&mut h, "the log", |h| {
        h.query_by_label("cutting 1 of 6\ncutting 2 of 6").is_some()
    });
    h.get_by_label("Log · j1");
    h.get_by_label_contains("prep · Friday · cuts");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    h.get_by_label("Stop prep · Friday · cuts? It can't be resumed.");
    assert!(
        CANCELLED.lock().unwrap().is_none(),
        "nothing stops before the yes"
    );
    h.get_by_label("Stop it").click();
    until(&mut h, "stopping", |h| {
        h.query_by_label("Stopping…").is_some()
    });
    assert_eq!(*CANCELLED.lock().unwrap(), Some(json!({"id": "j1"})));
}

fn live(name: &str, _: &Value) -> Result<Value, String> {
    Ok(match name {
        // What `jobs` says while the live file exists (app/tests/live.rs).
        "jobs" => json!({
            "jobs": [job("j1", "queued")],
            "held": "jobs wait while the stream in /streams/Friday is live; stream_end starts them",
        }),
        "job" => job("j1", "queued"),
        _ => json!({"projects": []}),
    })
}

#[test]
fn while_live_the_banner_lists_waiting_jobs() {
    let mut h = open(live);
    h.get_by_label(&label("Activity")).click();
    until(&mut h, "the banner", |h| {
        h.query_by_label("Heavy jobs wait until the stream ends.")
            .is_some()
    });
    h.get_by_label("Waiting: prep · Friday · cuts");
}

#[cfg(feature = "snapshots")]
fn showcase(name: &str, args: &Value) -> Result<Value, String> {
    let mut done = job("j0", "done");
    done["tool"] = "render".into();
    done["ended"] = "2026-11-30T08:20:00Z".into();
    let mut failed = job("j3", "failed");
    failed["tool"] = "transcribe".into();
    failed["ended"] = "2026-11-30T07:00:00Z".into();
    failed["error"] = "mockingbird exited with status 1".into();
    let mut queued = job("j2", "queued");
    queued["tool"] = "render".into();
    Ok(match name {
        "jobs" => json!({"jobs": [failed, done, job("j1", "running"), queued], "held": "live"}),
        "job" => {
            let mut j = job("j1", "running");
            j["log"] = (1..=40)
                .map(|i| format!("[prep] cut {i} of 40: 00:{i:02}:00 to 00:{i:02}:45"))
                .collect::<Vec<_>>()
                .join("\n")
                .into();
            j
        }
        _ => shortlist(name, args)?,
    })
}

/// Ideas and Activity with data, for the M7-8 PR.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_ideas_and_activity() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let mut h = open_at(showcase, 2.0);
    // A click at 2x misses the sidebar, so the page is set directly.
    h.state_mut().page = Page::Ideas;
    until(&mut h, "the shortlist", |h| {
        h.query_by_label("A new model is out").is_some()
    });
    h.run_steps(2);
    h.render()
        .unwrap()
        .save(format!("{dir}/ideas.png"))
        .unwrap();
    h.state_mut().page = Page::Activity;
    until(&mut h, "the log", |h| {
        h.query_by_label_contains("cut 40 of 40").is_some()
    });
    h.run_steps(3);
    h.render()
        .unwrap()
        .save(format!("{dir}/activity.png"))
        .unwrap();
}

//! The Stream page's plan and live states, and the LIVE pill, driven
//! headless on a home of their own. OBS never answers here, as on a Mac
//! where it isn't running, except where a fake says otherwise.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::Key;
use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mockingbird_studio::ui::{App, PAGES, Page, backend, settings, stream};
use serde_json::{Value, json};
use studio_core::{ops, project::Via};

fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn home() -> PathBuf {
    root().join("home")
}

/// The folder new streams go in. Each test empties it.
fn streams() -> PathBuf {
    root().join("streams")
}

/// One test at a time, each with no stream and an empty streams folder:
/// they share the home, and its live file.
fn setup() -> MutexGuard<'static, ()> {
    static ENV: Once = Once::new();
    static ONE: Mutex<()> = Mutex::new(());
    ENV.call_once(|| {
        fs::create_dir_all(home()).unwrap();
        // SAFETY: set once, before any test reads the environment.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home());
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", root().join("no-obs.json"));
        }
    });
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = fs::remove_file(home().join("live"));
    let _ = fs::remove_dir_all(streams());
    fs::create_dir_all(streams()).unwrap();
    let config = format!("projects = []\n[live]\nfolder = {:?}\n", streams());
    fs::write(home().join("config.toml"), config).unwrap();
    one
}

/// The real operations, with OBS's check saying it's there, so Welcome
/// gives way to the stream page. Starting, marking and the live poll still
/// find no OBS.
fn obs_check_up(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "obs_check" => Ok(json!({"reachable": true, "port": 4455, "version": "31.0.0",
            "recording": false, "streaming": false})),
        _ => backend::window(name, args),
    }
}

fn open(dispatch: backend::Dispatch) -> Harness<'static, App> {
    open_at(dispatch, 1.0)
}

fn open_at(dispatch: backend::Dispatch, scale: f32) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .with_pixels_per_point(scale)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch));
    until(&mut h, "setup done", |h| {
        settings::with(&h.ctx, |s, _| s.ready())
    });
    h
}

fn until(h: &mut Harness<App>, what: &str, done: impl Fn(&Harness<App>) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    h.step();
    while !done(h) {
        assert!(
            Instant::now() < end,
            "never saw {what}: {:?}",
            h.state().toasts
        );
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    h.run_steps(2);
}

fn press(h: &mut Harness<App>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(2);
}

fn type_in(h: &mut Harness<App>, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.run_steps(1);
    h.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    h.run_steps(1);
}

fn live(h: &Harness<App>) -> bool {
    stream::with(&h.ctx, |s, _| s.live())
}

/// The one stream project in the streams folder.
fn project() -> PathBuf {
    fs::read_dir(streams())
        .unwrap()
        .next()
        .expect("a stream project")
        .unwrap()
        .path()
}

fn toml() -> String {
    fs::read_to_string(project().join("project.toml")).unwrap()
}

/// A stream project made with the real operations, its plan set.
fn planned(items: Value) -> PathBuf {
    let dir = streams().join("planned");
    let args = json!({"dir": dir, "title": "Planned", "workflow": "live"});
    ops::dispatch("project_new", &args, Via::Mcp).unwrap();
    let args = json!({"project": dir, "items": items});
    ops::dispatch("plan_set", &args, Via::Mcp).unwrap();
    dir
}

#[test]
fn plan_go_live_and_clip_three_minutes() {
    let _one = setup();
    let mut h = open(obs_check_up);
    h.get_by_label("No stream planned yet");
    type_in(&mut h, "Title", "Building live");
    press(&mut h, "+ Add an item");
    type_in(&mut h, "1", "Show the new build");
    press(&mut h, "● Go live");
    until(&mut h, "the stream live", live);
    assert!(project().ends_with(format!(
        "{} Building live",
        jiff::tz::TimeZone::system()
            .to_datetime(jiff::Timestamp::now())
            .date()
    )));
    assert!(toml().contains("Show the new build"));
    // OBS didn't start recording, so the stream started with a warning.
    h.get_by_label_contains("OBS isn't recording:");
    press(&mut h, "Clip 3 min");
    until(&mut h, "the mark's row", |h| {
        h.query_by_label("#1").is_some()
    });
    h.get_by_label("Clip marks (1)");
    let toml = toml();
    assert!(toml.contains("minutes = 3"), "{toml}");
    assert!(toml.contains("via = \"window\""), "{toml}");
}

/// The refusal core gives when another stream is live, for a stream
/// started outside the window after the page last looked.
fn other_live(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "stream_start" => Err("the stream in /Users/me/other is live; stream_end it first".into()),
        _ => obs_check_up(name, args),
    }
}

#[test]
fn go_live_refused_beside_a_live_stream_is_said_by_the_button() {
    let _one = setup();
    planned(json!([{"title": "Q&A", "minutes": 20}]));
    let mut h = open(other_live);
    until(&mut h, "the planned stream", |h| {
        h.query_by_label("Plan").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    press(&mut h, "● Go live");
    until(&mut h, "the refusal", |h| {
        h.query_by_label_contains("Can't go live: the stream in /Users/me/other is live")
            .is_some()
    });
    assert!(!live(&h));
}

#[test]
fn live_tick_relabel_remove_and_the_pill() {
    let _one = setup();
    let dir = planned(json!([{"title": "Q&A", "minutes": 20}, {"title": "Tease next week"}]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    let mut h = open(obs_check_up);
    until(&mut h, "the stream live", live);
    press(&mut h, "Q&A");
    until(&mut h, "the tick", |_| toml().contains("done = "));
    press(&mut h, "Clip 1 min");
    until(&mut h, "the mark", |h| h.query_by_label("#1").is_some());
    type_in(&mut h, "#1", "great bit");
    h.key_press(Key::Enter);
    h.run_steps(2);
    until(&mut h, "the label saved", |_| {
        toml().contains("label = \"great bit\"")
    });
    press(&mut h, "×");
    press(&mut h, "Remove");
    until(&mut h, "the mark gone", |_| !toml().contains("[[marker]]"));
    // The pill shows on another page and goes back to the stream.
    let (_, icon, name) = PAGES.iter().find(|p| p.0 == Page::Videos).unwrap();
    press(&mut h, &format!("{icon}  {name}"));
    assert_eq!(h.state().page, Page::Videos);
    h.get_by_label_contains("● LIVE 0:00:").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Stream);
    fs::remove_file(home().join("live")).unwrap();
}

fn slow_obs(name: &str, args: &Value) -> Result<Value, String> {
    if name == "obs_check" {
        std::thread::sleep(Duration::from_secs(1));
    }
    obs_check_up(name, args)
}

#[test]
fn background_checks_dont_show_working() {
    let _one = setup();
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .build_eframe(|cc| App::new(&cc.egui_ctx, slow_obs));
    // The footer's OBS check and the stream poll are in flight.
    h.run_steps(5);
    assert!(h.query_by_label("Working…").is_none());
}

/// The OBS fake for the PR's images: recording and broadcasting.
#[cfg(feature = "snapshots")]
fn obs_live(name: &str, args: &Value) -> Result<Value, String> {
    let mut v = obs_check_up(name, args)?;
    if matches!(name, "stream_start" | "stream_status") && v["project"].is_string() {
        v["obs"] = json!({"recording": true, "streaming": true});
    }
    if name == "mark" {
        v["warning"] = Value::Null;
    }
    Ok(v)
}

/// `target/snapshots/stream-*.png` for the PR, at 2x.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_stream() {
    let _one = setup();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    fs::create_dir_all(dir).unwrap();
    let snap = |h: &mut Harness<App>, name: &str| {
        h.run_steps(2);
        h.render()
            .unwrap()
            .save(format!("{dir}/{name}.png"))
            .unwrap();
    };
    let project = planned(json!([
        {"title": "Show the new build", "minutes": 15},
        {"title": "Q&A", "minutes": 20},
        {"title": "Tease next week", "minutes": 5},
    ]));
    let mut h = open_at(obs_live, 2.0);
    until(&mut h, "the plan", |h| {
        h.query_by_label("Plan").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    snap(&mut h, "stream-plan");
    // Clicks are off at 2x, so the stream is driven with the operations.
    let run = |op: &str, args: Value| ops::dispatch(op, &args, Via::Window).unwrap();
    run("stream_start", json!({"project": project}));
    let first = run("stream_status", json!({"project": project}))["plan"][0]["id"].clone();
    run("plan_tick", json!({"project": project, "id": first}));
    run("mark", json!({"minutes": 1, "label": "the demo works"}));
    run("mark", json!({"minutes": 3}));
    run("suggest", json!({"text": "25 min on item 2, planned 20."}));
    until(&mut h, "two marks and the suggestion", |h| {
        h.query_by_label("#2").is_some()
            && h.query_by_label("25 min on item 2, planned 20.").is_some()
    });
    snap(&mut h, "stream-live");
    drop(h);
    fs::remove_file(home().join("live")).unwrap();
    fs::remove_dir_all(&project).unwrap();
    let project = planned(json!([{"title": "Q&A", "minutes": 20}]));
    run("stream_start", json!({"project": project}));
    let mut h = open_at(obs_check_up, 2.0);
    until(&mut h, "the stream live", live);
    snap(&mut h, "stream-obs-warning");
    fs::remove_file(home().join("live")).unwrap();
}

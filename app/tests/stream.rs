//! The Stream page's plan and live states, and the LIVE pill, driven
//! headless on a home of their own. OBS never answers here, as on a Mac
//! where it isn't running, except where a fake says otherwise.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::Key;
use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
#[cfg(feature = "snapshots")]
use mockingbird_studio::ui::stream::live::Tab;
use mockingbird_studio::ui::{App, PAGES, Page, backend, card, keys, settings, stream};
use serde_json::{Value, json};
use studio_core::{ops, project::Via};

fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn home() -> PathBuf {
    root().join("home")
}

/// Counts the calls to [`setup`].
static SETUPS: AtomicUsize = AtomicUsize::new(0);

/// The folder new streams go in, a new one for each [`setup`]. A window's
/// calls run on threads that can outlive its test, and a late `plan_set`
/// mustn't write where the next test makes its project.
fn streams() -> PathBuf {
    root().join(format!("streams-{}", SETUPS.load(Ordering::SeqCst)))
}

/// One test at a time, each with no stream and an empty streams folder of
/// its own: they share the home, and its live file.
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
    *CHAT.lock().unwrap() = Value::Null;
    let _ = fs::remove_file(home().join("live"));
    SETUPS.fetch_add(1, Ordering::SeqCst);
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
    h.state_mut().page = Page::Stream;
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

/// Plan, Set up, Go live and Live, with OBS as the encoder.
#[test]
fn plan_set_up_go_live_and_clip_three_minutes() {
    let _one = setup();
    let mut h = open(obs_check_up);
    h.get_by_label("No stream planned yet");
    type_in(&mut h, "Title", "Building live");
    press(&mut h, "+ Add a section");
    type_in(&mut h, "1", "Show the new build");
    press(&mut h, "Set up the stream →");
    // Set up shows OBS, the clips folder and the keys.
    h.get_by_label("Set up");
    h.get_by_label_contains("Goes in ");
    h.get_by_label("While live: ⌃⌥1 ⌃⌥3 ⌃⌥5 mark the last 1, 3 or 5 minutes.");
    // Back to Plan from the steps line, and the plan typed is still there.
    press(&mut h, "① Plan");
    h.get_by_label("No stream planned yet");
    press(&mut h, "② Set up");
    press(&mut h, "● Go live");
    until(&mut h, "the stream live", live);
    // Live now: the steps can't go back.
    h.get_by_label("① Plan");
    assert!(h.query_by_role_and_label(Role::Button, "① Plan").is_none());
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
    until(&mut h, "the mark counted", |h| {
        h.query_by_label("Marks 1").is_some()
    });
    press(&mut h, "Marks 1");
    h.get_by_label("#1");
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
        h.query_by_label("Sections").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    press(&mut h, "Set up the stream →");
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
    // Now and Next, worked out from the plan with OBS.
    h.get_by_label("Now");
    h.get_by_role_and_label(Role::CheckBox, "Q&A").click();
    h.run_steps(2);
    until(&mut h, "the tick", |_| toml().contains("done = "));
    press(&mut h, "Clip 1 min");
    until(&mut h, "the mark", |h| {
        h.query_by_label("Marks 1").is_some()
    });
    press(&mut h, "Marks 1");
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

#[test]
fn a_live_stream_whose_folder_is_gone_is_said_once_and_ended() {
    let _one = setup();
    let dir = planned(json!([]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    let mut h = open(obs_check_up);
    until(&mut h, "the stream live", live);
    fs::remove_dir_all(&dir).unwrap();
    until(&mut h, "the stale stream said", |h| {
        h.query_by_label_contains("The live stream's folder is gone")
            .is_some()
    });
    assert!(!live(&h));
    // Polls keep coming, and nothing more is shown for them.
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    assert!(h.state().toasts.is_empty(), "{:?}", h.state().toasts);
    press(&mut h, "End that stream");
    until(&mut h, "the live file cleared", |h| {
        !home().join("live").exists()
            && h.query_by_label_contains("The live stream's folder is gone")
                .is_none()
    });
    h.get_by_label("No stream planned yet");
}

#[test]
fn a_second_stream_with_the_same_title_that_day_goes_live() {
    let _one = setup();
    let date = jiff::tz::TimeZone::system()
        .to_datetime(jiff::Timestamp::now())
        .date();
    let first = streams().join(format!("{date} Building live"));
    fs::create_dir_all(&first).unwrap();
    let mut h = open(obs_check_up);
    h.get_by_label("No stream planned yet");
    type_in(&mut h, "Title", "Building live");
    press(&mut h, "Set up the stream →");
    press(&mut h, "● Go live");
    until(&mut h, "the stream live", live);
    let second = streams().join(format!("{date} Building live 2"));
    assert!(second.join("project.toml").is_file());
    assert_eq!(fs::read_dir(&first).unwrap().count(), 0);
    fs::remove_file(home().join("live")).unwrap();
}

static SAVES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The first `plan_set` answers late.
fn slow_first_save(name: &str, args: &Value) -> Result<Value, String> {
    if name == "plan_set" && SAVES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(800));
    }
    obs_check_up(name, args)
}

#[test]
fn a_late_plan_reply_after_a_move_puts_no_id_on_the_wrong_item() {
    let _one = setup();
    let dir = planned(json!([]));
    let mut h = open(slow_first_save);
    until(&mut h, "the planned stream", |h| {
        stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    press(&mut h, "+ Add a section");
    type_in(&mut h, "1", "A");
    // Adding the next item saves [A], which answers late.
    press(&mut h, "+ Add a section");
    type_in(&mut h, "2", "B");
    h.get_all_by_label("↓").next().unwrap().click();
    h.run_steps(2);
    let plan = || {
        let v = ops::dispatch("stream_status", &json!({"project": dir}), Via::Mcp).unwrap();
        v["plan"].as_array().cloned().unwrap_or_default()
    };
    until(&mut h, "the plan saved as moved", |_| {
        let p = plan();
        p.len() == 2 && p[0]["title"] == "B" && p[1]["title"] == "A"
    });
    // A third save sends the ids the page holds now.
    type_in(&mut h, "1", "!");
    press(&mut h, "+ Add a section");
    until(&mut h, "the third save", |_| plan()[0]["title"] == "B!");
    let p = plan();
    assert_eq!(p[1]["title"], "A");
    // A's first id, from the late reply, never went onto B.
    assert_ne!(p[0]["id"], 1, "{p:?}");
}

/// Types `text` into the last point field on the page.
fn type_point(h: &mut Harness<App>, text: &str) {
    h.get_all_by_role_and_label(Role::TextInput, "•")
        .last()
        .unwrap()
        .focus();
    h.run_steps(1);
    h.get_all_by_role_and_label(Role::TextInput, "•")
        .last()
        .unwrap()
        .type_text(text);
    h.run_steps(1);
}

#[test]
fn plan_sections_points_starts_and_a_ninth_point() {
    let _one = setup();
    planned(json!([
        {"title": "Show the new build", "minutes": 15},
        {"title": "Q&A"},
        {"title": "Tease next week", "minutes": 5},
    ]));
    let mut h = open(obs_check_up);
    until(&mut h, "the planned stream", |h| {
        h.query_by_label("Sections").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    h.get_by_label("total 20 min");
    h.get_by_label("starts 0:00");
    // Q&A has no minutes: no start, and the one after it follows it.
    assert!(h.query_by_label("starts 0:15").is_none());
    h.get_by_label("after the previous one");
    // A section with two points.
    press(&mut h, "+ Add a section");
    type_in(&mut h, "4", "Wrap up");
    h.get_all_by_label("+ point").last().unwrap().click();
    h.run_steps(2);
    type_point(&mut h, "thank the regulars");
    h.get_all_by_label("+ point").last().unwrap().click();
    h.run_steps(2);
    type_point(&mut h, "say when the next stream is");
    // The card shows the section being typed.
    h.get_by_label("• thank the regulars");
    snap(&mut h, "stream-plan-points");
    // The first two swap.
    h.get_all_by_label("↓").next().unwrap().click();
    h.run_steps(2);
    until(&mut h, "both changes saved", |_| {
        let t = toml();
        let at = |x: &str| t.find(x).unwrap_or(usize::MAX);
        at("Q&A") < at("Show the new build")
            && t.contains("\"thank the regulars\"")
            && t.contains("\"say when the next stream is\"")
    });
    assert!(h.query_by_label_contains("starts ").is_none());
    assert_eq!(h.get_all_by_label("after the previous one").count(), 3);
    // Six more fill Wrap up; a ninth is refused in plain words.
    for _ in 0..7 {
        h.get_all_by_label("+ point").last().unwrap().click();
        h.run_steps(2);
    }
    assert_eq!(h.get_all_by_role_and_label(Role::TextInput, "•").count(), 8);
    h.get_by_label("A section holds at most 8 points. Delete one to add another.");
    snap(&mut h, "stream-plan-full");
}

#[test]
fn a_title_typed_here_keeps_the_points_the_agent_set() {
    let _one = setup();
    let dir = planned(json!([{"title": "Q&A"}]));
    let mut h = open(obs_check_up);
    until(&mut h, "the planned stream", |h| {
        stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    // The agent gives Q&A points after the window has its plan.
    let id = stream::with(&h.ctx, |s, _| s.view["plan"][0]["id"].clone());
    let items = json!([{"id": id, "title": "Q&A", "points": ["from the agent"]}]);
    ops::dispatch(
        "plan_set",
        &json!({"project": dir, "items": items}),
        Via::Mcp,
    )
    .unwrap();
    type_in(&mut h, "1", "!");
    press(&mut h, "+ Add a section");
    until(&mut h, "the title saved", |_| toml().contains("Q&A!"));
    assert!(toml().contains("\"from the agent\""), "{}", toml());
}

#[test]
fn deleting_a_section_above_keeps_the_card_on_the_one_selected() {
    let _one = setup();
    planned(json!([{"title": "A"}, {"title": "B"}, {"title": "C"}, {"title": "D"}]));
    let mut h = open(obs_check_up);
    until(&mut h, "the planned stream", |h| {
        h.query_by_label("Sections").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    // The card shows C, the third.
    h.get_by_role_and_label(Role::Label, "3").click();
    h.run_steps(2);
    h.get_by_label("C");
    h.get_all_by_label("×").next().unwrap().click();
    h.run_steps(2);
    h.get_by_label("C");
    assert!(h.query_by_label("D").is_none());
}

/// Core's refusal to go live while an upload runs.
fn uploading(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "stream_start" => Err(
            "the youtube job 20261130-1 is running; wait for it or job_cancel it before going live"
                .into(),
        ),
        _ => obs_check_up(name, args),
    }
}

#[test]
fn go_live_beside_an_upload_says_so_in_plain_words() {
    let _one = setup();
    planned(json!([]));
    let mut h = open(uploading);
    until(&mut h, "the planned stream", |h| {
        stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    press(&mut h, "Set up the stream →");
    press(&mut h, "● Go live");
    until(&mut h, "the refusal", |h| {
        h.query_by_label(
            "Can't go live: An upload is running. Wait for it, or cancel it on Activity, then go live.",
        )
        .is_some()
    });
}

fn keys_on(h: &Harness<App>) -> bool {
    keys::with(&h.ctx, |k| !k.on.is_empty())
}

fn keys_off(h: &Harness<App>) -> Option<String> {
    keys::with(&h.ctx, |k| k.off.clone())
}

#[test]
fn a_stale_live_file_registers_no_keys() {
    let _one = setup();
    // A live file that names no project.
    fs::write(home().join("live"), "").unwrap();
    let mut h = open(obs_check_up);
    until(&mut h, "the keys off", |h| keys_off(h).is_some());
    assert!(!keys_on(&h));
    let off = keys_off(&h).unwrap();
    assert!(
        off.starts_with("the live file names no project. Remove "),
        "{off}"
    );
    assert!(off.ends_with("/live."), "{off}");
    press(&mut h, "Set up the stream →");
    h.get_by_label_contains("Clip keys off:");
    fs::remove_file(home().join("live")).unwrap();
    // A live stream's keys, then its folder gone.
    let dir = planned(json!([]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    until(&mut h, "the keys on", keys_on);
    h.get_by_label("Clip keys on: ⌃⌥1 ⌃⌥3 ⌃⌥5");
    fs::remove_dir_all(&dir).unwrap();
    until(&mut h, "the keys off", |h| !keys_on(h));
    assert!(keys_off(&h).unwrap().contains("which has no project.toml"));
    fs::remove_file(home().join("live")).unwrap();
}

fn refused(_: &[global_hotkey::hotkey::HotKey]) -> Result<(), String> {
    Err("macOS refused the clip keys: taken".into())
}

#[test]
fn keys_macos_refuses_are_said_on_the_stream_page() {
    let _one = setup();
    let mut h = open(obs_check_up);
    h.state_mut().register_keys = refused;
    let dir = planned(json!([]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    until(&mut h, "the stream live", live);
    until(&mut h, "the refusal", |h| {
        h.query_by_label("Clip keys off: macOS refused the clip keys: taken")
            .is_some()
    });
    fs::remove_file(home().join("live")).unwrap();
}

fn mark_fails(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "mark" => Err("OBS fell over".into()),
        _ => obs_check_up(name, args),
    }
}

#[test]
fn a_key_press_marks_via_the_window_and_a_failed_one_is_shown() {
    let _one = setup();
    let dir = planned(json!([]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    let mut h = open(obs_check_up);
    until(&mut h, "the keys on", keys_on);
    keys::press(&h.ctx, 5);
    until(&mut h, "the mark", |_| toml().contains("minutes = 5"));
    assert!(toml().contains("via = \"window\""), "{}", toml());
    drop(h);
    let mut h = open(mark_fails);
    until(&mut h, "the keys on", keys_on);
    keys::press(&h.ctx, 3);
    until(&mut h, "the failure on the page", |h| {
        h.query_by_label("The 3 minute key didn't mark: OBS fell over")
            .is_some()
    });
    assert!(h.state().toasts.iter().any(|(t, _)| t == "OBS fell over"));
    fs::remove_file(home().join("live")).unwrap();
}

#[test]
fn next_ticks_the_current_section_via_the_window_and_card_hides_it() {
    let _one = setup();
    let dir = planned(json!([{"title": "Intro", "minutes": 5}, {"title": "Q&A"}]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    static TICKS: Mutex<Vec<Value>> = Mutex::new(Vec::new());
    fn ticks(name: &str, args: &Value) -> Result<Value, String> {
        if name == "plan_tick" {
            TICKS.lock().unwrap().push(args.clone());
        }
        // backend::window runs it as the window, Via::Window.
        obs_check_up(name, args)
    }
    ops::dispatch("live_settings", &json!({"card": "on"}), Via::Mcp).unwrap();
    let mut h = open(ticks);
    until(&mut h, "the keys on", keys_on);
    let title = |h: &Harness<App>| stream::card(&h.ctx).map(|c| c["title"].clone());
    keys::pressed(&h.ctx, "next");
    // The tick's reply moves the card on, without waiting for the poll.
    until(&mut h, "the card on Q&A", |h| {
        title(h) == Some("Q&A".into())
    });
    keys::pressed(&h.ctx, "next");
    until(&mut h, "both ticked", |_| {
        toml().matches("done = ").count() == 2
    });
    // Intro is id 1, Q&A id 2: two presses, two sections.
    let ticks = TICKS.lock().unwrap().clone();
    let ids: Vec<_> = ticks.iter().map(|t| t["id"].clone()).collect();
    assert_eq!(ids, [1, 2], "{ticks:?}");
    until(&mut h, "the card on", |h| {
        settings::with(&h.ctx, |s, _| s.live["card"] == true)
    });
    assert!(!card::hidden());
    keys::pressed(&h.ctx, "card");
    assert!(card::hidden());
    keys::pressed(&h.ctx, "card");
    assert!(!card::hidden());
    // With [live] card off, the key does nothing.
    settings::with(&h.ctx, |s, _| s.live["card"] = false.into());
    keys::pressed(&h.ctx, "card");
    assert!(!card::hidden());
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
    h.state_mut().page = Page::Stream;
    // The footer's OBS check and the stream poll are in flight.
    h.run_steps(5);
    assert!(h.query_by_label("Working…").is_none());
}

/// The chat reader's state in [`studio`]'s `stream_status`.
static CHAT: Mutex<Value> = Mutex::new(Value::Null);
/// What [`studio`]'s `chat_show` was asked, in order.
static SHOWN: Mutex<Vec<Value>> = Mutex::new(Vec::new());

/// Appends messages to the stream's `chat.jsonl`, as the reader would,
/// with ids from where the file is.
fn chat_lines(dir: &Path, list: &[(&str, &str)]) {
    use std::io::Write;
    let file = dir.join("chat.jsonl");
    let had = fs::read_to_string(&file).map_or(0, |t| t.lines().count());
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .unwrap();
    for (i, (author, text)) in list.iter().enumerate() {
        let line = json!({"at": "2026-12-05T14:00:00Z", "platform": "youtube",
            "author_id": format!("UC{author}"), "author": author, "text": text,
            "id": format!("m{}", had + i + 1)});
        writeln!(f, "{line}").unwrap();
    }
}

/// The two messages the tests and the snapshot show: Bangla, and a web
/// address.
fn two_messages(dir: &Path) {
    chat_lines(
        dir,
        &[
            ("rifat", "ভাই এটা কিভাবে করলেন?"),
            ("sam", "see https://example.com/redo for the bug"),
        ],
    );
}

/// Studio's encoder as `stream_status` will give it (ENCODER.md): YouTube
/// live, Instagram reconnecting 12 s, X failed, chat read ([`CHAT`]) and an
/// open poll. The section is the plan's first item. `chat_show` is
/// recorded in [`SHOWN`]. The rest is real, `chat` too.
fn studio(name: &str, args: &Value) -> Result<Value, String> {
    let ago = |s: i64| (jiff::Timestamp::now() - jiff::SignedDuration::from_secs(s)).to_string();
    if name == "chat_show" {
        SHOWN.lock().unwrap().push(args.clone());
        return Ok(json!({"shown": args["id"]}));
    }
    let mut v = obs_check_up(name, args)?;
    if name == "stream_status" && v["live"]["state"] == "live" {
        v.as_object_mut().unwrap().remove("obs");
        let first = v["plan"]
            .as_array()
            .and_then(|p| p.iter().find(|i| i["done"].is_null()));
        if let Some(i) = first {
            v["section"] = json!({"id": i["id"], "title": i["title"], "points": ["ask what to build next"],
                "spent": 730, "planned": 1200, "next": "Tease next week"});
        }
        v["encoder"] = json!({
            "state": "live", "since": ago(5025), "error": null,
            "recording": {"path": "/tmp/recording.mov", "seconds": 5025.2, "bytes": 3812000000u64},
            "sources": {"mic": {"name": "Mic", "ok": true, "level": 0.42},
                        "system_sound": {"on": true, "level": 0.10}},
            "layouts": [
                {"name": "horizontal", "width": 1920, "height": 1080, "fps": 30.0, "late": 0.001},
                {"name": "vertical", "width": 1080, "height": 1920, "fps": 30.0, "late": 0.0},
            ],
            "outputs": [
                {"platform": "youtube", "layout": "horizontal", "state": "live", "kbps": 5980,
                 "since": ago(5020), "error": null},
                {"platform": "instagram", "layout": "vertical", "state": "reconnecting", "kbps": 0,
                 "since": ago(12), "error": null},
                {"platform": "x", "layout": "horizontal", "state": "failed", "kbps": 0,
                 "since": ago(40), "error": "the server closed the connection"},
            ],
            "chat": match CHAT.lock().unwrap().clone() {
                Value::Null => json!({"state": "reading", "count": 2, "error": null}),
                c => c,
            },
            "poll": {"id": 1, "question": "What next?", "options": ["Shorts", "Chat replay", "Thumbnails"],
                     "votes": [12, 30, 4], "ends": ago(-42)},
        });
    }
    Ok(v)
}

/// Poll 1 of [`studio`]'s encoder, planned and opened with the real
/// operations, so the panel counts it.
fn poll_open(dir: &Path) {
    let polls =
        json!([{"question": "What next?", "options": ["Shorts", "Chat replay", "Thumbnails"]}]);
    ops::dispatch(
        "poll_set",
        &json!({"project": dir, "polls": polls}),
        Via::Mcp,
    )
    .unwrap();
    ops::dispatch("poll_start", &json!({"project": dir, "id": 1}), Via::Mcp).unwrap();
}

#[test]
fn studio_health_line_tabs_chat_and_next() {
    let _one = setup();
    let dir = planned(json!([{"title": "Q&A", "minutes": 20}, {"title": "Tease next week"}]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    poll_open(&dir);
    two_messages(&dir);
    let mut h = open(studio);
    until(&mut h, "the outputs", |h| {
        h.query_by_label_contains("Instagram ● reconnecting, 1")
            .is_some()
    });
    // X failed: said in red, and the stream runs on with its timer.
    h.get_by_label_contains("X ● failed, ");
    h.get_by_label("X: the server closed the connection");
    h.get_by_label("YouTube ● 6.0 Mbps");
    h.get_by_label("● LIVE");
    assert!(live(&h));
    // No OBS line with Studio's encoder.
    assert!(h.query_by_label("OBS recording").is_none());
    h.get_by_label("Horizontal · what YouTube and X get");
    h.get_by_label("What next?");
    // The encoder's count of the open poll.
    h.get_by_label("2 Chat replay");
    h.get_by_label("30");
    h.get_by_label("End poll");
    // The counts on the tabs.
    h.get_by_label("Chat 2");
    h.get_by_label("Marks 0");
    h.get_by_label("Agent 0");
    press(&mut h, "Clip 1 min");
    until(&mut h, "the mark counted", |h| {
        h.query_by_label("Marks 1").is_some()
    });
    // A web address in chat is plain text, not a link.
    press(&mut h, "Chat 2");
    until(&mut h, "the chat", |h| {
        h.query_by_label("see https://example.com/redo for the bug")
            .is_some()
    });
    assert!(h.query_by_role(Role::Link).is_none());
    // Next ticks the section under way.
    h.get_by_label("• ask what to build next");
    h.get_by_role_and_label(Role::Button, "Next").click();
    h.run_steps(2);
    until(&mut h, "the tick", |_| toml().contains("done = "));
    // The tick's reply keeps the encoder: still Studio's layout and tab.
    h.get_by_label("Chat 2");
    h.get_by_label("rifat");
    fs::remove_file(home().join("live")).unwrap();
}

/// A stream live on Studio's encoder with the Chat tab open, its chat
/// read with the real `chat`.
fn chat_open(state: Value) -> (PathBuf, Harness<'static, App>) {
    *CHAT.lock().unwrap_or_else(|e| e.into_inner()) = state;
    SHOWN.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let dir = planned(json!([{"title": "Q&A", "minutes": 20}]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    let mut h = open(studio);
    until(&mut h, "Studio's encoder", |h| {
        stream::with(&h.ctx, |s, _| s.view["encoder"].is_object())
    });
    stream::with(&h.ctx, |s, _| s.tab = stream::live::Tab::Chat);
    (dir, h)
}

#[test]
fn chat_rows_are_plain_text_and_show_puts_one_up() {
    let _one = setup();
    let (dir, mut h) = chat_open(Value::Null);
    two_messages(&dir);
    until(&mut h, "the rows", |h| {
        h.query_by_label("see https://example.com/redo for the bug")
            .is_some()
    });
    h.get_by_label("Reading YouTube's chat");
    h.get_by_label("rifat");
    // Bangla is a picture Core Text drew, read out as its text.
    h.get_by_label("ভাই এটা কিভাবে করলেন?");
    assert!(h.query_by_role(Role::Link).is_none());
    // Show on sam's row, then Hide.
    h.get_all_by_label("Show").nth(1).unwrap().click();
    until(&mut h, "Hide", |h| h.query_by_label("Hide").is_some());
    press(&mut h, "Hide");
    until(&mut h, "no Hide", |h| h.query_by_label("Hide").is_none());
    // The project as core wrote it in the live file.
    let p = stream::with(&h.ctx, |s, _| s.view["project"].clone());
    assert_eq!(
        *SHOWN.lock().unwrap(),
        [json!({"project": p, "id": "m2"}), json!({"project": p})]
    );
    fs::remove_file(home().join("live")).unwrap();
}

#[test]
fn chat_says_a_spent_quota_and_a_missing_sign_in_in_plain_words() {
    let _one = setup();
    let quota = json!({"state": "failed", "count": 0,
        "error": "YouTube answered 403: quotaExceeded The request cannot be completed because you have exceeded your quota."});
    let (_, mut h) = chat_open(quota);
    until(&mut h, "the quota line", |h| {
        h.query_by_label_contains("chat allowance for today is used up")
            .is_some()
    });
    assert!(h.query_by_label_contains("quotaExceeded").is_none());
    fs::remove_file(home().join("live")).unwrap();
    drop(h);

    let _ = fs::remove_dir_all(streams().join("planned"));
    let off = json!({"state": "off", "count": 0,
        "error": "Mine isn't signed in to read chat. Sign in again with youtube_connect and chat"});
    let (_, mut h) = chat_open(off);
    until(&mut h, "the sign-in line", |h| {
        h.query_by_label("Sign in again to let Studio read your chat.")
            .is_some()
    });
    press(&mut h, "Settings ›");
    assert_eq!(h.state().page, Page::Settings);
    fs::remove_file(home().join("live")).unwrap();
}

#[test]
fn the_pop_up_setting_is_written_to_chat() {
    let _one = setup();
    let (_, mut h) = chat_open(Value::Null);
    let setting = |h: &Harness<App>| {
        h.get_by_role_and_label(Role::ComboBox, "Pop-ups on the stream")
            .value()
    };
    until(&mut h, "the setting read", |h| {
        setting(h).as_deref() == Some("All")
    });
    h.get_by_role_and_label(Role::ComboBox, "Pop-ups on the stream")
        .click();
    h.run_steps(2);
    press(&mut h, "Picked");
    until(&mut h, "the setting written", |_| {
        fs::read_to_string(home().join("config.toml"))
            .unwrap()
            .contains("popups = \"picked\"")
    });
    fs::remove_file(home().join("live")).unwrap();
}

#[test]
fn the_chat_list_follows_the_newest_and_holds_still_when_scrolled_up() {
    let _one = setup();
    let (dir, mut h) = chat_open(Value::Null);
    let many: Vec<(String, String)> = (1..=60)
        .map(|i| (format!("viewer{i}"), format!("message {i}")))
        .collect();
    let list: Vec<(&str, &str)> = many.iter().map(|(a, t)| (a.as_str(), t.as_str())).collect();
    chat_lines(&dir, &list);
    until(&mut h, "60 rows", |h| {
        h.query_by_label("message 60").is_some()
    });
    // Following: the newest is at the list's foot, 360 points under the
    // setting above it at most.
    let foot = h
        .get_by_role_and_label(Role::ComboBox, "Pop-ups on the stream")
        .rect()
        .max
        .y
        + 380.0;
    let newest = h.get_by_label("message 60").rect();
    assert!(newest.max.y <= foot, "{newest:?} {foot}");
    assert!(newest.max.y > foot - 60.0, "{newest:?} {foot}");
    // A new one is followed.
    chat_lines(&dir, &[("late", "message 61")]);
    until(&mut h, "row 61", |h| {
        h.query_by_label("message 61").is_some()
    });
    h.run_steps(4);
    let r = h.get_by_label("message 61").rect();
    assert!(r.max.y <= foot && r.max.y > foot - 60.0, "{r:?} {foot}");
    // Scrolled up, more coming in doesn't move what's read.
    h.hover_at(r.center());
    h.event(eframe::egui::Event::MouseWheel {
        unit: eframe::egui::MouseWheelUnit::Point,
        delta: eframe::egui::vec2(0.0, 300.0),
        modifiers: Default::default(),
    });
    h.run_steps(10);
    let read = h.get_by_label("message 40").rect();
    chat_lines(&dir, &[("more", "message 62"), ("more", "message 63")]);
    until(&mut h, "row 63", |h| {
        h.query_by_label("message 63").is_some()
    });
    h.run_steps(4);
    assert_eq!(h.get_by_label("message 40").rect(), read);
    fs::remove_file(home().join("live")).unwrap();
}

#[test]
fn a_chat_backlog_arrives_whole() {
    let _one = setup();
    let (dir, mut h) = chat_open(Value::Null);
    let many: Vec<(String, String)> = (1..=250)
        .map(|i| (format!("viewer{i}"), format!("message {i}")))
        .collect();
    let list: Vec<(&str, &str)> = many.iter().map(|(a, t)| (a.as_str(), t.as_str())).collect();
    chat_lines(&dir, &list);
    until(&mut h, "250 messages", |h| {
        stream::with(&h.ctx, |s, _| {
            let n: Vec<u64> = s.chat.iter().filter_map(|m| m["n"].as_u64()).collect();
            n == (1..=250).collect::<Vec<u64>>()
        })
    });
    fs::remove_file(home().join("live")).unwrap();
}

static RESTARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Studio's encoder died mid-stream, until `stream_start` starts it again.
fn dead_encoder(name: &str, args: &Value) -> Result<Value, String> {
    use std::sync::atomic::Ordering::SeqCst;
    if name == "stream_start" {
        RESTARTED.store(true, SeqCst);
    }
    let asked = if name == "stream_start" {
        "stream_status"
    } else {
        name
    };
    let mut v = obs_check_up(asked, args)?;
    if asked == "stream_status" && v["live"]["state"] == "live" {
        v.as_object_mut().unwrap().remove("obs");
        v["encoder"] = if RESTARTED.load(SeqCst) {
            json!({"state": "live", "error": null, "recording": {"path": "/tmp/recording-2.mov"}})
        } else {
            // A restart that failed leaves it stopped, not failed.
            json!({"state": "stopped", "error": "the encoder stopped without saying why"})
        };
    }
    Ok(v)
}

/// Issue #153: a stopped encoder is said on the Live page in red, with a
/// button that starts it again through stream_start; the stream stays live.
#[test]
fn a_dead_encoder_is_offered_a_restart() {
    let _one = setup();
    RESTARTED.store(false, std::sync::atomic::Ordering::SeqCst);
    let dir = planned(json!([{"title": "Q&A", "minutes": 20}]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    let mut h = open(dead_encoder);
    until(&mut h, "the offer", |h| {
        h.query_by_label("Start the encoder again").is_some()
    });
    h.get_by_label_contains("The encoder stopped: the encoder stopped without saying why");
    assert!(live(&h));
    press(&mut h, "Start the encoder again");
    until(&mut h, "the encoder running again", |h| {
        h.query_by_label("Start the encoder again").is_none()
    });
    assert!(RESTARTED.load(std::sync::atomic::Ordering::SeqCst));
    assert!(live(&h));
    fs::remove_file(home().join("live")).unwrap();
}

/// However long the plan and the marks, the clip buttons, Next and End
/// stream stay on a 1200x900 window, with OBS and with Studio's encoder.
#[test]
fn end_stream_stays_in_view() {
    for dispatch in [obs_check_up as backend::Dispatch, studio] {
        let _one = setup();
        let items: Vec<Value> = (1..=30)
            .map(|i| json!({"title": format!("Item {i}"), "minutes": 5}))
            .collect();
        let dir = planned(json!(items));
        ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
        for _ in 0..30 {
            ops::dispatch("mark", &json!({"minutes": 1, "project": dir}), Via::Mcp).unwrap();
        }
        let mut h = open(dispatch);
        until(&mut h, "the marks", |h| {
            h.query_by_label("Marks 30").is_some()
        });
        for tab in ["Plan", "Marks 30"] {
            press(&mut h, tab);
            for label in ["End stream", "Clip 5 min", "Next"] {
                let r = h.get_by_role_and_label(Role::Button, label).rect();
                assert!(r.max.y <= 900.0, "{label} at {r:?} with {tab}");
            }
        }
        // The list itself runs off the window.
        assert!(h.get_by_label("#1").rect().min.y > 900.0);
        fs::remove_file(home().join("live")).unwrap();
    }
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
        {"title": "Show the new build", "minutes": 15,
         "points": ["the marker bug from last week", "demo: redo a cut"]},
        // A line of Bangla, to see whether its conjuncts join (E-S9).
        {"title": "দর্শকদের প্রশ্ন: স্ক্রিপ্ট আর ক্ষমতা", "minutes": 20},
        {"title": "Tease next week", "minutes": 5},
    ]));
    let v = ops::dispatch("stream_status", &json!({"project": project}), Via::Mcp).unwrap();
    let polls = json!([{"question": "What next?", "options": ["Shorts", "Chat replay", "Thumbnails"],
        "section": v["plan"][1]["id"], "seconds": 60}]);
    ops::dispatch(
        "poll_set",
        &json!({"project": project, "polls": polls}),
        Via::Mcp,
    )
    .unwrap();
    // Clicks are off at 2x, so Set up is reached at 1x.
    let mut h = open(obs_live);
    until(&mut h, "the plan", |h| {
        h.query_by_label("Sections").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    press(&mut h, "Set up the stream →");
    snap(&mut h, "stream-setup");
    drop(h);
    let mut h = open_at(obs_live, 2.0);
    until(&mut h, "the plan", |h| {
        h.query_by_label("Sections").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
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
    stream::with(&h.ctx, |s, _| s.tab = Tab::Marks);
    until(&mut h, "two marks and the suggestion", |h| {
        h.query_by_label("#2").is_some() && h.query_by_label("Agent 1").is_some()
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
    drop(h);
    fs::remove_file(home().join("live")).unwrap();
    fs::remove_dir_all(&project).unwrap();
    let project = planned(json!([
        {"title": "Q&A", "minutes": 20, "points": ["ask what to build next"]},
        {"title": "Tease next week", "minutes": 5},
    ]));
    run("stream_start", json!({"project": project}));
    run("mark", json!({"minutes": 3}));
    poll_open(&project);
    two_messages(&project);
    let mut h = open_at(studio, 2.0);
    stream::with(&h.ctx, |s, _| s.tab = Tab::Chat);
    until(&mut h, "the chat", |h| {
        h.query_by_label_contains("example.com").is_some()
    });
    snap(&mut h, "stream-live-studio");
    drop(h);
    // A key set before the poll key came, on its default: only it is off.
    run(
        "live_settings",
        json!({"keys": "{\"1\": \"Control+Alt+P\"}"}),
    );
    let mut h = open_at(studio, 2.0);
    until(&mut h, "the poll key left off", |h| {
        h.query_by_label_contains("The poll key is off").is_some()
    });
    snap(&mut h, "stream-live-keys-off");
    run("live_settings", json!({"keys": "{\"1\": \"\"}"}));
    fs::remove_file(home().join("live")).unwrap();
}

/// What the after-the-stream test's `status` says of the steps and jobs.
static SCENE: Mutex<Value> = Mutex::new(Value::Null);

/// The real operations, with `status`'s jobs and step states from
/// [`SCENE`], so no job runs.
fn after(name: &str, args: &Value) -> Result<Value, String> {
    let mut v = obs_check_up(name, args)?;
    if name == "status" {
        let scene = SCENE.lock().unwrap().clone();
        v["jobs"] = scene["jobs"].clone();
        for step in v["steps"].as_array_mut().unwrap() {
            let id = step["id"].as_str().unwrap().to_string();
            for (k, x) in scene["steps"][&id].as_object().into_iter().flatten() {
                step[k] = x.clone();
            }
        }
    }
    Ok(v)
}

fn scene(steps: Value, jobs: Value) {
    *SCENE.lock().unwrap() = json!({"steps": steps, "jobs": jobs});
}

/// A stream started with the real operations and ended by hand, so no prep
/// job is queued and no runner starts.
fn ended_stream() -> PathBuf {
    let dir = planned(json!([{"title": "Q&A", "minutes": 20}]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    fs::remove_file(home().join("live")).unwrap();
    let file = dir.join("project.toml");
    let ended = format!("state = \"ended\"\nended = \"{}\"", jiff::Timestamp::now());
    let toml = fs::read_to_string(&file).unwrap();
    assert!(toml.contains("state = \"live\""), "{toml}");
    fs::write(&file, toml.replacen("state = \"live\"", &ended, 1)).unwrap();
    dir
}

/// `target/snapshots/<name>.png` for the PR.
fn snap(h: &mut Harness<App>, name: &str) {
    #[cfg(feature = "snapshots")]
    {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
        fs::create_dir_all(dir).unwrap();
        h.render()
            .unwrap()
            .save(format!("{dir}/{name}.png"))
            .unwrap();
    }
    let _ = (h, name);
}

/// Whether a frame from now asks for `text` on the clipboard.
fn copies(h: &mut Harness<App>, text: &str) -> bool {
    (0..4).any(|_| {
        h.step();
        h.output()
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, eframe::egui::OutputCommand::CopyText(t) if t == text))
    })
}

#[test]
fn after_the_stream_rows_follow_the_jobs_and_steps() {
    let _one = setup();
    ended_stream();
    let running = json!([{"id": "p1", "kind": "prep", "tool": "prep", "state": "running"}]);
    scene(json!({}), running);
    let mut h = open(after);
    until(&mut h, "prep running", |h| {
        h.query_by_label("Cutting and transcribing").is_some()
    });
    h.get_by_label("Your clips are on their way");
    h.get_by_label("Activity ›");
    assert!(h.query_by_label_contains("Tell it:").is_none());

    let cut = json!({"state": "done", "output": [{"path": "cuts/1.mp4"}, {"path": "cuts/2.mp4"}]});
    let prep_done = json!([{"id": "p1", "kind": "prep", "tool": "prep", "state": "done"}]);
    scene(
        json!({"cuts": cut, "edits": {"ready": true}}),
        prep_done.clone(),
    );
    until(&mut h, "edits waiting on the agent", |h| {
        h.query_by_label("Tell it: \"Edit my stream clips\"")
            .is_some()
    });
    h.get_by_label("Cut 2 stretches from the recording");
    snap(&mut h, "stream-after-agent");
    h.get_by_label("Copy").click();
    assert!(copies(&mut h, stream::SENTENCE));

    // Claimed: the agent is on it. A done render from an earlier round
    // isn't this round's.
    let mut old = prep_done.as_array().unwrap().clone();
    old.push(json!({"id": "r0", "kind": "render", "tool": "local", "state": "done"}));
    scene(
        json!({"cuts": cut, "edits": {"ready": true, "claim": {"by": "pane 1"}}}),
        json!(old),
    );
    until(&mut h, "edits claimed", |h| {
        h.query_by_label("Your agent is editing").is_some()
    });
    assert!(h.query_by_label_contains("Tell it:").is_none());
    assert!(h.query_by_label("Rendered").is_none());
    h.get_by_label("Render");

    let mut jobs = prep_done.as_array().unwrap().clone();
    jobs.push(
        json!({"id": "r1", "kind": "render", "tool": "local", "state": "failed",
        "error": "exited with 1: no such file: cuts/2.mp4"}),
    );
    scene(
        json!({"cuts": cut, "edits": {"state": "done"}}),
        json!(jobs),
    );
    until(&mut h, "the failed render", |h| {
        h.query_by_label("Render failed").is_some()
    });
    h.get_by_label("exited with 1: no such file: cuts/2.mp4");
    h.get_by_label("Your agent edited the clips");
    snap(&mut h, "stream-after-failed");
    press(&mut h, "Activity ›");
    assert_eq!(h.state().page, Page::Activity);
    let (_, icon, name) = PAGES.iter().find(|p| p.0 == Page::Stream).unwrap();
    press(&mut h, &format!("{icon}  {name}"));

    jobs[1]["state"] = "done".into();
    let steps = json!({"cuts": cut, "edits": {"state": "done"}, "clips": {"state": "review"}});
    scene(steps, json!(jobs));
    until(&mut h, "clips in review", |h| {
        h.query_by_label("Review the clips ›").is_some()
    });
    h.get_by_label("Rendered");
    h.get_by_label("Your clips are ready");
    snap(&mut h, "stream-after-review");
    press(&mut h, "Review the clips ›");
    assert_eq!(h.state().page, Page::Clips);
    // On this stream's review, not the list.
    h.run_steps(2);
    h.get_by_label("← Clips");
}

/// [`after`], with ENCODER.md's sample recording in `stream_status`.
fn recorded(name: &str, args: &Value) -> Result<Value, String> {
    let mut v = after(name, args)?;
    if name == "stream_status" {
        v["encoder"] = json!({"state": "stopped", "recording":
        {"path": "/streams/Q&A/recording.mov", "seconds": 5025.2, "bytes": 3812000000u64},
        "outputs": [
            {"platform": "youtube", "state": "stopped", "error": null},
            {"platform": "x", "state": "stopped", "error": "didn't close in 10 seconds"},
            {"platform": "tiktok", "state": "failed", "error": "tiktok: it has no stream key"},
        ]});
    }
    Ok(v)
}

#[test]
fn after_the_stream_says_the_recording_is_saved() {
    let _one = setup();
    ended_stream();
    scene(json!({}), json!([]));
    let mut h = open(recorded);
    until(&mut h, "the recording row", |h| {
        h.query_by_label("Recording saved · 1:23:45 · 3.8 GB")
            .is_some()
    });
    h.get_by_label("Show in Finder");
    // What each output last said, too.
    h.get_by_label("X: didn't close in 10 seconds");
    h.get_by_label("TikTok: it has no stream key");
    assert!(h.query_by_label_contains("YouTube:").is_none());
    snap(&mut h, "stream-after-recording");
}

#[test]
fn after_the_stream_says_where_the_chat_was_saved() {
    let _one = setup();
    let dir = ended_stream();
    scene(json!({}), json!([]));
    two_messages(&dir);
    let mut h = open(after);
    until(&mut h, "the chat row", |h| {
        h.query_by_label_contains("Chat saved in ").is_some()
    });
    let shown = stream::with(&h.ctx, |s, _| s.view["project"].clone());
    let line = format!("Chat saved in {}/chat.jsonl", shown.as_str().unwrap());
    h.get_by_label(&line);
    h.get_by_label("Show the chat in Finder");
}

/// Takes the clips folder out of the config, so setup isn't done.
fn no_folder() {
    let file = home().join("config.toml");
    let text = fs::read_to_string(&file).unwrap();
    let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with("folder")).collect();
    fs::write(&file, kept.join("\n")).unwrap();
}

/// The window with OBS off and setup not done.
fn open_not_ready() -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .build_eframe(|cc| App::new(&cc.egui_ctx, backend::window));
    h.state_mut().page = Page::Stream;
    until(&mut h, "the settings and OBS", |h| {
        settings::with(&h.ctx, |s, _| s.live.is_object() && !s.obs.is_null())
    });
    assert!(!settings::with(&h.ctx, |s, _| s.ready() || s.obs_up()));
    h
}

const WELCOME: &str = "Clip your live streams without leaving the stream.";

#[test]
fn obs_off_and_setup_not_done_a_live_stream_still_shows() {
    let _one = setup();
    let dir = planned(json!([{"title": "Q&A", "minutes": 20}]));
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    no_folder();
    let mut h = open_not_ready();
    until(&mut h, "the live page", |h| {
        h.query_by_label("End stream").is_some()
    });
    assert!(h.query_by_label(WELCOME).is_none());
}

#[test]
fn obs_off_and_setup_not_done_an_ended_stream_still_shows() {
    let _one = setup();
    ended_stream();
    no_folder();
    let mut h = open_not_ready();
    until(&mut h, "the after-stream page", |h| {
        h.query_by_label_contains("Your clips are").is_some()
    });
    assert!(h.query_by_label(WELCOME).is_none());
}

/// The ops the window sent, by name, for the poll tests.
static SENT: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn counting(name: &str, args: &Value) -> Result<Value, String> {
    if name.starts_with("poll_") {
        SENT.lock().unwrap().push(name.into());
    }
    obs_check_up(name, args)
}

/// The plan's poll editor: a poll under a section is saved with poll_set,
/// and one with a single option isn't, and says why.
#[test]
fn a_poll_under_a_section_is_saved_and_one_option_is_refused() {
    let _one = setup();
    let dir = planned(json!([{"title": "Q&A", "minutes": 20}]));
    let mut h = open(obs_check_up);
    until(&mut h, "the section saved", |h| {
        h.query_by_label("+ poll").is_some() && stream::with(&h.ctx, |s, _| s.view.is_object())
    });
    press(&mut h, "+ poll");
    type_in(&mut h, "▣ Poll", "What next?");
    type_in(&mut h, "Option 1", "Shorts");
    // Left with one option: refused here, nothing written.
    type_in(&mut h, "open for", "60");
    until(&mut h, "the refusal", |h| {
        h.query_by_label_contains("a poll needs at least two options")
            .is_some()
    });
    let file = dir.join("project.toml");
    assert!(!fs::read_to_string(&file).unwrap().contains("[[poll]]"));
    type_in(&mut h, "Option 2", "Chat replay");
    type_in(&mut h, "Option 1", "");
    until(&mut h, "the poll in project.toml", |_| {
        fs::read_to_string(&file).unwrap().contains("[[poll]]")
    });
    assert!(h.query_by_label_contains("at least two options").is_none());
    let v = ops::dispatch("stream_status", &json!({"project": dir}), Via::Mcp).unwrap();
    let poll = &v["polls"][0];
    assert_eq!(poll["question"], "What next?", "{v}");
    assert_eq!(poll["options"], json!(["Shorts", "Chat replay"]));
    assert_eq!(poll["seconds"], 60);
    assert_eq!(poll["section"], v["plan"][0]["id"]);
}

/// Live's Start and End, and the `poll` key, call poll_start and poll_end.
#[test]
fn start_end_and_the_poll_key_call_the_operations() {
    let _one = setup();
    SENT.lock().unwrap().clear();
    let dir = planned(json!([{"title": "Q&A"}]));
    let polls = json!([
        {"question": "What next?", "options": ["Shorts", "Chat replay"], "seconds": 60},
        {"question": "Tea or coffee?", "options": ["Tea", "Coffee"]},
    ]);
    ops::dispatch(
        "poll_set",
        &json!({"project": dir, "polls": polls}),
        Via::Mcp,
    )
    .unwrap();
    ops::dispatch("stream_start", &json!({"project": dir}), Via::Mcp).unwrap();
    let mut h = open(counting);
    until(&mut h, "the keys on", keys_on);
    assert!(keys::with(&h.ctx, |k| k
        .on
        .iter()
        .any(|(m, t)| *m == "poll" && t == "Control+Alt+P")));
    h.get_by_label("Next: What next?");
    press(&mut h, "Start poll");
    until(&mut h, "the poll open", |h| {
        h.query_by_label("End poll").is_some()
    });
    h.get_by_label("Votes are counted when it ends.");
    press(&mut h, "End poll");
    until(&mut h, "the result", |h| {
        h.query_by_label("Last poll: What next?").is_some()
    });
    // The key opens the next one and closes it.
    keys::pressed(&h.ctx, "poll");
    until(&mut h, "the second open", |h| {
        h.query_by_label("Tea or coffee?").is_some()
    });
    keys::pressed(&h.ctx, "poll");
    until(&mut h, "the second closed", |h| {
        h.query_by_label("Last poll: Tea or coffee?").is_some()
    });
    assert_eq!(
        *SENT.lock().unwrap(),
        ["poll_start", "poll_end", "poll_start", "poll_end"]
    );
    let toml = fs::read_to_string(dir.join("project.toml")).unwrap();
    assert_eq!(toml.matches("closed = ").count(), 2, "{toml}");
    fs::remove_file(home().join("live")).unwrap();
}

/// After the stream, each poll that ran with its count.
#[test]
fn after_the_stream_each_polls_result() {
    let _one = setup();
    let dir = ended_stream();
    let file = dir.join("project.toml");
    let poll = "\n[[poll]]\nid = 1\nquestion = \"What next?\"\noptions = [\"Shorts\", \"Chat replay\"]\nopened = \"2026-12-05T14:21:00Z\"\nclosed = \"2026-12-05T14:22:00Z\"\nvotes = [12, 30]\n";
    let mut toml = fs::read_to_string(&file).unwrap();
    toml.push_str(poll);
    fs::write(&file, toml).unwrap();
    scene(json!({}), json!([]));
    let mut h = open(after);
    until(&mut h, "the result", |h| {
        h.query_by_label("42 votes").is_some()
    });
    h.get_by_label("What next?");
    h.get_by_label("2 Chat replay");
    snap(&mut h, "stream-after-polls");
}

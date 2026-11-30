//! Clips and Review, driven headless on streams made with the real ops.
//! The clips aren't real video, so there's no player: a click on the strip
//! moves the playhead, which is what i and o read.

use std::path::Path;
use std::sync::Once;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use mockingbird_studio::ui::{App, PAGES, backend};
use serde_json::{Value, json};
use studio_core::{ops, project::Via};

fn home() {
    static HOME: Once = Once::new();
    HOME.call_once(|| {
        let home = tempfile::tempdir().unwrap().keep();
        // SAFETY: every test calls this first, and `Once` makes the others
        // wait until it's set.
        unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home) };
    });
}

fn run(op: &str, args: Value) -> Value {
    ops::dispatch(op, &args, Via::Cli).unwrap_or_else(|e| panic!("{op}: {e}"))
}

/// A stream whose `clips` step is in review with three 30-second clips.
/// The first has two segments. The files aren't video, so `duration` is
/// written into project.toml by hand, as ffprobe would have.
fn stream(title: &str) -> String {
    stream_in(title, "stream")
}

/// [`stream`], in a folder called `folder`.
fn stream_in(title: &str, folder: &str) -> String {
    home();
    let dir = tempfile::tempdir().unwrap().keep().join(folder);
    run(
        "project_new",
        json!({"dir": dir, "title": title, "workflow": "live"}),
    );
    let p = |f: &str| json!({"project": dir, "files": [f]});
    for (step, file) in [("cuts", "cuts/01.txt"), ("edits", "edits/01.toml")] {
        std::fs::write(dir.join(file), "x").unwrap();
        let mut args = p(file);
        args["step"] = step.into();
        run("submit", args);
    }
    let clips = ["clips/01.mp4", "clips/02.mp4", "clips/03.mp4"];
    for c in clips {
        std::fs::write(dir.join(c), "not a video").unwrap();
    }
    let segments = json!({"clips/01.mp4": [
        {"label": "Intro", "from": 0, "to": 10},
        {"label": "Demo", "from": 10, "to": 30},
    ]});
    run(
        "submit",
        json!({"project": dir, "step": "clips", "files": clips, "segments": segments.to_string()}),
    );
    let toml = dir.join("project.toml");
    let mut text = std::fs::read_to_string(&toml).unwrap();
    for c in clips {
        let line = format!("path = \"{c}\"\n");
        assert!(text.contains(&line), "{text}");
        text = text.replace(&line, &format!("{line}duration = 30.0\n"));
    }
    std::fs::write(toml, text).unwrap();
    dir.to_str().unwrap().into()
}

fn status(project: &str) -> Value {
    run("status", json!({"project": project}))
}

fn clips_step(project: &str) -> Value {
    let s = status(project);
    s["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "clips")
        .unwrap()
        .clone()
}

fn open() -> Harness<'static, App> {
    home();
    Harness::builder()
        .with_size([1200.0, 780.0])
        .build_eframe(|cc| App::new(&cc.egui_ctx, backend::window))
}

fn until(h: &mut Harness<App>, what: &str, done: impl Fn(&Harness<App>) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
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

fn page(h: &mut Harness<App>, name: &str) {
    let (_, icon, _) = PAGES.iter().find(|p| p.2 == name).unwrap();
    // Clips carries a count once a stream waits.
    h.get_by_label_contains(&format!("{icon}  {name}")).click();
    h.run_steps(2);
}

/// Opens Clips, then the stream named `title`.
fn review(h: &mut Harness<App>, title: &str) {
    page(h, "Clips");
    until(h, title, |h| shows(h, title));
    h.get_by_label(title).click();
    until(h, "the clips", |h| {
        h.query_by_label_contains("3 clips ·").is_some()
    });
}

/// Clicks the strip `frac` of the way along.
fn seek(h: &mut Harness<App>, frac: f32) {
    let r = h.get_by_label("Timeline").rect();
    let pos = pos2(r.left() + r.width() * frac, r.center().y);
    h.event(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    h.run_steps(2);
}

fn press(h: &mut Harness<App>, key: Key) {
    h.key_press(key);
    h.run_steps(2);
}

fn notes(project: &str) -> Vec<Value> {
    status(project)["open_notes"].as_array().unwrap().clone()
}

#[test]
fn keep_drop_then_approve_from_the_keys() {
    let project = stream("Keys stream");
    let mut h = open();
    review(&mut h, "Keys stream");
    press(&mut h, Key::K);
    until(&mut h, "one kept", |h| {
        shows(h, "3 clips · 1 kept · 0 dropped · 2 undecided")
    });
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::D);
    until(&mut h, "one dropped", |h| {
        shows(h, "3 clips · 1 kept · 1 dropped · 1 undecided")
    });
    assert!(h.get_by_label("Approve").accesskit_node().is_disabled());
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::K);
    until(&mut h, "all decided", |h| {
        shows(h, "3 clips · 2 kept · 1 dropped · 0 undecided")
    });
    h.get_by_label("Approve").click();
    until(&mut h, "approved", |h| shows(h, "Approved"));
    let step = clips_step(&project);
    assert_eq!(step["state"], "approved");
    assert_eq!(step["last_decision"]["via"], "window");
    let out = &step["output"];
    let decided: Vec<_> = (0..3).map(|i| &out[i]["decision"]["decision"]).collect();
    assert_eq!(decided, [&json!("keep"), &json!("drop"), &json!("keep")]);
    let toml = std::fs::read_to_string(Path::new(&project).join("project.toml")).unwrap();
    assert!(toml.contains("decision = \"approved\""), "{toml}");
    assert!(toml.contains("via = \"window\""), "{toml}");
}

#[test]
fn a_stretch_from_i_and_o_and_o_first_asks_for_i() {
    let project = stream("Stretch stream");
    let mut h = open();
    review(&mut h, "Stretch stream");
    press(&mut h, Key::O);
    h.get_by_label("Press i first");
    // Nothing was asked of the server: no note, and no "Working…".
    h.run_steps(5);
    assert!(notes(&project).is_empty());
    assert!(h.state().toasts.is_empty(), "{:?}", h.state().toasts);

    seek(&mut h, 0.25);
    press(&mut h, Key::I);
    assert!(!shows(&h, "Press i first"));
    seek(&mut h, 0.75);
    press(&mut h, Key::O);
    h.get_by_label("Cut this out").click();
    until(&mut h, "the bar", |_| !notes(&project).is_empty());
    let n = &notes(&project)[0];
    assert_eq!(n["text"], "Cut this out");
    assert_eq!(n["path"], "clips/01.mp4");
    let (at, to) = (n["at"].as_f64().unwrap(), n["to"].as_f64().unwrap());
    assert!((at - 7.5).abs() < 0.5 && (to - 22.5).abs() < 0.5, "{n}");
}

#[test]
fn the_keys_do_nothing_with_another_page_showing() {
    let project = stream("Hidden stream");
    let mut h = open();
    review(&mut h, "Hidden stream");
    page(&mut h, "Videos");
    seek_free_keys(&mut h);
    page(&mut h, "Ideas");
    seek_free_keys(&mut h);
    h.run_steps(5);
    assert!(notes(&project).is_empty());
    let step = clips_step(&project);
    assert!(step["output"][0].get("decision").is_none(), "{step}");
    assert_eq!(step["state"], "review");
}

#[test]
fn o_at_or_before_i_marks_no_stretch() {
    let project = stream("Backwards stream");
    let mut h = open();
    review(&mut h, "Backwards stream");
    seek(&mut h, 0.75);
    press(&mut h, Key::I);
    seek(&mut h, 0.25);
    press(&mut h, Key::O);
    h.get_by_label("Press o after the start");
    assert!(
        h.get_by_label("Cut this out")
            .accesskit_node()
            .is_disabled()
    );
    h.run_steps(5);
    assert!(notes(&project).is_empty());
}

/// `status` for a stream in a `slow-` folder answers after 300 ms.
fn slow(op: &str, args: &Value) -> Result<Value, String> {
    let project = args["project"].as_str().unwrap_or_default();
    if op == "status" && project.contains("slow-") {
        std::thread::sleep(Duration::from_millis(300));
    }
    backend::window(op, args)
}

#[test]
fn a_late_status_for_the_stream_left_is_dropped() {
    stream_in("First stream", "slow-stream");
    stream("Second stream");
    home();
    let mut h = Harness::builder()
        .with_size([1200.0, 780.0])
        .build_eframe(|cc| App::new(&cc.egui_ctx, slow));
    page(&mut h, "Clips");
    until(&mut h, "both streams", |h| {
        shows(h, "First stream") && shows(h, "Second stream")
    });
    // Leave the slow one before its status answers, and open the other.
    h.get_by_label("First stream").click();
    h.run_steps(2);
    h.get_by_label("← Clips").click();
    h.run_steps(2);
    h.get_by_label("Second stream").click();
    // The click's own frame still draws the list.
    h.step();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        h.step();
        assert!(
            !shows(&h, "First stream"),
            "the slow stream's status showed"
        );
        if shows(&h, "Second stream") && h.query_by_label_contains("3 clips ·").is_some() {
            break;
        }
        assert!(Instant::now() < end, "never saw the second stream");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Past the slow reply: still the second stream.
    std::thread::sleep(Duration::from_millis(400));
    h.run_steps(3);
    assert!(!shows(&h, "First stream"));
    assert!(shows(&h, "Second stream"));
}

fn seek_free_keys(h: &mut Harness<App>) {
    for key in [Key::K, Key::D, Key::I, Key::O, Key::N, Key::Space] {
        press(h, key);
    }
}

#[test]
fn send_back_lists_the_open_notes_and_sends_them() {
    let project = stream("Redo stream");
    run(
        "note_add",
        json!({"project": project, "step": "clips", "path": "clips/02.mp4", "at": 5, "text": "start later"}),
    );
    let mut h = open();
    review(&mut h, "Redo stream");
    h.get_by_label("Send back").click();
    until(&mut h, "the sheet", |h| shows(h, "Send back with notes"));
    // The sheet's first frame only measures it; it's drawn in place after.
    h.run_steps(2);
    h.get_by_label("Clip 02 0:05");
    h.get_by_label("start later");
    h.get_all_by_label("Send back").last().unwrap().click();
    until(&mut h, "sent back", |h| shows(h, "Sent back"));
    let step = clips_step(&project);
    assert_eq!(step["state"], "redo");
    let d = &step["last_decision"];
    assert_eq!(
        (&d["via"], &d["decision"]),
        (&json!("window"), &json!("redo"))
    );
    assert_eq!(d["note"], "See the notes on the clips.");
    // The notes stay open for the agent to act on.
    assert_eq!(notes(&project).len(), 1);
}

/// The image for the PR: a clip with a point note and a stretch on its
/// strip, at 2x, into `target/snapshots/`. Not run in CI.
#[cfg(feature = "snapshots")]
#[test]
fn snapshot() {
    let project = stream("Building the clip editor live");
    let note = |at: f64, to: Option<f64>, text: &str| {
        let mut a = json!({"project": project, "step": "clips", "path": "clips/01.mp4", "at": at, "text": text});
        if let Some(to) = to {
            a["to"] = to.into();
        }
        run("note_add", a);
    };
    note(4.0, None, "Start here");
    note(12.0, Some(19.5), "Cut this out: the typo");
    run(
        "short_decide",
        json!({"project": project, "path": "clips/02.mp4", "decision": "keep"}),
    );
    run(
        "short_decide",
        json!({"project": project, "path": "clips/03.mp4", "decision": "drop"}),
    );
    home();
    let mut h = Harness::builder()
        .with_size([1200.0, 780.0])
        .with_pixels_per_point(2.0)
        .build_eframe(|cc| App::new(&cc.egui_ctx, backend::window));
    // At 2x the tree's rects are in pixels, so clicks go to half of them.
    let click = |h: &mut Harness<App>, label: &str, frac: f32| {
        let r = h.get_by_label(label).rect();
        let pos = pos2(r.left() + r.width() * frac, r.center().y) / 2.0;
        h.event(Event::PointerMoved(pos));
        for pressed in [true, false] {
            let button = PointerButton::Primary;
            let modifiers = Modifiers::NONE;
            h.event(Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            });
        }
        h.run_steps(2);
    };
    h.state_mut().page = mockingbird_studio::ui::Page::Clips;
    let title = "Building the clip editor live";
    until(&mut h, title, |h| shows(h, title));
    click(&mut h, title, 0.5);
    until(&mut h, "the clips", |h| {
        h.query_by_label_contains("3 clips ·").is_some()
    });
    click(&mut h, "Timeline", 0.3);
    let dir: std::path::PathBuf =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots").into();
    std::fs::create_dir_all(&dir).unwrap();
    h.render().unwrap().save(dir.join("review.png")).unwrap();
}

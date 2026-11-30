//! Videos: the list and a project's page, driven headless on projects made
//! with the real ops in the test's own folders.

use std::path::Path;
use std::sync::Once;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mockingbird_studio::ui::{App, Page, backend};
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

/// An explainer project in a new folder, listed.
fn video(title: &str) -> String {
    home();
    let dir = tempfile::tempdir().unwrap().keep().join("video");
    let got = run("project_new", json!({"dir": dir, "title": title}));
    got["project"].as_str().unwrap().into()
}

/// Submits `file` with `text` for `step`, and approves it when it's a gate.
fn pass(project: &str, step: &str, file: &str, text: &str, approve: bool) {
    std::fs::write(Path::new(project).join(file), text).unwrap();
    run(
        "submit",
        json!({"project": project, "step": step, "files": [file]}),
    );
    if approve {
        run("approve", json!({"project": project, "step": step}));
    }
}

/// A project whose script is in review.
fn script_in_review(title: &str) -> String {
    let p = video(title);
    pass(&p, "research", "research/notes.md", "sources", true);
    pass(
        &p,
        "script",
        "script/script.md",
        "# Cold open\nA line to say.\n",
        false,
    );
    p
}

fn status(project: &str) -> Value {
    run("status", json!({"project": project}))
}

fn step(project: &str, id: &str) -> Value {
    let s = status(project);
    let steps = s["steps"].as_array().unwrap();
    steps.iter().find(|s| s["id"] == id).unwrap().clone()
}

fn listed(project: &str) -> bool {
    let all = run("projects", json!({}));
    all["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["project"] == project)
}

fn toml(project: &str) -> String {
    std::fs::read_to_string(Path::new(project).join("project.toml")).unwrap()
}

fn open() -> Harness<'static, App> {
    home();
    let mut h = Harness::builder()
        .with_size([1200.0, 780.0])
        .build_eframe(|cc| App::new(&cc.egui_ctx, backend::window));
    h.state_mut().page = Page::Videos;
    h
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

/// Types `text` into the empty field named `label`.
fn type_in(h: &mut Harness<App>, role: Role, label: &str, text: &str) {
    h.get_by_role_and_label(role, label).focus();
    h.run_steps(1);
    h.get_by_role_and_label(role, label).type_text(text);
    h.run_steps(1);
}

/// Opens the project titled `title` from the list.
fn project(h: &mut Harness<App>, title: &str) {
    until(h, title, |h| shows(h, title));
    h.get_by_label(title).click();
    until(h, "its steps", |h| shows(h, "← Videos"));
}

#[test]
fn add_a_folder_note_its_script_and_send_it_back() {
    let p = script_in_review("Folder video");
    // Made in the test and taken off the list, so the window adds it.
    run("project_remove", json!({"project": p}));
    assert!(!listed(&p));
    // Another card, so the list has loaded before the click: the buttons
    // move once it has.
    video("Neighbour video");
    let mut h = open();
    until(&mut h, "the list", |h| shows(h, "Neighbour video"));
    h.get_by_label("Add existing folder").click();
    until(&mut h, "the sheet", |h| {
        shows(h, "The project's folder, with its project.toml")
    });
    h.run_steps(2);
    type_in(
        &mut h,
        Role::TextInput,
        "The project's folder, with its project.toml",
        &p,
    );
    h.run_steps(2);
    h.get_by_label("Add").click();
    project(&mut h, "Folder video");
    assert!(listed(&p));
    until(&mut h, "the script", |h| {
        shows(h, "Script · version 1 · Waiting for you")
    });
    until(&mut h, "its text", |h| {
        h.query_by_label_contains("A line to say.").is_some()
    });
    type_in(
        &mut h,
        Role::MultilineTextInput,
        "A note on this file",
        "Open on the number",
    );
    h.run_steps(2);
    h.get_by_label("Add a note").click();
    until(&mut h, "the note", |h| shows(h, "Open on the number"));
    let notes = status(&p)["open_notes"].clone();
    assert_eq!(notes[0]["path"], "script/script.md", "{notes}");
    h.get_by_label("Send back").click();
    until(&mut h, "the sheet", |h| shows(h, "Send back with notes"));
    h.run_steps(2);
    h.get_all_by_label("Send back").last().unwrap().click();
    until(&mut h, "sent back", |h| {
        shows(h, "Script · version 1 · Sent back")
    });
    assert_eq!(step(&p, "script")["state"], "redo");
    let t = toml(&p);
    assert!(t.contains("decision = \"redo\""), "{t}");
    assert!(t.contains("note = \"See the notes.\""), "{t}");
}

#[test]
fn approve_is_written_as_from_the_window() {
    let p = script_in_review("Approve video");
    let mut h = open();
    project(&mut h, "Approve video");
    until(&mut h, "the script", |h| {
        shows(h, "Script · version 1 · Waiting for you")
    });
    h.get_by_label("Approve").click();
    until(&mut h, "approved", |h| {
        shows(h, "Script · version 1 · Approved")
    });
    let d = step(&p, "script")["last_decision"].clone();
    assert_eq!(
        (&d["decision"], &d["via"]),
        (&json!("approved"), &json!("window"))
    );
    assert!(toml(&p).contains("via = \"window\""));
}

#[test]
fn unclaim_shows_only_on_a_stale_claim() {
    let p = video("Claimed video");
    run(
        "claim",
        json!({"project": p, "step": "research", "by": "old pane"}),
    );
    let mut h = open();
    project(&mut h, "Claimed video");
    until(&mut h, "the claim", |h| {
        h.query_by_label_contains("claimed by old pane").is_some()
    });
    assert!(!shows(&h, "Unclaim"), "a fresh claim offers no Unclaim");

    // An hour old: its session may have gone.
    let t = toml(&p);
    let by = t.find("by = \"old pane\"").unwrap();
    let at = by + t[by..].find("at = ").unwrap();
    let end = at + t[at..].find('\n').unwrap();
    let old = (jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)).to_string();
    let t = format!("{}at = {old:?}{}", &t[..at], &t[end..]);
    std::fs::write(Path::new(&p).join("project.toml"), t).unwrap();
    until(&mut h, "Unclaim", |h| shows(h, "Unclaim"));
    h.get_by_label("Unclaim").click();
    until(&mut h, "no claim", |h| !shows(h, "Unclaim"));
    assert!(step(&p, "research")["claim"].is_null());
}

#[test]
fn remove_asks_then_leaves_the_folder_on_disk() {
    let p = video("Removed video");
    let mut h = open();
    until(&mut h, "the card", |h| shows(h, "Removed video"));
    // The Remove on this card: the one level with its title.
    let row = h.get_by_label("Removed video").rect();
    let remove = h.get_all_by_label("Remove").find(|b| {
        let r = b.rect();
        r.top() < row.bottom() + 24.0 && r.bottom() > row.top() - 24.0
    });
    remove.unwrap().click();
    until(&mut h, "the question", |h| {
        shows(h, "Take Removed video off the list?")
    });
    h.run_steps(2);
    // Nothing is taken off until the yes.
    assert!(listed(&p));
    h.get_by_label("Take it off the list").click();
    until(&mut h, "the card gone", |h| !shows(h, "Removed video"));
    assert!(!listed(&p));
    assert!(Path::new(&p).join("project.toml").is_file());
    assert!(Path::new(&p).join("script").is_dir());
}

/// The images for the PR, at 2x, into `target/snapshots/`. Not run in CI.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots() {
    use eframe::egui::{Event, Modifiers, PointerButton};
    let script = script_in_review("Why the rupee fell this week");
    run(
        "note_add",
        json!({"project": script, "step": "script", "path": "script/script.md", "text": "Open on the number, not the history"}),
    );
    // A video at previews, through every step before it. The file isn't
    // video, so its length is written in by hand, as ffprobe would.
    let film = video("Inside a chip factory");
    pass(&film, "research", "research/notes.md", "x", true);
    pass(&film, "script", "script/script.md", "x", true);
    pass(&film, "voice", "voice/voice.txt", "x", true);
    pass(&film, "look", "look/look.txt", "x", true);
    pass(&film, "assets", "assets/list.txt", "x", false);
    std::fs::write(Path::new(&film).join("previews/ch1.mp4"), "not a video").unwrap();
    let segments = json!({"previews/ch1.mp4": [
        {"label": "Cold open", "from": 0, "to": 12},
        {"label": "The line", "from": 12, "to": 40},
    ]});
    run(
        "submit",
        json!({"project": film, "step": "previews", "files": ["previews/ch1.mp4"], "segments": segments.to_string()}),
    );
    let t = toml(&film).replace(
        "path = \"previews/ch1.mp4\"\n",
        "path = \"previews/ch1.mp4\"\nduration = 40.0\n",
    );
    std::fs::write(Path::new(&film).join("project.toml"), t).unwrap();
    run(
        "note_add",
        json!({"project": film, "step": "previews", "path": "previews/ch1.mp4", "at": 6, "to": 14, "text": "Cut this out: the false start"}),
    );
    run(
        "note_add",
        json!({"project": film, "step": "previews", "path": "previews/ch1.mp4", "at": 25, "text": "Hold on the wafer longer"}),
    );
    home();
    let mut h = Harness::builder()
        .with_size([1200.0, 780.0])
        .with_pixels_per_point(2.0)
        .build_eframe(|cc| App::new(&cc.egui_ctx, backend::window));
    h.state_mut().page = Page::Videos;
    let dir: std::path::PathBuf =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots").into();
    std::fs::create_dir_all(&dir).unwrap();
    until(&mut h, "the list", |h| shows(h, "Inside a chip factory"));
    h.run_steps(3);
    h.render()
        .unwrap()
        .save(dir.join("videos-list.png"))
        .unwrap();
    // At 2x the tree's rects are in pixels, so clicks go to half of them.
    let click = |h: &mut Harness<App>, label: &str| {
        let pos = h.get_by_label(label).rect().center() / 2.0;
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
    for (title, file, ready) in [
        (
            "Why the rupee fell this week",
            "videos-script.png",
            "A line to say.",
        ),
        (
            "Inside a chip factory",
            "videos-video.png",
            "Hold on the wafer longer",
        ),
    ] {
        click(&mut h, title);
        until(&mut h, ready, |h| {
            h.query_by_label_contains(ready).is_some()
        });
        h.run_steps(3);
        h.render().unwrap().save(dir.join(file)).unwrap();
        click(&mut h, "← Videos");
        until(&mut h, "the list", |h| shows(h, title));
    }
}

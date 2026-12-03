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
    let end = Instant::now() + Duration::from_secs(20);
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
    // Other tests add videos to the same home, so this one may sit below
    // the fold, where a pointer can't reach it.
    h.get_by_label(title).click_accesskit();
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
    // Other tests' videos may push this card below the fold, where a
    // pointer can't reach it.
    remove.unwrap().click_accesskit();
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

/// A video through `previews`, then its `shorts` step with one short in
/// review.
fn shorts_in_review(title: &str) -> String {
    let p = video(title);
    for (step, file, gate) in [
        ("research", "research/notes.md", true),
        ("script", "script/script.md", true),
        ("voice", "voice/voice.txt", true),
        ("look", "look/look.txt", true),
        ("sound", "sound/sound.txt", true),
        ("assets", "assets/list.txt", false),
        ("previews", "previews/ch1.txt", true),
        ("shorts", "shorts/01.mp4", false),
    ] {
        pass(&p, step, file, "x", gate);
    }
    p
}

/// A PNG header that says 1280×720, which is all the check reads.
fn png(project: &str, file: &str) {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend([0, 0, 5, 0, 0, 0, 2, 0xD0, 8, 2, 0, 0, 0]);
    std::fs::write(Path::new(project).join(file), png).unwrap();
}

const SHEET: &str = "title = \"Inside a chip factory\"\ndescription = \"How a wafer becomes a chip.\"\ntags = [\"chips\", \"factory\"]\ncategory = 28\nmade_for_kids = false\naltered_content = false\n";

/// A video with its shorts approved, at `step`, which is in review.
fn at(title: &str, step: &str) -> String {
    let p = shorts_in_review(title);
    run("approve", json!({"project": p, "step": "shorts"}));
    for (id, file, text) in [
        ("film", "film/film.mp4", "x"),
        ("thumbnail", "thumbnail/thumb.png", ""),
        ("description", "description/sheet.toml", SHEET),
        ("upload", "upload/film.mp4", "x"),
    ] {
        if id == "thumbnail" {
            png(&p, file);
            run("submit", json!({"project": p, "step": id, "files": [file]}));
        } else {
            pass(&p, id, file, text, false);
        }
        if id == step {
            break;
        }
        run("approve", json!({"project": p, "step": id}));
    }
    p
}

/// Its upload step approved and posted, as the youtube job writes it, with
/// the visibility Google changed and the thumbnail it refused.
fn posted(title: &str) -> String {
    let p = at(title, "upload");
    run("approve", json!({"project": p, "step": "upload"}));
    let post = "\n[[post]]\nstep = \"upload\"\nround = 1\nat = \"2026-12-01T10:00:00Z\"\nvideo = \"abc123\"\nurl = \"https://youtu.be/abc123\"\nchannel = \"main\"\nvisibility_asked = \"public\"\nvisibility_set = \"private\"\nthumbnail = \"refused\"\n";
    let t = toml(&p) + post;
    std::fs::write(Path::new(&p).join("project.toml"), t).unwrap();
    p
}

#[test]
fn a_kept_short_gets_its_upload_step() {
    let p = shorts_in_review("Shorts video");
    let mut h = open();
    project(&mut h, "Shorts video");
    until(&mut h, "the short", |h| shows(h, "Not decided"));
    h.get_by_label("Keep").click();
    until(&mut h, "kept", |h| shows(h, "Kept"));
    h.get_by_label("Approve").click();
    until(&mut h, "Post", |h| shows(h, "Post"));
    h.get_by_label("Post").click();
    until(&mut h, "its upload step", |h| shows(h, "Upload-01"));
    assert_eq!(step(&p, "upload-01")["short"], "shorts/01.mp4");
    assert!(shows(
        &h,
        "Waiting for your agent to submit the clip and its sheet."
    ));
}

#[test]
fn a_films_changed_title_sends_its_description_back() {
    let p = at("Film sent back", "upload");
    let mut h = open();
    project(&mut h, "Film sent back");
    // The upload step is the one waiting, so it's the one showing.
    until(&mut h, "the sheet", |h| shows(h, "21 / 100 characters"));
    h.get_by_role_and_label(Role::TextInput, "Title").focus();
    h.run_steps(1);
    h.key_press(eframe::egui::Key::End);
    h.get_by_role_and_label(Role::TextInput, "Title")
        .type_text(" again");
    h.run_steps(2);
    h.get_by_label("Send back").click();
    until(&mut h, "sent back", |_| {
        step(&p, "description")["state"] == "redo"
    });
    let d = &step(&p, "description")["last_decision"];
    assert_eq!(d["note"], "Title: Inside a chip factory again", "{d}");
    assert_eq!(step(&p, "upload")["state"], "redo");
}

#[test]
fn a_posted_upload_step_shows_its_link() {
    posted("Posted video");
    let mut h = open();
    project(&mut h, "Posted video");
    until(&mut h, "the steps", |h| shows(h, "Upload"));
    // The last step sits below the fold of a 780-point window, where a
    // pointer can't reach it.
    h.get_by_label("Upload").click_accesskit();
    until(&mut h, "the link", |h| shows(h, "https://youtu.be/abc123"));
    assert!(shows(&h, "Copy link"));
    assert!(shows(&h, "Posted to main as private"));
    assert!(
        h.query_by_label_contains("Google set it to private, not public")
            .is_some()
    );
    assert!(
        h.query_by_label_contains("YouTube refused the thumbnail")
            .is_some()
    );
    // Approved from the panel only, and nothing left to approve.
    assert!(!shows(&h, "Approve and post"));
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
    at("Five habits of fast editors", "description");
    let thumb = at("Why cities are loud", "thumbnail");
    // A picture to show, in place of the header the check reads.
    image::RgbImage::from_fn(1280, 720, |x, y| {
        image::Rgb([(x / 5) as u8, 60, (y / 3) as u8])
    })
    .save(Path::new(&thumb).join("thumbnail/thumb.png"))
    .unwrap();
    posted("How a lens is ground");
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
    for (title, step, file, ready) in [
        (
            "Why the rupee fell this week",
            None,
            "videos-script.png",
            "A line to say.",
        ),
        (
            "Inside a chip factory",
            None,
            "videos-video.png",
            "Hold on the wafer longer",
        ),
        (
            "Five habits of fast editors",
            None,
            "videos-sheet.png",
            "How a wafer becomes a chip.",
        ),
        (
            "Why cities are loud",
            None,
            "videos-thumbnail.png",
            "thumbnail/thumb.png",
        ),
        (
            "How a lens is ground",
            Some("Upload"),
            "videos-posted.png",
            "https://youtu.be/abc123",
        ),
    ] {
        click(&mut h, title);
        if let Some(step) = step {
            until(&mut h, step, |h| shows(h, step));
            click(&mut h, step);
        }
        until(&mut h, ready, |h| {
            h.query_by_label_contains(ready).is_some()
        });
        h.run_steps(3);
        h.render().unwrap().save(dir.join(file)).unwrap();
        click(&mut h, "← Videos");
        until(&mut h, "the list", |h| shows(h, title));
    }
}

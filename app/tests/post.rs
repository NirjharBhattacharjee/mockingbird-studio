//! The posting panel, driven headless: a stream's clip is kept in Review,
//! posted from the panel, and the youtube job's program is run against the
//! stand-in Google the upload tests use.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use eframe::egui::{DroppedFile, Event, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use mockingbird_studio::ui::{App, PAGES, backend};
use serde_json::{Value, json};
use studio_core::{ops, project::Via};

#[path = "common/google.rs"]
mod google;
use google::{Fake, REFRESH, film, serve};

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio");

/// One home, keychain and fake Google for the whole file: the home is
/// read from the process's environment.
fn world() -> Arc<Mutex<Fake>> {
    static WORLD: Once = Once::new();
    static mut FAKE: Option<Arc<Mutex<Fake>>> = None;
    WORLD.call_once(|| {
        let home = tempfile::tempdir().unwrap().keep();
        let keychain = tempfile::tempdir().unwrap().keep();
        std::fs::write(
            home.join("config.toml"),
            "projects = []\n\n[[niche]]\nid = \"n\"\nname = \"N\"\nvisibility = \"public\"\nchannel = \"main\"\n\n[[channel]]\nlabel = \"main\"\n",
        )
        .unwrap();
        let secret =
            json!({"client_id": "id", "client_secret": "secret", "refresh_token": REFRESH});
        std::fs::write(keychain.join("main"), secret.to_string()).unwrap();
        let fake = serve(|_| {});
        // SAFETY: every test calls this first, and `Once` makes the others
        // wait until it's set.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home);
            std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keychain);
            std::env::set_var("MOCKINGBIRD_STUDIO_GOOGLE", &fake.lock().unwrap().base);
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", "/nonexistent/obs.json");
            FAKE = Some(fake);
        }
    });
    // SAFETY: written once above, before any read.
    #[allow(static_mut_refs)]
    unsafe {
        FAKE.clone().unwrap()
    }
}

fn run(op: &str, args: Value) -> Value {
    ops::dispatch(op, &args, Via::Cli).unwrap_or_else(|e| panic!("{op}: {e}"))
}

/// A stream in niche `n` with two clips in review, the second dropped.
/// The first is the bytes the fake expects. The folder goes when the
/// returned guard drops.
fn stream(title: &str) -> (tempfile::TempDir, PathBuf) {
    world();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("stream");
    run(
        "project_new",
        json!({"dir": dir, "title": title, "workflow": "live", "niche": "n"}),
    );
    let dir = dir.canonicalize().unwrap();
    for (step, file) in [("cuts", "cuts/01.txt"), ("edits", "edits/01.toml")] {
        std::fs::write(dir.join(file), "x").unwrap();
        run(
            "submit",
            json!({"project": dir, "step": step, "files": [file]}),
        );
    }
    std::fs::write(dir.join("clips/01.mp4"), film()).unwrap();
    std::fs::write(dir.join("clips/02.mp4"), "not a video").unwrap();
    let files = ["clips/01.mp4", "clips/02.mp4"];
    run(
        "submit",
        json!({"project": dir, "step": "clips", "files": files}),
    );
    run(
        "short_decide",
        json!({"project": dir, "path": "clips/02.mp4", "decision": "drop"}),
    );
    (root, dir)
}

/// What the agent does once Post adds the step: submits the clip and its
/// sheet.
fn agent_submits(dir: &Path) {
    std::fs::write(
        dir.join("upload-01/sheet.toml"),
        "title = \"The demo worked\"\ndescription = \"A clip.\"\ntags = [\"test\"]\ncategory = 28\nmade_for_kids = false\naltered_content = true\n",
    )
    .unwrap();
    run(
        "submit",
        json!({"project": dir, "step": "upload-01", "files": ["clips/01.mp4", "upload-01/sheet.toml"]}),
    );
}

/// A PNG header saying `w`x`h`, which is all the check reads.
fn png(w: u32, h: u32) -> PathBuf {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(w.to_be_bytes());
    png.extend(h.to_be_bytes());
    png.extend([8, 2, 0, 0, 0]);
    let file = tempfile::tempdir().unwrap().keep().join("thumb.png");
    std::fs::write(&file, png).unwrap();
    file
}

fn open() -> Harness<'static, App> {
    world();
    Harness::builder()
        .with_size([1200.0, 780.0])
        .build_eframe(|cc| App::new(&cc.egui_ctx, backend::window))
}

fn until(h: &mut Harness<App>, what: &str, done: impl Fn(&Harness<App>) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    h.step();
    while !done(h) {
        assert!(
            Instant::now() < end,
            "never saw {what}; toasts: {:?}",
            h.state().toasts
        );
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}

fn shows(h: &Harness<App>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// Opens Clips and the stream, keeps clip 01, approves, and opens its
/// panel with Post. Returns once the step waits for the agent.
fn kept_and_posted(h: &mut Harness<App>, title: &str) {
    let (_, icon, _) = PAGES.iter().find(|p| p.2 == "Clips").unwrap();
    h.get_by_label_contains(&format!("{icon}  Clips")).click();
    until(h, title, |h| shows(h, title));
    h.get_by_label(title).click();
    until(h, "the clips", |h| shows(h, "2 clips ·"));
    h.key_press(Key::K);
    until(h, "all decided", |h| {
        shows(h, "1 kept · 1 dropped · 0 undecided")
    });
    h.get_by_label("Approve").click();
    until(h, "the Post button", |h| h.query_by_label("Post").is_some());
    h.get_by_label("Post").click();
    until(h, "the step", |h| shows(h, "Waiting for your agent"));
}

/// Drops `file` with the pointer over the drop zone.
fn drop_file(h: &mut Harness<App>, file: PathBuf) {
    let zone = h.get_by_label("Drop a thumbnail here, or").rect().center();
    h.event(Event::PointerMoved(zone));
    h.run_steps(1);
    h.input_mut().dropped_files.push(DroppedFile {
        path: Some(file),
        ..Default::default()
    });
    h.run_steps(2);
}

fn upload_step(dir: &Path) -> Value {
    let s = run("status", json!({"project": dir}));
    let steps = s["steps"].as_array().unwrap();
    steps
        .iter()
        .find(|s| s["id"] == "upload-01")
        .unwrap()
        .clone()
}

fn toml(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("project.toml")).unwrap()
}

#[test]
fn a_kept_clip_posts_with_its_thumbnail() {
    let (_root, dir) = stream("Post stream");
    let mut h = open();
    kept_and_posted(&mut h, "Post stream");
    agent_submits(&dir);
    until(&mut h, "the sheet", |h| shows(h, "15 / 100 characters"));
    assert!(shows(&h, "Goes to main as public."));
    drop_file(&mut h, png(1280, 720));
    until(&mut h, "the thumbnail on", |_| {
        toml(&dir).contains("upload-01/thumbnail.png")
    });
    // The button is off until the thumbnail's reply is in.
    until(&mut h, "Approve and post on", |h| {
        !h.get_by_label("Approve and post")
            .accesskit_node()
            .is_disabled()
    });
    h.get_by_label("Approve and post").click();
    until(&mut h, "approved", |_| {
        upload_step(&dir)["state"] == "approved"
    });
    let d = &upload_step(&dir)["last_decision"];
    assert_eq!(d["via"], "window", "{d}");
    assert!(d["at"].is_string(), "{d}");
    // The youtube job's program, run straight, as the runner would.
    let out = Command::new(BIN)
        .args(["youtube-upload", dir.to_str().unwrap(), "--step=upload-01"])
        .output()
        .unwrap();
    let said =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let text = toml(&dir);
    assert_eq!(text.matches("[[post]]").count(), 1, "{text}");
    assert!(text.contains("thumbnail = \"set\""), "{text}");
    let f = world();
    assert!(f.lock().unwrap().thumbnail.starts_with(b"\x89PNG"));
    until(&mut h, "posted", |h| shows(h, "Posted to main as public"));
    assert!(shows(&h, "01 ✓ posted"));
    assert!(!shows(&h, "Queued to post"));
}

#[test]
fn a_thumbnail_of_the_wrong_size_shows_the_rule_and_attaches_nothing() {
    let (_root, dir) = stream("Wrong size stream");
    let mut h = open();
    kept_and_posted(&mut h, "Wrong size stream");
    agent_submits(&dir);
    until(&mut h, "the sheet", |h| shows(h, "15 / 100 characters"));
    drop_file(&mut h, png(1920, 1080));
    until(&mut h, "the rule", |h| {
        shows(h, "is 1920x1080 PNG; a thumbnail must be 1280x720")
    });
    let text = toml(&dir);
    assert!(!text.contains("thumbnail"), "{text}");
    assert!(!dir.join("upload-01/thumbnail.png").exists());
}

#[test]
fn a_refused_thumbnail_leaves_the_one_before_it() {
    let (_root, dir) = stream("Refused thumbnail stream");
    let keep = json!({"project": dir, "path": "clips/01.mp4", "decision": "keep"});
    run("short_decide", keep);
    run("approve", json!({"project": dir, "step": "clips"}));
    run(
        "short_upload",
        json!({"project": dir, "path": "clips/01.mp4"}),
    );
    agent_submits(&dir);
    let thumb = |file: &Path| {
        let args = json!({"project": dir, "step": "upload-01", "file": file});
        ops::dispatch("short_thumbnail", &args, Via::Cli)
    };
    let first = png(1280, 720);
    thumb(&first).unwrap();
    let placed = dir.join("upload-01/thumbnail.png");
    let before = (std::fs::read(&placed).unwrap(), toml(&dir));

    // The sheet broke after it was submitted: the step refuses the new one.
    std::fs::write(dir.join("upload-01/sheet.toml"), "title = 1\n").unwrap();
    let second = png(1280, 720);
    std::fs::write(
        &second,
        [std::fs::read(&second).unwrap(), b"new".to_vec()].concat(),
    )
    .unwrap();
    assert!(thumb(&second).is_err());
    assert_eq!((std::fs::read(&placed).unwrap(), toml(&dir)), before);
    assert!(!dir.join("upload-01/.thumbnail-new.png").exists());

    let err = thumb(&placed).unwrap_err();
    assert!(err.contains("already this step's thumbnail"), "{err}");
    let err = thumb(Path::new("thumb.png")).unwrap_err();
    assert!(err.contains("isn't an absolute path"), "{err}");
    assert_eq!((std::fs::read(&placed).unwrap(), toml(&dir)), before);
}

#[test]
fn a_changed_title_goes_back_as_a_note_and_posts_nothing() {
    let (_root, dir) = stream("Changed stream");
    let mut h = open();
    kept_and_posted(&mut h, "Changed stream");
    agent_submits(&dir);
    until(&mut h, "the sheet", |h| shows(h, "15 / 100 characters"));
    h.get_by_role_and_label(Role::TextInput, "Title").focus();
    h.run_steps(1);
    h.key_press(Key::End);
    h.get_by_role_and_label(Role::TextInput, "Title")
        .type_text(" twice");
    h.run_steps(2);
    assert!(shows(&h, "Changed here only."));
    // Review's own Send back is first, and off once the clips are approved.
    h.get_all_by_label("Send back").last().unwrap().click();
    until(&mut h, "sent back", |h| shows(h, "Sent back."));
    let step = upload_step(&dir);
    assert_eq!(step["state"], "redo");
    let note = &step["last_decision"]["note"];
    assert_eq!(note, "Title: The demo worked twice", "{step}");
    let text = toml(&dir);
    assert!(!text.contains("[[post]]"), "{text}");
    let jobs = run("jobs", json!({"project": dir}));
    assert!(
        !jobs.to_string().contains("youtube"),
        "a youtube job was queued: {jobs}"
    );
}

/// The images for the PR: the panel before and after the post, at 2x,
/// into `target/snapshots/`. Not run in CI.
#[cfg(feature = "snapshots")]
#[test]
fn snapshot() {
    use eframe::egui::{Event, Modifiers, PointerButton, pos2};
    let title = "Building the clip editor live";
    let (_root, dir) = stream(title);
    let decide = json!({"project": dir, "path": "clips/01.mp4", "decision": "keep"});
    run("short_decide", decide);
    run("approve", json!({"project": dir, "step": "clips"}));
    run(
        "short_upload",
        json!({"project": dir, "path": "clips/01.mp4"}),
    );
    agent_submits(&dir);
    let thumb = tempfile::tempdir().unwrap().keep().join("thumb.png");
    image::RgbImage::from_fn(1280, 720, |x, y| {
        image::Rgb([(x / 5) as u8, 60, (y / 3) as u8])
    })
    .save(&thumb)
    .unwrap();
    let args = json!({"project": dir, "step": "upload-01", "file": thumb});
    run("short_thumbnail", args);
    let mut h = Harness::builder()
        .with_size([1200.0, 780.0])
        .with_pixels_per_point(2.0)
        .build_eframe(|cc| App::new(&cc.egui_ctx, backend::window));
    // At 2x the tree's rects are in pixels, so clicks go to half of them.
    let click = |h: &mut Harness<App>, label: &str| {
        let pos = h.get_by_label(label).rect().center() / 2.0;
        h.event(Event::PointerMoved(pos));
        for pressed in [true, false] {
            let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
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
    until(&mut h, title, |h| shows(h, title));
    click(&mut h, title);
    until(&mut h, "the sheet", |h| shows(h, "15 / 100 characters"));
    let out: PathBuf = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots").into();
    std::fs::create_dir_all(&out).unwrap();
    h.run_steps(5);
    h.render()
        .unwrap()
        .save(out.join("post-before.png"))
        .unwrap();
    click(&mut h, "Approve and post");
    until(&mut h, "approved", |_| {
        upload_step(&dir)["state"] == "approved"
    });
    let ok = Command::new(BIN)
        .args(["youtube-upload", dir.to_str().unwrap(), "--step=upload-01"])
        .status()
        .unwrap();
    assert!(ok.success());
    until(&mut h, "posted", |h| shows(h, "Posted to main"));
    h.run_steps(5);
    h.render()
        .unwrap()
        .save(out.join("post-after.png"))
        .unwrap();
}

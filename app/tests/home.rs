//! Home (C6), driven headless with egui_kittest and a fake dispatch: no job
//! runs and no video plays. Each test has its own dispatch, so tests running
//! at once don't read each other's answers.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mockingbird_studio::ui::{App, Page};
use serde_json::{Value, json};

fn open(dispatch: fn(&str, &Value) -> Result<Value, String>, scale: f32) -> Harness<'static, App> {
    Harness::builder()
        .with_size([1200.0, 780.0])
        .with_pixels_per_point(scale)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch))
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

/// A synthetic 16:9 picture, drawn once, for a thumbnail.
fn picture() -> &'static PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        let path = tempfile::tempdir().unwrap().keep().join("f1.png");
        image::RgbaImage::from_fn(320, 180, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 160, 255])
        })
        .save(&path)
        .unwrap();
        path
    })
}

/// A made video `w1` with a picture, and `r1` still making, newer.
fn two(name: &str, _: &Value) -> Result<Value, String> {
    let job = |id: &str, state: &str, line: &str| {
        json!({
            "id": id, "kind": "make", "state": state,
            "created": "2026-12-04T10:00:00Z", "started": "2026-12-04T10:00:00Z",
            "args": json!({"brief": {"line": line}}).to_string(),
        })
    };
    Ok(match name {
        "make_list" => json!({"videos": [
            {"id": "r1", "line": "Why the build broke", "job": "running", "state": "sound",
             "created": "2026-12-04T11:00:00Z"},
            {"id": "w1", "line": "A tip on cutting pauses", "job": "done", "state": "ready",
             "created": "2026-12-04T10:00:00Z", "picture": picture(),
             "video": "/home/videos/w1/attempts/1/video.mp4"},
        ]}),
        "look_setting" => json!({"studio_picks": true}),
        "make_notes" => json!({"notes": [], "fixes": []}),
        "make_status" => json!({
            "job": job("w1", "done", "A tip on cutting pauses"), "state": "ready",
            "tries": 1, "frames": [], "recent": [],
            "video": "/home/videos/w1/attempts/1/video.mp4",
        }),
        _ => json!({}),
    })
}

/// [`two`], with `make_status` answering for whichever was asked.
fn either(name: &str, args: &Value) -> Result<Value, String> {
    if name == "make_status" && args["id"] == "r1" {
        return Ok(json!({
            "job": {"id": "r1", "kind": "make", "state": "running",
                    "created": "2026-12-04T11:00:00Z", "started": "2026-12-04T11:00:00Z",
                    "args": r#"{"brief":{"line":"Why the build broke"}}"#},
            "state": "sound", "tries": 0, "frames": [], "recent": [],
        }));
    }
    two(name, args)
}

#[test]
fn the_window_opens_on_home_with_the_videos_newest_first() {
    let mut h = open(either, 1.0);
    assert_eq!(h.state().page, Page::Home);
    until(&mut h, "the videos", |h| {
        shows(h, "A tip on cutting pauses")
    });
    let newer = h.get_by_label("Why the build broke").rect().min;
    let older = h.get_by_label("A tip on cutting pauses").rect().min;
    assert!(
        newer.y < older.y || (newer.y == older.y && newer.x < older.x),
        "newest first"
    );
    h.get_by_label("Ready");
    h.get_by_label("Making…");

    // A ready one opens in Watch.
    h.get_by_label("A tip on cutting pauses").click_accesskit();
    until(&mut h, "Watch", |h| shows(h, "Your video is ready"));
    assert_eq!(h.state().page, Page::NewVideo);
    until(&mut h, "its notes", |h| {
        shows(h, "No notes yet. Press n to pin one where the video is.")
    });

    // Back Home, a running one opens on Making, not the last one's Watch.
    h.get_by_label("🏠  Home").click_accesskit();
    until(&mut h, "Home", |h| shows(h, "Why the build broke"));
    h.get_by_label("Why the build broke").click_accesskit();
    until(&mut h, "Making", |h| shows(h, "Making the sound"));
    h.get_by_label("Making your video");
    assert!(h.state().toasts.is_empty(), "{:?}", h.state().toasts);
}

#[test]
fn no_videos_says_how_to_make_one() {
    fn none(name: &str, _: &Value) -> Result<Value, String> {
        Ok(match name {
            "make_list" => json!({"videos": []}),
            _ => json!({}),
        })
    }
    let mut h = open(none, 1.0);
    until(&mut h, "the empty state", |h| {
        shows(h, "No videos made yet")
    });
    h.get_by_label("Make a video").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::NewVideo);
}

#[test]
fn a_list_that_cant_be_read_says_why_and_tries_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    fn broken(name: &str, _: &Value) -> Result<Value, String> {
        match name {
            "make_list" if ASKED.fetch_add(1, Ordering::SeqCst) == 0 => {
                Err("can't read the jobs folder".into())
            }
            "make_list" => Ok(json!({"videos": []})),
            _ => Ok(json!({})),
        }
    }
    let mut h = open(broken, 1.0);
    until(&mut h, "the error", |h| {
        shows(h, "Couldn't read your videos: can't read the jobs folder.")
    });
    // Not asked again every 2 seconds while it's failed.
    h.run_steps(5);
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
    h.get_by_label("Try again").click_accesskit();
    until(&mut h, "the empty state", |h| {
        shows(h, "No videos made yet")
    });
}

#[test]
fn home_shows_it_is_reading_until_the_list_comes() {
    fn slow(name: &str, args: &Value) -> Result<Value, String> {
        if name == "make_list" {
            std::thread::sleep(Duration::from_millis(500));
        }
        two(name, args)
    }
    let mut h = open(slow, 1.0);
    h.run_steps(2);
    h.get_by_label("Reading your videos…");
    until(&mut h, "the videos", |h| shows(h, "Why the build broke"));
}

/// Home's images for the PR, at 2x, into `target/snapshots/`.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_home() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let mut h = open(either, 2.0);
    until(&mut h, "the videos", |h| {
        shows(h, "A tip on cutting pauses")
    });
    // The picture is decoded off the UI thread.
    std::thread::sleep(Duration::from_millis(300));
    h.run_steps(3);
    h.render().unwrap().save(format!("{dir}/home.png")).unwrap();
}

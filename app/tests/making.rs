//! The Making screen (C3), driven headless with egui_kittest and a fake
//! dispatch: no recording, no agent, no job is run. Each test's dispatch
//! answers `make_status` for its own job id, so tests running at once don't
//! read each other's answers.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mockingbird_studio::ui::{App, Page};
use serde_json::{Value, json};

fn open(dispatch: fn(&str, &Value) -> Result<Value, String>, scale: f32) -> Harness<'static, App> {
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

fn job(id: &str, state: &str) -> Value {
    json!({
        "id": id, "kind": "make", "state": state,
        "created": "2026-12-04T10:00:00Z",
        "started": "2026-12-04T10:00:00Z",
        "args": r#"{"brief":{"line":"A tip on cutting pauses"}}"#,
    })
}

/// `make_status` for a job in `state`, its video in `video_state`.
fn status(id: &str, state: &str, video_state: &str) -> Value {
    json!({
        "job": job(id, state),
        "folder": format!("/home/videos/{id}"),
        "state": video_state,
        "tries": 1,
        "frames": [],
        "recent": [{"at_ms": 1, "kind": "progress", "step": "sound", "what": "Calling music"}],
    })
}

/// The window's own polls, the look switch on, and `jobs` as `list`.
fn base(name: &str, list: Value) -> Result<Value, String> {
    Ok(match name {
        "look_setting" => json!({"studio_picks": true}),
        "jobs" => json!({"jobs": list}),
        "projects" => json!({"projects": []}),
        _ => json!({}),
    })
}

static CANCELLED: Mutex<Option<Value>> = Mutex::new(None);

/// Starts j9 from the form; it's making its sound until it's cancelled.
fn makes(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "make" => Ok(json!({"job": job("j9", "queued"), "folder": "/home/videos/j9"})),
        "make_status" if CANCELLED.lock().unwrap().is_some() => {
            Ok(status("j9", "cancelled", "cancelled"))
        }
        "make_status" => Ok(status("j9", "running", "sound")),
        "job_cancel" => {
            *CANCELLED.lock().unwrap() = Some(args.clone());
            Ok(json!({"id": "j9", "cancel": "asked"}))
        }
        _ => base(name, json!([])),
    }
}

fn fill(h: &mut Harness<App>) {
    let line = h.get_by_label("What should it be?");
    line.focus();
    line.type_text("A tip on cutting pauses");
    h.run_steps(2);
    h.input_mut().dropped_files.push(eframe::egui::DroppedFile {
        path: Some("/fake/recording.mov".into()),
        ..Default::default()
    });
    h.run_steps(2);
}

#[test]
fn make_shows_the_step_in_plain_words_and_cancel_stops_it() {
    let mut h = open(makes, 1.0);
    h.run_steps(2);
    fill(&mut h);
    h.get_by_label("Make").click();
    until(&mut h, "the making screen", |h| {
        shows(h, "Making your video")
    });
    until(&mut h, "the sound step", |h| shows(h, "Making the sound"));
    h.get_by_label("A tip on cutting pauses");
    h.get_by_label("✓ Story");
    h.get_by_label("● Sound");
    h.get_by_label("○ Shots");
    h.get_by_label("Calling music");
    h.get_by_label("None yet. They show here as the picture is made.");
    assert!(
        h.query_all_by_label_contains("Time so far")
            .next()
            .is_some(),
        "no time so far"
    );
    assert!(!shows(&h, "Make another"), "offered while it runs");
    h.get_by_label("Cancel").click();
    until(&mut h, "cancelled", |h| shows(h, "Cancelled"));
    assert_eq!(
        CANCELLED.lock().unwrap().clone().unwrap(),
        json!({"id": "j9"})
    );
    h.get_by_label("You cancelled it. Nothing more is being made.");
    h.get_by_label("Make another").click();
    h.run_steps(2);
    h.get_by_label("What should it be?");
}

static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// j7 is still going from before the window opened; j6 is long done.
fn reopened(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "make_status" => {
            let id = args["id"].as_str().unwrap().to_string();
            ASKED.lock().unwrap().push(id.clone());
            Ok(status(&id, "running", "making"))
        }
        _ => base(name, json!([job("j6", "done"), job("j7", "running")])),
    }
}

#[test]
fn opening_the_window_shows_a_running_make_again() {
    let mut h = open(reopened, 1.0);
    until(&mut h, "the running make", |h| {
        shows(h, "Making the picture")
    });
    assert!(ASKED.lock().unwrap().iter().all(|id| id == "j7"));
    h.get_by_label("✓ Shots");
    h.get_by_label("● Picture");
    h.get_by_label("Follow it in Activity").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Activity);
}

fn ready(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_status" => {
            let mut s = status("j5", "done", "ready");
            s["job"]["ended"] = json!("2026-12-04T10:02:05Z");
            s["video"] = json!("/home/videos/j5/attempts/1/video.mp4");
            Ok(s)
        }
        _ => base(name, json!([job("j5", "running")])),
    }
}

#[test]
fn a_ready_video_shows_how_long_it_took_and_offers_another() {
    let mut h = open(ready, 1.0);
    until(&mut h, "ready", |h| shows(h, "Your video is ready"));
    h.get_by_label("Took 2:05");
    h.get_by_label("/home/videos/j5");
    assert!(!shows(&h, "Cancel"));
    h.get_by_label("Make another").click();
    h.run_steps(2);
    h.get_by_label("What should it be?");
}

fn failed(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_status" => {
            let mut s = status("j4", "failed", "failed");
            s["fix"] = json!("The shots in plan.json can't be used. Plan the shots again");
            Ok(s)
        }
        _ => base(name, json!([job("j4", "running")])),
    }
}

#[test]
fn a_failed_video_says_what_to_do() {
    let mut h = open(failed, 1.0);
    until(&mut h, "failed", |h| {
        shows(h, "Your video couldn't be made")
    });
    h.get_by_label("The shots in plan.json can't be used. Plan the shots again.");
    h.get_by_label("Make another");
}

static RUN_ASKED: Mutex<Vec<Value>> = Mutex::new(Vec::new());

/// j8 ended; `run_report` gives its run, the sound step's agent not having
/// reported its output tokens or cost.
fn ran(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "make_status" => failed(name, args).map(|mut s| {
            s["job"] = job("j8", "failed");
            s
        }),
        "run_report" => {
            RUN_ASKED.lock().unwrap().push(args.clone());
            let cost = |s: f64, runs: u32, i: Value, o: Value, usd: Value| json!({"seconds": s, "runs": runs, "input_tokens": i, "output_tokens": o, "cost_usd": usd});
            let step = |name: &str, c: Value| {
                let mut c = c;
                c["step"] = json!(name);
                c
            };
            Ok(json!({"runs": [{"id": "j8", "run": {
                "steps": [
                    step("queued", cost(1.0, 0, json!(null), json!(null), json!(null))),
                    step("story", cost(42.0, 1, json!(12000), json!(800), json!(0.5))),
                    step("sound", cost(65.0, 1, json!(9000), json!(null), json!(null))),
                ],
                "first_mix": 100.0, "first_frame": null, "finished": null,
                "total": cost(108.0, 2, json!(21000), json!(null), json!(null)),
            }}]}))
        }
        _ => base(name, json!([job("j8", "running")])),
    }
}

#[test]
fn an_ended_make_shows_its_run_and_what_wasnt_reported() {
    let mut h = open(ran, 1.0);
    until(&mut h, "the run", |h| {
        shows(h, "Run: time and usage per step")
    });
    assert_eq!(*RUN_ASKED.lock().unwrap(), [json!({"id": "j8"})]);
    h.get_by_label("Run: time and usage per step").click();
    until(&mut h, "the table", |h| shows(h, "Tokens in"));
    h.get_by_label("First mix 1:40   First frame not yet   Finished not yet");
    h.get_by_label("Waiting");
    h.get_by_label("Story");
    h.get_by_label("12000");
    h.get_by_label("$0.50");
    h.get_by_label("Total");
    h.get_by_label("1:48");
    assert_eq!(h.query_all_by_label("not reported").count(), 4);
}

fn unreadable(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_status" => Err("no job \"j3\"".into()),
        _ => base(name, json!([job("j3", "running")])),
    }
}

#[test]
fn a_status_it_cant_read_is_an_error_with_try_again() {
    let mut h = open(unreadable, 1.0);
    until(&mut h, "the error", |h| {
        shows(h, "Couldn't read how the video is going: no job \"j3\".")
    });
    h.get_by_label("Try again");
}

static FRAMES_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

fn framing(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_status" => {
            let dir = FRAMES_DIR.lock().unwrap().clone().unwrap();
            let mut s = status("j2", "running", "making");
            s["frames"] = json!([dir.join("1.png"), dir.join("broken.png")]);
            Ok(s)
        }
        _ => base(name, json!([job("j2", "running")])),
    }
}

#[test]
fn frames_show_as_they_appear() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("making-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    image::RgbaImage::from_pixel(32, 18, image::Rgba([200, 60, 60, 255]))
        .save(dir.join("1.png"))
        .unwrap();
    std::fs::write(dir.join("broken.png"), "not a picture").unwrap();
    *FRAMES_DIR.lock().unwrap() = Some(dir);
    let mut h = open(framing, 1.0);
    until(&mut h, "the frames", |h| {
        shows(h, "broken.png can't be shown")
    });
    assert!(!shows(&h, "1.png can't be shown"));
    assert!(!shows(
        &h,
        "None yet. They show here as the picture is made."
    ));
}

fn look_broken(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "look_setting" => Err("look.json is unreadable".into()),
        _ => base(name, json!([])),
    }
}

#[test]
fn the_look_check_shows_its_error_with_try_again() {
    let mut h = open(look_broken, 1.0);
    until(&mut h, "the look error", |h| {
        shows(
            h,
            "Couldn't read the look setting: look.json is unreadable.",
        )
    });
    h.get_by_label("Try again");
}

static MIX_GONE: Mutex<bool> = Mutex::new(false);
static MIX_FAILED: Mutex<bool> = Mutex::new(false);

/// j1's mix passed, until a new sound step takes it away. There's no file:
/// headless, no player opens, so nothing is ever played.
fn mixed(name: &str, _: &Value) -> Result<Value, String> {
    match name {
        "make_status" => {
            if *MIX_FAILED.lock().unwrap() {
                let mut s = status("j1", "failed", "failed");
                s["mix"] = json!("/home/videos/j1/mix.wav");
                return Ok(s);
            }
            let mut s = status("j1", "running", "making");
            if !*MIX_GONE.lock().unwrap() {
                s["mix"] = json!("/home/videos/j1/mix.wav");
            }
            Ok(s)
        }
        _ => base(name, json!([job("j1", "running")])),
    }
}

#[test]
fn the_mix_plays_from_making_once_it_passed() {
    let mut h = open(mixed, 1.0);
    until(&mut h, "the mix", |h| shows(h, "▶ Play"));
    h.get_by_label("The sound");
    h.get_by_label("0:00 / 0:00");
    h.get_by_label("Timeline");
    // Playing doesn't stop the making: its step and frames still show.
    h.get_by_label("▶ Play").click();
    h.run_steps(2);
    h.get_by_label("Making the picture");
    h.get_by_label("Frames so far");
    h.get_by_label("Cancel");
    *MIX_GONE.lock().unwrap() = true;
    until(&mut h, "the mix taken away", |h| {
        shows(h, "It plays here once it passes its checks.")
    });
    assert!(!shows(&h, "▶ Play"));
    // A job that ends stops the mix: no Play or Pause is left behind.
    *MIX_GONE.lock().unwrap() = false;
    until(&mut h, "the mix again", |h| shows(h, "▶ Play"));
    *MIX_FAILED.lock().unwrap() = true;
    until(&mut h, "failed", |h| {
        shows(h, "Your video couldn't be made")
    });
    assert!(!shows(&h, "▶ Play"));
}

#[test]
fn before_the_mix_passes_making_says_it_will_play() {
    let mut h = open(reopened, 1.0);
    until(&mut h, "the running make", |h| {
        shows(h, "Making the picture")
    });
    h.get_by_label("It plays here once it passes its checks.");
    assert!(!shows(&h, "▶ Play"));
}

/// The screen's states for the PR, at 2x, into `target/snapshots/`. Not run
/// in CI: a runner may have no Metal.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_making() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let snap = |h: &mut Harness<App>, name: &str| {
        h.run_steps(3);
        h.state_mut().toasts.clear();
        h.run_steps(1);
        h.render()
            .unwrap()
            .save(format!("{dir}/making-{name}.png"))
            .unwrap();
    };
    let frames = Path::new(env!("CARGO_TARGET_TMPDIR")).join("making-snap");
    std::fs::create_dir_all(&frames).unwrap();
    for (i, c) in [[124u8, 107, 255], [52, 211, 153], [245, 176, 58]]
        .iter()
        .enumerate()
    {
        image::RgbaImage::from_fn(320, 180, |x, y| {
            let f = (x + y) as f32 / 500.0;
            image::Rgba([
                (c[0] as f32 * f) as u8,
                (c[1] as f32 * f) as u8,
                (c[2] as f32 * f) as u8,
                255,
            ])
        })
        .save(frames.join(format!("{i}.png")))
        .unwrap();
    }
    *FRAMES_DIR.lock().unwrap() = Some(frames.clone());
    fn snap_frames(name: &str, a: &Value) -> Result<Value, String> {
        match name {
            "make_status" => {
                let dir = FRAMES_DIR.lock().unwrap().clone().unwrap();
                let mut s = status("j2", "running", "making");
                s["frames"] = json!(
                    (0..3)
                        .map(|i| dir.join(format!("{i}.png")))
                        .collect::<Vec<_>>()
                );
                s["recent"][0]["what"] = json!("Rendering shot 3 of 5");
                s["mix"] = json!("/home/videos/j2/mix.wav");
                Ok(s)
            }
            _ => framing(name, a),
        }
    }
    let mut h = open(snap_frames, 2.0);
    until(&mut h, "the frames", |h| shows(h, "Making the picture"));
    snap(&mut h, "running");
    let mut h = open(makes, 2.0);
    h.run_steps(2);
    fill(&mut h);
    h.get_by_label("Make").click_accesskit();
    until(&mut h, "the sound step", |h| shows(h, "Making the sound"));
    snap(&mut h, "no-frames");
    let mut h = open(ready, 2.0);
    until(&mut h, "ready", |h| shows(h, "Your video is ready"));
    snap(&mut h, "ready");
    let mut h = open(failed, 2.0);
    until(&mut h, "failed", |h| {
        shows(h, "Your video couldn't be made")
    });
    snap(&mut h, "failed");
    let mut h = open(unreadable, 2.0);
    until(&mut h, "the error", |h| shows(h, "Try again"));
    snap(&mut h, "error");
}

/// The Run section for the PR: closed under a ready video, and open under
/// a failed one.
#[cfg(feature = "snapshots")]
#[test]
fn snapshots_run() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots");
    std::fs::create_dir_all(dir).unwrap();
    let snap = |h: &mut Harness<App>, name: &str| {
        h.run_steps(3);
        h.state_mut().toasts.clear();
        h.run_steps(1);
        h.render()
            .unwrap()
            .save(format!("{dir}/run-{name}.png"))
            .unwrap();
    };
    fn ready_ran(name: &str, a: &Value) -> Result<Value, String> {
        match name {
            "run_report" => ran(name, a),
            _ => ready(name, a),
        }
    }
    let mut h = open(ready_ran, 2.0);
    until(&mut h, "the run", |h| {
        shows(h, "Run: time and usage per step")
    });
    snap(&mut h, "ready");
    h.get_by_label("Run: time and usage per step")
        .click_accesskit();
    until(&mut h, "the table", |h| shows(h, "Tokens in"));
    h.get_by_label("Total").scroll_to_me();
    snap(&mut h, "ready-open");
    let mut h = open(ran, 2.0);
    until(&mut h, "the run", |h| {
        shows(h, "Run: time and usage per step")
    });
    h.get_by_label("Run: time and usage per step")
        .click_accesskit();
    until(&mut h, "the table", |h| shows(h, "Tokens in"));
    snap(&mut h, "open");
}

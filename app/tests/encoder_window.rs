//! The window on Studio's real encoder, run with no capture
//! (`MOCKINGBIRD_STUDIO_CAPTURE=none`), so no permission or GPU is needed
//! and no prompt can appear. The operations that start the encoder or the
//! runner go through the built binary, since this test's own binary can't
//! be either.

#[path = "../../core/tests/ingest/mod.rs"]
mod ingest;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use ingest::{Rules, ingest, of};
use mockingbird_studio::ui::{App, PAGES, Page, backend, settings, stream};
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio");

fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn home() -> PathBuf {
    root().join("home")
}

fn lock_free() -> bool {
    let lock = home().join("encoder/lock");
    !lock.exists() || File::open(lock).is_ok_and(|f| f.try_lock().is_ok())
}

/// Stops a test's encoder however the test ends.
struct Cleanup;

impl Drop for Cleanup {
    fn drop(&mut self) {
        if !lock_free()
            && let Ok(pid) = fs::read_to_string(home().join("encoder/lock"))
        {
            let _ = Command::new("kill").args(["-9", pid.trim()]).status();
        }
    }
}

/// One test at a time, on a home with Studio as the encoder and no
/// platform, so Record only is all there is.
fn setup() -> (MutexGuard<'static, ()>, Cleanup) {
    static ENV: Once = Once::new();
    static ONE: Mutex<()> = Mutex::new(());
    ENV.call_once(|| {
        fs::create_dir_all(home()).unwrap();
        // SAFETY: set once, before any test reads the environment. The
        // binary's runs inherit them.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home());
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", root().join("no-obs.json"));
            std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", root().join("keychain"));
            std::env::set_var("MOCKINGBIRD_STUDIO_CAPTURE", "none");
            std::env::set_var(
                "MOCKINGBIRD_STUDIO_PERMISSIONS",
                "screen=allowed,camera=allowed,mic=allowed",
            );
            std::env::set_var(
                "MOCKINGBIRD_STUDIO_SOURCES",
                r#"{"displays": [[1920, 1080]], "windows": [], "cameras": [], "mics": []}"#,
            );
        }
    });
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // The last test's stream gone, so Plan shows.
    let streams = root().join("streams");
    let _ = fs::remove_dir_all(&streams);
    let _ = fs::remove_file(home().join("live"));
    let _ = fs::remove_file(home().join("encoder/status.json"));
    STARTED.store(0, Ordering::SeqCst);
    fs::create_dir_all(&streams).unwrap();
    let config = format!(
        "projects = []\n[live]\nfolder = {streams:?}\nencoder = \"studio\"\nupload_mbps = 20\n"
    );
    fs::write(home().join("config.toml"), config).unwrap();
    (one, Cleanup)
}

/// The `preview on=yes` calls that have answered with the encoder up.
static STARTED: AtomicUsize = AtomicUsize::new(0);

/// The window's operations, with those that start a process run by the
/// built binary.
fn real(name: &str, args: &Value) -> Result<Value, String> {
    if !matches!(name, "preview" | "stream_start" | "stream_end") {
        return backend::window(name, args);
    }
    let mut cmd = Command::new(BIN);
    cmd.arg(name.replace('_', "-"));
    for (k, v) in args.as_object().into_iter().flatten() {
        cmd.arg(format!("--{}", k.replace('_', "-")));
        if v != true {
            cmd.arg(v.as_str().map_or_else(|| v.to_string(), str::to_string));
        }
    }
    let out = cmd.arg("--json").output().map_err(|e| e.to_string())?;
    if out.status.success() {
        if name == "preview" && args["on"] == "yes" {
            STARTED.fetch_add(1, Ordering::SeqCst);
        }
        serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// [`real`], with the file a capturing encoder would have written: with no
/// capture, `stream_end`'s recording has its start and no file.
fn filed(name: &str, args: &Value) -> Result<Value, String> {
    let mut v = real(name, args)?;
    if name != "stream_end" {
        return Ok(v);
    }
    let rec = &mut v["encoder"]["recording"];
    if rec.is_object() && rec["path"].is_null() {
        let folder = rec["folder"].as_str().unwrap_or_default().to_string();
        rec["path"] = format!("{folder}/recording.mov").into();
        rec["seconds"] = 2.0.into();
        rec["bytes"] = 3.0e6.into();
    }
    Ok(v)
}

/// [`real`], with a preview refused for an upload, as core says it.
fn uploading(name: &str, args: &Value) -> Result<Value, String> {
    if name == "preview" && args["on"] == "yes" {
        return Err("no preview now: the youtube job 20261202-1 is running; wait for it or job_cancel it before going live".into());
    }
    real(name, args)
}

fn open(dispatch: backend::Dispatch, scale: f32) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .with_pixels_per_point(scale)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch));
    h.state_mut().page = Page::Stream;
    until(&mut h, "setup done", 10, |h| {
        settings::with(&h.ctx, |s, _| s.ready())
    });
    h.get_by_label("Set up the stream →").click_accesskit();
    h.run_steps(2);
    h
}

fn until(h: &mut Harness<App>, what: &str, secs: u64, done: impl Fn(&Harness<App>) -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    h.step();
    while !done(h) {
        assert!(
            Instant::now() < end,
            "never saw {what}: {:?}",
            h.state().toasts
        );
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
    h.run_steps(2);
}

fn shows(h: &Harness<App>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// Waits until Set up has drawn its preview and `on=yes` has answered.
/// The preview is drawn after the encoder's status file says it runs, and
/// moves what's beside and below it: a click made before then misses.
fn previewing(h: &mut Harness<App>) {
    until(h, "the layout and on=yes answered", 10, |h| {
        shows(h, "Horizontal 1920×1080") && STARTED.load(Ordering::SeqCst) == 1
    });
}

/// The encoder's status, as its file says.
fn encoder() -> Value {
    fs::read_to_string(home().join("encoder/status.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn go(h: &mut Harness<App>, name: &str) {
    let (_, icon, _) = PAGES.iter().find(|p| p.2 == name).unwrap();
    h.get_by_label(&format!("{icon}  {name}")).click();
    h.run_steps(2);
}

#[test]
fn set_up_starts_a_preview_and_leaving_stops_it() {
    let _one = setup();
    let mut h = open(real, 1.0);
    let left = |h: &Harness<App>| h.get_by_label("Sources").rect().left();
    let first = left(&h);
    until(&mut h, "the preview running", 10, |_| {
        !lock_free() && encoder()["state"] == "preview"
    });
    assert!(home().join("encoder/preview-horizontal.jpg").is_file());
    until(&mut h, "the layout", 5, |h| {
        shows(h, "Horizontal 1920×1080")
    });
    until(&mut h, "its picture", 10, |h| {
        stream::with(&h.ctx, |s, _| s.pictured())
    });
    // The picture moved nothing: a click on Sources isn't lost.
    assert_eq!(left(&h), first);
    go(&mut h, "Videos");
    until(&mut h, "the preview stopped", 10, |_| lock_free());
}

#[test]
fn leaving_right_after_opening_stops_the_encoder_once_its_up() {
    let _one = setup();
    let mut h = open(real, 1.0);
    go(&mut h, "Videos");
    until(&mut h, "the encoder stopped", 15, |_| {
        lock_free() && encoder()["state"] == "stopped"
    });
}

#[test]
fn closing_the_window_on_set_up_stops_the_encoder() {
    let _one = setup();
    let mut h = open(real, 1.0);
    // With on=yes still on its way.
    eframe::App::on_exit(h.state_mut(), None);
    assert!(lock_free());
    assert_eq!(encoder()["state"], "stopped");
}

#[test]
fn a_source_change_starts_the_preview_again() {
    let _one = setup();
    let mut h = open(real, 1.0);
    previewing(&mut h);
    until(&mut h, "the sources", 5, |h| {
        h.query_by_label("System sound").is_some()
    });
    let first = encoder()["pid"].clone();
    h.get_by_label("System sound").click();
    h.run_steps(2);
    // First, so a click that missed doesn't look like a restart that did.
    until(&mut h, "the change saved", 5, |_| {
        let config = fs::read_to_string(home().join("config.toml")).unwrap();
        config.contains("system_sound = true")
    });
    until(&mut h, "a new encoder", 15, |_| {
        encoder()["state"] == "preview" && encoder()["pid"] != first
    });
    go(&mut h, "Videos");
    until(&mut h, "the preview stopped", 10, |_| lock_free());
}

#[test]
fn a_preview_that_dies_is_said_and_started_again() {
    let _one = setup();
    let mut h = open(real, 1.0);
    // Killed before on=yes answers, it would be a refused start.
    previewing(&mut h);
    let first = encoder()["pid"].clone();
    let _ = Command::new("kill")
        .args(["-9", &first.to_string()])
        .status();
    until(&mut h, "why it stopped", 5, |h| {
        shows(
            h,
            "The preview stopped: the encoder stopped without saying why",
        ) && !shows(h, "Horizontal 1920×1080")
    });
    until(&mut h, "a new encoder", 15, |h| {
        encoder()["state"] == "preview"
            && encoder()["pid"] != first
            && shows(h, "Horizontal 1920×1080")
    });
    go(&mut h, "Videos");
    until(&mut h, "the preview stopped", 10, |_| lock_free());
}

#[test]
fn try_again_stops_an_encoder_that_hangs_and_starts_another() {
    let _one = setup();
    real("preview", &serde_json::json!({"on": "yes"})).unwrap();
    let hung = encoder()["pid"].clone();
    let _ = Command::new("kill")
        .args(["-STOP", &hung.to_string()])
        .status();
    // Its status is stale after 5 seconds.
    std::thread::sleep(Duration::from_millis(5500));
    let mut h = open(real, 1.0);
    until(&mut h, "the refusal", 10, |h| {
        shows(h, "hasn't written its status") && h.query_by_label("Try again").is_some()
    });
    h.get_by_label("Try again").click();
    h.run_steps(2);
    until(&mut h, "a new encoder", 25, |_| {
        encoder()["state"] == "preview" && encoder()["pid"] != hung
    });
    go(&mut h, "Videos");
    until(&mut h, "the preview stopped", 10, |_| lock_free());
}

#[test]
fn a_refused_preview_says_which_job() {
    let _one = setup();
    let mut h = open(uploading, 1.0);
    until(&mut h, "the refusal", 5, |h| {
        shows(
            h,
            "No preview while an upload runs (youtube job 20261202-1)",
        )
    });
    assert!(!shows(&h, "Horizontal 1920×1080"));
    h.get_by_label("Try again");
    assert!(lock_free());
}

#[test]
fn record_only_goes_live_then_end_stream_shows_the_recording() {
    let _one = setup();
    let mut h = open(filed, 1.0);
    previewing(&mut h);
    until(&mut h, "Record only on", 5, |h| {
        h.query_by_label("Record only")
            .is_some_and(|n| !n.accesskit_node().is_disabled())
    });
    h.get_by_label("Record only").click();
    h.run_steps(2);
    until(&mut h, "Live", 15, |h| shows(h, "● LIVE"));
    // With no capture there's no file, but the recording has its start. A
    // poll can show Live before the start has answered.
    until(&mut h, "the recording's start", 10, |h| {
        let view = stream::with(&h.ctx, |s, _| s.view.clone());
        view["encoder"]["recording"]["record_zero"].is_string() && view["record_only"].is_string()
    });
    h.get_by_label("REC");
    // Core's word on it stays past the next status poll.
    std::thread::sleep(Duration::from_millis(2500));
    h.run_steps(2);
    h.get_by_label_contains("This stream records only, as asked");
    until(&mut h, "the timer running", 5, |h| shows(h, "0:00:0"));
    // Leaving Set up didn't stop the encoder it handed the stream.
    h.run_steps(5);
    assert_eq!(encoder()["state"], "live");
    h.get_by_label("End stream").click();
    h.run_steps(2);
    until(&mut h, "After with the recording", 20, |h| {
        shows(h, "Recording saved · 0:00:02 · 3 MB")
    });
    assert!(lock_free());
}

/// Platforms on, each with a key `<name>-key`, sent to a server on this
/// Mac. Only a debug build takes such an address.
fn platforms(url: &str, names: &[&str]) {
    let keys = root().join("keychain/mockingbird-studio-stream-key");
    let _ = fs::remove_dir_all(&keys);
    fs::create_dir_all(&keys).unwrap();
    let mut config = fs::read_to_string(home().join("config.toml")).unwrap();
    for n in names {
        config += &format!("[[platform]]\nname = \"{n}\"\nurl = \"{url}\"\n");
        fs::write(keys.join(n), format!("{n}-key")).unwrap();
    }
    fs::write(home().join("config.toml"), config).unwrap();
}

/// Presses Go live on two platforms once it's ready.
fn go_live(h: &mut Harness<App>) {
    let word = "● Go live on 2 platforms";
    until(h, "Go live on", 15, |h| {
        h.query_by_label(word)
            .is_some_and(|n| !n.accesskit_node().is_disabled())
    });
    h.get_by_label(word).click();
    h.run_steps(2);
    until(h, "Live", 15, |h| shows(h, "● LIVE"));
}

fn end(h: &mut Harness<App>) {
    h.get_by_label("End stream").click();
    h.run_steps(2);
    until(h, "After", 30, |h| shows(h, "Your clips are on their way"));
    assert!(lock_free());
}

fn paste_key(h: &mut Harness<App>, name: &str, key: &str) {
    let label = format!("New key for {name}");
    h.get_by_role_and_label(Role::PasswordInput, &label).focus();
    h.run_steps(1);
    h.get_by_role_and_label(Role::PasswordInput, &label)
        .type_text(key);
    h.run_steps(1);
    h.get_by_label("Save key").click();
    h.run_steps(2);
}

#[test]
fn go_live_on_two_platforms_shows_both_live() {
    let _one = setup();
    let (url, conns) = ingest(|_, _| Rules::default());
    platforms(&url, &["youtube", "x"]);
    let mut h = open(real, 1.0);
    go_live(&mut h);
    until(&mut h, "both live", 15, |h| {
        shows(h, "YouTube ● 0.0 Mbps") && shows(h, "X ● 0.0 Mbps")
    });
    assert_eq!(conns.lock().unwrap().len(), 2);
    end(&mut h);
}

#[test]
fn a_key_pasted_while_live_brings_a_failed_platform_back() {
    let _one = setup();
    let (url, conns) = ingest(|key, _| Rules {
        refuse: key == "x-key",
        ..Rules::default()
    });
    platforms(&url, &["youtube", "x"]);
    let mut h = open(real, 1.0);
    go_live(&mut h);
    until(&mut h, "X refused", 15, |h| {
        shows(h, "X ● failed") && shows(h, "X: refused the stream key")
    });
    paste_key(&mut h, "x", "x-fresh");
    until(&mut h, "X live", 15, |h| {
        shows(h, "X ● 0.0 Mbps") && !shows(h, "New key for x")
    });
    assert!(!shows(&h, "x-fresh"));
    assert_eq!(of(&conns, "x-fresh").len(), 1);
    assert_eq!(of(&conns, "youtube-key").len(), 1);
    end(&mut h);
}

/// Puts the variable back however the test ends.
struct TestSource;

impl TestSource {
    fn on() -> TestSource {
        // SAFETY: under the tests' one lock.
        unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_CAPTURE", "test") };
        TestSource
    }
}

impl Drop for TestSource {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_CAPTURE", "none") };
    }
}

/// With the test source, so something's sent: needs the GPU and
/// VideoToolbox. YouTube's ingest stops mid-stream and refuses twice before
/// it takes the stream back. X is refused, then given a new key.
#[test]
#[ignore]
fn an_ingest_that_stops_is_shown_reconnecting_then_live() {
    let _one = setup();
    let _source = TestSource::on();
    let (url, conns) = ingest(|key, before| Rules {
        cut_after: (key == "youtube-key" && before == 0).then_some(200),
        refuse: key == "x-key" || key == "youtube-key" && (1..=2).contains(&before),
        ..Rules::default()
    });
    platforms(&url, &["youtube", "x"]);
    let mut h = open(real, 1.0);
    go_live(&mut h);
    until(&mut h, "YouTube reconnecting", 20, |h| {
        shows(h, "YouTube ● reconnecting")
    });
    paste_key(&mut h, "x", "x-fresh");
    until(&mut h, "both live", 30, |h| {
        shows(h, "YouTube ● ") && shows(h, "X ● ") && {
            let v = stream::with(&h.ctx, |s, _| s.view["encoder"]["outputs"].clone());
            v.as_array()
                .is_some_and(|l| l.len() == 2 && l.iter().all(|o| o["state"] == "live"))
        }
    });
    until(&mut h, "bytes on the line", 10, |h| {
        !shows(h, "YouTube ● 0.0") && !shows(h, "X ● 0.0")
    });
    let yt = of(&conns, "youtube-key");
    assert_eq!(yt.len(), 4, "cut, refused twice, then live");
    // The output tried again starts as a first one does: the metadata and
    // both configurations, then a keyframe.
    let fresh = of(&conns, "x-fresh");
    let first: Vec<(u8, u8)> = fresh[0]
        .lock()
        .unwrap()
        .tags
        .iter()
        .take(4)
        .map(|t| (t.0, t.2[0]))
        .collect();
    assert_eq!(first[1..], [(9, 0x17), (8, 0xAF), (9, 0x17)]);
    assert_eq!(first[0].0, 18);
    end(&mut h);
}

/// The images for the PR, at 2x, into `target/snapshots/`. Not run in CI.
#[cfg(feature = "snapshots")]
#[test]
fn snapshot() {
    let out: PathBuf = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots").into();
    fs::create_dir_all(&out).unwrap();
    let _one = setup();
    // The test source, drawn by the real compositor: it needs the GPU.
    // SAFETY: only this test runs in a snapshot run.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_CAPTURE", "test") };
    let mut h = open(real, 2.0);
    until(&mut h, "a picture", 10, |_| {
        home().join("encoder/preview-horizontal.jpg").is_file()
    });
    h.run_steps(10);
    h.render()
        .unwrap()
        .save(out.join("setup-encoder.png"))
        .unwrap();
    h.get_by_label("Record only").click_accesskit();
    h.run_steps(2);
    until(&mut h, "Live", 15, |h| shows(h, "● LIVE"));
    std::thread::sleep(Duration::from_secs(2));
    h.run_steps(10);
    h.render()
        .unwrap()
        .save(out.join("live-encoder.png"))
        .unwrap();
    h.get_by_label("End stream").click_accesskit();
    h.run_steps(2);
    until(&mut h, "After", 20, |h| shows(h, "Recording saved"));
}

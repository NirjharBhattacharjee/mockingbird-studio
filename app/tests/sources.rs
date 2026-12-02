//! Issue #150: `sources` and the permissions in `go_live_check`, on a
//! faked Mac (`MOCKINGBIRD_STUDIO_SOURCES`, `MOCKINGBIRD_STUDIO_PERMISSIONS`,
//! debug builds only), so no prompt appears and CI needs no camera. The
//! `#[ignore]` tests capture this Mac's screen for real.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{BIN, Client};
use serde_json::{Value, json};

/// Window titles a reply must never hold.
const TITLES: [&str; 2] = ["Bank statement", "Inbox (3)"];

fn mac() -> String {
    json!({
        "displays": [[3024, 1964], [1920, 1080]],
        "windows": [["Safari", TITLES[0]], ["Ghostty", ""], ["Safari", TITLES[1]]],
        "cameras": ["FaceTime HD Camera"],
        "mics": ["MacBook Pro Microphone", "USB Mic"],
    })
    .to_string()
}

fn home(name: &str, config: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("sources-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.toml"), config).unwrap();
    root
}

fn cli(home: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Value, String> {
    let mac = mac();
    let out = Command::new(BIN)
        .args(args)
        .arg("--json")
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .env("MOCKINGBIRD_STUDIO_SOURCES", &mac)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn no_title(reply: &str) {
    for t in TITLES {
        assert!(!reply.contains(t), "a window title in {reply}");
    }
}

#[test]
fn sources_lists_and_chooses_keeping_the_rest_of_the_config() {
    let config = "projects = []\n\n[live]\nupload_mbps = 20\n\n[sources]\nsystem_sound = true\n";
    let home = home("choose", config);

    let v = cli(&home, &["sources"], &[]).unwrap();
    no_title(&v.to_string());
    let ids: Vec<&str> = v["displays"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["display:1", "display:2"]);
    assert_eq!(v["displays"][0]["width"], 3024);
    assert_eq!(v["apps"], json!(["Ghostty", "Safari"]));
    assert_eq!(v["cameras"], json!(["FaceTime HD Camera"]));
    let chosen = &v["chosen"];
    assert_eq!(
        chosen["screen"], "display:1",
        "the main display unless chosen"
    );
    assert_eq!(
        (chosen["camera"].clone(), chosen["mic"].clone()),
        (Value::Null, Value::Null)
    );
    assert_eq!(chosen["system_sound"], true);

    let args = [
        "sources",
        "--screen",
        "window:Safari",
        "--camera",
        "FaceTime HD Camera",
        "--mic",
        "USB Mic",
        "--system-sound",
        "no",
    ];
    let v = cli(&home, &args, &[]).unwrap();
    no_title(&v.to_string());
    assert_eq!(
        v["chosen"],
        json!({"screen": "window:Safari", "camera": "FaceTime HD Camera", "mic": "USB Mic", "system_sound": false})
    );
    let text = fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(text.contains("upload_mbps = 20"), "{text}");
    assert!(text.contains("screen = \"window:Safari\""), "{text}");

    // An empty camera chooses none; what isn't given is kept.
    let v = cli(&home, &["sources", "--camera", ""], &[]).unwrap();
    assert_eq!(v["chosen"]["camera"], Value::Null);
    assert_eq!(v["chosen"]["mic"], "USB Mic");

    // What isn't there is refused, with what is, and the config is left alone.
    let before = fs::read_to_string(home.join("config.toml")).unwrap();
    for args in [
        &["sources", "--screen", "window:Mail"][..],
        &["sources", "--screen", "display:3"],
        &["sources", "--screen", "Safari"],
        &["sources", "--camera", "Elgato"],
        &["sources", "--system-sound", "maybe"],
    ] {
        let e = cli(&home, args, &[]).unwrap_err();
        no_title(&e);
        assert!(e.contains("no ") || e.contains("yes or no"), "{e}");
    }
    let e = cli(&home, &["sources", "--screen", "window:Mail"], &[]).unwrap_err();
    assert!(e.contains("window:Safari"), "{e}");
    assert_eq!(
        fs::read_to_string(home.join("config.toml")).unwrap(),
        before
    );

    // Over MCP too, and still no title.
    let mac = mac();
    let mut c = Client::start_env(&home, &[("MOCKINGBIRD_STUDIO_SOURCES", &mac)]);
    let (v, _) = c.call("sources", json!({"screen": "display:2"}));
    no_title(&v.to_string());
    assert_eq!(v["chosen"]["screen"], "display:2");
}

#[test]
fn permission_ask_answers_the_faked_permissions_and_takes_camera_or_mic() {
    let home = home("ask", "projects = []\n");
    let fake = [(
        "MOCKINGBIRD_STUDIO_PERMISSIONS",
        "screen=allowed,camera=allowed,mic=refused",
    )];
    let ask = |what| cli(&home, &["permission-ask", "--what", what], &fake);
    let v = ask("camera").unwrap();
    assert_eq!(
        v,
        json!({"screen": "allowed", "camera": "allowed", "mic": "refused"})
    );
    let e = ask("screen").unwrap_err();
    assert!(e.contains("what should be camera or mic"), "{e}");
}

fn check(home: &Path, permissions: &str) -> Value {
    cli(
        home,
        &["go-live-check"],
        &[("MOCKINGBIRD_STUDIO_PERMISSIONS", permissions)],
    )
    .unwrap()
}

fn has(list: &Value, words: &str) -> bool {
    list.as_array()
        .unwrap()
        .iter()
        .any(|p| p.as_str().unwrap().contains(words))
}

#[test]
fn go_live_check_says_what_each_permission_means() {
    let home = home("check", "projects = []\n\n[live]\nencoder = \"studio\"\n");

    let v = check(&home, "screen=refused,camera=not_asked,mic=refused");
    assert_eq!(
        v["permissions"],
        json!({"screen": "refused", "camera": "not_asked", "mic": "refused"})
    );
    let (problems, warnings) = (&v["problems"], &v["warnings"]);
    assert!(
        has(
            problems,
            "Studio isn't allowed to record the screen. Turn on mockingbird-studio in System Settings, Privacy & Security, Screen & System Audio Recording"
        ),
        "{v}"
    );
    assert_eq!(problems.as_array().unwrap().len(), 1, "{v}");
    assert!(
        has(
            warnings,
            "macOS hasn't been asked to let Studio use the camera yet, so the stream goes out without it."
        ),
        "{v}"
    );
    assert!(
        has(
            warnings,
            "Studio isn't allowed to use the microphone, so the stream goes out without it. Turn it on in System Settings, Privacy & Security, Microphone."
        ),
        "{v}"
    );

    let v = check(&home, "screen=allowed,camera=allowed,mic=allowed");
    assert_eq!(v["problems"], json!([]), "{v}");
    assert!(!has(&v["warnings"], "Studio"), "{v}");

    // A chosen screen that has gone is a problem; a camera, a warning.
    cli(
        &home,
        &[
            "sources",
            "--screen",
            "window:Ghostty",
            "--camera",
            "FaceTime HD Camera",
        ],
        &[],
    )
    .unwrap();
    let gone =
        json!({"displays": [[1920, 1080]], "windows": [], "cameras": [], "mics": []}).to_string();
    let v = cli(
        &home,
        &["go-live-check"],
        &[
            (
                "MOCKINGBIRD_STUDIO_PERMISSIONS",
                "screen=allowed,camera=allowed,mic=allowed",
            ),
            ("MOCKINGBIRD_STUDIO_SOURCES", &gone),
        ],
    )
    .unwrap();
    assert!(
        has(
            &v["problems"],
            "Ghostty's window is chosen in sources but isn't on screen now"
        ),
        "{v}"
    );
    assert!(
        has(
            &v["warnings"],
            "The camera \"FaceTime HD Camera\" chosen in sources isn't connected"
        ),
        "{v}"
    );

    // With OBS as the encoder, Studio's permissions don't come into it.
    let obs = home_with_obs();
    let v = check(&obs, "screen=refused,camera=refused,mic=refused");
    assert_eq!(v["permissions"], Value::Null, "{v}");
    assert!(!has(&v["problems"], "Studio"), "{v}");
}

fn home_with_obs() -> PathBuf {
    home("obs", "projects = []\n\n[live]\nencoder = \"obs\"\n")
}

/// Where `pid`'s largest on-screen window is in a still of the main
/// display, which covers 1920×1080 at the display's shape: left, top,
/// right, bottom, in the still's pixels.
fn window_bounds(pid: u32) -> Option<(f64, f64, f64, f64)> {
    use objc2::runtime::AnyObject;
    use objc2_core_graphics::{
        CGDisplayBounds, CGMainDisplayID, CGWindowListCopyWindowInfo, CGWindowListOption,
    };
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0)?;
    // SAFETY: toll-free bridged, and `list` outlives the borrow.
    let list: &NSArray<NSDictionary<NSString, AnyObject>> =
        unsafe { &*(&*list as *const _ as *const _) };
    let num = |d: &NSDictionary<NSString, AnyObject>, k: &str| {
        d.objectForKey(&NSString::from_str(k))
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .map(|n| n.as_f64())
    };
    let (x, y, w, h) = list
        .iter()
        .filter(|d| {
            num(d, "kCGWindowOwnerPID") == Some(pid as f64) && num(d, "kCGWindowLayer") == Some(0.0)
        })
        .filter_map(|d| {
            let b = d
                .objectForKey(&NSString::from_str("kCGWindowBounds"))?
                .downcast::<NSDictionary>()
                .ok()?;
            let b: &NSDictionary<NSString, AnyObject> = unsafe { &*(&*b as *const _ as *const _) };
            Some((
                num(b, "X")?,
                num(b, "Y")?,
                num(b, "Width")?,
                num(b, "Height")?,
            ))
        })
        .max_by(|a, b| (a.2 * a.3).total_cmp(&(b.2 * b.3)))?;
    let screen = CGDisplayBounds(CGMainDisplayID()).size;
    let s = (1920.0 / screen.width).max(1080.0 / screen.height);
    Some((x * s, y * s, (x + w) * s, (y + h) * s))
}

/// RGBA of a still, and its size.
type Still = (usize, usize, Vec<u8>);

fn mean_difference(a: &Still, b: &Still, inside: impl Fn(usize, usize) -> bool) -> (f64, f64) {
    let (w, h) = (a.0, a.1);
    let (mut sums, mut counts) = ([0f64; 2], [0f64; 2]);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let d: f64 = (0..3)
                .map(|c| (a.2[i + c] as f64 - b.2[i + c] as f64).abs())
                .sum::<f64>()
                / 3.0;
            let k = usize::from(inside(x, y));
            sums[k] += d;
            counts[k] += 1.0;
        }
    }
    (sums[1] / counts[1].max(1.0), sums[0] / counts[0].max(1.0))
}

/// Needs Screen Recording for whatever runs the tests (a terminal that has
/// it); never asks for it.
#[test]
#[ignore]
fn a_display_covers_the_canvas_and_a_window_fits_inside_it() {
    // Covering 1920×1080: one side meets it, the other reaches past it.
    let covers = |w: usize, h: usize| w >= 1920 && h >= 1080 && (w == 1920 || h == 1080);
    let d = studio_encoder::still("display:1", false).unwrap();
    assert!(covers(d.0, d.1), "display:1 at {}×{}", d.0, d.1);
    assert!(d.2.iter().any(|&b| b > 16), "a black display frame");
    let apps = cli(
        &home("still", "projects = []\n"),
        &["sources"],
        &[("MOCKINGBIRD_STUDIO_SOURCES", "")],
    )
    .unwrap()["apps"]
        .clone();
    let app = apps[0].as_str().expect("an app with a window on screen");
    let w = studio_encoder::still(&format!("window:{app}"), false).unwrap();
    // Fitted inside 1920×1080: one side meets it, the other stays within.
    let fits = |w: usize, h: usize| w <= 1920 && h <= 1080 && (w == 1920 || h == 1080);
    assert!(fits(w.0, w.1), "{app}'s window at {}×{}", w.0, w.1);
    println!(
        "display:1 at {}×{}, window:{app} at {}×{}",
        d.0, d.1, w.0, w.1
    );
}

/// Opens Studio's window and waits until it's drawn: the window and its
/// rectangle in a still.
fn open_window(home: &Path) -> (std::process::Child, (f64, f64, f64, f64)) {
    let window = Command::new(BIN)
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = window.id();
    let began = Instant::now();
    let bounds = loop {
        if let Some(b) = window_bounds(pid) {
            break b;
        }
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "Studio's window never showed"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    // Drawn, not just mapped.
    std::thread::sleep(Duration::from_secs(2));
    (window, bounds)
}

/// The window's rectangle differs between a still that leaves Studio out
/// and one that keeps it; the rest of the screen doesn't.
fn left_out(without: &Still, with: &Still, bounds: (f64, f64, f64, f64)) {
    let (x0, y0, x1, y1) = bounds;
    let (inside, outside) = mean_difference(without, with, |x, y| {
        let (x, y) = (x as f64, y as f64);
        x > x0 + 8.0 && x < x1 - 8.0 && y > y0 + 8.0 && y < y1 - 8.0
    });
    println!("mean difference: {inside:.1} in Studio's window, {outside:.1} elsewhere");
    assert!(
        inside > 10.0 && inside > 4.0 * outside,
        "{inside} against {outside}"
    );
}

/// Opens Studio's window, then captures the display twice: leaving out
/// Studio's windows, and keeping them.
#[test]
#[ignore]
fn a_studio_window_on_screen_is_left_out_of_the_capture() {
    let (mut window, bounds) = open_window(&home("window", "projects = []\n"));
    let without = studio_encoder::still("display:1", false);
    let with = studio_encoder::still("display:1", true);
    let _ = window.kill();
    let _ = window.wait();
    left_out(&without.unwrap(), &with.unwrap(), bounds);
}

/// A capture started before Studio's window opens leaves the window out
/// once it looks again, as the encoder does once a second.
#[test]
#[ignore]
fn a_studio_window_opened_after_the_capture_starts_is_left_out() {
    let home = home("later", "projects = []\n");
    let mut opened = None;
    let without = studio_encoder::still_after("display:1", false, || {
        opened = Some(open_window(&home));
    });
    let with = studio_encoder::still("display:1", true);
    let (mut window, bounds) = opened.unwrap();
    let _ = window.kill();
    let _ = window.wait();
    left_out(&without.unwrap(), &with.unwrap(), bounds);
}

//! The Stream page's Set up step with Studio as the encoder, on a home of
//! its own. Platforms, layouts, keys and the go-live check are the real
//! operations, keys in the Keychain's test folder. No encoder runs here:
//! `preview` answers ENCODER.md's sample `encoder` block (encoder_window.rs
//! runs the real one, with no capture).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use mockingbird_studio::ui::{App, PAGES, Page, backend, settings};
use serde_json::{Value, json};
use studio_core::{ops, project::Via};

fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn home() -> PathBuf {
    root().join("home")
}

fn keychain() -> PathBuf {
    root().join("keychain")
}

/// One test at a time, each with `config` after `[live]`'s folder and a
/// Keychain with no keys.
fn setup(config: &str) -> MutexGuard<'static, ()> {
    static ENV: Once = Once::new();
    static ONE: Mutex<()> = Mutex::new(());
    ENV.call_once(|| {
        fs::create_dir_all(home()).unwrap();
        // SAFETY: set once, before any test reads the environment.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home());
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", root().join("no-obs.json"));
            std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keychain());
            // Studio's permissions and sources faked, so go_live_check
            // never asks macOS through LaunchServices.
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
    let _ = fs::remove_dir_all(keychain());
    LOG.lock().unwrap().clear();
    let streams = root().join("streams");
    fs::create_dir_all(&streams).unwrap();
    let config = format!("projects = []\n[live]\nfolder = {streams:?}\n{config}");
    fs::write(home().join("config.toml"), config).unwrap();
    one
}

/// Studio as the encoder, a 20 Mbps line, YouTube horizontal and
/// Instagram vertical.
const TWO: &str = r#"encoder = "studio"
upload_mbps = 20
[[platform]]
name = "youtube"
url = "rtmps://a.rtmps.youtube.com/live2"
layout = "horizontal"
[[platform]]
name = "instagram"
url = "rtmps://live-upload.instagram.com:443/rtmp"
layout = "vertical"
"#;

fn key(name: &str, key: &str) {
    let args = json!({"name": name, "key": key});
    ops::dispatch("platform_key_set", &args, Via::Cli).unwrap();
}

/// The real operations, OBS there, and ENCODER.md's sample `encoder`
/// block from `preview`.
fn sample(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "obs_check" => Ok(json!({"reachable": true, "port": 4455, "version": "31.0.0",
            "recording": false, "streaming": false})),
        "preview" => Ok(json!({
            "state": "preview", "since": null, "error": null, "recording": null,
            "sources": {
                "screen": {"name": "Display 1", "ok": true},
                "camera": {"name": "FaceTime HD Camera", "ok": true},
                "mic": {"name": "MacBook Pro Microphone", "ok": true, "level": 0.42},
                "system_sound": {"on": true, "level": 0.10}
            },
            "layouts": [], "outputs": [], "chat": null, "poll": null
        })),
        _ => backend::window(name, args),
    }
}

/// The `preview` starts and stops, and the other calls a test names, as
/// they were made and as they answered.
static LOG: Mutex<Vec<String>> = Mutex::new(vec![]);

fn log(line: &str) {
    LOG.lock().unwrap().push(line.into());
}

fn logged() -> Vec<String> {
    LOG.lock().unwrap().clone()
}

/// [`sample`], logging; a start that takes a moment and is refused; and a
/// camera macOS hasn't been asked about until `permission_ask`.
fn noted(name: &str, args: &Value) -> Result<Value, String> {
    match (name, args["on"].as_str()) {
        ("preview", Some(on)) => {
            log(&format!("preview {on}"));
            // Slow, so leaving or a change comes while it's on its way.
            std::thread::sleep(Duration::from_millis(300));
            log(&format!("{on} answered"));
        }
        ("stream_start", _) => {
            log(match args["record_only"] == true {
                true => "start record only",
                false => "start",
            });
            std::thread::sleep(Duration::from_millis(600));
            log("start refused");
            return Err("no room".into());
        }
        ("permission_ask", _) => {
            log(&format!("ask {}", args["what"].as_str().unwrap()));
            return Ok(json!({"screen": "allowed", "camera": "allowed", "mic": "allowed"}));
        }
        ("go_live_check", _) => {
            let mut v = sample(name, args)?;
            if !logged().iter().any(|l| l == "ask camera") {
                v["permissions"]["camera"] = json!("not_asked");
            }
            return Ok(v);
        }
        _ => {}
    }
    sample(name, args)
}

/// A preview started, stopped and started again, one call at a time.
const AGAIN: [&str; 6] = [
    "preview yes",
    "yes answered",
    "preview no",
    "no answered",
    "preview yes",
    "yes answered",
];

fn open(dispatch: backend::Dispatch, scale: f32) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .with_pixels_per_point(scale)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch));
    h.state_mut().page = Page::Stream;
    until(&mut h, "setup done", |h| {
        settings::with(&h.ctx, |s, _| s.ready())
    });
    h.get_by_label("Set up the stream →").click_accesskit();
    h.run_steps(2);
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

fn shows(h: &Harness<App>, text: &str) -> bool {
    h.query_by_label_contains(text).is_some()
}

fn enabled(h: &Harness<App>, label: &str) -> bool {
    !h.get_by_label_contains(label)
        .accesskit_node()
        .is_disabled()
}

#[test]
fn two_layouts_each_with_its_platforms_and_one_switched_off() {
    let _one = setup(TWO);
    key("youtube", "yt-secret-1");
    key("instagram", "ig-secret-1");
    let mut h = open(sample, 1.0);
    until(&mut h, "both previews", |h| {
        shows(h, "Horizontal 1920×1080") && shows(h, "Vertical 1080×1920")
    });
    h.get_by_label("→ youtube");
    h.get_by_label("→ instagram");
    h.get_by_label("Mic: MacBook Pro Microphone");
    h.get_by_label_contains("about 11.3 Mbps for 2 platforms");
    assert!(enabled(&h, "● Go live on 2 platforms"));
    assert!(enabled(&h, "Record only"));
    h.get_by_role_and_label(Role::CheckBox, "instagram").click();
    h.run_steps(2);
    until(&mut h, "the total dropping", |h| {
        shows(h, "about 6.4 Mbps for 1 platform") && !shows(h, "Vertical 1080×1920")
    });
    h.get_by_label("● Go live on 1 platform");
    let config = fs::read_to_string(home().join("config.toml")).unwrap();
    assert!(config.contains("on = false"), "{config}");
}

#[test]
fn changing_the_layouts_in_use_starts_the_preview_again() {
    let _one = setup(TWO);
    key("youtube", "yt-secret-1");
    key("instagram", "ig-secret-1");
    let mut h = open(noted, 1.0);
    until(&mut h, "both previews", |h| shows(h, "Vertical 1080×1920"));
    h.get_by_role_and_label(Role::CheckBox, "instagram").click();
    h.run_steps(2);
    until(&mut h, "the preview again", |_| logged() == AGAIN);
    // The horizontal layout is recorded anyway: nothing to start again for.
    h.get_by_role_and_label(Role::CheckBox, "youtube").click();
    h.run_steps(2);
    until(&mut h, "no platform on", |h| {
        shows(h, "0.0 Mbps for 0 platforms")
    });
    std::thread::sleep(Duration::from_millis(300));
    h.run_steps(5);
    assert_eq!(logged(), AGAIN);
}

#[test]
fn asking_for_the_camera_starts_the_preview_again_once_its_allowed() {
    let _one = setup("encoder = \"studio\"\n");
    let mut h = open(noted, 1.0);
    until(&mut h, "the Ask button", |h| {
        shows(h, "Ask for the camera") && logged().len() == 2
    });
    h.get_by_label("Ask for the camera").click();
    h.run_steps(2);
    until(&mut h, "the preview again", |_| {
        let l = logged();
        l.iter().any(|x| x == "ask camera")
            && l.iter().filter(|x| *x != "ask camera").eq(AGAIN.iter())
    });
    until(&mut h, "the button gone", |h| {
        !shows(h, "Ask for the camera")
    });
}

#[test]
fn a_start_on_its_way_locks_the_sources_and_a_refused_one_stops_the_preview_left() {
    let _one = setup("encoder = \"studio\"\n");
    let mut h = open(noted, 1.0);
    until(&mut h, "Record only on", |h| {
        logged().len() == 2 && enabled(h, "Record only") && shows(h, "System sound")
    });
    h.get_by_label("Record only").click();
    h.run_steps(2);
    until(&mut h, "the start", |_| {
        logged().iter().any(|l| l == "start record only")
    });
    assert!(!enabled(&h, "System sound"));
    let (_, icon, _) = PAGES.iter().find(|p| p.2 == "Videos").unwrap();
    h.get_by_label(&format!("{icon}  Videos")).click();
    h.run_steps(2);
    until(&mut h, "the preview stopped", |_| {
        logged().iter().any(|l| l == "no answered")
    });
    assert_eq!(
        logged(),
        [
            "preview yes",
            "yes answered",
            "start record only",
            "start refused",
            "preview no",
            "no answered"
        ]
    );
}

/// [`noted`], with a preview that can't start.
fn refused(name: &str, args: &Value) -> Result<Value, String> {
    let v = noted(name, args);
    if name == "preview" && args["on"] == "yes" {
        return Err("the encoder didn't start: it hangs".into());
    }
    v
}

#[test]
fn a_preview_that_couldnt_start_is_stopped_by_try_again_and_by_leaving() {
    let _one = setup("encoder = \"studio\"\n");
    let mut h = open(refused, 1.0);
    until(&mut h, "the refusal", |h| shows(h, "Try again"));
    h.get_by_label("Try again").click();
    h.run_steps(2);
    until(&mut h, "stopped, then refused again", |h| {
        logged() == AGAIN && shows(h, "Try again")
    });
    let (_, icon, _) = PAGES.iter().find(|p| p.2 == "Videos").unwrap();
    h.get_by_label(&format!("{icon}  Videos")).click();
    h.run_steps(2);
    until(&mut h, "stopped on leaving", |_| {
        logged().iter().filter(|l| *l == "no answered").count() == 2
    });
}

/// [`sample`], logging, with the choices and the checks after them slow.
fn slow(name: &str, args: &Value) -> Result<Value, String> {
    let choice = match name {
        "sources" => args["system_sound"].is_string(),
        "platform_set" => true,
        "go_live_check" => !logged().is_empty(),
        _ => false,
    };
    if choice {
        std::thread::sleep(Duration::from_millis(400));
    }
    let v = sample(name, args);
    if choice {
        log(name);
    }
    v
}

#[test]
fn nothing_goes_live_while_a_choice_is_on_its_way() {
    let _one = setup(TWO);
    key("youtube", "yt-secret-1");
    key("instagram", "ig-secret-1");
    let mut h = open(slow, 1.0);
    let ready = |h: &Harness<App>| enabled(h, "Record only") && enabled(h, "● Go live");
    until(&mut h, "ready", |h| ready(h) && shows(h, "System sound"));
    // Horizontal is recorded anyway, so no restart turns them off.
    h.get_by_role_and_label(Role::CheckBox, "youtube").click();
    h.run_steps(2);
    assert!(!enabled(&h, "Record only") && !enabled(&h, "● Go live"));
    until(&mut h, "ready again", ready);
    assert_eq!(logged(), ["platform_set", "go_live_check"]);
    h.get_by_label("System sound").click();
    h.run_steps(2);
    assert!(logged().len() == 2, "{:?}", logged());
    assert!(!enabled(&h, "Record only") && !enabled(&h, "● Go live"));
    until(&mut h, "ready after the source", ready);
    assert_eq!(
        logged()[2..],
        ["sources", "go_live_check"],
        "the choice, then its check"
    );
}

#[test]
fn a_chosen_source_that_isnt_there_says_so() {
    let _one =
        setup("encoder = \"studio\"\n[sources]\nscreen = \"display:2\"\nmic = \"USB Mic\"\n");
    let mut h = open(sample, 1.0);
    until(&mut h, "the menus", |h| {
        h.query_by_value("Display 2 (not connected)").is_some()
    });
    h.get_by_value("USB Mic (not connected)");
    h.get_by_value("None");
}

#[test]
fn a_problem_disables_both_buttons() {
    let _one = setup(&TWO.replace("vertical", "nope"));
    let mut h = open(sample, 1.0);
    until(&mut h, "the problem", |h| {
        shows(h, "✕ instagram uses no layout")
    });
    h.get_by_label("Fix what's marked ✕ above to go live.");
    assert!(!enabled(&h, "● Go live"));
    assert!(!enabled(&h, "Record only"));
}

#[test]
fn a_missing_key_is_warned_about_until_its_pasted() {
    let _one = setup(TWO);
    key("youtube", "yt-secret-1");
    let mut h = open(sample, 1.0);
    until(&mut h, "the warning", |h| {
        shows(h, "! instagram has no stream key")
    });
    // The one with no key is sent nothing.
    assert!(enabled(&h, "● Go live on 1 platform"));
    assert!(enabled(&h, "Record only"));
    let field = Role::PasswordInput;
    h.get_by_role_and_label(field, "instagram").focus();
    h.run_steps(1);
    h.get_by_role_and_label(field, "instagram")
        .type_text("ig-pasted");
    h.run_steps(1);
    // YouTube's row has a Save key too, off while its field is empty.
    h.query_all_by_label("Save key")
        .find(|n| !n.accesskit_node().is_disabled())
        .unwrap()
        .click();
    h.run_steps(2);
    let stored = keychain().join("mockingbird-studio-stream-key/instagram");
    until(&mut h, "the key stored and the warning gone", |h| {
        stored.exists() && !shows(h, "! instagram")
    });
    assert_eq!(fs::read_to_string(&stored).unwrap(), "ig-pasted");
    let typed = h.get_by_role_and_label(field, "instagram");
    assert_eq!(typed.value().unwrap_or_default(), "");
    assert!(enabled(&h, "● Go live on 2 platforms"));
    assert!(!shows(&h, "ig-pasted"));
}

#[test]
fn a_saved_key_cant_be_undone_back_and_an_unsaved_one_is_dropped() {
    let _one = setup(TWO);
    let mut h = open(sample, 1.0);
    until(&mut h, "the rows", |h| {
        h.query_by_role_and_label(Role::PasswordInput, "instagram")
            .is_some()
    });
    let field = Role::PasswordInput;
    let paste = |h: &mut Harness<App>, text: &str| {
        h.get_by_role_and_label(field, "instagram").focus();
        h.run_steps(1);
        h.get_by_role_and_label(field, "instagram").type_text(text);
        h.run_steps(1);
    };
    paste(&mut h, "ig-pasted");
    // Two seconds still, so the field's undo keeps the key.
    h.run_steps(8);
    h.query_all_by_label("Save key")
        .find(|n| !n.accesskit_node().is_disabled())
        .unwrap()
        .click();
    h.run_steps(2);
    h.get_by_role_and_label(field, "instagram").focus();
    h.run_steps(1);
    h.key_press_modifiers(eframe::egui::Modifiers::COMMAND, eframe::egui::Key::Z);
    h.run_steps(2);
    let typed = h.get_by_role_and_label(field, "instagram").value();
    assert_eq!(typed.unwrap_or_default(), "");
    // Typed, not saved, and the page left: the field is empty on return.
    paste(&mut h, "half");
    assert_ne!(
        h.get_by_role_and_label(field, "instagram")
            .value()
            .unwrap_or_default(),
        ""
    );
    for name in ["Videos", "Stream"] {
        let (_, icon, _) = PAGES.iter().find(|p| p.2 == name).unwrap();
        h.get_by_label(&format!("{icon}  {name}")).click();
        h.run_steps(2);
    }
    until(&mut h, "the rows again", |h| {
        h.query_by_role_and_label(field, "instagram").is_some()
    });
    let typed = h.get_by_role_and_label(field, "instagram").value();
    assert_eq!(typed.unwrap_or_default(), "");
    // Nor does undo bring the last visit's key back.
    h.get_by_role_and_label(field, "instagram").focus();
    h.run_steps(1);
    h.key_press_modifiers(eframe::egui::Modifiers::COMMAND, eframe::egui::Key::Z);
    h.run_steps(2);
    let typed = h.get_by_role_and_label(field, "instagram").value();
    assert_eq!(typed.unwrap_or_default(), "");
}

#[test]
fn a_preset_adds_a_platform_with_its_url_and_layout() {
    let _one = setup("encoder = \"studio\"\n");
    let mut h = open(sample, 1.0);
    until(&mut h, "the rows", |h| shows(h, "+ Add a platform"));
    h.get_by_label("How?");
    h.get_by_label("+ Add a platform").click();
    h.run_steps(2);
    let press = |h: &mut Harness<App>, word: &str| {
        h.get_by_role_and_label(Role::Button, word).click();
        h.run_steps(2);
    };
    let url = |h: &mut Harness<App>, text: &str| {
        h.get_by_role_and_label(Role::TextInput, "URL").focus();
        h.run_steps(1);
        h.get_by_role_and_label(Role::TextInput, "URL")
            .type_text(text);
        h.run_steps(1);
    };
    press(&mut h, "YouTube");
    assert!(shows(&h, "Live Control Room"));
    url(&mut h, "rtmps://yt.example/live2");
    press(&mut h, "Add");
    let config = || fs::read_to_string(home().join("config.toml")).unwrap();
    until(&mut h, "YouTube added", |h| {
        shows(h, "→ youtube") && shows(h, "+ Add a platform")
    });
    let c = config();
    assert!(c.contains("rtmps://yt.example/live2"), "{c}");
    assert!(c.contains("layout = \"horizontal\""), "{c}");
    // Its name is taken now, so a second one is another platform.
    h.get_by_label("+ Add a platform").click();
    h.run_steps(2);
    press(&mut h, "YouTube");
    let name = h.get_by_role_and_label(Role::TextInput, "Name").value();
    assert_eq!(name.as_deref(), Some("youtube-2"));
    url(&mut h, "rtmps://yt2.example/live2");
    // Pressed again, it clears nothing.
    press(&mut h, "YouTube");
    let pasted = h.get_by_role_and_label(Role::TextInput, "URL").value();
    assert_eq!(pasted.as_deref(), Some("rtmps://yt2.example/live2"));
    // An address pasted for one platform isn't kept for the next.
    press(&mut h, "Instagram");
    let name = h.get_by_role_and_label(Role::TextInput, "Name").value();
    assert_eq!(name.as_deref(), Some("instagram"));
    assert!(h.query_by_value("rtmps://yt2.example/live2").is_none());
    url(&mut h, "rtmps://ig.example/rtmp");
    press(&mut h, "Add");
    until(&mut h, "Instagram added", |h| shows(h, "→ instagram"));
    let c = config();
    assert!(c.contains("rtmps://ig.example/rtmp"), "{c}");
    assert!(c.contains("layout = \"vertical\""), "{c}");
}

/// Checks under way, the most at once, how many there were, and which one
/// errs.
static CHECKS: Mutex<(usize, usize, usize, usize)> = Mutex::new((0, 0, 0, 0));

/// [`sample`], with slow checks, and one an error.
fn one_errs(name: &str, args: &Value) -> Result<Value, String> {
    if name != "go_live_check" {
        return sample(name, args);
    }
    let errs = {
        let mut c = CHECKS.lock().unwrap();
        c.0 += 1;
        c.1 = c.1.max(c.0);
        c.2 += 1;
        c.2 == c.3
    };
    let v = sample(name, args);
    std::thread::sleep(Duration::from_millis(400));
    CHECKS.lock().unwrap().0 -= 1;
    match errs {
        true => Err("the disk is away".into()),
        false => v,
    }
}

#[test]
fn checks_take_turns_and_one_that_errs_is_asked_again() {
    let _one = setup(TWO);
    key("youtube", "yt-secret-1");
    key("instagram", "ig-secret-1");
    let mut h = open(one_errs, 1.0);
    until(&mut h, "both, ready", |h| {
        shows(h, "● Go live on 2 platforms")
            && enabled(h, "Record only")
            && CHECKS.lock().unwrap().0 == 0
    });
    // Settings and Set up have each asked once: count from here.
    *CHECKS.lock().unwrap() = (0, 0, 0, 2);
    // Two changes, the second while the first one's check is on its way.
    for name in ["youtube", "instagram"] {
        h.get_by_role_and_label(Role::CheckBox, name).click();
        h.run_steps(2);
        until(&mut h, "its check", |_| CHECKS.lock().unwrap().0 == 1);
    }
    until(&mut h, "the error", |h| {
        shows(h, "Can't check: the disk is away")
    });
    assert!(!enabled(&h, "Record only") && !enabled(&h, "● Go live"));
    // Only when told to: a check can have macOS ask about the Keychain.
    for _ in 0..35 {
        std::thread::sleep(Duration::from_millis(100));
        h.step();
    }
    assert_eq!(CHECKS.lock().unwrap().2, 2);
    h.get_by_label("Check again").click();
    h.run_steps(2);
    until(&mut h, "asked again", |h| {
        shows(h, "for 0 platforms") && !shows(h, "Can't check")
    });
    until(&mut h, "ready", |h| enabled(h, "Record only"));
    let (_, most, n, _) = *CHECKS.lock().unwrap();
    assert_eq!((most, n), (1, 3));
}

/// The operations that err the next time they're asked.
static ERRS: Mutex<Vec<&str>> = Mutex::new(vec![]);

/// [`sample`], with each of [`ERRS`] an error once.
fn errs_once(name: &str, args: &Value) -> Result<Value, String> {
    let mut errs = ERRS.lock().unwrap();
    if let Some(i) = errs.iter().position(|e| *e == name) {
        errs.remove(i);
        return Err("the Keychain said no".into());
    }
    drop(errs);
    sample(name, args)
}

#[test]
fn check_again_brings_back_the_platforms_and_the_layouts() {
    // Settings asks for the check once too.
    for errs in [
        vec!["platforms", "go_live_check", "go_live_check"],
        vec!["platforms"],
        vec!["layouts"],
    ] {
        let _one = setup(TWO);
        key("youtube", "yt-secret-1");
        *ERRS.lock().unwrap() = errs.clone();
        let mut h = open(errs_once, 1.0);
        let rows = |h: &Harness<App>| {
            h.query_by_role_and_label(Role::CheckBox, "youtube")
                .is_some()
        };
        let adds = |h: &Harness<App>| shows(h, "+ Add a platform");
        until(&mut h, "Check again", |h| {
            shows(h, "Check again") && ERRS.lock().unwrap().is_empty()
        });
        // Nothing comes back by itself.
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(20));
            h.step();
        }
        let listed = !errs.contains(&"platforms");
        assert_eq!((rows(&h), adds(&h)), (listed, listed), "{errs:?}");
        assert!(!listed || !shows(&h, "System sound"), "{errs:?}");
        h.get_by_label("Check again").click();
        h.run_steps(2);
        until(&mut h, "all of it back", |h| {
            rows(h) && adds(h) && shows(h, "System sound") && !shows(h, "Check again")
        });
    }
}

/// How many times the platforms were listed.
static LISTED: Mutex<usize> = Mutex::new(0);

/// [`sample`], with a Keychain that's refused.
fn no_keychain(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "platforms" => {
            *LISTED.lock().unwrap() += 1;
            Err("the Keychain said no".into())
        }
        "go_live_check" => Err("the Keychain said no".into()),
        _ => sample(name, args),
    }
}

#[test]
fn a_list_of_platforms_that_errs_isnt_asked_for_over_and_over() {
    let _one = setup(TWO);
    let mut h = open(no_keychain, 1.0);
    until(&mut h, "the error", |h| shows(h, "Can't check"));
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
    let n = *LISTED.lock().unwrap();
    assert!(n <= 2, "{n} times");
}

#[test]
fn the_upload_line_turns_amber_over_three_quarters() {
    let _one = setup(&TWO.replace("upload_mbps = 20", "upload_mbps = 12"));
    key("youtube", "yt-secret-1");
    key("instagram", "ig-secret-1");
    let mut h = open(sample, 1.0);
    until(&mut h, "the amber line", |h| {
        shows(h, "94% of your line, over three quarters may drop frames")
    });
    // A warning doesn't stop the stream.
    assert!(enabled(&h, "● Go live on 2 platforms"));
}

#[test]
fn obs_as_the_encoder_shows_obs_and_no_platforms() {
    let _one = setup(&TWO.replace("encoder = \"studio\"", "encoder = \"obs\""));
    let mut h = open(sample, 1.0);
    h.get_by_label("Set up");
    // The footer says it too.
    until(&mut h, "OBS's state", |h| {
        h.query_all_by_label("● ready").count() == 2
    });
    h.get_by_label("Clip keys");
    assert!(!shows(&h, "Platforms"));
    assert!(enabled(&h, "● Go live"));
}

/// The images for the PR, at 2x, into `target/snapshots/`. Not run in CI.
#[cfg(feature = "snapshots")]
#[test]
fn snapshot() {
    let out: PathBuf = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots").into();
    fs::create_dir_all(&out).unwrap();
    let three = format!(
        "{TWO}[[platform]]\nname = \"tiktok\"\nurl = \"rtmps://push.tiktok.example/live\"\nlayout = \"vertical\"\non = false\n"
    );
    let _one = setup(&three);
    key("youtube", "yt-secret-1");
    key("instagram", "ig-secret-1");
    let mut h = open(sample, 2.0);
    until(&mut h, "the screen", |h| shows(h, "Vertical 1080×1920"));
    h.run_steps(5);
    h.render()
        .unwrap()
        .save(out.join("setup-studio.png"))
        .unwrap();
    h.get_by_label("+ Add a platform").click_accesskit();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "X").click_accesskit();
    h.run_steps(5);
    h.render()
        .unwrap()
        .save(out.join("setup-add-platform.png"))
        .unwrap();
    drop(h);
    drop(_one);
    let _one = setup("");
    let mut h = open(sample, 2.0);
    until(&mut h, "OBS's state", |h| {
        h.query_all_by_label("● ready").count() == 2
    });
    h.run_steps(5);
    h.render().unwrap().save(out.join("setup-obs.png")).unwrap();
}

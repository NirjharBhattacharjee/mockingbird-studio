//! Settings and Welcome, driven headless on a home of their own.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use mockingbird_studio::ui::settings::{self, State};
use mockingbird_studio::ui::{App, PAGES, Page, backend};
use serde_json::{Value, json};

fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn config() -> PathBuf {
    root().join("home/config.toml")
}

/// One test at a time, each on a fresh config.toml: they share the home.
fn setup() -> MutexGuard<'static, ()> {
    static ENV: Once = Once::new();
    static ONE: Mutex<()> = Mutex::new(());
    ENV.call_once(|| {
        fs::create_dir_all(root().join("home")).unwrap();
        // SAFETY: set once, before any test reads the environment.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", root().join("home"));
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", root().join("no-obs.json"));
            std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", root().join("keychain"));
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
    fs::write(config(), "projects = []\n").unwrap();
    one
}

/// The settings Settings, Welcome and the footer share.
fn st<R>(h: &Harness<App>, f: impl FnOnce(&mut State) -> R) -> R {
    settings::with(&h.ctx, |s, _| f(s))
}

fn open(dispatch: backend::Dispatch) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size([1200.0, 2000.0])
        .build_eframe(move |cc| App::new(&cc.egui_ctx, dispatch));
    h.state_mut().page = Page::Stream;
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
    h.run_steps(2);
}

fn go(h: &mut Harness<App>, name: &str) {
    let (_, icon, _) = PAGES.iter().find(|p| p.2 == name).unwrap();
    h.get_by_label(&format!("{icon}  {name}")).click();
    h.run_steps(2);
}

/// Replaces what's in the field named `label` with `text`.
fn type_in(h: &mut Harness<App>, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.run_steps(1);
    h.key_press_modifiers(eframe::egui::Modifiers::COMMAND, eframe::egui::Key::A);
    h.run_steps(1);
    h.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    h.run_steps(1);
}

fn press(h: &mut Harness<App>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(2);
}

/// Saves the Stream group and waits for the reply.
fn save(h: &mut Harness<App>) {
    press(h, "Save");
    until(h, "the save's reply", |h| {
        backend::pages(&h.ctx).lock().unwrap().working == 0
    });
}

/// The real operations, with an OBS that answers.
fn obs_up(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "obs_check" => Ok(json!({"reachable": true, "port": 4455, "version": "31.0.0",
            "recording": false, "streaming": false})),
        _ => backend::window(name, args),
    }
}

#[test]
fn welcome_shows_until_the_three_rows_are_done() {
    let _one = setup();
    let mut h = open(obs_up);
    until(&mut h, "OBS ready", |h| st(h, |s| s.obs_up()));
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    h.get_by_label("Clip your live streams without leaving the stream.");
    assert!(
        h.get_by_label("Plan my first stream →")
            .accesskit_node()
            .is_disabled()
    );
    go(&mut h, "Settings");
    type_in(&mut h, "Clips folder", "/Users/me/Movies/VOD");
    save(&mut h);
    go(&mut h, "Stream");
    h.get_by_label("No stream planned yet");
    // Reopened from Settings, Welcome shows again until it's dismissed.
    go(&mut h, "Settings");
    press(&mut h, "Open the setup checklist");
    h.run_steps(2);
    press(&mut h, "Plan my first stream →");
    h.run_steps(2);
    h.get_by_label("No stream planned yet");
}

#[test]
fn stream_stays_once_setup_is_done_and_obs_goes_away() {
    let _one = setup();
    fs::write(config(), "projects = []\n[live]\nfolder = \"/v\"\n").unwrap();
    let mut h = open(obs_up);
    until(&mut h, "ready", |h| st(h, |s| s.ready()));
    h.get_by_label("No stream planned yet");
    st(
        &h,
        |s| s.obs = json!({"reachable": false, "port": 4455, "error": "refused"}),
    );
    h.run_steps(2);
    h.get_by_label("No stream planned yet");
    // The footer and the plan's heading both say it.
    assert_eq!(h.query_all_by_label_contains("not reachable").count(), 2);
}

#[test]
fn an_empty_padding_saves_the_rest() {
    let _one = setup();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    go(&mut h, "Settings");
    type_in(&mut h, "Padding (seconds)", "");
    type_in(&mut h, "Language", "bn");
    save(&mut h);
    assert!(
        st(&h, |s| s.error.is_none()),
        "{:?}",
        st(&h, |s| s.error.clone())
    );
    let text = fs::read_to_string(config()).unwrap();
    assert!(text.contains("language = \"bn\""), "{text}");
    assert!(!text.contains("pad_seconds"), "{text}");
}

#[test]
fn obs_off_doesnt_hold_welcome_once_the_folder_is_set() {
    let _one = setup();
    fs::write(config(), "projects = []\n[live]\nfolder = \"/v\"\n").unwrap();
    let mut h = open(backend::window);
    until(&mut h, "OBS checked", |h| !st(h, |s| s.obs.is_null()));
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    h.get_by_label("No stream planned yet");
    // The footer and the plan's heading both say it.
    assert_eq!(h.query_all_by_label_contains("not reachable").count(), 2);
}

#[test]
fn folder_and_padding_are_written_to_config_toml() {
    let _one = setup();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    go(&mut h, "Settings");
    type_in(&mut h, "Clips folder", "/Users/me/Movies/VOD");
    type_in(&mut h, "Padding (seconds)", "4.5");
    save(&mut h);
    let text = fs::read_to_string(config()).unwrap();
    assert!(text.contains("folder = \"/Users/me/Movies/VOD\""), "{text}");
    assert!(text.contains("pad_seconds = 4.5"), "{text}");
    assert!(st(&h, |s| s.error.is_none()));
}

#[test]
fn a_refused_key_shows_the_rule_and_writes_nothing() {
    let _one = setup();
    let before = fs::read_to_string(config()).unwrap();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    go(&mut h, "Settings");
    type_in(&mut h, "Clip 1 min key", "Alt+Shift+1");
    save(&mut h);
    // In amber under Save, and as a toast.
    let rule = "macOS refuses a shortcut whose only modifiers are Option and Shift";
    assert_eq!(h.query_all_by_label_contains(rule).count(), 2);
    assert!(st(&h, |s| s.error.clone()).unwrap().contains(rule));
    assert_eq!(fs::read_to_string(config()).unwrap(), before);
}

#[test]
fn a_niche_and_a_feed_are_added_and_removed() {
    let _one = setup();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    go(&mut h, "Settings");
    type_in(&mut h, "New niche", "AI news");
    press(&mut h, "Add niche");
    until(&mut h, "the niche", |h| st(h, |s| s.niches.len()) == 1);
    // A refused add keeps what was typed.
    type_in(&mut h, "New niche", "AI news");
    press(&mut h, "Add niche");
    until(&mut h, "the refusal", |h| !h.state().toasts.is_empty());
    let typed = h
        .get_by_role_and_label(Role::TextInput, "New niche")
        .value();
    assert_eq!(typed.as_deref(), Some("AI news"));
    h.state_mut().toasts.clear();
    type_in(&mut h, "New feed for AI news", "https://a.example/feed.xml");
    press(&mut h, "Add feed");
    until(&mut h, "the feed", |h| {
        h.query_by_label("https://a.example/feed.xml").is_some()
    });
    assert!(
        fs::read_to_string(config())
            .unwrap()
            .contains("https://a.example/feed.xml")
    );
    press(&mut h, "✕");
    until(&mut h, "no feed", |h| {
        h.query_by_label("https://a.example/feed.xml").is_none()
    });
    press(&mut h, "Remove niche…");
    press(&mut h, "Remove");
    until(&mut h, "no niche", |h| st(h, |s| s.niches.is_empty()));
    assert!(!fs::read_to_string(config()).unwrap().contains("ai-news"));
}

#[test]
fn saved_feedback_is_listed_and_forgotten() {
    let _one = setup();
    let file = root().join("home/feedback.jsonl");
    fs::write(
        &file,
        r#"{"id":4,"kind":"reject","role":"sound","text":"lofi under the hook","at":"2026-12-04T00:00:00Z","via":"cli"}"#
            .to_string()
            + "\n",
    )
    .unwrap();
    let mut h = open(backend::window);
    go(&mut h, "Settings");
    until(&mut h, "the feedback", |h| {
        h.query_by_label("lofi under the hook").is_some()
    });
    assert!(h.query_by_label("reject · sound").is_some());
    press(&mut h, "Forget");
    until(&mut h, "no feedback", |h| {
        h.query_by_label("Nothing saved yet.").is_some()
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), "");
}

static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn opened(path: &Path) -> Result<(), String> {
    OPENED.lock().unwrap().push(path.to_path_buf());
    Ok(())
}

#[test]
fn how_opens_obs_md_as_a_file() {
    let _one = setup();
    let mut h = open(backend::window);
    h.state_mut().open_file = opened;
    // The checklist re-measures itself when a reply changes its rows.
    until(&mut h, "the checklist filled in", |h| {
        !st(h, |s| s.obs.is_null()) && st(h, |s| s.live.is_object())
    });
    press(&mut h, "How?");
    let opened = OPENED.lock().unwrap().clone();
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert!(opened[0].is_absolute() && opened[0].is_file(), "{opened:?}");
    assert!(opened[0].ends_with("docs/OBS.md"), "{opened:?}");
    assert!(h.state().toasts.is_empty(), "{:?}", h.state().toasts);
}

#[test]
fn settings_reads_config_toml_again_when_it_opens() {
    let _one = setup();
    let mut h = open(backend::window);
    go(&mut h, "Settings");
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    fs::write(config(), "projects = []\n[live]\nfolder = \"/elsewhere\"\n").unwrap();
    go(&mut h, "Videos");
    go(&mut h, "Settings");
    until(&mut h, "the new folder", |h| {
        st(h, |s| s.live["folder"] == "/elsewhere")
    });
}

#[test]
fn the_upload_speed_is_written_to_config_toml_and_read_back() {
    let _one = setup();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    go(&mut h, "Settings");
    h.get_by_label("Encoder");
    type_in(&mut h, "Upload speed (Mbps)", "fast");
    press(&mut h, "Save speed");
    h.get_by_label("The upload speed is a number of Mbps, such as 20");
    type_in(&mut h, "Upload speed (Mbps)", "35.5");
    press(&mut h, "Save speed");
    until(&mut h, "the speed read back", |h| {
        st(h, |s| s.live["upload_mbps"] == 35.5)
    });
    assert!(h.query_by_label_contains("is a number of Mbps").is_none());
    let text = fs::read_to_string(config()).unwrap();
    assert!(text.contains("upload_mbps = 35.5"), "{text}");
    let typed = h
        .get_by_role_and_label(Role::TextInput, "Upload speed (Mbps)")
        .value();
    assert_eq!(typed.as_deref(), Some("35.5"));
    // OBS's group shows while OBS is the encoder.
    h.get_by_label("Test connection");
}

#[test]
fn studio_is_chosen_in_settings_and_read_back() {
    let _one = setup();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    go(&mut h, "Settings");
    h.get_by_role_and_label(Role::RadioButton, "Studio").click();
    h.run_steps(2);
    until(&mut h, "Studio read back", |h| {
        st(h, |s| s.live["encoder"] == "studio")
    });
    let text = fs::read_to_string(config()).unwrap();
    assert!(text.contains("encoder = \"studio\""), "{text}");
    // OBS's group goes with OBS; read again on opening, Studio stays.
    assert!(h.query_by_label("Test connection").is_none());
    go(&mut h, "Videos");
    go(&mut h, "Settings");
    until(&mut h, "Studio again", |h| {
        st(h, |s| s.live["encoder"] == "studio")
    });
    let studio = h.get_by_role_and_label(Role::RadioButton, "Studio");
    assert_eq!(
        studio.accesskit_node().toggled(),
        Some(eframe::egui::accesskit::Toggled::True)
    );
}

#[test]
fn each_save_keeps_the_other_groups_unsaved_edit() {
    let _one = setup();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    go(&mut h, "Settings");
    let field = |h: &Harness<App>, label: &str| {
        h.get_by_role_and_label(Role::TextInput, label)
            .value()
            .unwrap_or_default()
    };
    type_in(&mut h, "Language", "bn");
    type_in(&mut h, "Upload speed (Mbps)", "30");
    press(&mut h, "Save speed");
    until(&mut h, "the speed saved", |h| {
        st(h, |s| s.live["upload_mbps"] == 30.0)
    });
    assert_eq!(field(&h, "Language"), "bn");
    type_in(&mut h, "Upload speed (Mbps)", "40");
    save(&mut h);
    until(&mut h, "the language saved", |h| {
        st(h, |s| s.live["language"] == "bn")
    });
    assert_eq!(field(&h, "Upload speed (Mbps)"), "40");
    // Zero and inf aren't speeds.
    for typed in ["0", "inf"] {
        type_in(&mut h, "Upload speed (Mbps)", typed);
        press(&mut h, "Save speed");
        h.get_by_label("The upload speed is a number of Mbps, such as 20");
    }
}

/// The real operations, with permission answers in `go_live_check`.
fn permissions(name: &str, args: &Value) -> Result<Value, String> {
    let mut v = backend::window(name, args)?;
    if name == "go_live_check" {
        v["permissions"] = json!({"screen": "allowed", "camera": "not_asked", "mic": "refused"});
    }
    Ok(v)
}

#[test]
fn welcome_with_studio_asks_for_the_three_permissions() {
    let _one = setup();
    fs::write(config(), "projects = []\n[live]\nencoder = \"studio\"\n").unwrap();
    let mut h = open(permissions);
    h.state_mut().open_file = opened;
    until(&mut h, "the permissions", |h| {
        st(h, |s| s.check["permissions"].is_object())
    });
    h.get_by_label("Screen Recording");
    h.get_by_label("Allowed");
    h.get_by_label("Not asked yet. Until it's allowed, the stream goes out without it.");
    h.get_by_label("Refused. Turn it on in System Settings, then reopen the app.");
    assert!(h.query_by_label("Test again").is_none());
    assert!(h.query_by_label("How?").is_none());
    OPENED.lock().unwrap().clear();
    press(&mut h, "Open Camera settings");
    let opened = OPENED.lock().unwrap().clone();
    let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera";
    assert_eq!(opened, [PathBuf::from(pane)]);
    // Studio's Settings has no OBS group.
    go(&mut h, "Settings");
    h.get_by_label("Encoder");
    assert!(h.query_by_label("Test connection").is_none());
}

/// The images for the PR, at 2x, into `target/snapshots/`. Not run in CI.
#[cfg(feature = "snapshots")]
#[test]
fn snapshot() {
    let _one = setup();
    let out: PathBuf = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/snapshots").into();
    fs::create_dir_all(&out).unwrap();
    let platforms = "upload_mbps = 20\n[[platform]]\nname = \"youtube\"\nurl = \"rtmps://a.rtmps.youtube.com/live2\"\nlayout = \"horizontal\"\n";
    let shot = |extra: &str, page: Option<&str>, name: &str| {
        fs::write(
            config(),
            format!("projects = []\n[live]\nfolder = \"/Users/me/Streams\"\n{extra}"),
        )
        .unwrap();
        let mut h = Harness::builder()
            .with_size([1200.0, 1400.0])
            .with_pixels_per_point(2.0)
            .build_eframe(|cc| App::new(&cc.egui_ctx, permissions));
        h.state_mut().page = Page::Stream;
        until(&mut h, "the settings", |h| {
            st(h, |s| s.live.is_object() && !s.check.is_null())
        });
        if let Some(p) = page {
            let (_, icon, _) = PAGES.iter().find(|x| x.2 == p).unwrap();
            h.get_by_label(&format!("{icon}  {p}")).click_accesskit();
        } else {
            st(&h, |s| s.welcome = true);
        }
        h.run_steps(6);
        h.render().unwrap().save(out.join(name)).unwrap();
    };
    shot(platforms, Some("Settings"), "settings-obs.png");
    shot(
        &format!("encoder = \"studio\"\n{platforms}"),
        Some("Settings"),
        "settings-studio.png",
    );
    shot("encoder = \"studio\"\n", None, "welcome-studio.png");
}

#[test]
fn the_card_is_off_with_obs_and_warns_before_it_turns_on() {
    let _one = setup();
    let mut h = open(backend::window);
    until(&mut h, "the settings", |h| st(h, |s| s.live.is_object()));
    // Unset, with OBS as the encoder: off.
    assert_eq!(st(&h, |s| s.live["card"].clone()), json!(false));
    go(&mut h, "Settings");
    press(&mut h, "Show the plan card while live");
    // The warning first, and nothing written yet.
    h.get_by_label_contains("Viewers may see the card");
    assert!(!fs::read_to_string(config()).unwrap().contains("card"));
    press(&mut h, "Cancel");
    assert!(
        h.query_by_label_contains("Viewers may see the card")
            .is_none()
    );
    press(&mut h, "Show the plan card while live");
    press(&mut h, "Turn the card on");
    until(&mut h, "the card on", |h| st(h, |s| s.live["card"] == true));
    assert!(
        fs::read_to_string(config())
            .unwrap()
            .contains("card = true")
    );
    // Off again needs no warning.
    press(&mut h, "Show the plan card while live");
    until(&mut h, "the card off", |h| {
        st(h, |s| s.live["card"] == false)
    });
    assert!(
        h.query_by_label_contains("Viewers may see the card")
            .is_none()
    );
}

/// A signed-in channel without chat, and a sign-in Google granted only
/// uploads for.
fn upload_only(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "youtube_status" => Ok(json!({"channels": [
            {"label": "main", "signed_in": true, "chat": false}]})),
        "youtube_connect" => Ok(json!({"label": args["label"], "signed_in": true,
            "chat": false, "note": "Google didn't grant reading the channel, so chat stays off"})),
        _ => obs_up(name, args),
    }
}

#[test]
fn a_partial_grant_shows_its_note_by_the_channel() {
    let _one = setup();
    let mut h = open(upload_only);
    go(&mut h, "Settings");
    until(&mut h, "the channel", |h| st(h, |s| !s.channels.is_empty()));
    press(&mut h, "Let Studio read this channel's chat");
    until(&mut h, "the note", |h| {
        h.query_by_label_contains("chat stays off").is_some()
    });
}

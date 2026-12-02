//! Platforms, layouts, stream keys and the go-live check, on a home of their
//! own. The Keychain is a folder here (`MOCKINGBIRD_STUDIO_KEYCHAIN_DIR`):
//! no test touches the real one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};

use serde_json::{Value, json};
use studio_core::ops::dispatch;
use studio_core::project::Via;

const KEY: &str = "abcd-efgh-ijkl-mnop-never-shown";

fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn config() -> PathBuf {
    root().join("home/config.toml")
}

fn keychain() -> PathBuf {
    root().join("keychain")
}

/// One test at a time, each from a fresh config.toml and Keychain folder.
fn setup(config_text: &str) -> MutexGuard<'static, ()> {
    static ENV: Once = Once::new();
    static ONE: Mutex<()> = Mutex::new(());
    ENV.call_once(|| {
        fs::create_dir_all(root().join("home")).unwrap();
        // SAFETY: set once, before any test reads the environment.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", root().join("home"));
            std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keychain());
        }
    });
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = fs::remove_dir_all(keychain());
    fs::create_dir_all(keychain()).unwrap();
    fs::write(config(), config_text).unwrap();
    one
}

fn run(name: &str, args: Value) -> Result<Value, String> {
    dispatch(name, &args, Via::Cli)
}

/// Every file under `dir`, read as text where it is text.
fn all_text(dir: &Path) -> String {
    let mut out = String::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out += &all_text(&p);
        } else {
            out += &String::from_utf8_lossy(&fs::read(&p).unwrap());
        }
    }
    out
}

const YT: &str = "rtmps://a.rtmps.youtube.com/live2";

#[test]
fn a_platform_is_added_changed_switched_off_and_removed_keeping_the_rest() {
    let _one =
        setup("projects = []\n\n[tool.voice]\ncommand = [\"tts\"]\n\n[live]\nlanguage = \"bn\"\n");
    let p = run(
        "platform_set",
        json!({"name": "youtube", "url": YT, "chat": "youtube"}),
    )
    .unwrap();
    assert_eq!(p["on"], true);
    assert_eq!(p["layout"], "horizontal");
    assert_eq!(p["key"], false);
    assert_eq!(p["chat"], "youtube");

    run(
        "platform_set",
        json!({"name": "youtube", "layout": "vertical"}),
    )
    .unwrap();
    let p = run("platform_set", json!({"name": "youtube", "on": "no"})).unwrap();
    assert_eq!(
        (p["on"].clone(), p["layout"].clone()),
        (json!(false), json!("vertical"))
    );
    assert_eq!(p["url"], YT);
    run(
        "platform_set",
        json!({"name": "x", "url": "rtmps://x.example/live"}),
    )
    .unwrap();
    let list = run("platforms", json!({})).unwrap();
    assert_eq!(list["platforms"].as_array().unwrap().len(), 2, "{list}");

    let text = fs::read_to_string(config()).unwrap();
    assert!(text.contains("command = [\"tts\"]"), "{text}");
    assert!(text.contains("language = \"bn\""), "{text}");

    run("platform_remove", json!({"name": "youtube"})).unwrap();
    let list = run("platforms", json!({})).unwrap();
    assert_eq!(list["platforms"][0]["name"], "x", "{list}");
    run("platform_remove", json!({"name": "x"})).unwrap();
    let text = fs::read_to_string(config()).unwrap();
    assert!(!text.contains("platform"), "{text}");
    assert!(text.contains("command = [\"tts\"]"), "{text}");
    assert!(run("platform_remove", json!({"name": "x"})).is_err());
}

#[test]
fn a_bad_url_layout_or_name_is_refused_and_changes_nothing() {
    let _one = setup("projects = []\n");
    let before = fs::read_to_string(config()).unwrap();
    for (args, said) in [
        (
            json!({"name": "yt", "url": "rtmp://a.rtmp.youtube.com/live2"}),
            "rtmps://",
        ),
        (
            json!({"name": "yt", "url": YT, "layout": "square"}),
            "no layout",
        ),
        (json!({"name": "y t", "url": YT}), "letters"),
        (json!({"name": "yt"}), "needs url"),
        (json!({"name": "yt", "url": YT, "on": "maybe"}), "yes or no"),
        (
            json!({"name": "yt", "url": YT, "chat": "tiktok"}),
            "only youtube",
        ),
    ] {
        let e = run("platform_set", args).unwrap_err();
        assert!(e.contains(said), "{e}");
        assert_eq!(fs::read_to_string(config()).unwrap(), before);
    }
}

#[test]
fn a_key_is_kept_only_in_the_keychain() {
    let _one = setup("projects = []\n");
    run("platform_set", json!({"name": "youtube", "url": YT})).unwrap();
    let r = run(
        "platform_key_set",
        json!({"name": "youtube", "key": format!("{KEY}\n")}),
    )
    .unwrap();
    assert_eq!(r["key"], true);
    assert!(r["key_set"].is_string());
    let list = run("platforms", json!({})).unwrap();
    assert_eq!(list["platforms"][0]["key"], true);
    assert!(list["platforms"][0]["key_set"].is_string());
    let check = run("go_live_check", json!({})).unwrap();
    for reply in [&r, &list, &check] {
        assert!(!reply.to_string().contains(KEY), "{reply}");
    }
    assert!(!all_text(&root().join("home")).contains(KEY));
    let item = keychain().join("mockingbird-studio-stream-key/youtube");
    assert_eq!(fs::read_to_string(item).unwrap(), KEY);

    let e = run("platform_key_set", json!({"name": "nope", "key": KEY})).unwrap_err();
    assert!(!e.contains(KEY), "{e}");
    assert!(run("platform_key_set", json!({"name": "youtube", "key": "  "})).is_err());
}

#[test]
fn a_hand_written_platform_with_name_and_url_gets_the_defaults() {
    let _one = setup(&format!(
        "projects = []\n\n[[platform]]\nname = \"youtube\"\nurl = \"{YT}\"\n"
    ));
    let list = run("platforms", json!({})).unwrap();
    assert_eq!(list["platforms"][0]["layout"], "horizontal");
    assert_eq!(list["platforms"][0]["on"], true);
}

#[test]
fn a_platform_and_a_channel_named_youtube_keep_apart() {
    let _one = setup("projects = []\n\n[[channel]]\nlabel = \"youtube\"\n");
    // The channel's token, as sign-in leaves it.
    let token = r#"{"client_id":"id","client_secret":"s","refresh_token":"r"}"#;
    fs::write(keychain().join("youtube"), token).unwrap();
    let signed_in =
        || run("youtube_status", json!({})).unwrap()["channels"][0]["signed_in"].clone();
    let before = signed_in();
    assert_eq!(before, true);

    run("platform_set", json!({"name": "youtube", "url": YT})).unwrap();
    run("platform_key_set", json!({"name": "youtube", "key": KEY})).unwrap();
    assert_eq!(
        fs::read_to_string(keychain().join("youtube")).unwrap(),
        token
    );
    run("platform_remove", json!({"name": "youtube"})).unwrap();
    assert_eq!(
        fs::read_to_string(keychain().join("youtube")).unwrap(),
        token
    );
    assert!(
        !keychain()
            .join("mockingbird-studio-stream-key/youtube")
            .exists()
    );
    assert_eq!(signed_in(), before);
}

#[test]
fn writing_operations_are_refused_over_mcp() {
    let _one = setup("projects = []\n");
    run("platform_set", json!({"name": "youtube", "url": YT})).unwrap();
    let before = fs::read_to_string(config()).unwrap();
    for (op, args) in [
        ("platform_set", json!({"name": "x", "url": YT})),
        ("platform_remove", json!({"name": "youtube"})),
        ("platform_key_set", json!({"name": "youtube", "key": KEY})),
    ] {
        let e = dispatch(op, &args, Via::Mcp).unwrap_err();
        assert!(e.contains("refused over MCP"), "{op}: {e}");
    }
    assert_eq!(fs::read_to_string(config()).unwrap(), before);
    assert!(!all_text(&keychain()).contains(KEY));
    // Reading is fine.
    for op in ["platforms", "layouts", "go_live_check"] {
        dispatch(op, &json!({}), Via::Mcp).unwrap();
    }
}

#[test]
fn a_layout_entry_changes_a_built_in_and_adds_one() {
    let _one = setup(
        "projects = []\n\n[[layout]]\nname = \"vertical\"\nkbps = 3000\n\n[[layout]]\nname = \"square\"\nwidth = 1080\nheight = 1080\nkbps = 4000\nsource = [{ kind = \"screen\", x = 0, y = 0, w = 1080, h = 1080 }]\n",
    );
    let v = run("layouts", json!({})).unwrap();
    let l = v["layouts"].as_array().unwrap();
    assert_eq!(l.len(), 3, "{v}");
    assert_eq!(l[0]["kbps"], 6000);
    assert_eq!(
        (l[1]["kbps"].clone(), l[1]["height"].clone()),
        (json!(3000), json!(1920))
    );
    assert_eq!(l[1]["source"].as_array().unwrap().len(), 3);
    assert_eq!(l[2]["name"], "square");
    assert_eq!(l[2]["fps"], 30.0);
    run(
        "platform_set",
        json!({"name": "ig", "url": YT, "layout": "square"}),
    )
    .unwrap();

    fs::write(
        config(),
        "projects = []\n\n[[layout]]\nname = \"wide\"\nkbps = 1\n",
    )
    .unwrap();
    let e = run("layouts", json!({})).unwrap_err();
    assert!(e.contains("needs width, height and kbps"), "{e}");
}

fn upload(check: &Value) -> f64 {
    check["upload"]["mbps"].as_f64().unwrap()
}

#[test]
fn the_upload_adds_up_per_platform_and_warns_over_75_percent() {
    let folder = root().join("streams");
    fs::create_dir_all(&folder).unwrap();
    let _one = setup(&format!(
        "projects = []\n\n[live]\nupload_mbps = 20\nfolder = \"{}\"\n",
        folder.display()
    ));
    let warned = |c: &Value| c["warnings"].to_string().contains("75%");
    run("platform_set", json!({"name": "a", "url": YT})).unwrap();
    run("platform_set", json!({"name": "b", "url": YT})).unwrap();
    for n in ["a", "b"] {
        run("platform_key_set", json!({"name": n, "key": KEY})).unwrap();
    }
    // Two on one layout: two connections of 6000 + 128, plus 5%.
    let c = run("go_live_check", json!({})).unwrap();
    assert!(
        (upload(&c) - 2.0 * 6128.0 * 1.05 / 1000.0).abs() < 1e-9,
        "{c}"
    );
    assert_eq!(c["layouts"], json!(["horizontal"]));
    assert_eq!(c["problems"], json!([]));
    assert!(!warned(&c), "{c}");
    assert!(c["disk"]["free_bytes"].as_u64().unwrap() > 0);

    run("platform_set", json!({"name": "b", "layout": "vertical"})).unwrap();
    let c = run("go_live_check", json!({})).unwrap();
    assert!(
        (upload(&c) - (6128.0 + 4628.0) * 1.05 / 1000.0).abs() < 1e-9,
        "{c}"
    );
    assert_eq!(c["layouts"], json!(["horizontal", "vertical"]));

    // 11.3 Mbps on a 14 Mbps line is over 75%.
    run("live_settings", json!({"upload_mbps": 14})).unwrap();
    let c = run("go_live_check", json!({})).unwrap();
    assert!(warned(&c), "{c}");
    assert_eq!(c["problems"], json!([]));

    // A platform switched off isn't counted; one with no key is warned about.
    run("platform_set", json!({"name": "b", "on": "no"})).unwrap();
    run("platform_set", json!({"name": "c", "url": YT})).unwrap();
    let c = run("go_live_check", json!({})).unwrap();
    assert!(
        (upload(&c) - 2.0 * 6128.0 * 1.05 / 1000.0).abs() < 1e-9,
        "{c}"
    );
    assert_eq!(c["problems"], json!([]));
    let no_key = json!("c has no stream key, so nothing would be sent to it");
    assert!(c["warnings"].as_array().unwrap().contains(&no_key), "{c}");
}

#[test]
fn live_settings_take_upload_and_the_encoder() {
    let _one = setup("projects = []\n");
    let v = run("live_settings", json!({})).unwrap();
    assert_eq!(v["encoder"], "obs");
    assert!(v["upload_mbps"].is_null());
    let v = run(
        "live_settings",
        json!({"upload_mbps": 25, "encoder": "obs"}),
    )
    .unwrap();
    assert_eq!(
        (v["upload_mbps"].clone(), v["encoder"].clone()),
        (json!(25.0), json!("obs"))
    );
    let v = run("live_settings", json!({"encoder": "studio"})).unwrap();
    assert_eq!(v["encoder"], "studio");
    let before = fs::read_to_string(config()).unwrap();
    assert!(run("live_settings", json!({"encoder": "vlc"})).is_err());
    assert!(run("live_settings", json!({"upload_mbps": 0})).is_err());
    assert_eq!(fs::read_to_string(config()).unwrap(), before);
}

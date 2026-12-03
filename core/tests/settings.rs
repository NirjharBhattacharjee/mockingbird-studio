//! `live_settings` and `project_remove` on a home of their own.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once};

use serde_json::{Value, json};
use studio_core::ops::dispatch;
use studio_core::project::Via;

fn root() -> &'static Path {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn config() -> PathBuf {
    root().join("home/config.toml")
}

/// One test at a time: they share the home and its config.toml.
fn setup() -> MutexGuard<'static, ()> {
    static ENV: Once = Once::new();
    static ONE: Mutex<()> = Mutex::new(());
    ENV.call_once(|| {
        fs::create_dir_all(root().join("home")).unwrap();
        // SAFETY: set once, before any test reads the environment.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", root().join("home"));
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", root().join("no-obs.json"));
        }
    });
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn run(name: &str, args: Value) -> Result<Value, String> {
    dispatch(name, &args, Via::Cli)
}

#[test]
fn live_settings_round_trips_and_keeps_the_rest() {
    let _one = setup();
    fs::write(
        config(),
        "projects = []\n\n[tool.voice]\ncommand = [\"tts\"]\n\n[render]\nbackend = \"local\"\n\n[live]\nsomething = 1\n",
    )
    .unwrap();
    let v = run("live_settings", json!({})).unwrap();
    assert_eq!(v["keys"]["3"], "Control+Alt+3", "{v}");
    assert_eq!(v["backend"], "local");
    assert!(v["error"].is_null());

    let set = json!({
        "folder": "/Users/me/streams",
        "keys": "{\"1\": \"Command+Shift+1\", \"5\": \"Control+Alt+9\"}",
        "pad_seconds": 4.5,
        "language": "bn",
        "model": "large-v3",
        "instructions": "Suggest a clip when the chat laughs.",
    });
    run("live_settings", set).unwrap();
    let v = run("live_settings", json!({})).unwrap();
    assert_eq!(v["folder"], "/Users/me/streams");
    assert_eq!(
        v["keys"],
        json!({"1": "Command+Shift+1", "3": "Control+Alt+3", "5": "Control+Alt+9",
            "next": "Control+Alt+Right", "card": "Control+Alt+0", "poll": "Control+Alt+P"})
    );
    assert_eq!(v["pad_seconds"], 4.5);
    assert_eq!(v["language"], "bn");
    assert_eq!(v["model"], "large-v3");
    assert_eq!(v["instructions"], "Suggest a clip when the chat laughs.");
    let text = fs::read_to_string(config()).unwrap();
    assert!(text.contains("command = [\"tts\"]"), "{text}");
    assert!(text.contains("something = 1"), "{text}");

    run("live_settings", json!({"language": ""})).unwrap();
    assert!(run("live_settings", json!({})).unwrap()["language"].is_null());
}

#[test]
fn the_card_follows_the_encoder_until_it_is_set() {
    let _one = setup();
    let card = || run("live_settings", json!({})).unwrap()["card"].clone();
    fs::write(config(), "projects = []\n").unwrap();
    assert_eq!(card(), false, "unset with OBS");
    fs::write(config(), "projects = []\n\n[live]\nencoder = \"studio\"\n").unwrap();
    assert_eq!(card(), true, "unset with Studio");
    run("live_settings", json!({"card": "off"})).unwrap();
    assert_eq!(card(), false);
    let before = fs::read_to_string(config()).unwrap();
    let e = run("live_settings", json!({"card": "maybe"})).unwrap_err();
    assert!(e.contains("on or off"), "{e}");
    assert_eq!(fs::read_to_string(config()).unwrap(), before);
    // Empty clears it: back to the encoder's default.
    run("live_settings", json!({"card": ""})).unwrap();
    assert!(!fs::read_to_string(config()).unwrap().contains("card"));
    assert_eq!(card(), true);
}

#[test]
fn chat_popups_go_in_the_chat_table() {
    let _one = setup();
    fs::write(config(), "projects = []\n").unwrap();
    let popups = || run("live_settings", json!({})).unwrap()["popups"].clone();
    assert_eq!(popups(), "all");
    run("live_settings", json!({"popups": "picked"})).unwrap();
    assert_eq!(popups(), "picked");
    assert!(
        fs::read_to_string(config())
            .unwrap()
            .contains("[chat]\npopups = \"picked\"")
    );
    let e = run("live_settings", json!({"popups": "some"})).unwrap_err();
    assert!(e.contains("all, picked or off"), "{e}");
    run("live_settings", json!({"popups": ""})).unwrap();
    assert_eq!(popups(), "all");
}

#[test]
fn a_key_that_wont_register_changes_nothing() {
    let _one = setup();
    fs::write(config(), "projects = []\n\n[live]\nlanguage = \"en\"\n").unwrap();
    let before = fs::read_to_string(config()).unwrap();
    for (keys, said) in [
        ("{\"1\": \"Alt+Shift+1\"}", "Option and Shift"),
        ("{\"3\": \"Control+Nope\"}", "Control+Nope"),
        ("{\"2\": \"Control+Alt+2\"}", "1, 3 or 5"),
        ("not json", "JSON"),
    ] {
        let args = json!({"keys": keys, "language": "bn"});
        let e = run("live_settings", args).unwrap_err();
        assert!(e.contains(said), "{e}");
        assert_eq!(fs::read_to_string(config()).unwrap(), before);
    }
    let e = run("live_settings", json!({"pad_seconds": -1})).unwrap_err();
    assert!(e.contains("pad_seconds"), "{e}");
    assert_eq!(fs::read_to_string(config()).unwrap(), before);
}

#[test]
fn project_remove_takes_it_off_the_list_and_leaves_its_files() {
    let _one = setup();
    fs::write(config(), "projects = []\n").unwrap();
    let dir = root().join("video");
    run("project_new", json!({"dir": dir, "title": "V"})).unwrap();
    fs::write(dir.join("script/draft.md"), "words").unwrap();
    let files = |d: &Path| {
        let mut all = vec![];
        let mut todo = vec![d.to_path_buf()];
        while let Some(p) = todo.pop() {
            if p.is_dir() {
                todo.extend(fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            } else {
                all.push((p.clone(), fs::read(&p).unwrap()));
            }
        }
        all.sort();
        all
    };
    let before = files(&dir);

    run("project_remove", json!({"project": "video"})).unwrap();
    assert_eq!(files(&dir), before);
    let list = run("projects", json!({})).unwrap();
    assert_eq!(list["projects"], json!([]));
    let e = run("project_remove", json!({"project": dir})).unwrap_err();
    assert!(e.contains("isn't on the list"), "{e}");
}

#[test]
fn the_live_stream_is_not_removed() {
    let _one = setup();
    fs::write(config(), "projects = []\n").unwrap();
    let dir = root().join("stream");
    run(
        "project_new",
        json!({"dir": dir, "title": "S", "workflow": "live"}),
    )
    .unwrap();
    run("stream_start", json!({"project": dir})).unwrap();
    let e = run("project_remove", json!({"project": dir})).unwrap_err();
    assert!(e.contains("live"), "{e}");
    let text = fs::read_to_string(config()).unwrap();
    assert!(text.contains("stream"), "{text}");
    run(
        "stream_end",
        json!({"project": dir, "recording": "/nowhere.mkv"}),
    )
    .ok();
    let _ = fs::remove_file(root().join("home/live"));
}

#[test]
fn a_bare_name_two_projects_share_is_refused() {
    let _one = setup();
    fs::write(config(), "projects = []\n").unwrap();
    for side in ["left", "right"] {
        let dir = root().join(side).join("twin");
        run("project_new", json!({"dir": dir, "title": "T"})).unwrap();
    }
    let e = run("project_remove", json!({"project": "twin"})).unwrap_err();
    assert!(e.contains("2 projects are named"), "{e}");
    let text = fs::read_to_string(config()).unwrap();
    assert_eq!(text.matches("twin").count(), 2, "{text}");
}

#[test]
fn an_empty_key_goes_back_to_its_default() {
    let _one = setup();
    fs::write(config(), "projects = []\n").unwrap();
    let keys = "{\"3\": \"Command+Shift+3\"}";
    run("live_settings", json!({"keys": keys})).unwrap();
    let v = run("live_settings", json!({"keys": "{\"3\": \"\"}"})).unwrap();
    assert_eq!(v["keys"]["3"], "Control+Alt+3", "{v}");
    let text = fs::read_to_string(config()).unwrap();
    assert!(!text.contains("Command+Shift+3"), "{text}");
}

#[test]
fn a_gone_folder_comes_off_the_list_under_its_real_path() {
    let _one = setup();
    fs::write(config(), "projects = []\n").unwrap();
    let real = fs::canonicalize(root()).unwrap().join("gone");
    run("project_new", json!({"dir": real, "title": "G"})).unwrap();
    fs::remove_file(real.join("project.toml")).unwrap();
    // The same folder through a symlink, as /tmp is to /private/tmp.
    let link = root().join("link");
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&real, &link).unwrap();
    run("project_remove", json!({"project": link})).unwrap();
    let text = fs::read_to_string(config()).unwrap();
    assert!(!text.contains("gone"), "{text}");
}

#[test]
fn the_same_key_given_twice_changes_nothing() {
    let _one = setup();
    fs::write(config(), "projects = []\n\n[live]\nlanguage = \"en\"\n").unwrap();
    let before = fs::read_to_string(config()).unwrap();
    for keys in [
        "{\"next\": \"Control+Alt+1\"}",
        "{\"3\": \"Command+Shift+3\", \"card\": \"Command+Shift+3\"}",
    ] {
        let e = run("live_settings", json!({"keys": keys})).unwrap_err();
        assert!(e.contains("is the same key as"), "{e}");
        assert_eq!(fs::read_to_string(config()).unwrap(), before);
    }
}

#[test]
fn a_config_with_only_the_three_mark_keys_gets_the_card_keys_default() {
    let _one = setup();
    fs::write(
        config(),
        "projects = []\n\n[live]\nkeys = { \"1\" = \"Command+Shift+1\", \"3\" = \"Control+Alt+3\", \"5\" = \"Control+Alt+5\" }\n",
    )
    .unwrap();
    let v = run("live_settings", json!({})).unwrap();
    assert!(v["error"].is_null(), "{v}");
    assert_eq!(v["keys"]["1"], "Command+Shift+1");
    assert_eq!(v["keys"]["next"], "Control+Alt+Right");
    assert_eq!(v["keys"]["card"], "Control+Alt+0");
    assert_eq!(v["keys"]["poll"], "Control+Alt+P");
}

/// A config from before the poll key whose own key is ⌃⌥P: the poll key is
/// left off and said, and every other key still works and can be changed.
#[test]
fn a_key_already_on_the_poll_keys_default_leaves_only_the_poll_key_off() {
    let _one = setup();
    fs::write(
        config(),
        "projects = []\n\n[live]\nkeys = { \"1\" = \"Control+Alt+P\" }\n",
    )
    .unwrap();
    let v = run("live_settings", json!({})).unwrap();
    assert!(v["error"].is_null(), "{v}");
    assert_eq!(v["keys"]["1"], "Control+Alt+P");
    assert_eq!(v["keys"]["3"], "Control+Alt+3");
    assert_eq!(v["keys"]["poll"], "");
    let off = v["keys_off"].as_str().unwrap();
    assert!(
        off.contains("poll key is off") && off.contains("\"1\""),
        "{off}"
    );
    let v = run(
        "live_settings",
        json!({"keys": "{\"3\": \"Control+Alt+4\"}"}),
    )
    .unwrap();
    assert_eq!(v["keys"]["3"], "Control+Alt+4", "{v}");
    assert!(v["error"].is_null(), "{v}");
    // Given a key of its own, it's back.
    let v = run(
        "live_settings",
        json!({"keys": "{\"poll\": \"Control+Alt+O\"}"}),
    )
    .unwrap();
    assert_eq!(v["keys"]["poll"], "Control+Alt+O", "{v}");
    assert!(v["keys_off"].is_null(), "{v}");
}

#[test]
fn a_refused_key_already_there_doesnt_block_saving_another() {
    let _one = setup();
    fs::write(
        config(),
        "projects = []\n\n[live]\nkeys = { \"1\" = \"Alt+1\" }\n",
    )
    .unwrap();
    let v = run(
        "live_settings",
        json!({"keys": "{\"3\": \"Command+Shift+3\"}"}),
    )
    .unwrap();
    assert_eq!(v["keys"]["3"], "Command+Shift+3", "{v}");
    assert!(v["error"].as_str().unwrap().contains("keys \"1\""), "{v}");
}

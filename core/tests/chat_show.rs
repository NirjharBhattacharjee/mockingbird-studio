//! `chat_show` tells the encoder which message to put up: refused with no
//! encoder or one that isn't live, an id the stream's chat doesn't have, a
//! message with a hidden word, or with pop-ups off.

use std::fs;

use serde_json::{Value, json};
use studio_core::encoder::{take_commands, take_lock, write_status};
use studio_core::{ops, project::Via};

#[test]
fn chat_show_sends_a_known_message_or_takes_it_down() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this binary, before anything reads it.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home.path()) };
    fs::write(home.path().join("config.toml"), "projects = []\n").unwrap();
    let dir = home.path().join("stream");
    let args = json!({"dir": dir, "title": "S", "workflow": "live"});
    ops::dispatch("project_new", &args, Via::Mcp).unwrap();
    fs::write(
        dir.join("chat.jsonl"),
        "{\"id\":\"m1\",\"author\":\"rifat\",\"text\":\"hi\"}\n\
         {\"id\":\"m3\",\"author\":\"x\",\"text\":\"buy SPAMcoin\"}\n",
    )
    .unwrap();
    let show = |args: Value| {
        let mut args = args;
        args["project"] = json!(dir);
        ops::dispatch("chat_show", &args, Via::Mcp)
    };
    let e = show(json!({"id": "m1"})).unwrap_err();
    assert!(e.contains("encoder isn't running"), "{e}");

    let _lock = take_lock().unwrap();
    write_status(json!({"state": "preview"})).unwrap();
    let e = show(json!({"id": "m1"})).unwrap_err();
    assert!(e.contains("encoder isn't live"), "{e}");
    write_status(json!({"state": "live"})).unwrap();
    let e = show(json!({"id": "m2"})).unwrap_err();
    assert!(e.contains("no chat message \"m2\""), "{e}");
    assert!(take_commands().is_empty());

    let config = fs::read_to_string(home.path().join("config.toml")).unwrap();
    fs::write(
        home.path().join("config.toml"),
        format!("{config}[chat]\nhide = [\"spam\"]\n"),
    )
    .unwrap();
    let e = show(json!({"id": "m3"})).unwrap_err();
    assert!(e.contains("[chat] hide"), "{e}");
    assert!(take_commands().is_empty());

    assert_eq!(show(json!({"id": "m1"})).unwrap(), json!({"shown": "m1"}));
    assert_eq!(show(json!({})).unwrap(), json!({"shown": null}));
    let config = fs::read_to_string(home.path().join("config.toml")).unwrap();
    fs::write(
        home.path().join("config.toml"),
        config.replace("[chat]\n", "[chat]\npopups = \"off\"\n"),
    )
    .unwrap();
    let e = show(json!({"id": "m1"})).unwrap_err();
    assert!(e.contains("popups is off"), "{e}");
    assert_eq!(
        take_commands(),
        [
            ("chat_show".into(), json!({"id": "m1"})),
            ("chat_show".into(), json!({"id": null})),
        ]
    );
}

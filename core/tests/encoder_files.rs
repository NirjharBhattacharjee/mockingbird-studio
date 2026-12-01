//! Both sides of the encoder's files, without an encoder: commands taken
//! once and in order, and a status that says when its writer has died.

use std::fs;

use serde_json::json;
use studio_core::encoder::{self, command, running, status, take_commands, take_lock};

#[test]
fn commands_and_status() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this binary, before anything reads it.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home.path()) };
    assert_eq!(status()["state"], "stopped");
    let lock = take_lock().unwrap();
    let me = std::process::id();
    assert_eq!(
        take_lock().unwrap_err(),
        format!("another encoder is running (pid {me})")
    );

    command("preview").unwrap();
    encoder::command_with("record", json!({"folder": "/s"})).unwrap();
    command("stop").unwrap();
    // A command still being written isn't one yet.
    fs::write(encoder::dir().join("commands/1-live.json.9.0.tmp"), "").unwrap();
    assert_eq!(
        take_commands(),
        [
            ("preview".into(), json!({})),
            ("record".into(), json!({"folder": "/s"})),
            ("stop".into(), json!({})),
        ]
    );
    assert!(take_commands().is_empty());

    encoder::write_status(json!({"state": "preview"})).unwrap();
    assert_eq!(running(), Some(me));
    assert_eq!(status()["state"], "preview");
    assert!(encoder::held().unwrap().contains("encoder runs"));

    // The lock let go with the state still preview: it died.
    drop(lock);
    assert_eq!(running(), None);
    assert!(encoder::held().is_none());
    let s = status();
    assert_eq!(s["state"], "failed");
    assert!(s["error"].as_str().unwrap().contains("stopped"), "{s}");
}

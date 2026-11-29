//! Two processes press mark at once on the live stream. Neither loses a
//! marker, and no two share an id.

use std::process::Command;

use serde_json::json;
use studio_core::ops::dispatch;
use studio_core::project::Via;

const CHILD: &str = "STUDIO_TEST_MARKER";
const MARKS_EACH: u64 = 30;

#[test]
fn two_processes_marking_at_once_lose_no_marker() {
    // The child: this same test binary, started below with CHILD set. It
    // names no project, so each mark finds the live stream.
    if std::env::var(CHILD).is_ok() {
        for _ in 0..MARKS_EACH {
            dispatch("mark", &json!({"minutes": 1}), Via::Cli).unwrap();
        }
        return;
    }

    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let dir = t.path().join("stream");
    // SAFETY: set before any thread this test starts reads the environment.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", &home) };
    // No OBS settings file, so no test reaches a real OBS.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_OBS", t.path().join("no-obs.json")) };
    dispatch(
        "project_new",
        &json!({"dir": dir, "title": "S", "workflow": "live"}),
        Via::Cli,
    )
    .unwrap();
    dispatch("stream_start", &json!({"project": dir}), Via::Cli).unwrap();

    let exe = std::env::current_exe().unwrap();
    let spawn = || {
        Command::new(&exe)
            .args(["--exact", "two_processes_marking_at_once_lose_no_marker"])
            .env(CHILD, "1")
            .env("MOCKINGBIRD_STUDIO_HOME", &home)
            .spawn()
            .unwrap()
    };
    let children = [spawn(), spawn()];
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }

    let v = dispatch("stream_status", &json!({}), Via::Cli).unwrap();
    let mut ids: Vec<u64> = v["markers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_u64().unwrap())
        .collect();
    ids.sort();
    assert_eq!(ids, (1..=2 * MARKS_EACH).collect::<Vec<_>>());
    assert_eq!(v["live"]["next_marker"], 2 * MARKS_EACH + 1);
}

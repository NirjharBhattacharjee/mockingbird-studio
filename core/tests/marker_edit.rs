//! Editing a marker removes its cut and transcript, so the next prep job
//! makes them again; once the stream has ended, no edit while prep is queued.

use std::fs;

use serde_json::json;
use studio_core::ops::dispatch;
use studio_core::project::Via;

#[test]
fn a_marker_edit_drops_its_cut_and_waits_for_prep() {
    let t = tempfile::tempdir().unwrap();
    // SAFETY: set before any thread this test starts reads the environment.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", t.path().join("home")) };
    let dir = t.path().join("stream");
    let run = |op: &str, args: serde_json::Value| dispatch(op, &args, Via::Cli);
    run(
        "project_new",
        json!({"dir": dir, "title": "S", "workflow": "live"}),
    )
    .unwrap();
    run("stream_start", json!({"project": dir})).unwrap();
    run("mark", json!({"minutes": 1})).unwrap();
    run("mark", json!({"minutes": 1})).unwrap();

    let cuts = dir.join("cuts");
    fs::create_dir_all(&cuts).unwrap();
    for f in ["01.mp4", "01.txt", "02.mp4", "02.txt"] {
        fs::write(cuts.join(f), "x").unwrap();
    }
    run("marker_set", json!({"id": 1, "minutes": 3})).unwrap();
    assert!(!cuts.join("01.mp4").exists() && !cuts.join("01.txt").exists());
    assert!(
        cuts.join("02.mp4").exists(),
        "only the edited marker's cut goes"
    );
    run("marker_remove", json!({"project": dir, "id": 2})).unwrap();
    assert!(!cuts.join("02.mp4").exists() && !cuts.join("02.txt").exists());

    let rec = t.path().join("rec.mkv");
    fs::write(&rec, "").unwrap();
    let v = run("stream_end", json!({"project": dir, "recording": rec})).unwrap();
    assert_eq!(v["prep"]["state"], "queued", "{v}");
    let e = run("marker_set", json!({"project": dir, "id": 1, "label": "x"})).unwrap_err();
    assert!(e.contains("prep job"), "{e}");
    let e = run("marker_remove", json!({"project": dir, "id": 1})).unwrap_err();
    assert!(e.contains("prep job"), "{e}");
}

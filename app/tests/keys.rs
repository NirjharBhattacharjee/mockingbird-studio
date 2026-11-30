//! The clip keys, moved here from the old window's `keys.rs`.

use std::time::{Duration, Instant};

use egui_kittest::Harness;
use mockingbird_studio::ui::{App, backend, keys};
use serde_json::json;
use studio_core::{live, ops, project::Via};

#[test]
fn option_and_shift_alone_are_refused() {
    assert!(live::key("Control+Alt+1").is_ok());
    assert!(live::key("Command+Shift+3").is_ok());
    assert!(live::key("Alt+Shift+5").is_err());
    assert!(live::key("Alt+1").is_err());
    assert!(live::key("1").is_err());
    assert!(live::key("Control+Nope").is_err());
}

#[test]
fn a_key_marks_via_the_window() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this binary that reads the environment.
    unsafe {
        std::env::set_var("MOCKINGBIRD_STUDIO_HOME", home.path());
        std::env::set_var("MOCKINGBIRD_STUDIO_OBS", home.path().join("no-obs.json"));
    }
    let dir = home.path().join("stream");
    let d = dir.to_str().unwrap();
    let args = json!({"dir": d, "title": "S", "workflow": "live"});
    ops::dispatch("project_new", &args, Via::Cli).unwrap();
    ops::dispatch("stream_start", &json!({"project": d}), Via::Cli).unwrap();

    let mut h = Harness::builder().build_eframe(|cc| App::new(&cc.egui_ctx, backend::window));
    h.step();
    keys::press(&h.ctx, 3);
    let toml = dir.join("project.toml");
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let text = std::fs::read_to_string(&toml).unwrap();
        if text.contains("minutes = 3") {
            assert!(text.contains("via = \"window\""), "{text}");
            break;
        }
        assert!(Instant::now() < end, "no marker: {text}");
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
}

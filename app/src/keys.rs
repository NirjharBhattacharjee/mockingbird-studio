//! The global keys that mark the last 1, 3 or 5 minutes. Registered while a
//! stream is live and dropped when it ends, so they work with OBS or a game
//! in front. Each one calls `mark`, recorded as coming from the window.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use studio_core::{live, ops, project::Via, store};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

const DEFAULTS: [(u64, &str); 3] = [
    (1, "Control+Alt+1"),
    (3, "Control+Alt+3"),
    (5, "Control+Alt+5"),
];

static ON: AtomicBool = AtomicBool::new(false);
/// Why the keys couldn't be registered, until they are.
static FAILED: Mutex<Option<String>> = Mutex::new(None);

/// One key: its minutes, the text from `config.toml` and the shortcut.
type Key = (u64, String, Shortcut);

/// `[live] keys` from `config.toml`, else the defaults, each checked.
fn wanted() -> Result<Vec<Key>, String> {
    let config = store::read_config()?;
    let table = config
        .rest
        .get("live")
        .and_then(|l| l.get("keys"))
        .and_then(|k| k.as_table());
    DEFAULTS
        .iter()
        .map(|&(m, default)| {
            let text = match table.and_then(|t| t.get(&m.to_string())) {
                None => default.to_string(),
                Some(v) => v
                    .as_str()
                    .ok_or(format!("[live] keys: \"{m}\" isn't text"))?
                    .to_string(),
            };
            let key = parse(&text).map_err(|e| format!("[live] keys \"{m}\" = {text:?}: {e}"))?;
            Ok((m, text, key))
        })
        .collect()
}

fn parse(text: &str) -> Result<Shortcut, String> {
    let key: Shortcut = text.parse().map_err(|e| format!("{e}"))?;
    if !key.mods.intersects(Modifiers::CONTROL | Modifiers::SUPER) {
        return Err("macOS refuses a shortcut whose only modifiers are Option and Shift; add Control or Command".into());
    }
    Ok(key)
}

/// What a key press does: a marker with `via = "window"`.
pub fn mark(minutes: u64) -> Result<Value, String> {
    ops::dispatch("mark", &json!({ "minutes": minutes }), Via::Window)
}

/// Keeps the keys in step with the live file, checked every 2 seconds.
/// A thread of its own, so it holds while the page is hidden behind OBS.
pub fn watch(app: AppHandle) {
    std::thread::spawn(move || {
        loop {
            let live = live::held().is_some();
            let failed = FAILED.lock().unwrap().is_some();
            if live != ON.load(Ordering::Relaxed) || (live && failed) {
                set(&app, live);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

fn set(app: &AppHandle, live: bool) {
    let keys = app.global_shortcut();
    let _ = keys.unregister_all();
    ON.store(false, Ordering::Relaxed);
    let mut failed = FAILED.lock().unwrap();
    *failed = None;
    if !live {
        return;
    }
    let registered = wanted().and_then(|want| {
        for (m, text, key) in want {
            keys.on_shortcut(key, move |_, _, e| {
                if e.state() == ShortcutState::Pressed {
                    // Off the main thread: mark may wait on OBS.
                    std::thread::spawn(move || {
                        if let Err(e) = mark(m) {
                            eprintln!("the {m} minute key: {e}");
                        }
                    });
                }
            })
            .map_err(|e| format!("can't register {text}: {e}"))?;
        }
        Ok(())
    });
    match registered {
        Ok(()) => ON.store(true, Ordering::Relaxed),
        Err(e) => {
            let _ = keys.unregister_all();
            *failed = Some(e);
        }
    }
}

/// For the stream page: the keys, whether they're registered, why not, and
/// `[live] folder` for a new stream.
#[tauri::command]
pub fn live_settings() -> Value {
    let folder = store::read_config().ok().and_then(|c| {
        c.rest
            .get("live")
            .and_then(|l| l.get("folder"))
            .and_then(|f| f.as_str().map(str::to_string))
    });
    let mut v = json!({
        "on": ON.load(Ordering::Relaxed),
        "folder": folder,
        "error": *FAILED.lock().unwrap(),
    });
    match wanted() {
        Ok(want) => {
            let keys: Map<String, Value> = want
                .into_iter()
                .map(|(m, text, _)| (m.to_string(), text.into()))
                .collect();
            v["keys"] = keys.into();
        }
        Err(e) => v["error"] = e.into(),
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_and_shift_alone_are_refused() {
        assert!(parse("Control+Alt+1").is_ok());
        assert!(parse("Command+Shift+3").is_ok());
        assert!(parse("Alt+Shift+5").is_err());
        assert!(parse("Alt+1").is_err());
        assert!(parse("1").is_err());
        assert!(parse("Control+Nope").is_err());
    }

    #[test]
    fn a_key_marks_via_the_window() {
        let home = std::env::temp_dir().join(format!("studio-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        // SAFETY: the only test in this binary that reads the environment.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", &home);
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", home.join("no-obs.json"));
        }
        let dir = home.join("stream");
        let d = dir.to_str().unwrap();
        let args = json!({"dir": d, "title": "S", "workflow": "live"});
        ops::dispatch("project_new", &args, Via::Cli).unwrap();
        ops::dispatch("stream_start", &json!({"project": d}), Via::Cli).unwrap();
        let got = mark(3).unwrap();
        assert_eq!(got["marker"]["via"], "window");
        assert_eq!(got["marker"]["minutes"], 3);
        let text = std::fs::read_to_string(dir.join("project.toml")).unwrap();
        assert!(text.contains("via = \"window\""), "{text}");
        let _ = std::fs::remove_dir_all(&home);
    }
}

//! The global keys that mark the last 1, 3 or 5 minutes, tick the current
//! section (`next`), hide or show the plan card (`card`) and open or close
//! a poll (`poll`), ported from `app/src/keys.rs` to `global-hotkey`.
//! Registered while a stream is live and dropped when it ends, so they work
//! with OBS or a game in front. A mark key calls `mark`, `next` calls
//! `plan_tick` and `poll` calls `poll_start` or `poll_end`, as the Stream
//! page's buttons do, all recorded as coming from the window.
//!
//! Two faults of the old keys are fixed here. A press that fails is a toast
//! and a line on the Stream page, not only a line on stderr. And the keys
//! register only when `stream_status` finds the project the live file
//! names, so a stale live file registers none.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use eframe::egui::Context;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde_json::{Value, json};
use studio_core::live;

use super::backend::{self, page};
use super::settings::{self, KEYS};
use super::{card, stream};

/// How often a registration macOS refused is tried again while live.
const RETRY: Duration = Duration::from_secs(2);

/// What registers the keys: [`register`] in the window. It's given the
/// whole set each time, and an empty one drops them.
pub type Register = fn(&[HotKey]) -> Result<(), String>;

#[derive(Default)]
pub struct State {
    /// The keys registered, as their name in `[live] keys` (`1`, `3`, `5`,
    /// `next`, `card`, `poll`) and the text from `config.toml`.
    pub on: Vec<(&'static str, String)>,
    /// Why the keys are off, when a stream is live or the live file is
    /// stale. None while they're on or no stream is live.
    pub off: Option<String>,
    /// Why the last press didn't mark. A good press clears it.
    pub failed: Option<String>,
    /// The hotkey ids registered, with their names.
    ids: Vec<(u32, &'static str)>,
    /// What was last asked for, so it registers once per change.
    wanted: Option<Result<Vec<(&'static str, String)>, String>>,
    tried: Option<Instant>,
}

/// The keys wanted now: the live stream's, or why there are none.
/// `stream` is the stream poll's verdict (see [`stream::State::keys`]) and
/// `live` the last `live_settings` reply.
fn wanted(stream: Result<(), String>, live: &Value) -> Result<Vec<(&'static str, String)>, String> {
    stream?;
    if let Some(e) = live["error"].as_str() {
        return Err(e.into());
    }
    // A key core left off (`keys_off`) has no text, and isn't registered.
    KEYS.iter()
        .filter(|(m, _)| live["keys"][m].as_str().is_some_and(|t| !t.is_empty()))
        .map(|(m, _)| {
            let text = live["keys"][m].as_str().unwrap_or_default();
            live::key(text).map_err(|e| format!("[live] keys \"{m}\" = {text:?}: {e}"))?;
            Ok((*m, text.to_string()))
        })
        .collect()
}

/// Keeps the keys in step with the stream poll and `[live] keys`, and
/// takes the presses' replies. Called every frame.
pub fn sync(ctx: &Context, register: Register) {
    let verdict = stream::with(ctx, |s, _| s.keys());
    // Nothing to register until `live_settings` has answered.
    let Some(live) = settings::with(ctx, |s, _| s.live.is_object().then(|| s.live.clone())) else {
        return;
    };
    let quiet = verdict.as_ref().err() == Some(&None);
    let want = wanted(verdict.map_err(|e| e.unwrap_or_default()), &live);
    let held = page::<State>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page { backend, state } = &mut *held;
    for r in backend.replies() {
        state.failed = r
            .result
            .err()
            .map(|e| format!("The {} minute key didn't mark: {e}", r.to));
    }
    let retry =
        state.off.is_some() && want.is_ok() && state.tried.is_none_or(|t| t.elapsed() >= RETRY);
    if state.wanted.as_ref() == Some(&want) && !retry {
        return;
    }
    state.wanted = Some(want.clone());
    state.tried = Some(Instant::now());
    state.on.clear();
    state.ids.clear();
    let set = want.and_then(|want| {
        let keys: Vec<HotKey> = want.iter().map(|(_, t)| live::key(t).unwrap()).collect();
        register(&keys)?;
        state.ids = keys
            .iter()
            .zip(&want)
            .map(|(k, (m, _))| (k.id(), *m))
            .collect();
        Ok(want)
    });
    match set {
        Ok(want) => {
            state.on = want;
            state.off = None;
        }
        Err(e) => {
            let _ = register(&[]);
            state.off = (!quiet).then_some(e);
        }
    }
    if retry || state.off.is_some() {
        ctx.request_repaint_after(RETRY);
    }
}

/// The keys' state for the Stream page.
pub fn with<R>(ctx: &Context, f: impl FnOnce(&State) -> R) -> R {
    f(&page::<State>(ctx).lock().unwrap().state)
}

/// What a mark key's press does: `mark` off the UI thread, since it may
/// wait on OBS. A refusal is a toast and stays on the Stream page.
pub fn press(ctx: &Context, minutes: u64) {
    let to = match minutes {
        1 => "1",
        3 => "3",
        _ => "5",
    };
    let held = page::<State>(ctx);
    let held = held.lock().unwrap();
    held.backend
        .quiet("mark", json!({ "minutes": minutes }), to);
}

thread_local! {
    /// The manager and the keys it holds. macOS wants it on the main thread.
    static MANAGER: RefCell<Option<(GlobalHotKeyManager, Vec<HotKey>)>> = const { RefCell::new(None) };
}

/// What a registered key's press does, by its name in `[live] keys`.
pub fn pressed(ctx: &Context, name: &str) {
    match name {
        "next" => stream::tick(ctx),
        "card" => card::toggle(ctx),
        "poll" => stream::poll_key(ctx),
        m => press(ctx, m.parse().unwrap_or(5)),
    }
}

/// Registers `keys` with macOS in place of the ones before. Main thread.
pub fn register(keys: &[HotKey]) -> Result<(), String> {
    MANAGER.with_borrow_mut(|m| {
        if m.is_none() {
            let manager = GlobalHotKeyManager::new().map_err(|e| format!("no global keys: {e}"))?;
            *m = Some((manager, Vec::new()));
        }
        let (manager, held) = m.as_mut().unwrap();
        let _ = manager.unregister_all(held);
        held.clear();
        if let Err(e) = manager.register_all(keys) {
            let _ = manager.unregister_all(keys);
            return Err(format!("macOS refused the clip keys: {e}"));
        }
        *held = keys.to_vec();
        Ok(())
    })
}

/// Sends each press of a registered key to [`press`]. Called once, when the
/// window opens. The handler runs even while the window is behind OBS.
pub fn listen(ctx: &Context) {
    let ctx = ctx.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state != HotKeyState::Pressed {
            return;
        }
        let name = with(&ctx, |s| {
            s.ids.iter().find(|(id, _)| *id == e.id).map(|k| k.1)
        });
        if let Some(name) = name {
            pressed(&ctx, name);
            ctx.request_repaint();
        }
    }));
}

/// A stand-in for [`register`] in tests: every key set registers.
pub fn pretend(_: &[HotKey]) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Value {
        json!({"keys": {"1": "Control+Alt+1", "3": "Control+Alt+3", "5": "Control+Alt+5",
            "next": "Control+Alt+Right", "card": "Control+Alt+0", "poll": "Control+Alt+P"}, "error": null})
    }

    #[test]
    fn keys_only_while_the_stream_is_found() {
        let on = wanted(Ok(()), &keys()).unwrap();
        assert_eq!(
            on.iter().map(|k| k.0).collect::<Vec<_>>(),
            ["1", "3", "5", "next", "card", "poll"]
        );
        let why = "live names /gone, which has no project.toml".to_string();
        assert_eq!(wanted(Err(why.clone()), &keys()), Err(why));
        let refused = json!({"keys": {"1": "Alt+1"}, "error": "[live] keys \"1\": no"});
        assert!(wanted(Ok(()), &refused).is_err());
    }

    /// A key core left off isn't registered; the others are.
    #[test]
    fn a_key_left_off_isnt_registered() {
        let mut live = keys();
        live["keys"]["poll"] = json!("");
        live["keys"]["1"] = json!("Control+Alt+P");
        let on = wanted(Ok(()), &live).unwrap();
        assert_eq!(
            on.iter().map(|k| k.0).collect::<Vec<_>>(),
            ["1", "3", "5", "next", "card"]
        );
    }
}

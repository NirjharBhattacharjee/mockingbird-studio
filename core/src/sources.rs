//! What Studio's encoder can capture, and whether macOS lets it
//! (docs/ENCODER.md, Capture). `sources` lists the displays, the apps that
//! have windows on screen, the cameras and the microphones, and chooses
//! among them in config.toml's `[sources]`. An app's name is all a window
//! gives: its title can hold private text, and an agent can call this.
//!
//! macOS answers "may this app capture?" for the app responsible for the
//! process asking, and a process started from a terminal is the terminal's.
//! So the permissions are asked by a new instance of Studio's bundle,
//! started through LaunchServices, as the encoder is (E-S8). No prompt
//! appears, except from `permission_ask`, which the user starts with a
//! button: macOS asks for the camera or the microphone only when an app
//! asks it to.

use std::path::Path;
use std::process::Stdio;

use objc2::rc::Retained;
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureDevice, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo,
};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayPixelsHigh, CGDisplayPixelsWide, CGGetActiveDisplayList,
    CGPreflightScreenCaptureAccess, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use serde_json::{Value, json};

use crate::encoder;
use crate::ops::Args;
use crate::project::{Result, Via};
use crate::store::{self, Config};

/// The screen the encoder captures when `[sources]` names none: the main
/// display, which macOS lists first.
pub const MAIN_DISPLAY: &str = "display:1";

/// What this Mac has. `windows` is (app, title) as macOS gives it; only
/// the app leaves this module.
#[derive(Default)]
struct Found {
    displays: Vec<(usize, usize)>,
    windows: Vec<(String, String)>,
    cameras: Vec<String>,
    mics: Vec<String>,
}

/// Debug builds take `MOCKINGBIRD_STUDIO_SOURCES`, a JSON object with
/// `displays` ([[width, height]]), `windows` ([[app, title]]), `cameras`
/// and `mics`, in place of this Mac's.
fn found() -> Found {
    let fake = std::env::var("MOCKINGBIRD_STUDIO_SOURCES")
        .ok()
        .filter(|f| cfg!(debug_assertions) && !f.is_empty());
    match fake {
        Some(f) => {
            let v: Value = serde_json::from_str(&f).unwrap_or_default();
            let pairs = |k: &str| -> Vec<Value> { v[k].as_array().cloned().unwrap_or_default() };
            let names = |k: &str| -> Vec<String> {
                pairs(k)
                    .iter()
                    .filter_map(|n| n.as_str().map(String::from))
                    .collect()
            };
            Found {
                displays: pairs("displays")
                    .iter()
                    .map(|d| {
                        (
                            d[0].as_u64().unwrap_or(0) as usize,
                            d[1].as_u64().unwrap_or(0) as usize,
                        )
                    })
                    .collect(),
                windows: pairs("windows")
                    .iter()
                    .map(|w| {
                        (
                            w[0].as_str().unwrap_or("").into(),
                            w[1].as_str().unwrap_or("").into(),
                        )
                    })
                    .collect(),
                cameras: names("cameras"),
                mics: names("mics"),
            }
        }
        None => Found {
            displays: displays(),
            windows: windows(),
            cameras: devices(unsafe { AVMediaTypeVideo }),
            mics: devices(unsafe { AVMediaTypeAudio }),
        },
    }
}

/// The active displays, the main display first: `display:<n>` is the
/// n-th, from 1.
pub fn display_ids() -> Vec<CGDirectDisplayID> {
    let mut ids: [CGDirectDisplayID; 16] = [0; 16];
    let mut count = 0u32;
    // SAFETY: room for 16 ids, and `count` says how many were written.
    unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) };
    ids[..count as usize].to_vec()
}

/// The active displays' sizes in pixels.
fn displays() -> Vec<(usize, usize)> {
    display_ids()
        .into_iter()
        .map(|d| (CGDisplayPixelsWide(d), CGDisplayPixelsHigh(d)))
        .collect()
}

/// The apps with an ordinary window on screen, and those windows' titles
/// as macOS gives them (none without Screen Recording). This process's
/// windows and every mockingbird-studio's are left out: the capture never
/// shows them.
fn windows() -> Vec<(String, String)> {
    let Some(list) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    ) else {
        return vec![];
    };
    // SAFETY: a CFArray of CFDictionary is toll-free bridged to NSArray of
    // NSDictionary, and `list` outlives the borrow.
    let list: &NSArray<NSDictionary<NSString, objc2::runtime::AnyObject>> =
        unsafe { &*(&*list as *const _ as *const _) };
    let key = NSString::from_str;
    let own = std::process::id() as i64;
    let mut out = vec![];
    for w in list.iter() {
        let get = |k: &str| w.objectForKey(&key(k));
        let number = |k| {
            get(k)
                .and_then(|v| v.downcast::<NSNumber>().ok())
                .map(|n| n.as_i64())
        };
        let text = |k| {
            get(k)
                .and_then(|v| v.downcast::<NSString>().ok())
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        let app = text("kCGWindowOwnerName");
        if number("kCGWindowLayer") != Some(0)
            || number("kCGWindowOwnerPID") == Some(own)
            || app.is_empty()
            || is_ours(&app)
        {
            continue;
        }
        out.push((app, text("kCGWindowName")));
    }
    out
}

/// Whether an app's name is a mockingbird-studio's: the bundle's or the
/// bare binary's.
pub fn is_ours(app: &str) -> bool {
    app == "mockingbird-studio" || app == "mockingbird studio"
}

fn devices(kind: Option<&'static AVMediaType>) -> Vec<String> {
    let Some(kind) = kind else { return vec![] };
    // The discovery session needs a device type per kind; this lists all.
    #[allow(deprecated)]
    let list: Retained<NSArray<AVCaptureDevice>> =
        unsafe { AVCaptureDevice::devicesWithMediaType(kind) };
    list.iter()
        .map(|d| unsafe { d.localizedName() }.to_string())
        .collect()
}

impl Found {
    fn display_ids(&self) -> Vec<String> {
        (1..=self.displays.len())
            .map(|i| format!("display:{i}"))
            .collect()
    }

    /// Each app once, sorted. Never a title.
    fn apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = self.windows.iter().map(|(a, _)| a.clone()).collect();
        apps.sort();
        apps.dedup();
        apps
    }

    fn has_screen(&self, s: &str) -> bool {
        match s.split_once(':') {
            Some(("display", _)) => self.display_ids().iter().any(|d| d == s),
            Some(("window", app)) => self.apps().iter().any(|a| a == app),
            _ => false,
        }
    }

    fn screens(&self) -> Vec<String> {
        let mut all = self.display_ids();
        all.extend(self.apps().iter().map(|a| format!("window:{a}")));
        all
    }
}

/// What `[sources]` chooses.
pub struct Chosen {
    pub screen: String,
    pub camera: Option<String>,
    pub mic: Option<String>,
    pub system_sound: bool,
}

pub fn chosen(c: &Config) -> Chosen {
    let s = c.rest.get("sources");
    let text = |k| {
        s.and_then(|s| s.get(k))
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(String::from)
    };
    Chosen {
        screen: text("screen").unwrap_or(MAIN_DISPLAY.into()),
        camera: text("camera"),
        mic: text("mic"),
        system_sound: s
            .and_then(|s| s.get("system_sound"))
            .and_then(|v| v.as_bool())
            == Some(true),
    }
}

/// A screen choice in words: "Display 1", "Safari's window".
pub fn screen_name(s: &str) -> String {
    match s.split_once(':') {
        Some(("display", n)) => format!("Display {n}"),
        Some(("window", app)) => format!("{app}'s window"),
        _ => s.to_string(),
    }
}

/// `sources`: lists what can be captured and what's chosen, after
/// choosing the ones given. An empty camera or mic chooses none.
pub(crate) fn sources(a: &Args, _: Via) -> Result<Value> {
    let f = found();
    let one_of = |what: &str, v: &str, list: &[String]| -> Result<()> {
        if list.iter().any(|x| x == v) {
            Ok(())
        } else if list.is_empty() {
            Err(format!("no {what} {v:?}: this Mac has none"))
        } else {
            Err(format!("no {what} {v:?}; there's {}", list.join(", ")))
        }
    };
    let screen = a.opt("screen");
    if let Some(s) = &screen
        && !f.has_screen(s)
    {
        one_of("screen", s, &f.screens())?;
    }
    for (k, list) in [("camera", &f.cameras), ("mic", &f.mics)] {
        if let Some(v) = a.opt(k).filter(|v| !v.is_empty()) {
            one_of(k, &v, list)?;
        }
    }
    let system = match a.opt("system_sound").as_deref() {
        None => None,
        Some("yes") => Some(true),
        Some("no") => Some(false),
        Some(o) => return Err(format!("system_sound should be yes or no, not {o:?}")),
    };
    let changes =
        screen.is_some() || a.opt("camera").is_some() || a.opt("mic").is_some() || system.is_some();
    if changes {
        store::update_config(|c| {
            let table = c
                .rest
                .entry("sources")
                .or_insert(toml::Value::Table(Default::default()));
            let t = table
                .as_table_mut()
                .ok_or("[sources] in config.toml isn't a table")?;
            if let Some(s) = screen {
                t.insert("screen".into(), s.into());
            }
            for k in ["camera", "mic"] {
                match a.opt(k).as_deref() {
                    Some("") => drop(t.remove(k)),
                    Some(v) => drop(t.insert(k.into(), v.into())),
                    None => {}
                }
            }
            if let Some(s) = system {
                t.insert("system_sound".into(), s.into());
            }
            Ok(())
        })?;
    }
    let ch = chosen(&store::read_config()?);
    let displays: Vec<Value> = f
        .displays
        .iter()
        .zip(f.display_ids())
        .map(|(&(w, h), id)| json!({ "id": id, "name": screen_name(&id), "width": w, "height": h }))
        .collect();
    Ok(json!({
        "displays": displays,
        "apps": f.apps(),
        "cameras": f.cameras,
        "mics": f.mics,
        "chosen": {
            "screen": ch.screen,
            "camera": ch.camera,
            "mic": ch.mic,
            "system_sound": ch.system_sound,
        },
    }))
}

/// This process's permissions, as macOS answers for the app responsible
/// for it: `allowed`, `not_asked` or `refused`. macOS answers only yes or
/// no for the screen, so a screen not allowed is `refused` whether or not
/// it was asked.
pub fn here() -> Value {
    let av = |t: Option<&'static AVMediaType>| match t
        .map(|t| unsafe { AVCaptureDevice::authorizationStatusForMediaType(t) })
    {
        Some(AVAuthorizationStatus::Authorized) => "allowed",
        Some(AVAuthorizationStatus::NotDetermined) => "not_asked",
        _ => "refused",
    };
    json!({
        "screen": if CGPreflightScreenCaptureAccess() { "allowed" } else { "refused" },
        "camera": av(unsafe { AVMediaTypeVideo }),
        "mic": av(unsafe { AVMediaTypeAudio }),
    })
}

/// `mockingbird-studio permissions`: prints [`here`]. Started through
/// LaunchServices by [`permissions`], so the answer is Studio's.
pub fn print_permissions() -> std::process::ExitCode {
    println!("{}", here());
    std::process::ExitCode::SUCCESS
}

/// `mockingbird-studio ask <camera|mic>`: asks macOS to let Studio use
/// it, waits for the user's answer, then prints [`here`]. Started through
/// LaunchServices by [`permission_ask`], so the prompt names Studio.
pub fn print_ask(what: &str) -> std::process::ExitCode {
    let kind = match what {
        "camera" => unsafe { AVMediaTypeVideo },
        "mic" => unsafe { AVMediaTypeAudio },
        _ => None,
    };
    let Some(kind) = kind else {
        eprintln!("ask takes camera or mic, not {what:?}");
        return std::process::ExitCode::FAILURE;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let done = block2::RcBlock::new(move |_: objc2::runtime::Bool| {
        let _ = tx.send(());
    });
    // SAFETY: a media type macOS gave, and a block it may call on any thread.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(kind, &done) };
    let _ = rx.recv();
    print_permissions()
}

/// `permission_ask`: has macOS ask the user to let Studio use the camera
/// or the microphone, and answers the permissions after. macOS asks once:
/// after that it's changed in System Settings. Debug builds with
/// `MOCKINGBIRD_STUDIO_PERMISSIONS` answer the faked ones and ask nothing.
pub(crate) fn permission_ask(a: &Args, _: Via) -> Result<Value> {
    let what = a.text("what");
    if !matches!(what.as_str(), "camera" | "mic") {
        return Err(format!("what should be camera or mic, not {what:?}"));
    }
    ask_studio(&["ask", &what])
}

/// Studio's permissions, asked by a new instance of its bundle. Debug
/// builds take `MOCKINGBIRD_STUDIO_PERMISSIONS`, such as
/// `screen=allowed,camera=not_asked,mic=refused`, in place of macOS's.
fn permissions() -> Result<Value> {
    ask_studio(&["permissions"])
}

/// A new instance of Studio's bundle run with `args`, and the permissions
/// it printed.
fn ask_studio(args: &[&str]) -> Result<Value> {
    let fake = std::env::var("MOCKINGBIRD_STUDIO_PERMISSIONS")
        .ok()
        .filter(|_| cfg!(debug_assertions));
    if let Some(f) = fake {
        let mut v = json!({});
        for (k, state) in f.split(',').filter_map(|p| p.split_once('=')) {
            v[k.trim()] = json!(state.trim());
        }
        return Ok(v);
    }
    let out = answer_path();
    std::fs::create_dir_all(encoder::dir())
        .map_err(|e| format!("can't make {}: {e}", encoder::dir().display()))?;
    let ran = encoder::studio_app(args, &out, Path::new("/dev/null"))?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    let read = std::fs::read_to_string(&out);
    let _ = std::fs::remove_file(&out);
    let why = match ran {
        Err(e) => format!("can't run open: {e}"),
        Ok(o) if !o.status.success() => String::from_utf8_lossy(&o.stderr).trim().to_string(),
        Ok(_) => match read
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(t.trim()).ok())
        {
            Some(v) if v.is_object() => return Ok(v),
            _ => "it gave no answer".into(),
        },
    };
    Err(format!(
        "can't ask macOS what Studio may capture ({why}). Studio has to be an app for that: run scripts/bundle.sh, then start Studio from the app it makes."
    ))
}

/// A file for one answer to [`permissions`], never another call's: the
/// MCP server and the window may ask at once.
fn answer_path() -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    encoder::dir().join(format!("permissions-{}-{n}.json", std::process::id()))
}

const WHERE: &str = "System Settings, Privacy & Security";

/// For `go_live_check` with Studio's encoder: the permissions, and the
/// problems and warnings from them and from the sources chosen. Without
/// screen permission nothing can go out, so that's a problem; without the
/// camera or the microphone the stream goes on without it, a warning.
/// Debug builds on the test source need neither, unless the permissions
/// are faked.
pub(crate) fn check(c: &Config, problems: &mut Vec<String>, warnings: &mut Vec<String>) -> Value {
    let faked =
        cfg!(debug_assertions) && std::env::var_os("MOCKINGBIRD_STUDIO_PERMISSIONS").is_some();
    if encoder::capture() != "display" && !faked {
        return Value::Null;
    }
    let p = match permissions() {
        Ok(p) => p,
        Err(e) => {
            problems.push(e);
            return Value::Null;
        }
    };
    let state = |k: &str| p[k].as_str().unwrap_or("refused").to_string();
    if state("screen") != "allowed" {
        problems.push(format!(
            "Studio isn't allowed to record the screen. Turn on mockingbird-studio in {WHERE}, Screen & System Audio Recording (add it with + if it isn't listed), then start again."
        ));
    }
    for (k, what, pane) in [
        ("camera", "camera", "Camera"),
        ("mic", "microphone", "Microphone"),
    ] {
        match state(k).as_str() {
            "allowed" => {}
            "not_asked" => warnings.push(format!(
                "macOS hasn't been asked to let Studio use the {what} yet, so the stream goes out without it."
            )),
            _ => warnings.push(format!(
                "Studio isn't allowed to use the {what}, so the stream goes out without it. Turn it on in {WHERE}, {pane}."
            )),
        }
    }
    let f = found();
    let ch = chosen(c);
    if !f.has_screen(&ch.screen) {
        problems.push(format!(
            "{} is chosen in sources but isn't on screen now; choose another with sources.",
            screen_name(&ch.screen)
        ));
    }
    for (what, name, list) in [
        ("camera", &ch.camera, &f.cameras),
        ("microphone", &ch.mic, &f.mics),
    ] {
        if let Some(n) = name.as_ref().filter(|n| !list.contains(n)) {
            warnings.push(format!(
                "The {what} {n:?} chosen in sources isn't connected, so the stream goes out without it."
            ));
        }
    }
    p
}

/// The `.app` the running binary sits in, if it's in one.
pub fn bundle() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_are_displays_then_apps_once_each() {
        let f = Found {
            displays: vec![(3024, 1964), (1920, 1080)],
            windows: vec![
                ("Safari".into(), "bank".into()),
                ("Ghostty".into(), "".into()),
                ("Safari".into(), "mail".into()),
            ],
            ..Found::default()
        };
        assert_eq!(
            f.screens(),
            ["display:1", "display:2", "window:Ghostty", "window:Safari"]
        );
        assert!(f.has_screen("display:2") && !f.has_screen("display:3"));
        assert!(f.has_screen("window:Safari") && !f.has_screen("window:Mail"));
        assert!(!f.has_screen("Safari"));
        assert_eq!(screen_name("window:Safari"), "Safari's window");
    }

    /// Two answers asked for at once never share a file.
    #[test]
    fn concurrent_permission_checks_answer_in_files_of_their_own() {
        let ask = || std::thread::spawn(|| (0..100).map(|_| answer_path()).collect::<Vec<_>>());
        let (a, b) = (ask(), ask());
        let mut all = a.join().unwrap();
        all.extend(b.join().unwrap());
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }
}

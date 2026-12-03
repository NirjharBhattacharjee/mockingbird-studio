//! Where a stream goes: `[[platform]]` and `[[layout]]` in config.toml, the
//! two built-in layouts, the stream keys in the Keychain, and the go-live
//! check. A key is never returned, written to a file or put in an error.
//! Over MCP, the operations that change a platform or its key are refused.

use std::ffi::CString;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::keychain::{self, STREAM_KEYS};
use crate::ops::Args;
use crate::project::{Result, Via};
use crate::store::{self, Config};

/// Sound, per output, in kbps.
const SOUND_KBPS: u64 = 128;
/// The upload share over which the check warns.
const LINE_SHARE: f64 = 0.75;
/// Free disk under which the check warns: about three hours of 6 Mbps.
// ponytail: a fixed floor; work it out from the layouts and a planned length if it misleads.
const LOW_DISK: u64 = 10_000_000_000;

/// A `[[platform]]` in config.toml. The key is in the Keychain, not here.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Platform {
    pub name: String,
    pub url: String,
    #[serde(default = "horizontal")]
    pub layout: String,
    #[serde(default = "yes")]
    pub on: bool,
    /// Whose chat API to read. Left out: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// When the key was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_set: Option<String>,
}

fn horizontal() -> String {
    "horizontal".into()
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Source {
    pub kind: String,
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    /// Fitted whole into its rectangle; otherwise it fills it and is cropped.
    #[serde(default)]
    pub fit: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Layout {
    pub name: String,
    pub width: u64,
    pub height: u64,
    pub fps: f64,
    pub kbps: u64,
    pub source: Vec<Source>,
}

/// A `[[layout]]`: a field left out keeps the built-in's.
#[derive(Deserialize)]
struct LayoutEntry {
    name: String,
    width: Option<u64>,
    height: Option<u64>,
    fps: Option<f64>,
    kbps: Option<u64>,
    source: Option<Vec<Source>>,
}

fn src(kind: &str, x: i64, y: i64, w: i64, h: i64) -> Source {
    Source {
        kind: kind.into(),
        x,
        y,
        w,
        h,
        fit: false,
    }
}

fn builtins() -> Vec<Layout> {
    vec![
        Layout {
            name: "horizontal".into(),
            width: 1920,
            height: 1080,
            fps: 30.0,
            kbps: 6000,
            source: vec![
                src("screen", 0, 0, 1920, 1080),
                src("camera", 1504, 832, 384, 216),
                src("chat", 32, 760, 640, 288),
                src("poll", 1240, 32, 648, 240),
            ],
        },
        Layout {
            name: "vertical".into(),
            width: 1080,
            height: 1920,
            fps: 30.0,
            kbps: 4500,
            source: vec![
                Source {
                    fit: true,
                    ..src("screen", 0, 0, 1080, 608)
                },
                src("camera", 0, 608, 1080, 1312),
                src("poll", 32, 640, 1016, 300),
                src("chat", 32, 1440, 1016, 400),
            ],
        },
    ]
}

/// The longest side a layout may have.
const MAX_SIDE: u64 = 4096;

/// The built-in layouts, changed or added to by `[[layout]]`.
pub fn layouts_of(c: &Config) -> Result<Vec<Layout>> {
    let mut all = builtins();
    let entries: Vec<LayoutEntry> = match c.rest.get("layout") {
        Some(v) => v
            .clone()
            .try_into()
            .map_err(|e| format!("[[layout]] in config.toml isn't valid: {e}"))?,
        None => vec![],
    };
    for e in entries {
        let i = match all.iter().position(|l| l.name == e.name) {
            Some(i) => i,
            None => {
                let (Some(width), Some(height), Some(kbps)) = (e.width, e.height, e.kbps) else {
                    return Err(format!(
                        "[[layout]] {:?} is new, so it needs width, height and kbps",
                        e.name
                    ));
                };
                all.push(Layout {
                    name: e.name.clone(),
                    width,
                    height,
                    fps: 30.0,
                    kbps,
                    source: vec![],
                });
                all.len() - 1
            }
        };
        let l = &mut all[i];
        // It names the preview's file.
        if l.name.is_empty()
            || !l
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!(
                "[[layout]] {:?}: a name is letters, digits, - and _",
                l.name
            ));
        }
        l.width = e.width.unwrap_or(l.width);
        l.height = e.height.unwrap_or(l.height);
        l.fps = e.fps.unwrap_or(l.fps);
        l.kbps = e.kbps.unwrap_or(l.kbps);
        if let Some(s) = e.source {
            l.source = s;
        }
        if l.width == 0 || l.height == 0 || l.kbps == 0 || l.fps <= 0.0 {
            return Err(format!(
                "[[layout]] {:?}: width, height, fps and kbps are more than 0",
                l.name
            ));
        }
        // The encoder takes even sizes only, and no more than it can encode.
        if l.width % 2 != 0 || l.height % 2 != 0 || l.width > MAX_SIDE || l.height > MAX_SIDE {
            return Err(format!(
                "[[layout]] {:?}: width and height are even and at most {MAX_SIDE}",
                l.name
            ));
        }
        for s in &l.source {
            if !["screen", "camera", "chat", "poll"].contains(&s.kind.as_str()) {
                return Err(format!(
                    "[[layout]] {:?}: no source kind {:?}; there's screen, camera, chat, poll",
                    l.name, s.kind
                ));
            }
            if s.w <= 0
                || s.h <= 0
                || s.x < 0
                || s.y < 0
                || s.x + s.w > l.width as i64
                || s.y + s.h > l.height as i64
            {
                return Err(format!(
                    "[[layout]] {:?}: the {} at {},{} sized {}x{} isn't inside the {}x{} canvas",
                    l.name, s.kind, s.x, s.y, s.w, s.h, l.width, l.height
                ));
            }
        }
    }
    Ok(all)
}

/// The layout Studio records.
pub const RECORDED: &str = "horizontal";

/// The layouts to encode: the recorded one first, then each one a platform
/// that's on names. Platforms that share a layout share its encode. A
/// layout that doesn't exist is left out; `go_live_check` says so.
pub fn in_use(c: &Config) -> Result<Vec<Layout>> {
    let mut all = layouts_of(c)?;
    let mut names = vec![RECORDED.to_string()];
    for p in platforms_of(c)?.into_iter().filter(|p| p.on) {
        if !names.contains(&p.layout) {
            names.push(p.layout);
        }
    }
    all.retain(|l| names.contains(&l.name));
    all.sort_by_key(|l| names.iter().position(|n| n == &l.name));
    Ok(all)
}

pub fn platforms_of(c: &Config) -> Result<Vec<Platform>> {
    match c.rest.get("platform") {
        Some(v) => v
            .clone()
            .try_into()
            .map_err(|e| format!("[[platform]] in config.toml isn't valid: {e}")),
        None => Ok(vec![]),
    }
}

fn put_platforms(c: &mut Config, list: &[Platform]) -> Result<()> {
    if list.is_empty() {
        c.rest.remove("platform");
    } else {
        let v = toml::Value::try_from(list).map_err(|e| e.to_string())?;
        c.rest.insert("platform".into(), v);
    }
    Ok(())
}

fn not_over_mcp(via: Via, op: &str) -> Result<()> {
    if via == Via::Mcp {
        Err(format!(
            "{op} is refused over MCP: change platforms and keys in the window or the CLI"
        ))
    } else {
        Ok(())
    }
}

/// `rtmps://` and a host. A debug build also takes `rtmp://127.0.0.1`, for
/// a test server.
fn check_url(url: &str) -> Result<()> {
    let host = |rest: &str| !rest.is_empty() && !rest.starts_with('/');
    let local = url
        .strip_prefix("rtmp://127.0.0.1")
        .is_some_and(|r| r.is_empty() || r.starts_with(':') || r.starts_with('/'));
    match url.strip_prefix("rtmps://") {
        Some(rest) if host(rest) => Ok(()),
        _ if cfg!(debug_assertions) && local => Ok(()),
        // What was typed isn't said: it can be a stream key.
        _ => Err("url should start with rtmps:// and a host".into()),
    }
}

/// The platform's stream key, for the encoder's output only: never into
/// a reply, a file or a log.
pub fn stream_key(name: &str) -> Result<Option<String>> {
    Ok(keychain::load(STREAM_KEYS, name)?.map(|k| String::from_utf8_lossy(&k).trim().to_string()))
}

pub(crate) fn has_key(name: &str) -> Result<bool> {
    Ok(keychain::load(STREAM_KEYS, name)?.is_some())
}

fn listing(p: &Platform) -> Result<Value> {
    Ok(json!({
        "name": p.name,
        "url": p.url,
        "layout": p.layout,
        "on": p.on,
        "chat": p.chat,
        "key": has_key(&p.name)?,
        "key_set": p.key_set,
    }))
}

/// `platforms`: each platform, and whether it has a key. Never the key.
pub(crate) fn platforms(_: &Args, _: Via) -> Result<Value> {
    let c = store::read_config()?;
    let list = platforms_of(&c)?
        .iter()
        .map(listing)
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({ "platforms": list }))
}

/// `platform_set`: adds a platform or changes the fields given.
pub(crate) fn platform_set(a: &Args, via: Via) -> Result<Value> {
    not_over_mcp(via, "platform_set")?;
    let name = a.text("name");
    crate::youtube::check_label(&name)
        .map_err(|_| "name should be letters, digits, - or _, such as youtube")?;
    if let Some(u) = a.opt("url") {
        check_url(&u)?;
    }
    let chat = a.opt("chat");
    if let Some(c) = chat.as_deref().filter(|c| !c.is_empty() && *c != "youtube") {
        return Err(format!(
            "chat {c:?}: only youtube has a chat this app can read"
        ));
    }
    let on = match a.opt("on").as_deref() {
        None => None,
        Some("yes") => Some(true),
        Some("no") => Some(false),
        Some(o) => return Err(format!("on should be yes or no, not {o:?}")),
    };
    let p = store::update_config(|c| {
        let layouts = layouts_of(c)?;
        if let Some(l) = a.opt("layout")
            && !layouts.iter().any(|x| x.name == l)
        {
            let names: Vec<_> = layouts.iter().map(|x| x.name.as_str()).collect();
            return Err(format!("no layout {l:?}; there's {}", names.join(", ")));
        }
        let mut list = platforms_of(c)?;
        let i = match list.iter().position(|p| p.name == name) {
            Some(i) => i,
            None => {
                let url = a.opt("url").ok_or("a new platform needs url")?;
                list.push(Platform {
                    name: name.clone(),
                    url,
                    layout: horizontal(),
                    on: yes(),
                    chat: None,
                    key_set: None,
                });
                list.len() - 1
            }
        };
        let p = &mut list[i];
        if let Some(u) = a.opt("url") {
            p.url = u;
        }
        if let Some(l) = a.opt("layout") {
            p.layout = l;
        }
        if let Some(on) = on {
            p.on = on;
        }
        match chat.as_deref() {
            Some("") => p.chat = None,
            Some(c) => p.chat = Some(c.into()),
            None => {}
        }
        let p = p.clone();
        put_platforms(c, &list)?;
        Ok(p)
    })?;
    listing(&p)
}

/// `platform_remove`: takes it out of config.toml and deletes its key.
pub(crate) fn platform_remove(a: &Args, via: Via) -> Result<Value> {
    not_over_mcp(via, "platform_remove")?;
    let name = a.text("name");
    store::update_config(|c| {
        let mut list = platforms_of(c)?;
        let before = list.len();
        list.retain(|p| p.name != name);
        if list.len() == before {
            return Err(format!("no platform {name:?}"));
        }
        put_platforms(c, &list)
    })?;
    keychain::delete(STREAM_KEYS, &name)?;
    Ok(json!({ "removed": name }))
}

/// `platform_key_set`: the key goes into the Keychain. The reply says only
/// that it's there. A live stream's output that failed or is reconnecting
/// tries it at once.
pub(crate) fn platform_key_set(a: &Args, via: Via) -> Result<Value> {
    not_over_mcp(via, "platform_key_set")?;
    let name = a.text("name");
    let key = a.text("key");
    let key = key.trim();
    if key.is_empty() {
        return Err("the key is empty".into());
    }
    let p = store::update_config(|c| {
        let mut list = platforms_of(c)?;
        let p = list.iter_mut().find(|p| p.name == name).ok_or(format!(
            "no platform {name:?}; add it with platform_set first"
        ))?;
        p.key_set = Some(Timestamp::now().to_string());
        let p = p.clone();
        put_platforms(c, &list)?;
        Ok(p)
    })?;
    // After the config is written, so the Keychain isn't asked while the
    // config lock is held.
    keychain::save(STREAM_KEYS, &name, key.as_bytes())?;
    crate::encoder::key_set(&name)
        .map_err(|e| format!("the key is saved, but the encoder couldn't be told: {e}"))?;
    listing(&p)
}

/// `layouts`: the built-ins and config.toml's.
pub(crate) fn layouts(_: &Args, _: Via) -> Result<Value> {
    let c = store::read_config()?;
    Ok(json!({ "layouts": layouts_of(&c)? }))
}

/// One output's upload in kbps: the layout's video, the sound, and 5% for
/// the protocol. Each platform is its own connection, even on one layout.
fn output_kbps(l: &Layout) -> f64 {
    (l.kbps + SOUND_KBPS) as f64 * 1.05
}

/// Free bytes on the disk that holds `dir`, or its nearest folder that exists.
fn free_bytes(dir: &Path) -> Option<u64> {
    let dir = dir.ancestors().find(|d| d.exists())?;
    let c = CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a NUL-terminated path and `s` a zeroed statvfs.
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| u64::from(s.f_bavail) * s.f_frsize)
}

/// `go_live_check`: what Set up shows. `problems` stop a stream;
/// `warnings` don't. With Studio's encoder, its permissions and sources too.
pub(crate) fn go_live_check(a: &Args, _: Via) -> Result<Value> {
    check(a.opt("project"), None)
}

/// `go_live_check` for the platforms that are on, or only those in `only`.
pub(crate) fn check(project: Option<String>, only: Option<&[String]>) -> Result<Value> {
    let c = store::read_config()?;
    let layouts = layouts_of(&c)?;
    let mut problems = vec![];
    let mut warnings = vec![];
    let mut rows = vec![];
    let mut used: Vec<&str> = vec![];
    let mut kbps = 0.0;
    let picked = |p: &Platform| p.on && only.is_none_or(|o| o.contains(&p.name));
    for p in platforms_of(&c)?.iter().filter(|p| picked(p)) {
        let key = has_key(&p.name)?;
        if !key {
            warnings.push(format!(
                "{} has no stream key, so nothing would be sent to it",
                p.name
            ));
        }
        match layouts.iter().find(|l| l.name == p.layout) {
            Some(l) => {
                kbps += output_kbps(l);
                if !used.contains(&l.name.as_str()) {
                    used.push(&l.name);
                }
            }
            None => problems.push(format!("{} uses no layout {:?}", p.name, p.layout)),
        }
        rows.push(json!({ "name": p.name, "layout": p.layout, "key": key }));
    }
    if rows.is_empty() && only.is_none() {
        warnings.push("no platform is on, so the stream would only record".to_string());
    }
    let live = c.rest.get("live");
    let studio = live.and_then(|l| l.get("encoder")).and_then(|e| e.as_str()) == Some("studio");
    let permissions = if studio {
        crate::sources::check(&c, &mut problems, &mut warnings)
    } else {
        Value::Null
    };
    let line = live
        .and_then(|l| l.get("upload_mbps"))
        .and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64)));
    let mbps = kbps / 1000.0;
    let share = line.map(|l| mbps / l);
    match share {
        Some(s) if s > LINE_SHARE => warnings.push(format!(
            "the upload needs {mbps:.1} Mbps, {:.0}% of your {} Mbps line; over 75% may drop frames",
            s * 100.0,
            line.unwrap_or_default()
        )),
        None if !rows.is_empty() => {
            warnings.push("set upload_mbps in live_settings, from your own speed test".into())
        }
        _ => {}
    }
    let folder: Option<PathBuf> = match project {
        Some(p) => Some(crate::ops::project_dir(&p)?),
        None => live
            .and_then(|l| l.get("folder"))
            .and_then(|v| v.as_str())
            .filter(|f| !f.is_empty())
            .map(PathBuf::from),
    };
    let free = folder.as_deref().and_then(free_bytes);
    match (&folder, free) {
        (None, _) => warnings.push("no folder for streams yet: set one in live_settings".into()),
        (Some(f), None) => warnings.push(format!("can't read the free disk at {}", f.display())),
        (Some(f), Some(b)) if b < LOW_DISK => {
            warnings.push(format!("{:.1} GB free at {}", b as f64 / 1e9, f.display()))
        }
        _ => {}
    }
    Ok(json!({
        "platforms": rows,
        "layouts": used,
        "upload": { "mbps": mbps, "line_mbps": line, "share": share },
        "disk": { "folder": folder, "free_bytes": free },
        "permissions": permissions,
        "problems": problems,
        "warnings": warnings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_rtmps_with_a_host() {
        assert!(check_url("rtmps://a.rtmps.youtube.com/live2").is_ok());
        assert!(check_url("rtmp://a.rtmp.youtube.com/live2").is_err());
        assert!(check_url("rtmps://").is_err());
        assert!(check_url("https://example.com").is_err());
        // Tests are debug builds: a server on this Mac.
        assert!(check_url("rtmp://127.0.0.1:1935/live").is_ok());
        assert!(check_url("rtmp://127.0.0.1.evil.com/live").is_err());
    }

    #[test]
    fn a_refused_url_isnt_said_back() {
        // A key pasted into the wrong field.
        for typed in ["abcd-SECRET", "rtmp://live.example/app/abcd-SECRET"] {
            assert!(!check_url(typed).unwrap_err().contains("SECRET"));
        }
    }

    #[test]
    fn upload_adds_up_per_output() {
        let b = builtins();
        // Two on horizontal: two connections, though one encode.
        let two_on_one = 2.0 * output_kbps(&b[0]);
        assert!((two_on_one - 2.0 * 6128.0 * 1.05).abs() < 1e-6);
        let two_on_two = output_kbps(&b[0]) + output_kbps(&b[1]);
        assert!((two_on_two - (6128.0 + 4628.0) * 1.05).abs() < 1e-6);
    }

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn a_source_outside_the_canvas_is_refused() {
        let off = |x, y, w, h| {
            layouts_of(&config(&format!(
                "[[layout]]\nname = \"horizontal\"\nsource = [{{ kind = \"camera\", x = {x}, y = {y}, w = {w}, h = {h} }}]\n"
            )))
        };
        assert!(off(1504, 832, 384, 216).is_ok());
        assert!(
            off(1600, 832, 384, 216)
                .unwrap_err()
                .contains("isn't inside")
        );
        assert!(off(0, 900, 384, 216).is_err());
        assert!(off(-1, 0, 10, 10).is_err());
        assert!(off(0, 0, 0, 10).is_err());
        let kind = config(
            "[[layout]]\nname = \"vertical\"\nsource = [{ kind = \"logo\", x = 0, y = 0, w = 1, h = 1 }]\n",
        );
        assert!(layouts_of(&kind).unwrap_err().contains("no source kind"));
        let name = config("[[layout]]\nname = \"../x\"\nwidth = 1\nheight = 1\nkbps = 1\n");
        assert!(layouts_of(&name).unwrap_err().contains("a name is"));
        for (w, h) in [(1921, 1080), (1920, 1081), (8192, 1080)] {
            let odd = config(&format!(
                "[[layout]]\nname = \"horizontal\"\nwidth = {w}\nheight = {h}\n"
            ));
            assert!(
                layouts_of(&odd).unwrap_err().contains("are even"),
                "{w}x{h}"
            );
        }
    }

    #[test]
    fn platforms_on_one_layout_share_its_encode() {
        let names = |c: &Config| -> Vec<String> {
            in_use(c).unwrap().into_iter().map(|l| l.name).collect()
        };
        // Nothing on: only the recording.
        assert_eq!(names(&Config::default()), ["horizontal"]);
        let two = config(
            "[[platform]]\nname = \"youtube\"\nurl = \"rtmps://a/b\"\n\
             [[platform]]\nname = \"x\"\nurl = \"rtmps://c/d\"\nlayout = \"horizontal\"\n",
        );
        assert_eq!(names(&two), ["horizontal"]);
        let mixed = config(
            "[[platform]]\nname = \"tiktok\"\nurl = \"rtmps://a/b\"\nlayout = \"vertical\"\n\
             [[platform]]\nname = \"ig\"\nurl = \"rtmps://c/d\"\nlayout = \"vertical\"\n\
             [[platform]]\nname = \"off\"\nurl = \"rtmps://e/f\"\nlayout = \"square\"\non = false\n",
        );
        assert_eq!(names(&mixed), ["horizontal", "vertical"]);
    }
}

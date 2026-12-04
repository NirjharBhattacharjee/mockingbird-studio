//! The wiring from a brief to the makers, shared by the app's `make` and the
//! server's `run-job`: the size a layout asks for, the frame rate, the
//! mockingbird servers the checks use, and what's left of a video that
//! didn't go through.

use std::path::Path;

use crate::agent::{Agent, Cancel};
use crate::checks::{Asked, Mockingbird};
use crate::redo::{self, Makers};
use crate::story::Brief;
use crate::video::{State, Video};

/// The frame rate a hit's distance from its cut is counted in.
// ponytail: fixed at mockingbird's default; take it from the brief if a
// layout ever needs another.
pub const FPS: f64 = 30.0;

/// What a make runs with, as the app's or the server's settings give it.
pub struct Setup<'a> {
    pub agent: &'a Agent,
    /// mockingbird's program; `<program> mcp` is its MCP server.
    pub mockingbird: &'a Path,
    pub ffmpeg: &'a Path,
    /// mockingbird's plugin folder.
    pub plugin: &'a Path,
    /// The "Studio picks the look" setting, outside the video's folder.
    pub setting: &'a Path,
}

/// The pixel size a layout asks for, from the shape it starts with: 1080 on
/// the short side, so 16:9 is 1920x1080 and 9:16 is 1080x1920.
pub fn size(layout: &str) -> Result<(u32, u32), String> {
    let bad = || format!("layout {layout:?} should start with its shape, such as 16:9 or 9:16");
    let shape = layout.split([',', ' ']).next().unwrap_or_default();
    let (w, h) = shape.split_once(':').ok_or_else(bad)?;
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| (1..=100).contains(n));
    let (Some(w), Some(h)) = (side(w), side(h)) else {
        return Err(bad());
    };
    // Even, as encoders want.
    let long = |a: u32, b: u32| (1080 * a / b).div_ceil(2) * 2;
    Ok(if w >= h {
        (long(w, h), 1080)
    } else {
        (1080, long(h, w))
    })
}

/// Makes the video from `brief`, or with `notes`, makes again only what
/// they're on. False if it was cancelled.
pub fn makers(
    s: &Setup,
    brief: &str,
    video: &mut Video,
    cancel: &Cancel,
    notes: Option<&[redo::Note]>,
) -> Result<bool, String> {
    let brief: Brief = serde_json::from_str(brief).map_err(|e| format!("the brief: {e}"))?;
    let (width, height) = size(&brief.layout)?;
    let asked = Asked {
        width,
        height,
        min_s: brief.length.min_s,
        max_s: brief.length.max_s,
    };
    let mut tools = Mockingbird::start(s.mockingbird, s.ffmpeg)?;
    let mut meter = Mockingbird::start(s.mockingbird, s.ffmpeg)?;
    let mut k = Makers {
        agent: s.agent,
        tools: &mut tools,
        meter: &mut meter,
        plugin: s.plugin,
        setting: s.setting,
        asked: &asked,
        fps: FPS,
    };
    let made = match notes {
        Some(notes) => redo::notes(&mut k, video, cancel, notes),
        None => redo::whole(&mut k, video, cancel),
    }
    .map_err(|e| e.0)?;
    Ok(made.is_some())
}

/// Leaves the video cancelled or failed if `made` didn't go through, and a
/// fix (`fix`) that didn't put back as it was. `stopped` is whether a stop
/// was asked. False if it was cancelled.
pub fn settle(
    video: &mut Video,
    fix: bool,
    stopped: bool,
    made: Result<bool, String>,
) -> Result<bool, String> {
    if stopped || matches!(made, Ok(false)) {
        let _ = video.cancel();
        if fix {
            restore(video, "");
        }
        return Ok(false);
    }
    made.inspect_err(|e| {
        if !matches!(video.state(), State::Failed | State::Cancelled) {
            let _ = video.fail(e);
        }
        // A fix that didn't go through puts the video back as it was.
        if fix {
            restore(video, e);
        }
    })
}

/// Puts a fix that didn't go through back on the video before it, or logs
/// why it couldn't.
fn restore(video: &mut Video, why: &str) {
    if let Err(e) = video.restore(why) {
        let _ = video.decision("the video before the fix wasn't put back", &e.0);
    }
}

#[cfg(unix)]
static TERM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn term(_: libc::c_int) {
    TERM.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether this process got SIGTERM since [`on_term`].
#[cfg(unix)]
pub fn termed() -> bool {
    TERM.load(std::sync::atomic::Ordering::SeqCst)
}

/// A cancel that this process's SIGTERM asks: a job's stop.
#[cfg(unix)]
pub fn on_term() -> Cancel {
    let cancel = Cancel::default();
    // SAFETY: the handler only stores to an atomic.
    unsafe { libc::signal(libc::SIGTERM, term as libc::sighandler_t) };
    let flag = cancel.clone();
    std::thread::spawn(move || {
        while !termed() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        flag.cancel();
    });
    cancel
}

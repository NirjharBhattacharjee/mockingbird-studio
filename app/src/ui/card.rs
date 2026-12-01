//! The plan card (M11-2): a second window with no title bar, translucent,
//! top right, above full-screen windows, on every Space, transparent to the
//! mouse, with its sharing type set to none. While a stream is live and
//! `[live] card` is on, it shows `stream_status`'s `section` and the agent's
//! latest suggestion. `live_settings` says whether it's on: unset, it's on
//! with Studio's encoder and off with OBS (docs/ENCODER.md).
//!
//! In a debug build `MOCKINGBIRD_STUDIO_CARD` shows it with sample text,
//! live or not, for `tests/card.rs`: `1` shows it. Add `minimise` to
//! minimise the main window, `hide` to hide the app, and `shared` to leave
//! the sharing type alone (the control): for example `shared,hide`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{
    self, CentralPanel, Color32, Context, CornerRadius, Frame, RichText, ViewportBuilder,
    ViewportClass, ViewportCommand, ViewportId, WindowLevel,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSString};
use serde_json::{Value, json};

use super::{settings, stream, theme};

const TITLE: &str = "mockingbird studio plan card";
const SIZE: [f64; 2] = [360.0, 240.0];
const MARGIN: f64 = 24.0;
/// The stripe tests/card.rs looks for in a capture, drawn in the debug
/// mode only.
pub const MARKER: Color32 = Color32::from_rgb(255, 0, 255);

/// Said before the card is turned on with OBS as the encoder, and by Set up
/// while it's on.
pub const WARNING: &str = "Viewers may see the card: OBS captures the screen in a way that can't leave it out. Look at OBS's preview before you go live.";

/// Hidden by the `card` key until it's pressed again or the next stream
/// goes live.
static HIDDEN: AtomicBool = AtomicBool::new(false);

/// What the `card` key does: hides the card, or shows it again. Nothing
/// while `[live] card` is off.
pub fn toggle(ctx: &Context) {
    if settings::with(ctx, |s, _| s.live["card"] == true) {
        HIDDEN.fetch_xor(true, Ordering::Relaxed);
    }
}

/// Whether the `card` key has hidden the card.
pub fn hidden() -> bool {
    HIDDEN.load(Ordering::Relaxed)
}

/// What `MOCKINGBIRD_STUDIO_CARD` asks for, in a debug build only.
fn mode() -> Option<&'static str> {
    static MODE: OnceLock<Option<String>> = OnceLock::new();
    MODE.get_or_init(|| {
        std::env::var("MOCKINGBIRD_STUDIO_CARD")
            .ok()
            .filter(|m| cfg!(debug_assertions) && !m.is_empty())
    })
    .as_deref()
}

/// What the card shows: `section`'s fields and `suggestion`. None when
/// there's no card.
fn content(ctx: &Context) -> Option<Value> {
    if mode().is_some() {
        return Some(json!({
            "title": "Intro",
            "points": ["Say what we're building", "Show yesterday's bug"],
            "spent": 180,
            "planned": 720,
            "next": "The fix",
        }));
    }
    if hidden() || !settings::with(ctx, |s, _| s.live["card"] == true) {
        return None;
    }
    stream::card(ctx)
}

/// `3:05 / 12:00` in `calm`, and amber once the section runs over. The
/// card and the live page's Now share it.
pub fn clock(spent: i64, planned: Option<i64>, calm: Color32) -> (String, Color32) {
    let ms = |s: i64| format!("{}:{:02}", s / 60, s % 60);
    let of = planned.map_or(String::new(), |p| format!(" / {}", ms(p)));
    let over = planned.is_some_and(|p| spent > p);
    let colour = if over { theme::WARN } else { calm };
    (format!("{}{of}", ms(spent.max(0))), colour)
}

/// Called every frame from the main window.
pub fn show(ctx: &Context) {
    static NATIVE: AtomicBool = AtomicBool::new(false);
    static LIVE: AtomicBool = AtomicBool::new(false);
    // Read `[live] card` again as a stream goes live, so an agent's
    // live_settings card=on|off counts without reopening Settings. The
    // "card" reply resets no typed field.
    let live = stream::live_for(ctx).is_some();
    if live && !LIVE.swap(live, Ordering::Relaxed) {
        HIDDEN.store(false, Ordering::Relaxed);
        settings::with(ctx, |_, b| b.quiet("live_settings", json!({}), "card"));
    }
    LIVE.store(live, Ordering::Relaxed);
    let Some(card) = content(ctx) else {
        // A new card is a new AppKit window, set up again.
        NATIVE.store(false, Ordering::Relaxed);
        return;
    };
    let builder = ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size([SIZE[0] as f32, SIZE[1] as f32])
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_active(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_mouse_passthrough(true);
    let id = ViewportId::from_hash_of("card");
    ctx.show_viewport_deferred(id, builder, move |ctx, class| {
        // Headless (tests), the card is a window inside the main one, and
        // there's no AppKit window.
        let frame = Frame::new()
            .fill(Color32::from_black_alpha(190))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(14);
        if class == ViewportClass::Embedded {
            let inner = egui::vec2(SIZE[0] as f32 - 28.0, SIZE[1] as f32 - 28.0);
            egui::Window::new(TITLE)
                .title_bar(false)
                .frame(frame)
                .fixed_size(inner)
                .anchor(egui::Align2::RIGHT_TOP, [-MARGIN as f32, MARGIN as f32])
                .show(ctx, |ui| body(ui, &card));
            return;
        }
        CentralPanel::default()
            .frame(frame)
            .show(ctx, |ui| body(ui, &card));
        if !NATIVE.load(Ordering::Relaxed) {
            NATIVE.store(native(ctx, mode().unwrap_or_default()), Ordering::Relaxed);
        }
    });
    // egui paints a deferred viewport only when asked: follow the main
    // window's repaints, so the clock moves and native() gets its retries.
    ctx.request_repaint_of(id);
}

fn body(ui: &mut egui::Ui, card: &Value) {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    if mode().is_some() {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(SIZE[0] as f32, 10.0)),
            0.0,
            MARKER,
        );
        ui.add_space(8.0);
    }
    let (time, colour) = clock(
        card["spent"].as_i64().unwrap_or(0),
        card["planned"].as_i64(),
        Color32::LIGHT_GRAY,
    );
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(text(&card["title"]))
                .color(Color32::WHITE)
                .strong(),
        );
        ui.label(RichText::new(time).color(colour));
    });
    for p in card["points"].as_array().into_iter().flatten() {
        ui.label(RichText::new(format!("• {}", text(p))).color(Color32::WHITE));
    }
    if card["next"].is_string() {
        let next = format!("Next: {}", text(&card["next"]));
        ui.label(RichText::new(next).color(Color32::LIGHT_GRAY));
    }
    if card["suggestion"].is_string() {
        ui.add_space(6.0);
        ui.label(RichText::new(text(&card["suggestion"])).color(theme::ACCENT));
    }
}

/// What egui can't say: sharing type none, a level above full-screen
/// windows, every Space, no hiding with the app. Done once per card, when
/// AppKit has the window: false until then. The debug mode's minimise and
/// hide follow.
fn native(ctx: &Context, mode: &str) -> bool {
    let mut found = false;
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let windows: Retained<NSArray<AnyObject>> = msg_send![app, windows];
        for window in windows.iter() {
            let title: Retained<NSString> = msg_send![&*window, title];
            if title.to_string() != TITLE {
                continue;
            }
            found = true;
            if !mode.contains("shared") {
                // NSWindowSharingNone.
                let _: () = msg_send![&*window, setSharingType: 0usize];
            }
            // NSScreenSaverWindowLevel: above full-screen apps.
            let _: () = msg_send![&*window, setLevel: 1000isize];
            // canJoinAllSpaces | stationary | ignoresCycle | fullScreenAuxiliary.
            let _: () = msg_send![&*window, setCollectionBehavior: (1usize << 0) | (1 << 4) | (1 << 6) | (1 << 8)];
            let _: () = msg_send![&*window, setCanHide: false];
            let _: () = msg_send![&*window, setOpaque: false];
            let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
            let _: () = msg_send![&*window, setBackgroundColor: clear];
            let _: () = msg_send![&*window, setIgnoresMouseEvents: true];
            let screen: *mut AnyObject = msg_send![&*window, screen];
            if !screen.is_null() {
                let visible: NSRect = msg_send![screen, visibleFrame];
                let origin = NSPoint::new(
                    visible.origin.x + visible.size.width - SIZE[0] - MARGIN,
                    visible.origin.y + visible.size.height - SIZE[1] - MARGIN,
                );
                let _: () = msg_send![&*window, setFrameOrigin: origin];
            }
            if mode.contains("minimise") {
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(true));
            }
            if mode.contains("hide") {
                let _: () = msg_send![app, hide: std::ptr::null::<AnyObject>()];
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_turns_amber_once_over() {
        let calm = Color32::LIGHT_GRAY;
        assert_eq!(clock(185, Some(720), calm), ("3:05 / 12:00".into(), calm));
        assert_eq!(clock(720, Some(720), calm).1, calm);
        assert_eq!(
            clock(721, Some(720), calm),
            ("12:01 / 12:00".into(), theme::WARN)
        );
        // No minutes planned: never over.
        assert_eq!(clock(9000, None, calm), ("150:00".into(), calm));
    }
}

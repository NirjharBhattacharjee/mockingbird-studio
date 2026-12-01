//! The plan card's window (E-S5 spike): no title bar, translucent, top
//! right, above full-screen windows, on every Space, transparent to the
//! mouse, with its sharing type set to none. It shows sample text. Until
//! M11-2 it shows only in a debug build with `MOCKINGBIRD_STUDIO_CARD` set:
//! `1` shows it. Add `minimise` to minimise the main window, `hide` to hide
//! the app, and `shared` to leave the sharing type alone (the control): for
//! example `shared,hide`. `tests/card.rs` captures the screen in each case.

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{
    self, CentralPanel, Color32, Context, CornerRadius, Frame, RichText, ViewportBuilder,
    ViewportCommand, ViewportId, WindowLevel,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSString};

const TITLE: &str = "mockingbird studio plan card";
const SIZE: [f64; 2] = [360.0, 150.0];
const MARGIN: f64 = 24.0;
/// The stripe tests/card.rs looks for in a capture.
pub const MARKER: Color32 = Color32::from_rgb(255, 0, 255);

/// Whether the card will show, so the main window is made transparent too.
pub fn wanted() -> bool {
    mode().is_some()
}

/// What `MOCKINGBIRD_STUDIO_CARD` asks for, in a debug build only.
fn mode() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("MOCKINGBIRD_STUDIO_CARD")
        .ok()
        .filter(|m| !m.is_empty())
}

/// Called every frame from the main window.
pub fn show(ctx: &Context) {
    let Some(mode) = mode() else { return };
    static ONCE: AtomicBool = AtomicBool::new(false);
    // Hiding goes through AppKit once the card is up (see `native`).
    if mode.contains("minimise") && !ONCE.swap(true, Ordering::Relaxed) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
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
    ctx.show_viewport_deferred(ViewportId::from_hash_of("card"), builder, move |ctx, _| {
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_black_alpha(190))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(14),
            )
            .show(ctx, |ui| {
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(SIZE[0] as f32, 10.0)),
                    0.0,
                    MARKER,
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Intro · 3 of 12 min")
                        .color(Color32::WHITE)
                        .strong(),
                );
                ui.label(RichText::new("• Say what we're building").color(Color32::WHITE));
                ui.label(RichText::new("• Show yesterday's bug").color(Color32::WHITE));
                ui.label(RichText::new("Next: The fix").color(Color32::LIGHT_GRAY));
            });
        native(&mode);
    });
}

/// What egui can't say: sharing type none, a level above full-screen
/// windows, every Space, no hiding with the app. Done once, when AppKit
/// has the window.
fn native(mode: &str) {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let windows: Retained<NSArray<AnyObject>> = msg_send![app, windows];
        for window in windows.iter() {
            let title: Retained<NSString> = msg_send![&*window, title];
            if title.to_string() != TITLE {
                continue;
            }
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
            DONE.store(true, Ordering::Relaxed);
            if mode.contains("hide") {
                let _: () = msg_send![app, hide: std::ptr::null::<AnyObject>()];
            }
        }
    }
}

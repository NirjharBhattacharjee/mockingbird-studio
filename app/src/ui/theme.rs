//! WINDOW.md's Look: colours, fonts and spacing. No page sets its own.

use std::sync::Arc;

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin,
    Shadow, Stroke, TextStyle, Theme, Ui, Vec2, Visuals, vec2,
};

/// The canvas behind every page.
pub const APP: Color32 = Color32::from_rgb(0x0B, 0x0C, 0x0F);
/// The sidebar and cards: one step up from the canvas.
pub const PANEL: Color32 = Color32::from_rgb(0x14, 0x15, 0x1A);
/// Buttons, and boxes inside a card: one step up again.
pub const RAISED: Color32 = Color32::from_rgb(0x1E, 0x20, 0x26);
/// Text boxes: sunk below the card they sit in.
pub const FIELD: Color32 = Color32::from_rgb(0x0E, 0x0F, 0x13);
pub const TEXT: Color32 = Color32::from_rgb(0xF1, 0xF2, 0xF5);
pub const DIM: Color32 = Color32::from_rgb(0x8F, 0x93, 0x9E);
pub const BORDER: Color32 = Color32::from_rgb(0x26, 0x28, 0x30);
pub const ACCENT: Color32 = Color32::from_rgb(0x7C, 0x6B, 0xFF);
/// The accent as text or a ring, light enough to read on the dark.
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0xB3, 0xA9, 0xFF);
/// The accent as a tint behind the chosen sidebar entry and selected text.
pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(0x1F, 0x1B, 0x40, 0x40);
pub const LIVE: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x5E);
pub const READY: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
pub const WARN: Color32 = Color32::from_rgb(0xF5, 0xB0, 0x3A);
/// Steps not reached yet, and the lines between steps.
pub const FAINT: Color32 = Color32::from_rgb(0x4E, 0x51, 0x5B);

/// Every card's and button's corners.
pub const RADIUS: u8 = 10;
/// The page's margin, and the gap between a page's blocks.
pub const GAP: f32 = 24.0;
/// How long a widget takes to open, fade or slide, in seconds.
pub const MOTION: f32 = 0.16;

/// The button that moves the stream on: Set up the stream, Go live.
pub const GO: Vec2 = vec2(120.0, 36.0);
/// The clip buttons' height while live.
pub const CLIP_HEIGHT: f32 = 72.0;

/// A card: a block on a page, such as a settings group, a video or a job.
pub fn card() -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(RADIUS)
        .inner_margin(Margin::same(18))
}

/// A box inside a card, or a small one on its own: a chat line, a note.
pub fn inset() -> Frame {
    Frame::new()
        .fill(RAISED)
        .corner_radius(RADIUS - 2)
        .inner_margin(Margin::same(12))
}

/// A 16 pt heading inside a page.
pub fn section() -> TextStyle {
    TextStyle::Name("section".into())
}

/// The 36 pt live timer.
pub fn timer() -> TextStyle {
    TextStyle::Name("timer".into())
}

/// Sets the look on `ctx`. Returns whether SF Pro loaded.
pub fn apply(ctx: &Context) -> bool {
    let sf_pro = fonts(ctx);
    // Dark only (W3), whatever the system's appearance.
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.visuals = visuals();
        s.spacing.item_spacing = vec2(10.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 7.0);
        s.spacing.window_margin = 18.0.into();
        s.spacing.menu_margin = 10.0.into();
        s.spacing.indent = 20.0;
        s.animation_time = MOTION;
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Heading, FontId::proportional(28.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (section(), FontId::proportional(16.0)),
            (timer(), FontId::monospace(36.0)),
        ]
        .into();
    });
    sf_pro
}

/// SF Pro and SF Mono from the system, in front of egui's own fonts, which
/// stay as the fallback (and for the icons). After SF Pro, which has no
/// Bangla letters, comes Kohinoor Bangla for chat and plan lines in Bangla.
/// Never bundled: Apple's licence.
fn fonts(ctx: &Context) -> bool {
    let mut defs = FontDefinitions::default();
    let mut loaded = true;
    // Inserted at the front in turn, so the last one here comes first.
    for (name, file, family) in [
        ("bangla", "KohinoorBangla.ttc", FontFamily::Proportional),
        ("sf-pro", "SFNS.ttf", FontFamily::Proportional),
        ("sf-mono", "SFNSMono.ttf", FontFamily::Monospace),
    ] {
        match std::fs::read(format!("/System/Library/Fonts/{file}")) {
            Ok(bytes) => {
                defs.font_data
                    .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
                defs.families
                    .entry(family)
                    .or_default()
                    .insert(0, name.into());
            }
            // A Mac without the Bangla font still has SF Pro.
            Err(_) => loaded &= name == "bangla",
        }
    }
    ctx.set_fonts(defs);
    loaded
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.panel_fill = APP;
    v.window_fill = RAISED;
    v.extreme_bg_color = FIELD;
    v.faint_bg_color = PANEL;
    v.code_bg_color = RAISED;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(RADIUS + 2);
    v.menu_corner_radius = CornerRadius::same(RADIUS);
    v.weak_text_color = Some(DIM);
    v.hyperlink_color = ACCENT_TEXT;
    // The chosen sidebar entry and selected text: a tint, with the text
    // and the focus ring in the light accent.
    v.selection.bg_fill = ACCENT_SOFT;
    v.selection.stroke = Stroke::new(1.0, ACCENT_TEXT);
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT_TEXT);
    let shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;
    v.slider_trailing_fill = true;
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.corner_radius = CornerRadius::same(RADIUS);
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.corner_radius = CornerRadius::same(RADIUS - 2);
        s.fg_stroke = Stroke::new(1.0, TEXT);
        s.expansion = 0.0;
    }
    // Buttons and boxes keep a hairline, so a text box shows where it is.
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.bg_fill = RAISED;
    w.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    w.inactive.fg_stroke = Stroke::new(1.0, Color32::from_rgb(0xDA, 0xDC, 0xE2));
    let hover = Color32::from_rgb(0x2A, 0x2C, 0x34);
    w.hovered.weak_bg_fill = hover;
    w.hovered.bg_fill = hover;
    w.hovered.bg_stroke = Stroke::new(1.0, FAINT);
    w.active.weak_bg_fill = BORDER;
    w.active.bg_fill = BORDER;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.open.weak_bg_fill = hover;
    v
}

/// A page's title and the empty state that says what to do next.
pub fn empty(ui: &mut Ui, title: &str, what: &str, next: &str) {
    ui.heading(title);
    ui.add_space(GAP * 2.0);
    ui.vertical_centered(|ui| {
        ui.label(eframe::egui::RichText::new(what).text_style(section()));
        ui.label(eframe::egui::RichText::new(next).color(DIM));
    });
}

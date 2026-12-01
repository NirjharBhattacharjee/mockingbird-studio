//! WINDOW.md's Look: colours, fonts and spacing. No page sets its own.

use std::sync::Arc;

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke,
    TextStyle, Theme, Ui, Vec2, Visuals, vec2,
};

pub const APP: Color32 = Color32::from_rgb(0x0F, 0x10, 0x12);
pub const PANEL: Color32 = Color32::from_rgb(0x17, 0x18, 0x1B);
pub const RAISED: Color32 = Color32::from_rgb(0x1F, 0x20, 0x24);
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xE8, 0xEA);
pub const DIM: Color32 = Color32::from_rgb(0x9A, 0x9B, 0xA1);
pub const BORDER: Color32 = Color32::from_rgb(0x2A, 0x2B, 0x30);
pub const ACCENT: Color32 = Color32::from_rgb(0x8B, 0x7C, 0xFF);
pub const LIVE: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x4F);
pub const READY: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
pub const WARN: Color32 = Color32::from_rgb(0xF5, 0xA5, 0x24);
/// Steps not reached yet, and the lines between steps.
pub const FAINT: Color32 = Color32::from_rgb(0x5A, 0x5B, 0x61);

/// The button that moves the stream on: Set up the stream, Go live.
pub const GO: Vec2 = vec2(120.0, 36.0);
/// The clip buttons' height while live.
pub const CLIP_HEIGHT: f32 = 72.0;

/// A 15 pt heading inside a page.
pub fn section() -> TextStyle {
    TextStyle::Name("section".into())
}

/// The 34 pt live timer.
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
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.window_margin = 16.0.into();
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, FontId::proportional(22.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (section(), FontId::proportional(15.0)),
            (timer(), FontId::monospace(34.0)),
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
    v.extreme_bg_color = APP;
    v.faint_bg_color = PANEL;
    v.code_bg_color = RAISED;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.weak_text_color = Some(DIM);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0, TEXT);
    v.popup_shadow = Default::default();
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.corner_radius = CornerRadius::same(6);
        s.fg_stroke = Stroke::new(1.0, TEXT);
    }
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.bg_fill = RAISED;
    w.hovered.weak_bg_fill = BORDER;
    w.hovered.bg_fill = BORDER;
    w.hovered.bg_stroke = Stroke::new(1.0, DIM);
    w.active.weak_bg_fill = BORDER;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    v
}

/// A page's title and the empty state that says what to do next.
pub fn empty(ui: &mut Ui, title: &str, what: &str, next: &str) {
    ui.heading(title);
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.label(eframe::egui::RichText::new(what).text_style(section()));
        ui.label(eframe::egui::RichText::new(next).color(DIM));
    });
}

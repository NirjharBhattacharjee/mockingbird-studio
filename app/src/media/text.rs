//! Text drawn by Core Text (studio-encoder's text.rs), for scripts egui
//! can't shape. egui lays out glyph by glyph, so Bangla's conjuncts and
//! vowel signs come out broken (E-S9).

use eframe::egui::{Color32, ColorImage};

/// Whether `text` has Bangla in it, which egui can't draw right.
pub fn needs_shaping(text: &str) -> bool {
    text.chars().any(|c| ('\u{0980}'..='\u{09FF}').contains(&c))
}

/// `text` in the system font at `points`, wrapped at `width` points, in
/// `colour`, as a picture `scale` pixels to the point.
pub fn picture(
    text: &str,
    points: f32,
    width: f32,
    scale: f32,
    colour: Color32,
) -> Option<ColorImage> {
    let rgba = colour.to_srgba_unmultiplied().map(|c| f64::from(c) / 255.0);
    let scale = f64::from(scale);
    let (w, h, pixels) = studio_encoder::text::picture(
        text,
        f64::from(points) * scale,
        f64::from(width) * scale,
        rgba,
    )?;
    Some(ColorImage::from_rgba_premultiplied([w, h], &pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bangla_is_drawn_wrapped_to_the_width() {
        assert!(needs_shaping("ভাই এটা কিভাবে করলেন?"));
        assert!(!needs_shaping("see https://example.com 🎉"));
        let one = picture("দর্শকদের প্রশ্ন", 14.0, 400.0, 2.0, Color32::WHITE).unwrap();
        assert!(one.size[0] <= 800 && one.size[1] < 60, "{:?}", one.size);
        assert!(one.pixels.iter().any(|p| p.a() > 0), "nothing drawn");
    }
}

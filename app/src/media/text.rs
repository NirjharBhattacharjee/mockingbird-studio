//! Text drawn by Core Text, for scripts egui can't shape. egui lays out
//! glyph by glyph, so Bangla's conjuncts and vowel signs come out broken
//! (E-S9). Core Text shapes them, and falls back to a font that has them.

use std::ptr::{null, null_mut};

use eframe::egui::{Color32, ColorImage};
use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFRange, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{CGColor, CGPath};
use objc2_core_text::{
    CTFont, CTFontUIFontType, CTFramesetter, kCTFontAttributeName, kCTForegroundColorAttributeName,
};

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
    let scale = f64::from(scale);
    let [r, g, b, a] = colour.to_srgba_unmultiplied().map(|c| f64::from(c) / 255.0);
    // SAFETY: Core Text and Core Foundation calls on values made here; the
    // dictionary's keys are Core Text's own constants with the value types
    // they document (a CTFont, a CGColor).
    unsafe {
        let font = CTFont::new_ui_font_for_language(
            CTFontUIFontType::System,
            f64::from(points) * scale,
            None,
        )?;
        let ink = CGColor::new_generic_rgb(r, g, b, a);
        let attrs = CFDictionary::<CFString, CFType>::from_slices(
            &[kCTFontAttributeName, kCTForegroundColorAttributeName],
            &[font.as_ref(), ink.as_ref()],
        );
        let string = CFAttributedString::new(
            None,
            Some(&CFString::from_str(text)),
            Some(attrs.as_opaque()),
        )?;
        let setter = CTFramesetter::with_attributed_string(&string);
        let all = CFRange::new(0, 0);
        let max = CGSize::new(f64::from(width) * scale, f64::MAX);
        let fit = setter.suggest_frame_size_with_constraints(all, None, max, null_mut());
        let size = CGSize::new(fit.width.ceil(), fit.height.ceil());
        let path = CGPath::with_rect(CGRect::new(CGPoint::ZERO, size), null());
        let frame: CFRetained<_> = setter.frame(all, &path, None);
        super::draw_rgba(size.width as usize, size.height as usize, |ctx| {
            frame.draw(ctx)
        })
    }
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
        let long = "দর্শকদের প্রশ্ন: স্ক্রিপ্ট আর ক্ষমতা ".repeat(4);
        let wrapped = picture(&long, 14.0, 200.0, 2.0, Color32::WHITE).unwrap();
        assert!(wrapped.size[0] <= 400, "{:?}", wrapped.size);
        assert!(wrapped.size[1] > 2 * one.size[1], "{:?}", wrapped.size);
    }
}

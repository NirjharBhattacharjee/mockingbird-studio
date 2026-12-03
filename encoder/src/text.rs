//! Text drawn by Core Text: Bangla's conjuncts and vowel signs, emoji, and
//! wrapping. Core Text shapes the text and falls back to a font that has
//! each character. The window uses it for chat rows egui can't shape
//! (E-S9), and the compositor for chat pop-ups.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFRange, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColor, CGColorSpace, CGContext, CGImageAlphaInfo, CGPath,
};
use objc2_core_text::{
    CTFont, CTFontUIFontType, CTFrame, CTFramesetter, kCTFontAttributeName,
    kCTForegroundColorAttributeName,
};

/// Text laid out in a block, ready to draw at its size.
pub struct Block {
    frame: CFRetained<CTFrame>,
    pub width: f64,
    pub height: f64,
}

impl Block {
    /// `text` in the system font, bold if `bold`, `px` pixels tall, wrapped
    /// at `width` pixels, in `rgba` (0 to 1, not premultiplied).
    pub fn new(text: &str, px: f64, width: f64, bold: bool, rgba: [f64; 4]) -> Option<Block> {
        let kind = match bold {
            true => CTFontUIFontType::EmphasizedSystem,
            false => CTFontUIFontType::System,
        };
        let [r, g, b, a] = rgba;
        // SAFETY: Core Text and Core Foundation calls on values made here;
        // the dictionary's keys are Core Text's own constants with the value
        // types they document (a CTFont, a CGColor).
        unsafe {
            let font = CTFont::new_ui_font_for_language(kind, px, None)?;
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
            let max = CGSize::new(width, f64::MAX);
            let fit = setter.suggest_frame_size_with_constraints(all, None, max, null_mut());
            let size = CGSize::new(fit.width.ceil(), fit.height.ceil());
            let path = CGPath::with_rect(CGRect::new(CGPoint::ZERO, size), null());
            Some(Block {
                frame: setter.frame(all, &path, None),
                width: size.width,
                height: size.height,
            })
        }
    }

    /// Draws the block with its top left at (`x`, `y`) from the context's
    /// top left, in a context `height` pixels tall.
    pub fn draw(&self, ctx: &CGContext, x: f64, y: f64, height: f64) {
        CGContext::save_g_state(Some(ctx));
        CGContext::translate_ctm(Some(ctx), x, height - y - self.height);
        // SAFETY: the frame was laid out by Core Text, the context is live.
        unsafe { self.frame.draw(ctx) };
        CGContext::restore_g_state(Some(ctx));
    }
}

/// Draws into a `width` × `height` bitmap and returns its RGBA bytes,
/// premultiplied, top row first. The context's origin is bottom left, as
/// Core Graphics has it.
pub fn draw_rgba(width: usize, height: usize, draw: impl FnOnce(&CGContext)) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let mut rgba = vec![0u8; width * height * 4];
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: `rgba` holds `height` rows of `width * 4` bytes and outlives
    // the context, which is dropped before it's returned.
    let ctx = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr() as *mut c_void,
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }?;
    draw(&ctx);
    drop(ctx);
    Some(rgba)
}

/// `text` as a picture: (width, height, premultiplied RGBA), wrapped at
/// `width` pixels.
pub fn picture(text: &str, px: f64, width: f64, rgba: [f64; 4]) -> Option<(usize, usize, Vec<u8>)> {
    let b = Block::new(text, px, width, false, rgba)?;
    let (w, h) = (b.width as usize, b.height as usize);
    let pixels = draw_rgba(w, h, |ctx| b.draw(ctx, 0.0, 0.0, b.height))?;
    Some((w, h, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [f64; 4] = [1.0; 4];

    #[test]
    fn bangla_is_drawn_wrapped_to_the_width() {
        let (w, h, px) = picture("দর্শকদের প্রশ্ন", 28.0, 800.0, WHITE).unwrap();
        assert!(w <= 800 && h < 60, "{w}×{h}");
        assert!(px.chunks(4).any(|p| p[3] > 0), "nothing drawn");
        let long = "দর্শকদের প্রশ্ন: স্ক্রিপ্ট আর ক্ষমতা ".repeat(4);
        let (w2, h2, _) = picture(&long, 28.0, 400.0, WHITE).unwrap();
        assert!(w2 <= 400, "{w2}");
        assert!(h2 > 2 * h, "{h2}");
    }

    /// A conjunct is one glyph, narrower than its letters drawn apart.
    #[test]
    fn conjuncts_are_joined() {
        let width = |t: &str| Block::new(t, 40.0, 1000.0, false, WHITE).unwrap().width;
        let joined = width("ক্ষ");
        let apart = width("ক") + width("ষ");
        assert!(joined < apart * 0.8, "ক্ষ {joined} against {apart}");
    }
}

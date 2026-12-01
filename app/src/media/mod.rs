//! Video, audio, PDF and shaped text for the window, through Apple's own frameworks.
//! macOS only. Nothing here calls an operation.

pub mod pdf;
pub mod player;
pub mod text;

use std::ffi::c_void;

use eframe::egui::ColorImage;
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo};

/// Draws into a `width` × `height` RGBA bitmap and returns it as an image.
/// The context's origin is bottom left, as CoreGraphics has it.
fn draw_rgba(width: usize, height: usize, draw: impl FnOnce(&CGContext)) -> Option<ColorImage> {
    if width == 0 || height == 0 {
        return None;
    }
    let mut rgba = vec![0u8; width * height * 4];
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: `rgba` holds `height` rows of `width * 4` bytes and outlives
    // the context, which is dropped at the end of this function.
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
    Some(ColorImage::from_rgba_premultiplied([width, height], &rgba))
}

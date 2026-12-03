//! Video, audio, PDF and shaped text for the window, through Apple's own frameworks.
//! macOS only. Nothing here calls an operation.

pub mod pdf;
pub mod player;
pub mod text;

use eframe::egui::ColorImage;
use objc2_core_graphics::CGContext;

/// Draws into a `width` × `height` RGBA bitmap and returns it as an image.
/// The context's origin is bottom left, as CoreGraphics has it.
fn draw_rgba(width: usize, height: usize, draw: impl FnOnce(&CGContext)) -> Option<ColorImage> {
    let rgba = studio_encoder::text::draw_rgba(width, height, draw)?;
    Some(ColorImage::from_rgba_premultiplied([width, height], &rgba))
}

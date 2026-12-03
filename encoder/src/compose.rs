//! The Core Image compositor: draws a layout's frame from its sources
//! straight into the encoder's pixel buffer, on the GPU, without waiting.

use objc2::rc::Retained;
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColorSpace;
use objc2_core_image::{CIColor, CIContext, CIImage, CIRenderDestination, CIRenderTask};
use studio_core::platform::Layout;

/// A rectangle on the canvas, from the top left, as `[[layout]]` writes
/// it in config.toml.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Scale and offset (in the rectangle's own top-left coordinates) that fit
/// or fill a `sw`×`sh` source into `rect`, centred.
pub fn place(sw: f64, sh: f64, rect: Rect, fill: bool) -> (f64, f64, f64) {
    let (sx, sy) = (rect.w / sw, rect.h / sh);
    let s = if fill { sx.max(sy) } else { sx.min(sy) };
    (
        s,
        rect.x + (rect.w - sw * s) / 2.0,
        rect.y + (rect.h - sh * s) / 2.0,
    )
}

pub struct Compositor {
    context: Retained<CIContext>,
    space: CFRetained<CGColorSpace>,
}

impl Compositor {
    pub fn new() -> Compositor {
        Compositor {
            context: unsafe { CIContext::contextWithOptions(None) },
            space: CGColorSpace::new_device_rgb().expect("device RGB"),
        }
    }

    /// `layout`'s frame: each source in its rectangle, fitted or filled, in
    /// the list's order, as a recipe: nothing is drawn until it's rendered.
    /// The camera is left out when there's none. `chat` has a picture at
    /// its size for each chat source with pop-ups up and each poll source
    /// with a poll up, by the source's place in the list. With
    /// `fit_screen`, as for a window, the screen is fitted, never cropped.
    pub fn compose(
        &self,
        layout: &Layout,
        screen: &CIImage,
        camera: Option<&CIImage>,
        chat: &[Option<Retained<CIImage>>],
        fit_screen: bool,
    ) -> Retained<CIImage> {
        let (width, height) = (layout.width as f64, layout.height as f64);
        let canvas = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height));
        let mut frame = unsafe {
            CIImage::imageWithColor(&CIColor::blackColor()).imageByCroppingToRect(canvas)
        };
        for (i, s) in layout.source.iter().enumerate() {
            let (source, fit) = match s.kind.as_str() {
                "screen" => (screen, s.fit || fit_screen),
                "camera" => match camera {
                    Some(c) => (c, s.fit),
                    None => continue,
                },
                "chat" | "poll" => match chat.get(i).and_then(Option::as_deref) {
                    Some(c) => (c, true),
                    None => continue,
                },
                _ => continue,
            };
            let rect = Rect {
                x: s.x as f64,
                y: s.y as f64,
                w: s.w as f64,
                h: s.h as f64,
            };
            let src = unsafe { source.extent() };
            let (k, x, y) = place(src.size.width, src.size.height, rect, !fit);
            // Core Image's origin is the bottom left.
            let y = height - y - src.size.height * k;
            let clip = CGRect::new(
                CGPoint::new(rect.x, height - rect.y - rect.h),
                CGSize::new(rect.w, rect.h),
            );
            let layer = unsafe {
                source
                    .imageByApplyingTransform(scale(k, x, y))
                    .imageByCroppingToRect(clip)
            };
            frame = unsafe { layer.imageByCompositingOverImage(&frame) };
        }
        frame
    }

    /// Starts drawing the `width`×`height` image at the origin into
    /// `into`, on the GPU, and returns at once. Wait for the task before
    /// using what it draws into.
    pub fn start(
        &self,
        image: &CIImage,
        into: &CIRenderDestination,
        width: usize,
        height: usize,
    ) -> Result<Retained<CIRenderTask>, String> {
        let rect = CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width as f64, height as f64),
        );
        unsafe {
            into.setColorSpace(Some(&self.space));
            self.context
                .startTaskToRender_fromRect_toDestination_atPoint_error(
                    image,
                    rect,
                    into,
                    CGPoint::new(0.0, 0.0),
                )
                .map_err(|e| format!("Core Image couldn't draw: {}", e.localizedDescription()))
        }
    }
}

pub fn scale(s: f64, tx: f64, ty: f64) -> CGAffineTransform {
    CGAffineTransform {
        a: s,
        b: 0.0,
        c: 0.0,
        d: s,
        tx,
        ty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_and_fill_a_wide_source_into_a_tall_rectangle() {
        let tall = Rect {
            x: 10.0,
            y: 20.0,
            w: 100.0,
            h: 200.0,
        };
        // Fit: full width, centred vertically.
        assert_eq!(place(200.0, 100.0, tall, false), (0.5, 10.0, 95.0));
        // Fill: full height, centred horizontally and cropped.
        assert_eq!(place(200.0, 100.0, tall, true), (2.0, -140.0, 20.0));
        // A portrait window into the 16:9 canvas: fitted it's pillarboxed.
        let wide = Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        assert_eq!(place(864.0, 1080.0, wide, false), (1.0, 528.0, 0.0));
        // Filled it covers the width and loses its top and bottom.
        let (s, x, y) = place(864.0, 1080.0, wide, true);
        assert!((s - 1920.0 / 864.0).abs() < 1e-9 && x.abs() < 1e-9 && (y + 660.0).abs() < 1e-9);
    }
}

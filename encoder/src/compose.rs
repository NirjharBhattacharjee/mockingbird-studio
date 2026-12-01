//! The Core Image compositor: draws a layout's frame from its sources
//! straight into the encoder's pixel buffer, on the GPU, without waiting.

use objc2::rc::Retained;
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColorSpace;
use objc2_core_image::{CIColor, CIContext, CIImage, CIRenderDestination, CIRenderTask};

/// A rectangle on the canvas, from the top left, as `[[layout]]` will
/// write it in config.toml.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// One layout: a canvas and where each source goes: the screen first,
/// then the camera.
pub struct Layout {
    pub name: &'static str,
    pub width: usize,
    pub height: usize,
    pub kbps: i32,
    /// (rectangle, fill): fill covers the rectangle and crops, otherwise fit.
    pub sources: Vec<(Rect, bool)>,
}

/// ENCODER.md's two built-in layouts.
pub fn built_in() -> [Layout; 2] {
    let r = |x, y, w, h| Rect { x, y, w, h };
    [
        Layout {
            name: "horizontal",
            width: 1920,
            height: 1080,
            kbps: 6000,
            sources: vec![
                (r(0.0, 0.0, 1920.0, 1080.0), true),
                (r(1504.0, 832.0, 384.0, 216.0), true),
            ],
        },
        Layout {
            name: "vertical",
            width: 1080,
            height: 1920,
            kbps: 4500,
            sources: vec![
                (r(0.0, 0.0, 1080.0, 608.0), false),
                (r(0.0, 608.0, 1080.0, 1312.0), true),
            ],
        },
    ]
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

    /// `layout`'s frame drawn from the screen and the camera, if there's
    /// one, as a recipe: nothing is drawn until it's rendered.
    pub fn compose(
        &self,
        layout: &Layout,
        screen: &CIImage,
        camera: Option<&CIImage>,
    ) -> Retained<CIImage> {
        let canvas = CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(layout.width as f64, layout.height as f64),
        );
        let mut frame = unsafe {
            CIImage::imageWithColor(&CIColor::blackColor()).imageByCroppingToRect(canvas)
        };
        let sources = [Some(screen), camera];
        for (&(rect, fill), source) in layout.sources.iter().zip(sources) {
            let Some(source) = source else { continue };
            let src = unsafe { source.extent() };
            let (s, x, y) = place(src.size.width, src.size.height, rect, fill);
            // Core Image's origin is the bottom left.
            let y = layout.height as f64 - y - src.size.height * s;
            let clip = CGRect::new(
                CGPoint::new(rect.x, layout.height as f64 - rect.y - rect.h),
                CGSize::new(rect.w, rect.h),
            );
            let layer = unsafe {
                source
                    .imageByApplyingTransform(scale(s, x, y))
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
    }

    #[test]
    fn built_in_layouts_stay_on_their_canvas() {
        for l in built_in() {
            for (r, _) in &l.sources {
                assert!(r.x >= 0.0 && r.y >= 0.0, "{}", l.name);
                assert!(
                    r.x + r.w <= l.width as f64 && r.y + r.h <= l.height as f64,
                    "{}",
                    l.name
                );
            }
        }
    }
}

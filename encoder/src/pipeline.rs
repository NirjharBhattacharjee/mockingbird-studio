//! One frame's work: draw each layout from the source and encode it. Core
//! Image draws without waiting: frame n starts drawing in its slot and goes
//! to the encoders in slot n + 1, so the frame thread waits on the GPU only
//! when a frame takes a whole slot to draw (issue #143, from E-S1).

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::CFRetained;
use objc2_core_image::{CIImage, CIRenderDestination, CIRenderTask, kCIFormatRGBA8};
use objc2_core_video::CVPixelBuffer;

use crate::compose::{self, Compositor, Layout, scale};
use crate::encode::Encoder;

/// Preview pictures are this wide.
pub const PREVIEW_WIDTH: usize = 640;

/// A layout's preview picture: 8-bit RGBA, top row first. The alpha is
/// ignored.
pub struct Picture {
    pub layout: &'static str,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// A frame being drawn. Dropping it waits for its drawing, so a buffer is
/// never freed while the GPU still writes to it.
struct Drawing {
    n: u64,
    tasks: Vec<Retained<CIRenderTask>>,
    buffers: Vec<CFRetained<CVPixelBuffer>>,
    /// (layout, width, height, RGBA being drawn into).
    pictures: Vec<(&'static str, usize, usize, Vec<u8>)>,
}

impl Drawing {
    fn wait(&self) -> Result<(), String> {
        for t in &self.tasks {
            unsafe { t.waitUntilCompletedAndReturnError() }
                .map_err(|e| format!("Core Image failed a frame: {}", e.localizedDescription()))?;
        }
        Ok(())
    }
}

impl Drop for Drawing {
    fn drop(&mut self) {
        let _ = self.wait();
    }
}

pub struct Pipeline {
    pub layouts: [Layout; 2],
    compositor: Compositor,
    pub encoders: Vec<Encoder>,
    drawing: Option<Drawing>,
}

impl Pipeline {
    /// The built-in layouts, each with its own H.264 session. With
    /// `fit_screen`, as for a window, the screen is fitted into its
    /// rectangle and never cropped.
    pub fn new(fit_screen: bool) -> Result<Pipeline, String> {
        let mut layouts = compose::built_in();
        if fit_screen {
            for l in &mut layouts {
                l.sources[0].1 = false;
            }
        }
        let encoders = layouts
            .iter()
            .map(|l| Encoder::new(l.width, l.height, l.kbps))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Pipeline {
            layouts,
            compositor: Compositor::new(),
            encoders,
            drawing: None,
        })
    }

    /// Draws every layout once and waits, encoding nothing: Core Image
    /// compiles its kernels on the first draw, before the clock starts.
    pub fn warm(&self, screen: &CIImage, camera: Option<&CIImage>) -> Result<(), String> {
        self.start(0, screen, camera, true).map(drop)
    }

    fn start(
        &self,
        n: u64,
        screen: &CIImage,
        camera: Option<&CIImage>,
        pictures: bool,
    ) -> Result<Drawing, String> {
        let mut d = Drawing {
            n,
            tasks: vec![],
            buffers: vec![],
            pictures: vec![],
        };
        for (layout, encoder) in self.layouts.iter().zip(&self.encoders) {
            let image = self.compositor.compose(layout, screen, camera);
            let buffer = encoder.buffer()?;
            let into = unsafe {
                CIRenderDestination::initWithPixelBuffer(CIRenderDestination::alloc(), &buffer)
            };
            d.buffers.push(buffer);
            d.tasks.push(
                self.compositor
                    .start(&image, &into, layout.width, layout.height)?,
            );
            if pictures {
                let s = PREVIEW_WIDTH as f64 / layout.width as f64;
                let (w, h) = (
                    PREVIEW_WIDTH,
                    (layout.height as f64 * s).round() as usize & !1,
                );
                d.pictures.push((layout.name, w, h, vec![0; w * h * 4]));
                let rgba = &mut d.pictures.last_mut().expect("just pushed").3;
                // SAFETY: the bytes stay put until `d` has waited for this task.
                let into = unsafe {
                    CIRenderDestination::initWithBitmapData_width_height_bytesPerRow_format(
                        CIRenderDestination::alloc(),
                        NonNull::new(rgba.as_mut_ptr() as *mut c_void).expect("a buffer"),
                        w,
                        h,
                        w * 4,
                        kCIFormatRGBA8,
                    )
                };
                let small = unsafe { image.imageByApplyingTransform(scale(s, 0.0, 0.0)) };
                d.tasks.push(self.compositor.start(&small, &into, w, h)?);
            }
        }
        Ok(d)
    }

    /// Starts drawing frame `n` of the clock from the screen and the
    /// camera, with a preview
    /// picture of each layout if `pictures`, then hands the frame before it
    /// to the encoders. Returns that frame's number and pictures.
    pub fn frame(
        &mut self,
        n: u64,
        screen: &CIImage,
        camera: Option<&CIImage>,
        pictures: bool,
    ) -> Result<Option<(u64, Vec<Picture>)>, String> {
        let d = self.start(n, screen, camera, pictures)?;
        self.drawing
            .replace(d)
            .map(|done| self.hand_over(done))
            .transpose()
    }

    fn hand_over(&self, mut d: Drawing) -> Result<(u64, Vec<Picture>), String> {
        d.wait()?;
        for (buffer, encoder) in d.buffers.iter().zip(&self.encoders) {
            encoder.encode(buffer, d.n)?;
        }
        let pictures = std::mem::take(&mut d.pictures)
            .into_iter()
            .map(|(layout, width, height, rgba)| Picture {
                layout,
                width,
                height,
                rgba,
            })
            .collect();
        Ok((d.n, pictures))
    }

    /// Hands over the frame still being drawn and waits for the encoders.
    pub fn finish(&mut self) -> Result<Option<(u64, Vec<Picture>)>, String> {
        let last = self.drawing.take().map(|d| self.hand_over(d)).transpose();
        for e in &self.encoders {
            e.finish();
        }
        last
    }
}

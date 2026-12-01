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
use studio_core::platform::Layout;

use crate::compose::{Compositor, scale};
use crate::encode::Encoder;

/// Preview pictures are this wide.
pub const PREVIEW_WIDTH: usize = 640;

/// A layout's preview picture: 8-bit RGBA, top row first. The alpha is
/// ignored.
pub struct Picture {
    pub layout: String,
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
    pictures: Vec<(String, usize, usize, Vec<u8>)>,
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
    /// The recorded layout first.
    pub layouts: Vec<Layout>,
    fit_screen: bool,
    compositor: Compositor,
    pub encoders: Vec<Encoder>,
    drawing: Option<Drawing>,
}

impl Pipeline {
    /// `layouts`, each with its own H.264 session. With `fit_screen`, as
    /// for a window, the screen is fitted into its rectangles and never
    /// cropped.
    // ponytail: one 30 fps clock for every layout; a layout's own fps is ignored until one needs another rate.
    pub fn new(layouts: Vec<Layout>, fit_screen: bool) -> Result<Pipeline, String> {
        let encoders = layouts
            .iter()
            .map(|l| Encoder::new(l.width as usize, l.height as usize, l.kbps as i32))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Pipeline {
            layouts,
            fit_screen,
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
            let image = self
                .compositor
                .compose(layout, screen, camera, self.fit_screen);
            let (lw, lh) = (layout.width as usize, layout.height as usize);
            let buffer = encoder.buffer()?;
            let into = unsafe {
                CIRenderDestination::initWithPixelBuffer(CIRenderDestination::alloc(), &buffer)
            };
            d.buffers.push(buffer);
            d.tasks.push(self.compositor.start(&image, &into, lw, lh)?);
            if pictures {
                let s = PREVIEW_WIDTH as f64 / lw as f64;
                let (w, h) = (PREVIEW_WIDTH, (lh as f64 * s).round() as usize & !1);
                d.pictures
                    .push((layout.name.clone(), w, h, vec![0; w * h * 4]));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_source::TestSource;
    use objc2::rc::autoreleasepool;
    use studio_core::platform;

    fn config(text: &str) -> studio_core::store::Config {
        toml::from_str(text).unwrap()
    }

    /// Both built-in layouts drawn from the test source, its frame standing
    /// in for the camera too. The pictures go to `$LAYOUT_PICTURES`, or the
    /// temp folder, for the pull request.
    #[test]
    #[ignore]
    fn both_built_in_layouts_from_the_test_source() {
        let c = config(
            "[[platform]]\nname = \"tiktok\"\nurl = \"rtmps://a/b\"\nlayout = \"vertical\"\n",
        );
        let mut p = Pipeline::new(platform::in_use(&c).unwrap(), false).unwrap();
        let source = TestSource::new();
        let mut pictures = vec![];
        for n in 0..3 {
            autoreleasepool(|_| {
                let f = source.frame(n);
                if let Some((_, pics)) = p.frame(n, &f, Some(&f), true).unwrap() {
                    pictures = pics;
                }
            });
        }
        p.finish().unwrap();
        assert!(p.encoders.iter().all(|e| e.made() == 3));
        let dir = std::env::var("LAYOUT_PICTURES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        let names: Vec<_> = pictures.iter().map(|p| p.layout.as_str()).collect();
        assert_eq!(names, ["horizontal", "vertical"]);
        for pic in &pictures {
            assert_eq!(pic.width, PREVIEW_WIDTH);
            // Not all black: something was drawn.
            assert!(pic.rgba.chunks(4).any(|px| px[..3] != [0, 0, 0]));
            let path = dir.join(format!("layout-{}.jpg", pic.layout));
            let rgb: Vec<u8> = pic
                .rgba
                .chunks(4)
                .flat_map(|px| [px[0], px[1], px[2]])
                .collect();
            image::save_buffer(
                &path,
                &rgb,
                pic.width as u32,
                pic.height as u32,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
            eprintln!("wrote {}", path.display());
        }
    }

    /// Two platforms on one layout make one encode, beside the recorded one.
    #[test]
    #[ignore]
    fn two_platforms_on_one_layout_make_one_encode() {
        let c = config(
            "[[platform]]\nname = \"tiktok\"\nurl = \"rtmps://a/b\"\nlayout = \"vertical\"\n\
             [[platform]]\nname = \"ig\"\nurl = \"rtmps://c/d\"\nlayout = \"vertical\"\n",
        );
        let p = Pipeline::new(platform::in_use(&c).unwrap(), false).unwrap();
        assert_eq!(p.encoders.len(), 2);
        let c = config(
            "[[platform]]\nname = \"youtube\"\nurl = \"rtmps://a/b\"\n\
             [[platform]]\nname = \"x\"\nurl = \"rtmps://c/d\"\n",
        );
        let p = Pipeline::new(platform::in_use(&c).unwrap(), false).unwrap();
        assert_eq!(p.encoders.len(), 1);
    }
}

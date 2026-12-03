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
use crate::popups::{self, Drawn};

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
    /// Per layout and source: the chat pop-ups or the poll up, if any.
    chat: Vec<Vec<Option<Retained<CIImage>>>>,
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
            chat: vec![],
        })
    }

    /// Draws every layout once and waits, encoding nothing: Core Image
    /// compiles its kernels on the first draw, before the clock starts.
    /// With empty pop-ups and without, so the first chat message costs no
    /// frame either.
    pub fn warm(&mut self, screen: &CIImage, camera: Option<&CIImage>) -> Result<(), String> {
        let empty = |l: &Layout| {
            l.source
                .iter()
                .map(|s| {
                    matches!(s.kind.as_str(), "chat" | "poll")
                        .then(|| vec![0; (s.w * s.h * 4) as usize])
                })
                .collect()
        };
        let all: Drawn = self.layouts.iter().map(empty).collect();
        self.set_chat(all.clone());
        self.set_poll(all);
        self.start(0, screen, camera, true)?.wait()?;
        self.set_chat(vec![]);
        self.set_poll(vec![]);
        self.start(0, screen, camera, true)?.wait()
    }

    /// The chat pop-ups on every frame from the next on.
    pub fn set_chat(&mut self, drawn: Drawn) {
        self.lay_over("chat", drawn);
    }

    /// The poll on every frame from the next on.
    pub fn set_poll(&mut self, drawn: Drawn) {
        self.lay_over("poll", drawn);
    }

    /// The pictures of the sources of `kind` from `drawn`; the others'
    /// stay as they are.
    fn lay_over(&mut self, kind: &str, drawn: Drawn) {
        let mut drawn = drawn.into_iter();
        self.chat.resize_with(self.layouts.len(), Vec::new);
        for (over, l) in self.chat.iter_mut().zip(&self.layouts) {
            let mut pictures = drawn.next().unwrap_or_default().into_iter();
            over.resize(l.source.len(), None);
            for (o, s) in over.iter_mut().zip(&l.source) {
                let rgba = pictures.next().flatten();
                if s.kind == kind {
                    *o = rgba.and_then(|r| popups::image(r, s.w as usize, s.h as usize));
                }
            }
        }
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
        for (i, (layout, encoder)) in self.layouts.iter().zip(&self.encoders).enumerate() {
            let chat = self.chat.get(i).map_or(&[][..], Vec::as_slice);
            let image = self
                .compositor
                .compose(layout, screen, camera, chat, self.fit_screen);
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

    /// Pop-ups show on both layouts' frames: inside the chat rectangle,
    /// nothing outside it changes, the Bangla one lowest. The pictures go
    /// to `$LAYOUT_PICTURES`, or the temp folder, for the pull request.
    #[test]
    #[ignore]
    fn pop_ups_show_in_both_layouts_chat_rectangles() {
        let c = config(
            "[[platform]]\nname = \"tiktok\"\nurl = \"rtmps://a/b\"\nlayout = \"vertical\"\n",
        );
        let mut p = Pipeline::new(platform::in_use(&c).unwrap(), false).unwrap();
        let source = TestSource::new();
        let msg = |id: &str, text: &str| {
            popups::Message::of(&serde_json::json!({"id": id, "author": "rifat", "text": text}))
                .unwrap()
        };
        let shown = [
            msg("a", "this is so good 🎉🔥 can you share the repo? 👀"),
            msg("b", "ভাই এটা কিভাবে করলেন? স্ক্রিপ্ট আর ক্ষমতা দুটোই দেখান"),
        ];
        let mut draw = |chat: Drawn| -> Vec<Picture> {
            p.set_chat(chat);
            autoreleasepool(|_| {
                let f = source.frame(0);
                p.frame(0, &f, Some(&f), true).unwrap();
            });
            p.finish().unwrap().unwrap().1
        };
        let layouts = platform::in_use(&c).unwrap();
        let before = draw(vec![]);
        let after = draw(popups::draw(&shown, &layouts));
        let dir = std::env::var("LAYOUT_PICTURES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        for ((l, a), b) in layouts.iter().zip(&before).zip(&after) {
            let s = l.source.iter().find(|s| s.kind == "chat").unwrap();
            let k = PREVIEW_WIDTH as f64 / l.width as f64;
            let (x, y) = (s.x as f64 * k, s.y as f64 * k);
            let (r, bottom) = (x + s.w as f64 * k, y + s.h as f64 * k);
            let (mut inside, mut lowest) = (0, 0);
            for (i, (p, q)) in a.rgba.chunks(4).zip(b.rgba.chunks(4)).enumerate() {
                if (0..3).all(|c| p[c].abs_diff(q[c]) < 12) {
                    continue;
                }
                let (px, py) = ((i % a.width) as f64, (i / a.width) as f64);
                // A pixel either side for the preview's scaling.
                assert!(
                    px >= x - 1.0 && px <= r + 1.0 && py >= y - 1.0 && py <= bottom + 1.0,
                    "{}: changed at {px},{py}",
                    l.name
                );
                inside += 1;
                lowest = lowest.max(py as i64);
            }
            assert!(inside > 2000, "{}: {inside} pixels changed", l.name);
            // Stacked up from the rectangle's bottom.
            assert!((lowest - bottom as i64).abs() < 4, "{}: {lowest}", l.name);
            let rgb: Vec<u8> = b.rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let path = dir.join(format!("chat-{}.jpg", l.name));
            let (w, h) = (b.width as u32, b.height as u32);
            image::save_buffer(&path, &rgb, w, h, image::ExtendedColorType::Rgb8).unwrap();
            eprintln!("wrote {}", path.display());
        }
    }

    /// A poll shows on both layouts' frames, in the poll rectangle only,
    /// beside the chat pop-ups; taken down, the pop-ups stay. The frames
    /// go to `$LAYOUT_PICTURES`, or the temp folder, for the pull request.
    #[test]
    #[ignore]
    fn a_poll_shows_in_both_layouts_poll_rectangles() {
        let c = config(
            "[[platform]]\nname = \"tiktok\"\nurl = \"rtmps://a/b\"\nlayout = \"vertical\"\n",
        );
        let layouts = platform::in_use(&c).unwrap();
        let mut p = Pipeline::new(layouts.clone(), false).unwrap();
        let source = TestSource::new();
        let up = crate::polls::Up {
            question: "পরের ভিডিও কোনটা? What next?".into(),
            options: vec!["Shorts".into(), "Chat replay".into(), "Thumbnails".into()],
            votes: vec![12, 30, 4],
            left: Some(42),
            closed: false,
        };
        let msg =
            popups::Message::of(&serde_json::json!({"id": "a", "author": "rifat", "text": "2 🎉"}))
                .unwrap();
        let frame = |p: &mut Pipeline| -> Vec<Picture> {
            autoreleasepool(|_| {
                let f = source.frame(0);
                p.frame(0, &f, Some(&f), true).unwrap();
            });
            p.finish().unwrap().unwrap().1
        };
        let bare = frame(&mut p);
        p.set_chat(popups::draw(&[msg], &layouts));
        p.set_poll(crate::polls::draw(Some(&up), &layouts));
        let both = frame(&mut p);
        p.set_poll(vec![]);
        let chat_only = frame(&mut p);
        // Changed pixels inside (and outside) a layout's `kind` rectangle.
        let changed = |l: &Layout, a: &Picture, b: &Picture, kind: &str| {
            let s = l.source.iter().find(|s| s.kind == kind).unwrap();
            let k = PREVIEW_WIDTH as f64 / l.width as f64;
            let (x, y) = (s.x as f64 * k - 1.0, s.y as f64 * k - 1.0);
            let (r, bottom) = (x + s.w as f64 * k + 2.0, y + s.h as f64 * k + 2.0);
            let (mut inside, mut outside) = (0, 0);
            for (i, (p, q)) in a.rgba.chunks(4).zip(b.rgba.chunks(4)).enumerate() {
                if (0..3).all(|c| p[c].abs_diff(q[c]) < 12) {
                    continue;
                }
                let (px, py) = ((i % a.width) as f64, (i / a.width) as f64);
                match px >= x && px <= r && py >= y && py <= bottom {
                    true => inside += 1,
                    false => outside += 1,
                }
            }
            (inside, outside)
        };
        let dir = std::env::var("LAYOUT_PICTURES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        for (i, l) in layouts.iter().enumerate() {
            let (poll, _) = changed(l, &chat_only[i], &both[i], "poll");
            assert!(poll > 2000, "{}: {poll} pixels of the poll", l.name);
            let (_, off_poll) = changed(l, &chat_only[i], &both[i], "poll");
            assert_eq!(
                off_poll, 0,
                "{}: the poll drew outside its rectangle",
                l.name
            );
            let (chat, off_chat) = changed(l, &bare[i], &chat_only[i], "chat");
            assert!(
                chat > 500 && off_chat == 0,
                "{}: {chat}, {off_chat}",
                l.name
            );
            let b = &both[i];
            let rgb: Vec<u8> = b.rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let path = dir.join(format!("poll-frame-{}.jpg", l.name));
            let (w, h) = (b.width as u32, b.height as u32);
            image::save_buffer(&path, &rgb, w, h, image::ExtendedColorType::Rgb8).unwrap();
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

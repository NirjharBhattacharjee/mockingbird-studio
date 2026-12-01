//! The test source: colour bars, a clock that moves across them, and a
//! white square for the first tenth of every second (the tick), and the
//! frame number in binary along the bottom left, so a test can read the
//! clock from the pixels. Made in code with Core Image, so it needs no
//! permission.

use objc2::rc::Retained;
use objc2_core_foundation::{CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_image::{CIColor, CIFilter, CIImage};
use objc2_foundation::{NSNumber, NSObjectNSKeyValueCoding, NSString, ns_string};

use crate::encode::FPS;

const W: f64 = 1920.0;
const H: f64 = 1080.0;
/// The frame number's bits, lowest first: each a square this wide at the
/// bottom left, white for 1 on a black strip.
pub const BITS: usize = 16;
pub const BIT: f64 = 40.0;

pub struct TestSource {
    bars: Retained<CIImage>,
    text: Retained<CIFilter>,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

fn fill(r: f64, g: f64, b: f64, at: CGRect) -> Retained<CIImage> {
    unsafe {
        CIImage::imageWithColor(&CIColor::colorWithRed_green_blue(r, g, b))
            .imageByCroppingToRect(at)
    }
}

impl TestSource {
    pub fn new() -> TestSource {
        const COLOURS: [(f64, f64, f64); 7] = [
            (0.75, 0.75, 0.75),
            (0.75, 0.75, 0.0),
            (0.0, 0.75, 0.75),
            (0.0, 0.75, 0.0),
            (0.75, 0.0, 0.75),
            (0.75, 0.0, 0.0),
            (0.0, 0.0, 0.75),
        ];
        let bar = W / COLOURS.len() as f64;
        let mut bars = fill(0.0, 0.0, 0.0, rect(0.0, 0.0, W, H));
        for (i, &(r, g, b)) in COLOURS.iter().enumerate() {
            bars = unsafe {
                fill(r, g, b, rect(i as f64 * bar, 0.0, bar, H)).imageByCompositingOverImage(&bars)
            };
        }
        let text = unsafe { CIFilter::textImageGeneratorFilter() };
        unsafe {
            text.setValue_forKey(Some(&NSNumber::new_f64(96.0)), ns_string!("inputFontSize"))
        };
        TestSource { bars, text }
    }

    /// Frame `n` of the 30 fps clock, labelled hh:mm:ss and the frame number in that second.
    pub fn frame(&self, n: u64) -> Retained<CIImage> {
        let fps = FPS as u64;
        let s = n / fps;
        let label = format!(
            "{:02}:{:02}:{:02} f{:02}",
            s / 3600,
            s / 60 % 60,
            s % 60,
            n % fps
        );
        unsafe {
            self.text
                .setValue_forKey(Some(&NSString::from_str(&label)), ns_string!("inputText"));
        }
        let clock = unsafe { self.text.outputImage() }.expect("text image");
        let size = unsafe { clock.extent() }.size;
        // Across and back once every 8 seconds.
        let span = W - size.width - 40.0;
        let phase = (n % (8 * fps)) as f64 / (8 * fps) as f64;
        let x = 20.0 + span * (1.0 - (2.0 * phase - 1.0).abs());
        let y = H / 2.0 - size.height / 2.0;
        let plate = fill(
            0.5,
            0.5,
            0.5,
            rect(x - 20.0, y - 10.0, size.width + 40.0, size.height + 20.0),
        );
        let clock = unsafe {
            clock.imageByApplyingTransform(CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: x,
                ty: y,
            })
        };
        let mut frame = unsafe {
            clock.imageByCompositingOverImage(&plate.imageByCompositingOverImage(&self.bars))
        };
        if n % fps < 3 {
            frame = unsafe {
                fill(1.0, 1.0, 1.0, rect(40.0, H - 200.0, 160.0, 160.0))
                    .imageByCompositingOverImage(&frame)
            };
        }
        // Core Image's origin is the bottom left.
        frame = unsafe {
            fill(0.0, 0.0, 0.0, rect(0.0, 0.0, BIT * BITS as f64, BIT))
                .imageByCompositingOverImage(&frame)
        };
        for i in (0..BITS).filter(|i| n >> i & 1 == 1) {
            frame = unsafe {
                fill(1.0, 1.0, 1.0, rect(i as f64 * BIT, 0.0, BIT, BIT))
                    .imageByCompositingOverImage(&frame)
            };
        }
        frame
    }
}

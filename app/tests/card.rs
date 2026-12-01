//! E-S5: is the plan card in a capture of the screen? Opens the window with
//! the card (src/ui/card.rs), captures the main display three ways and
//! looks for the card's magenta stripe in the top right. The pictures go to
//! target/card/. Needs Screen Recording for the terminal and a screen
//! someone can spare for a few seconds, so it's ignored:
//! `cargo test --test card -- --ignored --nocapture`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use image::RgbaImage;
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGDataProvider, CGImage, CGMainDisplayID};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

#[test]
#[ignore = "opens a window and captures the screen"]
fn the_card_in_each_capture() {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/card");
    std::fs::create_dir_all(&out).unwrap();
    let mut report: Vec<(&str, bool)> = Vec::new();
    let mut look = |how, img: RgbaImage, name| report.push((how, seen(&img, &out, name)));

    // The card as it will ship: sharing type none.
    let card = Card::open("1");
    look(
        "none: sck, Studio left out",
        sck(Some(card.pid())),
        "none-sck-studio-left-out",
    );
    look(
        "none: sck, nothing left out",
        sck(None),
        "none-sck-nothing-left-out",
    );
    look(
        "none: screencapture",
        screencapture(&out),
        "none-screencapture",
    );
    drop(card);

    // The control: sharing type left alone. The card must show when nothing
    // is left out, or the stripe test proves nothing, and Studio's own
    // filter must still leave it out.
    let card = Card::open("shared");
    look(
        "shared: sck, Studio left out",
        sck(Some(card.pid())),
        "shared-sck-studio-left-out",
    );
    look(
        "shared: sck, nothing left out",
        sck(None),
        "shared-sck-nothing-left-out",
    );
    drop(card);

    // Whether the card stays up: the control again, after the main
    // window is minimised, and after the app is hidden.
    let card = Card::open("shared,minimise");
    look(
        "shared, main window minimised: sck",
        sck(None),
        "shared-minimised",
    );
    drop(card);
    let card = Card::open("shared,hide");
    look("shared, app hidden: sck", sck(None), "shared-hidden");
    drop(card);

    for (how, card) in &report {
        let card = if *card { "IN the picture" } else { "not in it" };
        println!("{how}: card {card}");
    }
    let seen = |i: usize| report[i].1;
    assert!(!seen(0), "the card is in Studio's own capture");
    assert!(
        seen(4),
        "the control misses the card: the stripe test is broken"
    );
    assert!(
        !seen(3),
        "Studio's filter doesn't leave out its own windows"
    );
}

/// The window, opened with `MOCKINGBIRD_STUDIO_CARD=<mode>` and a home of
/// its own. Closed when dropped.
struct Card(Child, #[allow(dead_code)] tempfile::TempDir);

impl Card {
    fn open(mode: &str) -> Card {
        let home = tempfile::tempdir().unwrap();
        // MOCKINGBIRD_STUDIO_BIN: a copy of the binary, when another build
        // shares the target folder and may replace it mid-test.
        let bin = std::env::var("MOCKINGBIRD_STUDIO_BIN")
            .unwrap_or(env!("CARGO_BIN_EXE_mockingbird-studio").into());
        let child = Command::new(bin)
            .env("MOCKINGBIRD_STUDIO_HOME", home.path())
            .env("MOCKINGBIRD_STUDIO_CARD", mode)
            .spawn()
            .unwrap();
        // The window opens, the card follows a frame later, then AppKit
        // minimises or hides.
        std::thread::sleep(Duration::from_secs(5));
        Card(child, home)
    }

    fn pid(&self) -> i32 {
        self.0.id() as i32
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Saves the picture and says whether the card's stripe is in its top
/// right quarter.
fn seen(img: &RgbaImage, out: &Path, name: &str) -> bool {
    img.save(out.join(format!("{name}.png"))).unwrap();
    let (w, h) = img.dimensions();
    let magenta = (w / 2..w)
        .flat_map(|x| (0..h / 4).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = img.get_pixel(x, y).0;
            p[0] > 200 && p[1] < 80 && p[2] > 200
        })
        .count();
    // The stripe is 360 by 10 points.
    magenta > 1000
}

/// The main display through ScreenCaptureKit, leaving out the windows of
/// `exclude` if given. The same filter as the encoder's capture
/// (encoder/src/capture.rs), which leaves out its own process.
fn sck(exclude: Option<i32>) -> RgbaImage {
    let content = {
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |c: *mut SCShareableContent, _: *mut NSError| {
            let _ = tx.send(unsafe { Retained::retain(c) });
        });
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&done) };
        rx.recv().unwrap().expect("Screen Recording isn't allowed")
    };
    let main = CGMainDisplayID();
    let display = unsafe { content.displays() }
        .iter()
        .find(|d| unsafe { d.displayID() } == main)
        .unwrap();
    let apps: Vec<_> = unsafe { content.applications() }
        .iter()
        .filter(|a| Some(unsafe { a.processID() }) == exclude)
        .collect();
    assert_eq!(
        apps.len(),
        exclude.iter().count(),
        "the window's app isn't listed"
    );
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::from_retained_slice(&apps),
            &NSArray::<SCWindow>::new(),
        )
    };
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(display.width() as usize);
        config.setHeight(display.height() as usize);
        config.setShowsCursor(false);
    }
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |img: *mut CGImage, err: *mut NSError| {
        let reply = match unsafe { img.as_ref() } {
            Some(i) => Ok(unsafe { CFRetained::retain(i.into()) }),
            None => Err(unsafe { err.as_ref() }
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_default()),
        };
        let _ = tx.send(reply);
    });
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&done),
        )
    };
    let image: CFRetained<CGImage> = rx.recv().unwrap().expect("screenshot");
    bgra(&image)
}

/// A CGImage in BGRA, ScreenCaptureKit's format, as RGBA.
fn bgra(image: &CGImage) -> RgbaImage {
    let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let row = CGImage::bytes_per_row(Some(image));
    let data = CGDataProvider::data(CGImage::data_provider(Some(image)).as_deref())
        .unwrap()
        .to_vec();
    RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let i = y as usize * row + x as usize * 4;
        image::Rgba([data[i + 2], data[i + 1], data[i], 255])
    })
}

fn screencapture(out: &Path) -> RgbaImage {
    let path: PathBuf = out.join("screencapture-raw.png");
    let ok = Command::new("screencapture")
        .args(["-x", "-m", "-t", "png"])
        .arg(&path)
        .status()
        .unwrap()
        .success();
    assert!(ok, "screencapture failed");
    let img = image::open(&path).unwrap().to_rgba8();
    std::fs::remove_file(path).unwrap();
    img
}

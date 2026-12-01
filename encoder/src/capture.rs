//! Capture of one display or one window with ScreenCaptureKit, at its own
//! shape and big enough to cover the canvas, and of the system sound if
//! asked. Every window of a mockingbird-studio process is left out, ones
//! that open later too. The newest frame waits in a slot for the
//! compositor, so a slow frame never queues up behind another. The sound goes to a feed for the
//! mixer (sound.rs).

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::sound::{self, Feed};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGMainDisplayID, CGPreflightScreenCaptureAccess};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{CVPixelBuffer, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRunningApplication, SCShareableContent, SCStream,
    SCStreamConfiguration, SCStreamOutput, SCStreamOutputType, SCWindow,
};
use studio_core::encoder::BUNDLE_ID;
use studio_core::sources;

struct Slots {
    picture: Mutex<Option<CFRetained<CVPixelBuffer>>>,
    sound: Option<Feed>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StudioEncoderCaptureOutput"]
    #[ivars = Slots]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind == SCStreamOutputType::Audio {
                if let (Some(feed), Some(pcm)) = (&self.ivars().sound, sound::pcm(sample)) {
                    sound::push(feed, &pcm);
                }
                return;
            }
            // Frames where nothing changed carry no picture: keep the last one.
            if let Some(buffer) = unsafe { sample.image_buffer() } {
                *self.ivars().picture.lock().unwrap() = Some(buffer);
            }
        }
    }
);

/// The pids of the Studio apps a display's filter leaves out.
type Pids = Arc<Mutex<Vec<i32>>>;

/// The size a window is captured at.
type Size = Arc<Mutex<(usize, usize)>>;

pub struct Capture {
    /// Why the system sound isn't captured, when it was asked for and the
    /// picture started without it.
    pub sound_error: Option<String>,
    stream: Retained<SCStream>,
    output: Retained<Output>,
    /// The display captured with Studio's apps left out, and the pids of
    /// those apps, for [`Capture::refresh`]. None for a window, or a test
    /// that keeps Studio in.
    display: Option<(Retained<SCDisplay>, Pids)>,
    /// A window's id and the size it's captured at, for [`Capture::refresh`]
    /// to follow a resize.
    window: Option<(u32, Size)>,
    /// The canvas to cover or fit, and whether the sound is captured.
    canvas: (usize, usize),
    sound: bool,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Capture {
    /// Starts capturing `screen` (`display:<n>` or `window:<app>`) at its
    /// own shape, covering `width`×`height` for a display and fitted
    /// inside it for a window (see [`size`]), and the system sound into `sound` if
    /// given (leaving out this app's own). Every mockingbird-studio
    /// window is left out unless `ours` says to keep them, as a test
    /// does. Never asks for Screen Recording: without it, this fails and
    /// says so.
    pub fn start(
        screen: &str,
        width: usize,
        height: usize,
        sound: Option<Feed>,
        ours: bool,
    ) -> Result<Capture, String> {
        if !CGPreflightScreenCaptureAccess() {
            return Err("Screen Recording isn't allowed for this app. Allow it in System Settings, Privacy & Security, Screen & System Audio Recording.".into());
        }
        // Opens this process's connection to the window server: a window
        // filter asserts on a process that hasn't one yet.
        CGMainDisplayID();
        let content = shareable_content()?;
        // The filter, the size of what it captures, in points, and the
        // display with the Studio apps left out.
        let (filter, size, display, window_id) = match screen.split_once(':') {
            Some(("display", n)) => {
                let id = n
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| sources::display_ids().get(n.wrapping_sub(1)).copied())
                    .ok_or(format!("there's no {}", sources::screen_name(screen)))?;
                let display = unsafe { content.displays() }
                    .iter()
                    .find(|d| unsafe { d.displayID() } == id)
                    .ok_or(format!(
                        "{} isn't in ScreenCaptureKit's list",
                        sources::screen_name(screen)
                    ))?;
                let left_out = if ours { vec![] } else { studio_apps(&content) };
                let filter = display_filter(&display, &left_out);
                let size = unsafe { (display.width() as f64, display.height() as f64) };
                let pids = Arc::new(Mutex::new(pids(&left_out)));
                (filter, size, (!ours).then_some((display, pids)), None)
            }
            Some(("window", app)) => {
                let area = |w: &SCWindow| {
                    let f = unsafe { w.frame() };
                    f.size.width * f.size.height
                };
                let window = unsafe { content.windows() }
                    .iter()
                    .filter(|w| unsafe {
                        w.windowLayer() == 0
                            && w.isOnScreen()
                            && w.owningApplication().is_some_and(|a| {
                                a.applicationName().to_string() == app && (ours || !is_studio(&a))
                            })
                    })
                    .max_by(|a, b| area(a).total_cmp(&area(b)))
                    .ok_or(format!("{app} has no window on screen"))?;
                let filter = unsafe {
                    SCContentFilter::initWithDesktopIndependentWindow(
                        SCContentFilter::alloc(),
                        &window,
                    )
                };
                let f = unsafe { window.frame() };
                let id = unsafe { window.windowID() };
                (filter, (f.size.width, f.size.height), None, Some(id))
            }
            _ => return Err(format!("{screen:?} isn't display:<n> or window:<app>")),
        };

        // Its own shape, no border: the compositor fits or fills it.
        let captured = self::size(
            size.0,
            size.1,
            width,
            height,
            screen.starts_with("display:"),
        );
        let config = configuration(captured, sound.is_some());

        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                None,
            )
        };
        let wants_sound = sound.is_some();
        let output = Output::alloc().set_ivars(Slots {
            picture: Mutex::new(None),
            sound,
        });
        let output: Retained<Output> = unsafe { msg_send![super(output), init] };
        let queue = DispatchQueue::new("dev.mockingbird.studio.capture", None);
        let add = |kind| {
            unsafe {
                stream.addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    kind,
                    Some(&queue),
                )
            }
            .map_err(|e| e.localizedDescription().to_string())
        };
        add(SCStreamOutputType::Screen)
            .map_err(|e| format!("couldn't add the capture output: {e}"))?;
        // The picture goes on without the system sound.
        let sound_error = wants_sound
            .then(|| add(SCStreamOutputType::Audio).err())
            .flatten()
            .map(|e| format!("The system sound couldn't be captured: {e}"));

        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |err: *mut NSError| {
            let _ = tx.send(unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
        if let Some(e) = rx.recv().map_err(|_| "capture never started")? {
            return Err(format!("capture didn't start: {e}"));
        }
        Ok(Capture {
            sound_error,
            stream,
            output,
            display,
            window: window_id.map(|id| (id, Arc::new(Mutex::new(captured)))),
            canvas: (width, height),
            sound: wants_sound,
            _queue: queue,
        })
    }

    /// Looks again for Studio's apps, and when they've changed, such as
    /// Studio's window or the card opened after the capture started, gives
    /// the stream a filter that leaves them out too. For a window, looks at
    /// its size, and when it's been resized captures it at its new shape,
    /// so the picture is never squashed. Doesn't wait: the answer comes on
    /// ScreenCaptureKit's queue.
    pub fn refresh(&self) {
        if let Some((id, last)) = self.window.clone() {
            let stream = self.stream.clone();
            let ((width, height), sound) = (self.canvas, self.sound);
            let done = RcBlock::new(move |content: *mut SCShareableContent, _: *mut NSError| {
                let Some(content) = (unsafe { content.as_ref() }) else {
                    return;
                };
                let Some(w) = unsafe { content.windows() }
                    .iter()
                    .find(|w| unsafe { w.windowID() } == id)
                else {
                    return;
                };
                let f = unsafe { w.frame() };
                let now = size(f.size.width, f.size.height, width, height, false);
                let mut last = last.lock().unwrap();
                if *last != now {
                    *last = now;
                    let config = configuration(now, sound);
                    unsafe { stream.updateConfiguration_completionHandler(&config, None) };
                }
            });
            unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&done) };
            return;
        }
        let Some((display, last)) = self.display.clone() else {
            return;
        };
        let stream = self.stream.clone();
        let done = RcBlock::new(move |content: *mut SCShareableContent, _: *mut NSError| {
            let Some(content) = (unsafe { content.as_ref() }) else {
                return;
            };
            let apps = studio_apps(content);
            let now = pids(&apps);
            let mut last = last.lock().unwrap();
            if *last != now {
                *last = now;
                let filter = display_filter(&display, &apps);
                unsafe { stream.updateContentFilter_completionHandler(&filter, None) };
            }
        });
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&done) };
    }

    /// The newest frame, if one has arrived.
    pub fn latest(&self) -> Option<CFRetained<CVPixelBuffer>> {
        self.output.ivars().picture.lock().unwrap().clone()
    }

    /// Waits up to 5 seconds for the first frame.
    pub fn first(&self) -> Result<CFRetained<CVPixelBuffer>, String> {
        let waited = Instant::now();
        loop {
            if let Some(f) = self.latest() {
                return Ok(f);
            }
            if waited.elapsed() > Duration::from_secs(5) {
                return Err("no frame from the screen in 5 seconds".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The capture's settings: `size`, the screen's pixel format at 30 frames
/// a second, the cursor, and the system sound if `sound`.
fn configuration(size: (usize, usize), sound: bool) -> Retained<SCStreamConfiguration> {
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(size.0);
        config.setHeight(size.1);
        config.setScalesToFit(true);
        config.setPreservesAspectRatio(true);
        config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        config.setMinimumFrameInterval(CMTime::new(1, 30));
        config.setQueueDepth(5);
        config.setShowsCursor(true);
        if sound {
            config.setCapturesAudio(true);
            config.setSampleRate(sound::RATE as isize);
            config.setChannelCount(2);
            config.setExcludesCurrentProcessAudio(true);
        }
    }
    config
}

/// The size to capture a `sw`×`sh` source at, in even pixels: its own
/// shape, scaled to cover `width`×`height` for a display (a 16:10 display
/// comes at 1920×1200 for a 1920×1080 canvas, so filling it only crops)
/// or to fit inside it for a window, which is never cropped. Never more
/// than twice the canvas on a side, so an odd shape can't ask for a huge
/// buffer.
pub fn size(sw: f64, sh: f64, width: usize, height: usize, cover: bool) -> (usize, usize) {
    let (sx, sy) = (width as f64 / sw, height as f64 / sh);
    let s = if cover { sx.max(sy) } else { sx.min(sy) };
    let s = s.min(2.0 * sx).min(2.0 * sy);
    let even = |v: f64| ((v / 2.0).round() as usize * 2).max(2);
    (even(sw * s), even(sh * s))
}

/// The running mockingbird-studio apps.
fn studio_apps(content: &SCShareableContent) -> Vec<Retained<SCRunningApplication>> {
    unsafe { content.applications() }
        .iter()
        .filter(|a| is_studio(a))
        .collect()
}

fn pids(apps: &[Retained<SCRunningApplication>]) -> Vec<i32> {
    let mut p: Vec<i32> = apps.iter().map(|a| unsafe { a.processID() }).collect();
    p.sort();
    p
}

/// `display` with `left_out`'s windows left out.
fn display_filter(
    display: &SCDisplay,
    left_out: &[Retained<SCRunningApplication>],
) -> Retained<SCContentFilter> {
    unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            display,
            &NSArray::from_retained_slice(left_out),
            &NSArray::<SCWindow>::new(),
        )
    }
}

/// Whether an app is a mockingbird-studio process: this one, a bundle's,
/// or a bare binary's.
fn is_studio(a: &SCRunningApplication) -> bool {
    unsafe {
        a.processID() == std::process::id() as i32
            || a.bundleIdentifier().to_string().starts_with(BUNDLE_ID)
            || sources::is_ours(&a.applicationName().to_string())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |_: *mut NSError| {
            let _ = tx.send(());
        });
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        let _ = rx.recv();
    }
}

fn shareable_content() -> Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
        let reply = match unsafe { Retained::retain(content) } {
            Some(c) => Ok(c),
            None => Err(unsafe { err.as_ref() }
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_default()),
        };
        let _ = tx.send(reply);
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&done) };
    rx.recv()
        .map_err(|_| "ScreenCaptureKit never answered".to_string())?
        .map_err(|e| format!("couldn't list what can be captured: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_is_captured_at_its_own_shape() {
        // A 16:10 display covers 16:9 by its width, and fills it by cropping.
        assert_eq!(size(1512.0, 945.0, 1920, 1080, true), (1920, 1200));
        assert_eq!(size(1920.0, 1080.0, 1920, 1080, true), (1920, 1080));
        // A portrait window fits inside it, whole.
        assert_eq!(size(800.0, 1000.0, 1920, 1080, false), (864, 1080));
        // A very narrow one too, and a wide one by its width.
        assert_eq!(size(100.0, 1000.0, 1920, 1080, false), (108, 1080));
        assert_eq!(size(3000.0, 1000.0, 1920, 1080, false), (1920, 640));
        // Covering never asks for more than twice the canvas on a side.
        assert_eq!(size(100.0, 1000.0, 1920, 1080, true), (216, 2160));
    }
}

//! Capture of one display or one window with ScreenCaptureKit, at the
//! canvas's size, and of the system sound if asked. Every window of a
//! mockingbird-studio process is left out. The newest frame waits in a slot for the compositor, so a slow
//! frame never queues up behind another. The sound goes to a feed for the
//! mixer (sound.rs).

use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::compose;
use crate::sound::{self, Feed};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGMainDisplayID, CGPreflightScreenCaptureAccess};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{CVPixelBuffer, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRunningApplication, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamOutput, SCStreamOutputType, SCWindow,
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

pub struct Capture {
    /// Why the system sound isn't captured, when it was asked for and the
    /// picture started without it.
    pub sound_error: Option<String>,
    stream: Retained<SCStream>,
    output: Retained<Output>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Capture {
    /// Starts capturing `screen` (`display:<n>` or `window:<app>`) into
    /// `width`×`height`, fitted, and the system sound into `sound` if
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
        // The filter, and the size of what it captures, in points.
        let (filter, size) = match screen.split_once(':') {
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
                let left_out: Vec<_> = unsafe { content.applications() }
                    .iter()
                    .filter(|a| !ours && is_studio(a))
                    .collect();
                let filter = unsafe {
                    SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                        SCContentFilter::alloc(),
                        &display,
                        &NSArray::from_retained_slice(&left_out),
                        &NSArray::<SCWindow>::new(),
                    )
                };
                let size = unsafe { (display.width() as f64, display.height() as f64) };
                (filter, size)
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
                (filter, (f.size.width, f.size.height))
            }
            _ => return Err(format!("{screen:?} isn't display:<n> or window:<app>")),
        };

        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(width);
            config.setHeight(height);
            // Fitted and centred on the canvas, black round it.
            config.setScalesToFit(true);
            config.setPreservesAspectRatio(true);
            let (scale, x, y) = compose::place(
                size.0,
                size.1,
                compose::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: width as f64,
                    h: height as f64,
                },
                false,
            );
            config.setDestinationRect(CGRect::new(
                CGPoint::new(x, y),
                CGSize::new(size.0 * scale, size.1 * scale),
            ));
            config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            config.setMinimumFrameInterval(CMTime::new(1, 30));
            config.setQueueDepth(5);
            config.setShowsCursor(true);
            if sound.is_some() {
                config.setCapturesAudio(true);
                config.setSampleRate(sound::RATE as isize);
                config.setChannelCount(2);
                config.setExcludesCurrentProcessAudio(true);
            }
        }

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
            _queue: queue,
        })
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

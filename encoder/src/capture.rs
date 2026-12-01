//! Capture of one display with ScreenCaptureKit, and of the system sound
//! if asked. The newest frame waits in a slot for the compositor, so a slow
//! frame never queues up behind another. The sound goes to a feed for the
//! mixer (sound.rs).

use std::sync::{Mutex, mpsc};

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
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
    SCStreamOutputType, SCWindow,
};

/// The bundle's identifier (scripts/bundle.sh). Every window of a
/// mockingbird-studio process is left out of the capture.
const BUNDLE_ID: &str = "dev.mockingbird.studio";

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

pub struct Display {
    /// Why the system sound isn't captured, when it was asked for and the
    /// picture started without it.
    pub sound_error: Option<String>,
    stream: Retained<SCStream>,
    output: Retained<Output>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Display {
    /// Starts capturing the main display at `width` pixels wide, and the
    /// system sound into `sound` if given (leaving out this app's own).
    /// Never asks for Screen Recording: without it, this fails and says so.
    pub fn start(width: usize, sound: Option<Feed>) -> Result<Display, String> {
        if !CGPreflightScreenCaptureAccess() {
            return Err("Screen Recording isn't allowed for this app. Allow it in System Settings, Privacy & Security, Screen & System Audio Recording.".into());
        }
        let content = shareable_content()?;
        let main = CGMainDisplayID();
        let display = unsafe { content.displays() }
            .iter()
            .find(|d| unsafe { d.displayID() } == main)
            .ok_or("the main display isn't in ScreenCaptureKit's list")?;
        let own = std::process::id() as i32;
        let ours: Vec<_> = unsafe { content.applications() }
            .iter()
            .filter(|a| unsafe {
                a.processID() == own || a.bundleIdentifier().to_string() == BUNDLE_ID
            })
            .collect();
        let ours = NSArray::from_retained_slice(&ours);
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                &display,
                &ours,
                &NSArray::<SCWindow>::new(),
            )
        };

        let (w, h) = unsafe { (display.width() as usize, display.height() as usize) };
        let height = (width * h / w) & !1;
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(width);
            config.setHeight(height);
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
        Ok(Display {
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
}

impl Drop for Display {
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

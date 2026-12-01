//! The camera through AVFoundation. As with the screen, the newest frame
//! waits in a slot for the compositor.

use std::sync::Mutex;

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureOutput, AVCaptureSession, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::CVPixelBuffer;
use objc2_foundation::{NSObject, NSObjectProtocol};

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StudioEncoderCameraOutput"]
    #[ivars = Mutex<Option<CFRetained<CVPixelBuffer>>>]
    struct CameraOutput;

    unsafe impl NSObjectProtocol for CameraOutput {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for CameraOutput {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            if let Some(buffer) = unsafe { sample.image_buffer() } {
                *self.ivars().lock().unwrap() = Some(buffer);
            }
        }
    }
);

/// The camera, captured while this lives.
pub struct Camera {
    session: Retained<AVCaptureSession>,
    output: Retained<CameraOutput>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Camera {
    /// Starts the camera macOS calls `name`. Never asks for permission:
    /// without it, this fails and says so.
    pub fn start(name: &str) -> Result<Camera, String> {
        let video = unsafe { AVMediaTypeVideo }.ok_or("AVFoundation has no video")?;
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) } {
            AVAuthorizationStatus::Authorized => {}
            AVAuthorizationStatus::NotDetermined => {
                return Err(
                    "macOS hasn't been asked to allow the camera yet, so there's no camera.".into(),
                );
            }
            AVAuthorizationStatus::Denied => {
                return Err("The camera isn't allowed for this app. Allow it in System Settings, Privacy & Security, Camera.".into());
            }
            _ => {
                return Err(
                    "The camera is blocked on this Mac by a profile or Screen Time.".into(),
                );
            }
        }
        #[allow(deprecated)]
        let devices = unsafe { AVCaptureDevice::devicesWithMediaType(video) };
        let device = devices
            .iter()
            .find(|d| unsafe { d.localizedName() }.to_string() == name)
            .ok_or(format!("There's no camera called {name:?} on this Mac."))?;
        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
            .map_err(|e| format!("can't open {name}: {}", e.localizedDescription()))?;
        let session = unsafe { AVCaptureSession::new() };
        let out = unsafe { AVCaptureVideoDataOutput::new() };
        let output = CameraOutput::alloc().set_ivars(Mutex::new(None));
        let output: Retained<CameraOutput> = unsafe { msg_send![super(output), init] };
        let queue = DispatchQueue::new("dev.mockingbird.studio.camera", None);
        unsafe {
            out.setAlwaysDiscardsLateVideoFrames(true);
            out.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*output)),
                Some(&queue),
            );
            if !session.canAddInput(&input) || !session.canAddOutput(&out) {
                return Err(format!("can't capture from {name}"));
            }
            session.addInput(&input);
            session.addOutput(&out);
            session.startRunning();
        }
        Ok(Camera {
            session,
            output,
            _queue: queue,
        })
    }

    /// The newest frame, if one has arrived.
    pub fn latest(&self) -> Option<CFRetained<CVPixelBuffer>> {
        self.output.ivars().lock().unwrap().clone()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        unsafe { self.session.stopRunning() };
    }
}

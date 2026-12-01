//! One VideoToolbox H.264 session per layout: hardware, real time, no
//! B-frames, a keyframe every 2 seconds, and one on demand when an output
//! connects. What comes out is counted, and
//! kept for the recording when asked (`keep`); otherwise thrown away.

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{CMSampleBuffer, CMTime, kCMTimeInvalid, kCMVideoCodecType_H264};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferPool, kCVPixelBufferHeightKey,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTEncodeFrameOptionKey_ForceKeyFrame,
    kVTProfileLevel_H264_High_AutoLevel,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
};

pub const FPS: i32 = 30;

/// Invalidates the session when dropped, so the callback stops before
/// `out` is freed, even when `Encoder::new` fails after creating it.
struct Session(CFRetained<VTCompressionSession>);

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { self.0.invalidate() };
    }
}

impl std::ops::Deref for Session {
    type Target = VTCompressionSession;
    fn deref(&self) -> &VTCompressionSession {
        &self.0
    }
}

/// What the callback writes to.
#[derive(Default)]
struct Out {
    /// Frames the encoder handed back.
    made: AtomicU64,
    keep: AtomicBool,
    kept: Mutex<Vec<CFRetained<CMSampleBuffer>>>,
}

pub struct Encoder {
    // Dropped before `out`: fields drop in order.
    session: Session,
    pool: CFRetained<CVPixelBufferPool>,
    /// Boxed so the callback's pointer stays put.
    out: Box<Out>,
    /// The next frame is to be a keyframe.
    key_next: AtomicBool,
}

unsafe extern "C-unwind" fn on_frame(
    out: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    _flags: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    let Some(sample) = NonNull::new(sample).filter(|_| status == 0) else {
        return;
    };
    let out = unsafe { &*(out as *const Out) };
    out.made.fetch_add(1, Ordering::Relaxed);
    if out.keep.load(Ordering::Relaxed) {
        out.kept
            .lock()
            .unwrap()
            .push(unsafe { CFRetained::retain(sample) });
    }
}

fn num(v: i32) -> CFRetained<CFNumber> {
    CFNumber::new_i32(v)
}

impl Encoder {
    pub fn new(width: usize, height: usize, kbps: i32) -> Result<Encoder, String> {
        let (w, h) = (width as i32, height as i32);
        let spec = CFDictionary::<CFString, CFType>::from_slices(
            &[unsafe { kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder }],
            &[CFBoolean::new(true).as_ref()],
        );
        let surface = CFDictionary::<CFString, CFType>::empty();
        let (format, wn, hn) = (
            num(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32),
            num(w),
            num(h),
        );
        let keys = unsafe {
            [
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
                kCVPixelBufferIOSurfacePropertiesKey,
            ]
        };
        let attrs = CFDictionary::<CFString, CFType>::from_slices(
            &keys,
            &[format.as_ref(), wn.as_ref(), hn.as_ref(), surface.as_ref()],
        );
        let out = Box::<Out>::default();
        let mut made: *mut VTCompressionSession = null_mut();
        let status = unsafe {
            VTCompressionSession::create(
                None,
                w,
                h,
                kCMVideoCodecType_H264,
                Some(spec.as_opaque()),
                Some(attrs.as_opaque()),
                None,
                Some(on_frame),
                &*out as *const Out as *mut c_void,
                NonNull::from(&mut made),
            )
        };
        let session = NonNull::new(made)
            .filter(|_| status == 0)
            .map(|s| Session(unsafe { CFRetained::from_raw(s) }))
            .ok_or(format!(
                "VideoToolbox refused a {w}×{h} H.264 session ({status})"
            ))?;

        let set = |key: &CFString, value: &CFType| {
            let s = unsafe { VTSessionSetProperty(&session, key, Some(value)) };
            if s == 0 {
                Ok(())
            } else {
                Err(format!("couldn't set {key} ({s})"))
            }
        };
        let (bits, rate, gop) = (num(kbps * 1000), num(FPS), num(2));
        unsafe {
            set(kVTCompressionPropertyKey_RealTime, CFBoolean::new(true))?;
            set(
                kVTCompressionPropertyKey_AllowFrameReordering,
                CFBoolean::new(false),
            )?;
            set(
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_High_AutoLevel,
            )?;
            set(kVTCompressionPropertyKey_AverageBitRate, &bits)?;
            set(kVTCompressionPropertyKey_ExpectedFrameRate, &rate)?;
            set(kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, &gop)?;
            session.prepare_to_encode_frames();
        }
        let pool =
            unsafe { session.pixel_buffer_pool() }.ok_or("the session has no pixel buffer pool")?;
        Ok(Encoder {
            session,
            pool,
            out,
            key_next: AtomicBool::new(false),
        })
    }

    /// A buffer from the session's own pool, so the encoder takes it without a copy.
    pub fn buffer(&self) -> Result<CFRetained<CVPixelBuffer>, String> {
        let mut out: *mut CVPixelBuffer = null_mut();
        let status = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, &self.pool, NonNull::from(&mut out))
        };
        NonNull::new(out)
            .filter(|_| status == 0)
            .map(|b| unsafe { CFRetained::from_raw(b) })
            .ok_or(format!("no pixel buffer ({status})"))
    }

    /// Makes the next frame handed over a keyframe.
    pub fn key_next(&self) {
        self.key_next.store(true, Ordering::Relaxed);
    }

    /// Hands frame `n` (on the 30 fps clock) to the encoder.
    pub fn encode(&self, buffer: &CVPixelBuffer, n: u64) -> Result<(), String> {
        let key = self.key_next.swap(false, Ordering::Relaxed).then(|| {
            CFDictionary::<CFString, CFType>::from_slices(
                &[unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }],
                &[CFBoolean::new(true).as_ref()],
            )
        });
        let status = unsafe {
            self.session.encode_frame(
                buffer,
                CMTime::new(n as i64, FPS),
                CMTime::new(1, FPS),
                key.as_ref().map(|k| k.as_opaque()),
                null_mut(),
                null_mut(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("encode failed ({status})"))
        }
    }

    pub fn made(&self) -> u64 {
        self.out.made.load(Ordering::Relaxed)
    }

    /// Keeps what comes out from now on, for `take`, or stops keeping it.
    pub fn keep(&self, on: bool) {
        self.out.keep.store(on, Ordering::Relaxed);
        if !on {
            self.out.kept.lock().unwrap().clear();
        }
    }

    /// The frames kept since the last call, oldest first.
    pub fn take(&self) -> Vec<CFRetained<CMSampleBuffer>> {
        std::mem::take(&mut self.out.kept.lock().unwrap())
    }

    /// Waits for every frame handed over to come out.
    pub fn finish(&self) {
        unsafe {
            self.session.complete_frames(kCMTimeInvalid);
        }
    }
}

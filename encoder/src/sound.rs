//! Sound (docs/ENCODER.md): the microphone through AVFoundation and the
//! system sound through ScreenCaptureKit (capture.rs), or the test source's
//! tick, mixed to one stereo track at 48 kHz and encoded to AAC at 128 kbps
//! once. The frame clock drives it: by frame n, everything up to n × 1600
//! samples is mixed and encoded, so sound and picture keep one clock.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::{Arc, Mutex};

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_audio_toolbox::{
    AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterGetProperty,
    AudioConverterNew, AudioConverterRef, AudioConverterSetProperty,
    kAudioCodecBitRateControlMode_Constant, kAudioCodecPropertyBitRateControlMode,
    kAudioConverterCompressionMagicCookie, kAudioConverterEncodeBitRate,
};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate,
    AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession,
    AVMediaTypeAudio,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioStreamPacketDescription,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagsNativeFloatPacked,
    kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
};
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};

use crate::encode::FPS;

pub const RATE: usize = 48_000;
/// Samples (per channel) in one frame of the clock.
pub const PER_FRAME: usize = RATE / FPS as usize;
/// AAC samples per packet.
pub const PACKET: u64 = 1024;
/// Samples the AAC encoder starts before the sound it was given.
const PRIMING: i64 = 2112;
const KBPS: u32 = 128;
/// A capture is mixed once this much has queued, and after a gap.
const PREBUF: usize = RATE / 20;
/// More queued than this, and it's cut back to `PREBUF`.
// ponytail: a device's clock drifts from the frame clock, and this drops
// (or a gap pads) 50 ms every few minutes. Resample to the queue's length
// if that's ever heard.
const MOST: usize = RATE / 10;
/// A capture whose feed hasn't grown for this many seconds is said to have
/// stopped: unplugged, or sending a format `pcm` can't take.
pub const QUIET_SECONDS: usize = 3;

/// Where a capture's sound waits for the mixer: interleaved stereo.
pub type Feed = Arc<Mutex<VecDeque<f32>>>;

pub fn feed() -> Feed {
    Arc::new(Mutex::new(VecDeque::with_capacity(MOST * 4)))
}

/// A capture's sound as interleaved stereo, if it's 48 kHz 32-bit float
/// (what both captures are asked for), mono or stereo.
pub fn pcm(sample: &CMSampleBuffer) -> Option<Vec<f32>> {
    let desc = unsafe { sample.format_description() }?;
    let asbd = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&desc).as_ref() }?;
    let channels = asbd.mChannelsPerFrame as usize;
    if asbd.mFormatID != kAudioFormatLinearPCM
        || asbd.mFormatFlags & kAudioFormatFlagIsFloat == 0
        || asbd.mBitsPerChannel != 32
        || asbd.mSampleRate != RATE as f64
        || !(1..=2).contains(&channels)
    {
        return None;
    }
    let planar = asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0 && channels == 2;
    let frames = unsafe { sample.num_samples() }.max(0) as usize;
    let mut data = vec![0f32; frames * channels];
    let (per, first) = (
        if planar { frames } else { frames * channels },
        data.as_mut_ptr(),
    );
    let buffer = |at: *mut f32| AudioBuffer {
        mNumberChannels: if planar { 1 } else { channels as u32 },
        mDataByteSize: (per * 4) as u32,
        mData: at as *mut c_void,
    };
    // An AudioBufferList with room for two buffers.
    #[repr(C)]
    struct Two {
        count: u32,
        buffers: [AudioBuffer; 2],
    }
    let mut list = Two {
        count: if planar { 2 } else { 1 },
        buffers: [buffer(first), buffer(unsafe { first.add(per) })],
    };
    if planar {
        list.buffers[1].mData = unsafe { first.add(frames) } as *mut c_void;
    }
    let status = unsafe {
        sample.copy_pcm_data_into_audio_buffer_list(
            0,
            frames as i32,
            NonNull::from(&mut list).cast(),
        )
    };
    if status != 0 {
        return None;
    }
    Some(match (channels, planar) {
        (1, _) => data.iter().flat_map(|&s| [s, s]).collect(),
        (_, false) => data,
        _ => (0..frames)
            .flat_map(|i| [data[i], data[frames + i]])
            .collect(),
    })
}

/// Adds a capture's sound to its feed.
pub fn push(feed: &Feed, pcm: &[f32]) {
    feed.lock().unwrap().extend(pcm);
}

/// One input to the mix.
enum Input {
    /// The test source's tick: 1 kHz for the first tenth of every second,
    /// when the test picture shows its white square. It gets louder and
    /// quieter with the clock's 8-second sweep, so its level moves.
    Tick,
    Capture {
        feed: Feed,
        flowing: bool,
        /// The feed's length after the last call, to see whether it grew.
        last: usize,
        /// Samples of the clock since it last grew.
        quiet: usize,
    },
    Silent,
}

fn tick(i: usize) -> f32 {
    let at = i % RATE;
    if at >= RATE / 10 {
        return 0.0;
    }
    let phase = (i / RATE % 8) as f32 / 8.0;
    let loud = 0.3 + 0.5 * (1.0 - (2.0 * phase - 1.0).abs());
    loud * (std::f32::consts::TAU * 1000.0 * at as f32 / RATE as f32).sin()
}

impl Input {
    /// Adds `out.len() / 2` samples starting at sample `from` into `out`,
    /// and returns their peak.
    fn add(&mut self, from: usize, out: &mut [f32]) -> f32 {
        let mut peak = 0f32;
        match self {
            Input::Silent => {}
            Input::Tick => {
                for (i, pair) in out.chunks_exact_mut(2).enumerate() {
                    let s = tick(from + i);
                    pair[0] += s;
                    pair[1] += s;
                    peak = peak.max(s.abs());
                }
            }
            Input::Capture {
                feed,
                flowing,
                last,
                quiet,
            } => {
                let mut q = feed.lock().unwrap();
                if q.len() > *last {
                    *quiet = 0;
                } else {
                    *quiet += out.len() / 2;
                }
                *flowing |= q.len() >= PREBUF * 2;
                if *flowing {
                    // Only what's beyond this call's need and the queue's
                    // limit, so a late slot's sound is still mixed.
                    if q.len() > out.len() + MOST * 2 {
                        let over = q.len() - out.len() - PREBUF * 2;
                        q.drain(..over);
                    }
                    let n = out.len().min(q.len());
                    for (o, s) in out.iter_mut().zip(q.drain(..n)) {
                        *o += s;
                        peak = peak.max(s.abs());
                    }
                    // Ran dry: wait for `PREBUF` again rather than crackle.
                    *flowing = n == out.len();
                }
                *last = q.len();
            }
        }
        peak
    }
}

/// The mix and its encoder.
pub struct Sound {
    /// The microphone (or the tick) and the system sound.
    inputs: [Input; 2],
    /// Peaks since `levels` was last called.
    peaks: [f32; 2],
    /// Samples (per channel) mixed so far.
    mixed: usize,
    pub aac: Aac,
}

impl Sound {
    /// The tick in the microphone's place, and no system sound.
    pub fn test() -> Result<Sound, String> {
        Sound::new(Input::Tick, Input::Silent)
    }

    /// The captures that started. A missing one is silence.
    pub fn captured(mic: Option<Feed>, system: Option<Feed>) -> Result<Sound, String> {
        let input = |f: Option<Feed>| {
            f.map_or(Input::Silent, |feed| Input::Capture {
                feed,
                flowing: false,
                last: 0,
                quiet: 0,
            })
        };
        Sound::new(input(mic), input(system))
    }

    fn new(mic: Input, system: Input) -> Result<Sound, String> {
        Ok(Sound {
            inputs: [mic, system],
            peaks: [0.0; 2],
            mixed: 0,
            aac: Aac::new()?,
        })
    }

    /// Mixes and encodes everything up to frame `n` of the clock. Returns
    /// the AAC packets that came out.
    pub fn until(&mut self, n: u64) -> Result<Vec<Vec<u8>>, String> {
        let due = n as usize * PER_FRAME;
        if due <= self.mixed {
            return Ok(vec![]);
        }
        let mut mix = vec![0f32; (due - self.mixed) * 2];
        for (input, peak) in self.inputs.iter_mut().zip(&mut self.peaks) {
            *peak = peak.max(input.add(self.mixed, &mut mix));
        }
        mix.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
        self.mixed = due;
        self.aac.encode(&mix, false)
    }

    /// Encodes what's left. Nothing can be encoded after it.
    pub fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
        self.aac.encode(&[], true)
    }

    /// The microphone's and the system sound's peak since the last call, 0 to 1.
    pub fn levels(&mut self) -> [f32; 2] {
        std::mem::take(&mut self.peaks)
    }

    /// Whether the microphone's capture has sent nothing for
    /// `QUIET_SECONDS`.
    pub fn mic_quiet(&self) -> bool {
        matches!(self.inputs[0], Input::Capture { quiet, .. } if quiet >= QUIET_SECONDS * RATE)
    }
}

/// The sample of the clock that AAC packet `k`'s decoded sound starts at.
/// The first packets' is before 0: they hold the priming.
pub fn packet_start(k: u64) -> i64 {
    (k * PACKET) as i64 - PRIMING
}

/// An `OSStatus` of our own: the input proc has nothing more for now.
const WAIT_FOR_MORE: i32 = 1;

/// AudioToolbox's AAC encoder: interleaved stereo float in, one packet of
/// 1024 samples out at a time.
pub struct Aac {
    converter: AudioConverterRef,
    pending: Vec<f32>,
    /// What the converter was last handed. It may read it until it asks
    /// again, so it stays here until then.
    handed: Vec<f32>,
}

struct Give<'a> {
    pcm: &'a [f32],
    at: usize,
    end: bool,
    handed: &'a mut Vec<f32>,
}

unsafe extern "C-unwind" fn give(
    _: AudioConverterRef,
    packets: NonNull<u32>,
    data: NonNull<AudioBufferList>,
    _: *mut *mut AudioStreamPacketDescription,
    user: *mut c_void,
) -> i32 {
    let g = unsafe { &mut *(user as *mut Give) };
    let n = ((g.pcm.len() - g.at) / 2).min(unsafe { *packets.as_ptr() } as usize);
    g.handed.clear();
    g.handed.extend_from_slice(&g.pcm[g.at..g.at + n * 2]);
    g.at += n * 2;
    unsafe {
        *packets.as_ptr() = n as u32;
        let list = &mut *data.as_ptr();
        list.mNumberBuffers = 1;
        list.mBuffers[0] = AudioBuffer {
            mNumberChannels: 2,
            mDataByteSize: (n * 8) as u32,
            mData: g.handed.as_mut_ptr() as *mut c_void,
        };
    }
    // Nothing given and noErr is the end of the stream.
    if n == 0 && !g.end { WAIT_FOR_MORE } else { 0 }
}

pub fn pcm_format() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: RATE as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: 8,
        mFramesPerPacket: 1,
        mBytesPerFrame: 8,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

pub fn aac_format() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: RATE as f64,
        mFormatID: kAudioFormatMPEG4AAC,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 1024,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

impl Aac {
    pub fn new() -> Result<Aac, String> {
        let mut converter: AudioConverterRef = null_mut();
        let status = unsafe {
            AudioConverterNew(
                NonNull::from(&pcm_format()),
                NonNull::from(&aac_format()),
                NonNull::from(&mut converter),
            )
        };
        if status != 0 {
            return Err(format!("AudioToolbox has no AAC encoder ({status})"));
        }
        let aac = Aac {
            converter,
            pending: vec![],
            handed: vec![],
        };
        // Constant bitrate, set before the rate: platforms expect it.
        let set = |id, value: u32| unsafe {
            AudioConverterSetProperty(converter, id, 4, NonNull::from(&value).cast())
        };
        let status = match set(
            kAudioCodecPropertyBitRateControlMode,
            kAudioCodecBitRateControlMode_Constant,
        ) {
            0 => set(kAudioConverterEncodeBitRate, KBPS * 1000),
            s => s,
        };
        if status != 0 {
            return Err(format!(
                "the AAC encoder refused {KBPS} kbps constant ({status})"
            ));
        }
        Ok(aac)
    }

    /// Encodes `pcm` (interleaved stereo) and returns the packets that came
    /// out. With `end`, also encodes everything held back; nothing can be
    /// encoded after that.
    pub fn encode(&mut self, pcm: &[f32], end: bool) -> Result<Vec<Vec<u8>>, String> {
        self.pending.extend_from_slice(pcm);
        let mut g = Give {
            pcm: &self.pending,
            at: 0,
            end,
            handed: &mut self.handed,
        };
        let mut packets = vec![];
        loop {
            let mut out = [0u8; 2048];
            let mut desc: AudioStreamPacketDescription = unsafe { std::mem::zeroed() };
            let mut count = 1u32;
            let mut list = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: 2,
                    mDataByteSize: out.len() as u32,
                    mData: out.as_mut_ptr() as *mut c_void,
                }],
            };
            let status = unsafe {
                AudioConverterFillComplexBuffer(
                    self.converter,
                    Some(give),
                    &mut g as *mut Give as *mut c_void,
                    NonNull::from(&mut count),
                    NonNull::from(&mut list),
                    &mut desc,
                )
            };
            if count == 1 {
                packets.push(out[..list.mBuffers[0].mDataByteSize as usize].to_vec());
            }
            match status {
                0 if count == 1 => {}
                0 | WAIT_FOR_MORE => break,
                s => return Err(format!("the AAC encoder failed ({s})")),
            }
        }
        let used = g.at;
        self.pending.drain(..used);
        Ok(packets)
    }

    /// The encoder's magic cookie, an MPEG-4 ES descriptor that holds its
    /// AudioSpecificConfig (send.rs takes it out), which the
    /// recording (M9-3) and FLV's sequence header (M10) carry.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn cookie(&self) -> Vec<u8> {
        let mut cookie = vec![0u8; 256];
        let mut size = cookie.len() as u32;
        let status = unsafe {
            AudioConverterGetProperty(
                self.converter,
                kAudioConverterCompressionMagicCookie,
                NonNull::from(&mut size),
                NonNull::new(cookie.as_mut_ptr() as *mut c_void).expect("a buffer"),
            )
        };
        cookie.truncate(if status == 0 { size as usize } else { 0 });
        cookie
    }
}

impl Drop for Aac {
    fn drop(&mut self) {
        unsafe { AudioConverterDispose(self.converter) };
    }
}

/// Whether the microphone may be used, asked without making a prompt
/// appear. Debug builds take `MOCKINGBIRD_STUDIO_MIC_PERMISSION` (allowed,
/// unasked or refused) in place of macOS's answer.
pub fn mic_allowed() -> Result<(), String> {
    let fake = std::env::var("MOCKINGBIRD_STUDIO_MIC_PERMISSION")
        .ok()
        .filter(|_| cfg!(debug_assertions));
    let status = match fake.as_deref() {
        Some("allowed") => AVAuthorizationStatus::Authorized,
        Some("unasked") => AVAuthorizationStatus::NotDetermined,
        Some("refused") => AVAuthorizationStatus::Denied,
        _ => match unsafe { AVMediaTypeAudio } {
            Some(audio) => unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) },
            None => AVAuthorizationStatus::Restricted,
        },
    };
    match status {
        AVAuthorizationStatus::Authorized => Ok(()),
        AVAuthorizationStatus::NotDetermined => Err(
            "macOS hasn't been asked to allow the microphone yet, so there's no microphone.".into(),
        ),
        AVAuthorizationStatus::Denied => Err("The microphone isn't allowed for this app. Allow it in System Settings, Privacy & Security, Microphone.".into()),
        _ => Err("The microphone is blocked on this Mac by a profile or Screen Time.".into()),
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StudioEncoderMicOutput"]
    #[ivars = Feed]
    struct MicOutput;

    unsafe impl NSObjectProtocol for MicOutput {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for MicOutput {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            if let Some(pcm) = pcm(sample) {
                push(self.ivars(), &pcm);
            }
        }
    }
);

/// The microphone, captured into a feed while this lives.
pub struct Mic {
    session: Retained<AVCaptureSession>,
    _output: Retained<MicOutput>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Mic {
    /// Starts the microphone macOS calls `name`. Never asks for
    /// permission: without it, this fails and says so.
    pub fn start(name: &str, feed: Feed) -> Result<Mic, String> {
        mic_allowed()?;
        let audio = unsafe { AVMediaTypeAudio }.ok_or("AVFoundation has no audio")?;
        // The discovery session needs a device type per kind of microphone;
        // this lists every one.
        #[allow(deprecated)]
        let devices = unsafe { AVCaptureDevice::devicesWithMediaType(audio) };
        let device = devices
            .iter()
            .find(|d| unsafe { d.localizedName() }.to_string() == name)
            .ok_or(format!(
                "There's no microphone called {name:?} on this Mac."
            ))?;
        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
            .map_err(|e| format!("can't open {name}: {}", e.localizedDescription()))?;
        let session = unsafe { AVCaptureSession::new() };
        let out = unsafe { AVCaptureAudioDataOutput::new() };
        let keys = [
            "AVFormatIDKey",
            "AVSampleRateKey",
            "AVNumberOfChannelsKey",
            "AVLinearPCMBitDepthKey",
            "AVLinearPCMIsFloatKey",
            "AVLinearPCMIsNonInterleaved",
            "AVLinearPCMIsBigEndianKey",
        ]
        .map(NSString::from_str);
        let values = [
            NSNumber::new_u32(kAudioFormatLinearPCM),
            NSNumber::new_f64(RATE as f64),
            NSNumber::new_u32(2),
            NSNumber::new_u32(32),
            NSNumber::new_bool(true),
            NSNumber::new_bool(true),
            NSNumber::new_bool(false),
        ];
        let keys: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
        let values: Vec<&AnyObject> = values.iter().map(|v| v.as_ref()).collect();
        let settings = NSDictionary::from_slices(&keys, &values);
        let output = MicOutput::alloc().set_ivars(feed);
        let output: Retained<MicOutput> = unsafe { msg_send![super(output), init] };
        let queue = DispatchQueue::new("dev.mockingbird.studio.mic", None);
        unsafe {
            out.setAudioSettings(Some(&settings));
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
        Ok(Mic {
            session,
            _output: output,
            _queue: queue,
        })
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        unsafe { self.session.stopRunning() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_audio_toolbox::kAudioConverterDecompressionMagicCookie;

    struct Take<'a> {
        packets: &'a [Vec<u8>],
        next: usize,
        desc: AudioStreamPacketDescription,
    }

    unsafe extern "C-unwind" fn take(
        _: AudioConverterRef,
        count: NonNull<u32>,
        data: NonNull<AudioBufferList>,
        desc: *mut *mut AudioStreamPacketDescription,
        user: *mut c_void,
    ) -> i32 {
        let t = unsafe { &mut *(user as *mut Take) };
        let Some(p) = t.packets.get(t.next) else {
            unsafe { *count.as_ptr() = 0 };
            return 0;
        };
        t.next += 1;
        t.desc = AudioStreamPacketDescription {
            mStartOffset: 0,
            mVariableFramesInPacket: 0,
            mDataByteSize: p.len() as u32,
        };
        unsafe {
            *count.as_ptr() = 1;
            (*data.as_ptr()).mBuffers[0] = AudioBuffer {
                mNumberChannels: 2,
                mDataByteSize: p.len() as u32,
                mData: p.as_ptr() as *mut c_void,
            };
            if !desc.is_null() {
                *desc = &mut t.desc;
            }
        }
        0
    }

    /// Decodes AAC packets back to interleaved stereo with AudioToolbox.
    fn decode(packets: &[Vec<u8>], cookie: &[u8]) -> Vec<f32> {
        let mut converter: AudioConverterRef = null_mut();
        assert_eq!(
            unsafe {
                AudioConverterNew(
                    NonNull::from(&aac_format()),
                    NonNull::from(&pcm_format()),
                    NonNull::from(&mut converter),
                )
            },
            0
        );
        unsafe {
            AudioConverterSetProperty(
                converter,
                kAudioConverterDecompressionMagicCookie,
                cookie.len() as u32,
                NonNull::new(cookie.as_ptr() as *mut c_void).unwrap(),
            )
        };
        let mut t = Take {
            packets,
            next: 0,
            desc: unsafe { std::mem::zeroed() },
        };
        let mut pcm = vec![];
        loop {
            let mut out = vec![0f32; 1024 * 2];
            let mut count = 1024u32;
            let mut list = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: 2,
                    mDataByteSize: (out.len() * 4) as u32,
                    mData: out.as_mut_ptr() as *mut c_void,
                }],
            };
            let status = unsafe {
                AudioConverterFillComplexBuffer(
                    converter,
                    Some(take),
                    &mut t as *mut Take as *mut c_void,
                    NonNull::from(&mut count),
                    NonNull::from(&mut list),
                    null_mut(),
                )
            };
            assert_eq!(status, 0, "decoding failed");
            if count == 0 {
                break;
            }
            pcm.extend_from_slice(&out[..count as usize * 2]);
        }
        unsafe { AudioConverterDispose(converter) };
        pcm
    }

    /// Issue #145: 60 seconds of the tick, encoded the way the encoder
    /// does it (a frame of the clock at a time), decoded, is 60 seconds
    /// long within 50 ms and ticks once a second on the second. The clock
    /// runs as fast as it can, so this needs no minute.
    #[test]
    fn sixty_seconds_of_the_tick_come_back() {
        let mut sound = Sound::test().unwrap();
        let mut packets = vec![];
        for n in 1..=60 * FPS as u64 {
            packets.extend(sound.until(n).unwrap());
        }
        packets.extend(sound.finish().unwrap());
        let pcm = decode(&packets, &sound.aac.cookie());
        let left: Vec<f32> = pcm
            .iter()
            .step_by(2)
            .skip(PRIMING as usize)
            .copied()
            .collect();
        let length = left.len() as f64 / RATE as f64;
        assert!(
            (length - 60.0).abs() <= 0.050,
            "decoded {length:.4} s from 60 s"
        );
        let mut worst = 0f64;
        for k in 0..60 {
            let second = k * RATE;
            let onset = left[second.saturating_sub(RATE / 20)..]
                .iter()
                .position(|s| s.abs() > 0.15)
                .map(|p| p as f64 + second.saturating_sub(RATE / 20) as f64);
            let onset = onset.unwrap_or_else(|| panic!("no tick in second {k}"));
            let off_ms = (onset - second as f64) * 1000.0 / RATE as f64;
            assert!(
                off_ms.abs() < 2.0,
                "second {k}'s tick is {off_ms:.2} ms off"
            );
            worst = worst.max(off_ms.abs());
            let quiet = left[second + RATE / 5..second + RATE * 9 / 10]
                .iter()
                .fold(0f32, |m, s| m.max(s.abs()));
            assert!(
                quiet < 0.02,
                "second {k} isn't quiet after its tick ({quiet})"
            );
        }
        let bytes: usize = packets.iter().map(Vec::len).sum();
        eprintln!(
            "{} packets, {:.1} kbps, decoded {length:.4} s, 60 ticks, worst {worst:.3} ms off",
            packets.len(),
            bytes as f64 * 8.0 / 60.0 / 1000.0,
        );
    }

    /// A capture is mixed only once `PREBUF` has queued, cut back when too
    /// much has, and its peak is the level.
    #[test]
    fn a_capture_waits_for_enough_and_never_runs_far_behind() {
        let f = feed();
        let mut input = Input::Capture {
            feed: f.clone(),
            flowing: false,
            last: 0,
            quiet: 0,
        };
        let mut out = vec![0f32; PER_FRAME * 2];
        push(&f, &vec![0.5; PREBUF]); // half of PREBUF, in stereo samples
        assert_eq!(input.add(0, &mut out), 0.0);
        assert!(out.iter().all(|&s| s == 0.0));
        push(&f, &vec![0.5; PREBUF]);
        assert_eq!(input.add(0, &mut out), 0.5);
        assert_eq!(f.lock().unwrap().len(), PREBUF * 2 - PER_FRAME * 2);
        push(&f, &vec![0.25; MOST * 4]);
        input.add(0, &mut out);
        assert_eq!(f.lock().unwrap().len(), PREBUF * 2);
    }

    /// Slots skipped by a late frame are mixed from what queued meanwhile,
    /// not cut back as if the capture had run ahead.
    #[test]
    fn a_late_slot_still_mixes_the_sound_that_queued() {
        let f = feed();
        let mut sound = Sound::captured(Some(f.clone()), None).unwrap();
        // Ten slots' worth: loud first, quiet last.
        push(&f, &vec![0.9; PER_FRAME * 10]);
        push(&f, &vec![0.1; PER_FRAME * 10]);
        sound.until(10).unwrap();
        assert_eq!(sound.levels()[0], 0.9);
        assert!(f.lock().unwrap().is_empty());
    }

    /// A microphone that stops sending is noticed after `QUIET_SECONDS`, and
    /// forgiven when it sends again.
    #[test]
    fn a_microphone_that_stops_sending_is_noticed() {
        let f = feed();
        let mut sound = Sound::captured(Some(f.clone()), None).unwrap();
        let second = FPS as u64;
        push(&f, &vec![0.5; PREBUF * 4]);
        sound.until(1).unwrap();
        assert!(!sound.mic_quiet());
        sound.until(1 + QUIET_SECONDS as u64 * second).unwrap();
        assert!(sound.mic_quiet());
        push(&f, &vec![0.5; PER_FRAME * 2]);
        sound.until(2 + QUIET_SECONDS as u64 * second).unwrap();
        assert!(!sound.mic_quiet());
    }
}

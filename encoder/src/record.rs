//! The recording (docs/ENCODER.md, Record): the main layout's H.264 and the
//! AAC, as already encoded for the outputs, written by AVAssetWriter to
//! `recording.mov` in two-second fragments, so a crash or a full disk
//! leaves everything but the last few seconds playable. Nothing is encoded
//! twice: the writer passes the samples through.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{NonNull, null, null_mut};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use block2::RcBlock;
use jiff::{SignedDuration, Timestamp};
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterStatus, AVFileTypeQuickTimeMovie,
    AVMediaTypeAudio, AVMediaTypeVideo,
};
use objc2_core_audio_types::AudioStreamPacketDescription;
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, kCFBooleanTrue,
};
use objc2_core_media::{
    CMAudioFormatDescriptionCreate, CMAudioSampleBufferCreateReadyWithPacketDescriptions,
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSetAttachment, CMTime,
    kCMAttachmentMode_ShouldPropagate, kCMBlockBufferAssureMemoryNowFlag,
    kCMSampleAttachmentKey_NotSync, kCMSampleBufferAttachmentKey_GradualDecoderRefresh,
};
use objc2_foundation::{NSString, NSURL};
use serde_json::{Value, json};

use crate::sound::{Aac, PACKET, RATE, aac_format, packet_start};

pub const FILE: &str = "recording.mov";
/// The recording stops cleanly when less than this is free on its disk:
/// about five minutes of a stream at the default bitrate.
pub const RESERVE: u64 = 256 << 20;
/// Sound packets held while the first keyframe is awaited or the writer is
/// busy: about two seconds.
const HELD: usize = 100;
/// Frames held while the writer is busy: two seconds.
const QUEUED: usize = 60;
/// Sound packets written in one go, so catching up after a long wait doesn't
/// hold up the frame loop: about a second's.
const CATCH_UP: usize = 50;

/// Whether the recording must stop: under `RESERVE` free, or (debug builds,
/// for tests) past a quota of bytes written.
pub fn too_full(free: u64, written: u64, quota: Option<u64>) -> bool {
    free < RESERVE || quota.is_some_and(|q| written >= q)
}

/// Debug builds take `MOCKINGBIRD_STUDIO_RECORD_QUOTA`, in bytes, so a test
/// can stop a recording as a full disk would without filling one.
pub fn quota() -> Option<u64> {
    std::env::var("MOCKINGBIRD_STUDIO_RECORD_QUOTA")
        .ok()
        .and_then(|q| q.parse().ok())
        .filter(|_| cfg!(debug_assertions))
}

/// Bytes free on the disk that holds `path`, to this user.
pub fn free(path: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize)
}

fn seconds(t: CMTime) -> f64 {
    t.value as f64 / t.timescale as f64
}

/// Whether an encoded frame can start a file: a keyframe.
pub(crate) fn keyframe(s: &CMSampleBuffer) -> bool {
    let Some(list) = (unsafe { s.sample_attachments_array(false) }) else {
        return true;
    };
    if list.count() == 0 {
        return true;
    }
    let first = unsafe { list.value_at_index(0) } as *const CFDictionary;
    let not_sync = unsafe { (*first).value(kCMSampleAttachmentKey_NotSync as *const _ as _) };
    let yes = unsafe { kCFBooleanTrue }.map_or(null(), |t| t as *const CFBoolean as *const c_void);
    not_sync.is_null() || not_sync != yes
}

struct Writer {
    writer: Retained<AVAssetWriter>,
    video: Retained<AVAssetWriterInput>,
    audio: Option<Retained<AVAssetWriterInput>>,
}

fn input(
    kind: Option<&'static NSString>,
    format: &CMFormatDescription,
) -> Result<Retained<AVAssetWriterInput>, String> {
    let kind = kind.ok_or("AVFoundation has no such media type")?;
    let i = unsafe {
        AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings_sourceFormatHint(
            kind,
            None,
            Some(format),
        )
    };
    unsafe { i.setExpectsMediaDataInRealTime(true) };
    Ok(i)
}

impl Writer {
    fn start(
        path: &Path,
        video: &CMFormatDescription,
        audio: Option<&CMFormatDescription>,
        at: CMTime,
    ) -> Result<Writer, String> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let kind = unsafe { AVFileTypeQuickTimeMovie }.ok_or("no QuickTime file type")?;
        let writer = unsafe { AVAssetWriter::assetWriterWithURL_fileType_error(&url, kind) }
            .map_err(|e| {
                format!(
                    "can't write {}: {}",
                    path.display(),
                    e.localizedDescription()
                )
            })?;
        unsafe { writer.setMovieFragmentInterval(CMTime::new(2, 1)) };
        let video = input(unsafe { AVMediaTypeVideo }, video)?;
        let audio = audio
            .map(|a| input(unsafe { AVMediaTypeAudio }, a))
            .transpose()?;
        for i in std::iter::once(&video).chain(&audio) {
            if !unsafe { writer.canAddInput(i) } {
                return Err("the recording refused a track".into());
            }
            unsafe { writer.addInput(i) };
        }
        let w = Writer {
            writer,
            video,
            audio,
        };
        if !unsafe { w.writer.startWriting() } {
            return Err(w.error());
        }
        unsafe { w.writer.startSessionAtSourceTime(at) };
        Ok(w)
    }

    fn error(&self) -> String {
        unsafe { self.writer.error() }.map_or("the recording failed".into(), |e| {
            format!("the recording failed: {}", e.localizedDescription())
        })
    }

    fn put(&self, input: &AVAssetWriterInput, s: &CMSampleBuffer) -> Result<(), String> {
        if unsafe { input.appendSampleBuffer(s) } {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    /// Writes the end of the file and waits for it.
    fn finish(self) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move || {
            let _ = tx.send(());
        });
        unsafe { self.writer.finishWritingWithCompletionHandler(&done) };
        if rx.recv_timeout(Duration::from_secs(10)).is_err() {
            return Err("the recording took over 10 s to finish".into());
        }
        match unsafe { self.writer.status() } {
            AVAssetWriterStatus::Completed => Ok(()),
            _ => Err(self.error()),
        }
    }
}

/// A writer handed to another thread to finish. AVAssetWriter may be
/// finished from any thread, and nothing else touches it once it's here.
struct Finishing(Writer);

// SAFETY: see above; the frame thread has given the writer up.
unsafe impl Send for Finishing {}

/// Frames on their way to the writer: held while it's busy. Past `QUEUED`,
/// what's held is dropped and so is every frame up to the next keyframe, so
/// no frame is written without the frames it depends on.
struct Queue<T> {
    held: VecDeque<T>,
    skipping: bool,
    dropped: u64,
}

impl<T> Queue<T> {
    fn new() -> Queue<T> {
        Queue {
            held: VecDeque::new(),
            skipping: false,
            dropped: 0,
        }
    }

    fn push(&mut self, frame: T, key: bool) {
        if self.held.len() >= QUEUED {
            self.dropped += self.held.len() as u64;
            self.held.clear();
            self.skipping = true;
        }
        if self.skipping && !key {
            self.dropped += 1;
            return;
        }
        self.skipping = false;
        self.held.push_back(frame);
    }

    /// Writes what's held, oldest first, while `ready` says the writer can
    /// take more.
    fn drain(
        &mut self,
        mut ready: impl FnMut() -> bool,
        mut write: impl FnMut(T) -> Result<(), String>,
    ) -> Result<(), String> {
        while !self.held.is_empty() && ready() {
            write(self.held.pop_front().expect("not empty"))?;
        }
        Ok(())
    }
}

/// Sound packets on their way to the writer: the last `HELD` it hasn't taken.
/// One left out would move all later sound earlier, so silence is written in
/// its place.
#[derive(Default)]
struct Waiting {
    /// (packet number, packet), oldest first.
    held: VecDeque<(u64, Vec<u8>)>,
    /// The first packet number not written yet, once the writer has been
    /// offered one.
    next: Option<u64>,
    /// Packets that left the queue unwritten: the writer was busy for longer
    /// than it holds. While the silence for them is caught up the queue stays
    /// full, so about one more goes for every `CATCH_UP` of silence.
    dropped: u64,
}

impl Waiting {
    fn push(&mut self, k: u64, packet: &[u8]) {
        if self.held.len() == HELD {
            self.held.pop_front();
            // Before the writer was offered any, it's sound from before the
            // file, not a loss.
            self.dropped += self.next.is_some() as u64;
        }
        self.held.push_back((k, packet.to_vec()));
    }

    /// Writes what's held, oldest first, while `ready` says the writer can
    /// take more, up to `CATCH_UP`. `write` gets each number with its packet,
    /// or None where silence goes. Nothing waits for the writer.
    fn drain(
        &mut self,
        ready: impl Fn() -> bool,
        mut write: impl FnMut(u64, Option<&[u8]>) -> Result<(), String>,
    ) -> Result<(), String> {
        for _ in 0..CATCH_UP {
            let Some(&(k, _)) = self.held.front() else {
                break;
            };
            let next = *self.next.get_or_insert(k);
            if !ready() {
                break;
            }
            if next < k {
                write(next, None)?;
            } else {
                let (_, packet) = self.held.pop_front().expect("not empty");
                write(next, Some(&packet))?;
            }
            self.next = Some(next + 1);
        }
        Ok(())
    }
}

/// Whether sound packet `k` is from before a file whose first frame is at
/// `first`. The file starts with the packet before the one that holds that
/// time, to decode it; the writer's edit list hides what comes before.
fn before(k: u64, first: f64) -> bool {
    (packet_start(k) + 2 * PACKET as i64) as f64 <= first * RATE as f64
}

/// A packet of silence, to stand in for one that was lost.
fn silent_packet() -> Result<Vec<u8>, String> {
    Aac::new()?
        .encode(&[0.0; 8 * PACKET as usize], false)?
        .pop()
        .ok_or("the AAC encoder gave no silent packet".into())
}

/// The AAC encoder's format, with its magic cookie.
fn audio_format(cookie: &[u8]) -> Result<CFRetained<CMFormatDescription>, String> {
    let mut out: *const CMFormatDescription = null();
    let status = unsafe {
        CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&aac_format()),
            0,
            null(),
            cookie.len(),
            cookie.as_ptr() as *const c_void,
            None,
            NonNull::from(&mut out),
        )
    };
    NonNull::new(out as *mut CMFormatDescription)
        .filter(|_| status == 0)
        .map(|f| unsafe { CFRetained::from_raw(f) })
        .ok_or(format!("no format for the sound ({status})"))
}

/// One AAC packet as a sample buffer at `at`.
fn audio_sample(
    packet: &[u8],
    format: &CMFormatDescription,
    at: CMTime,
) -> Result<CFRetained<CMSampleBuffer>, String> {
    let len = packet.len();
    let mut block: *mut CMBlockBuffer = null_mut();
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            null_mut(),
            len,
            None,
            null(),
            0,
            len,
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        )
    };
    let block = NonNull::new(block)
        .filter(|_| status == 0)
        .map(|b| unsafe { CFRetained::from_raw(b) })
        .ok_or(format!("no block for a sound packet ({status})"))?;
    let bytes = NonNull::new(packet.as_ptr() as *mut c_void).ok_or("an empty packet")?;
    let status = unsafe { CMBlockBuffer::replace_data_bytes(bytes, &block, 0, len) };
    if status != 0 {
        return Err(format!("can't copy a sound packet ({status})"));
    }
    let desc = AudioStreamPacketDescription {
        mStartOffset: 0,
        mVariableFramesInPacket: 0,
        mDataByteSize: len as u32,
    };
    let mut out: *mut CMSampleBuffer = null_mut();
    let status = unsafe {
        CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            None,
            &block,
            format,
            1,
            at,
            &desc,
            NonNull::from(&mut out),
        )
    };
    let s = NonNull::new(out)
        .filter(|_| status == 0)
        .map(|s| unsafe { CFRetained::from_raw(s) })
        .ok_or(format!("no sample for a sound packet ({status})"))?;
    // Each packet needs the one before it to decode. Told so, the writer
    // states the priming in the file (`sgpd` and the edit list). Not told,
    // it repeats the first packet three times and leaves 2112 samples of
    // priming unsaid: AVFoundation knows to skip them, ffmpeg doesn't.
    // The second key has no constant in the SDK: it's the one AVAssetReader
    // puts on a file's own packets, and the writer ignores the first without
    // it. If a macOS drops it, `the_file_states_the_sounds_priming` fails.
    unsafe {
        CMSetAttachment(
            &s,
            kCMSampleBufferAttachmentKey_GradualDecoderRefresh,
            Some(CFNumber::new_i32(1).as_ref()),
            kCMAttachmentMode_ShouldPropagate,
        );
        CMSetAttachment(
            &s,
            &CFString::from_static_str("IsGradualDecoderRefreshAuthoritative"),
            Some(CFBoolean::new(true).as_ref()),
            kCMAttachmentMode_ShouldPropagate,
        );
    }
    Ok(s)
}

/// A recording being written. It starts at the first keyframe handed to
/// it; sound before that is held, then written from that frame on.
pub struct Recorder {
    pub path: PathBuf,
    audio_format: Option<CFRetained<CMFormatDescription>>,
    writer: Option<Writer>,
    /// The first frame's time on the encoder's clock, in seconds.
    first: Option<f64>,
    /// The end of the last frame written, on the same clock.
    last: f64,
    /// Frames waiting for the writer.
    queue: Queue<CFRetained<CMSampleBuffer>>,
    /// Sound waiting for the writer.
    sound: Waiting,
    /// A packet of silence, empty until one is first needed.
    silence: Vec<u8>,
}

/// `recording.mov`, or for the `n`th file of a stream `recording-n.mov`.
fn name(n: usize) -> String {
    match n {
        1 => FILE.into(),
        n => format!("recording-{n}.mov"),
    }
}

/// The first of `recording.mov`, `recording-2.mov`, … that isn't in
/// `folder` yet: an encoder started again mid-stream writes a new file.
fn free_path(folder: &Path) -> PathBuf {
    (1..)
        .map(|n| folder.join(name(n)))
        .find(|p| !p.exists())
        .expect("a free name")
}

impl Recorder {
    /// A recording in `folder`, with sound if `cookie` (the AAC encoder's)
    /// is given. A folder that has one already gets `recording-2.mov`, and
    /// so on.
    pub fn new(folder: &Path, cookie: Option<&[u8]>) -> Result<Recorder, String> {
        if !folder.is_dir() {
            return Err(format!("{} isn't a folder", folder.display()));
        }
        Ok(Recorder {
            path: free_path(folder),
            audio_format: cookie.map(audio_format).transpose()?,
            writer: None,
            first: None,
            last: 0.0,
            queue: Queue::new(),
            sound: Waiting::default(),
            silence: vec![],
        })
    }

    /// Frames and sound packets left out because the writer was busy for
    /// longer than they're held.
    pub fn dropped(&self) -> u64 {
        self.sound.dropped + self.queue.dropped
    }

    /// The first frame's time on the encoder's clock, once it's written.
    pub fn first(&self) -> Option<f64> {
        self.first
    }

    /// How long the recording is so far.
    pub fn seconds(&self) -> f64 {
        self.first.map_or(0.0, |f| self.last - f)
    }

    pub fn bytes(&self) -> u64 {
        std::fs::metadata(&self.path).map_or(0, |m| m.len())
    }

    /// Writes one encoded frame of the main layout, or holds it while the
    /// writer is busy. Frames before the first keyframe are skipped.
    pub fn video(&mut self, s: CFRetained<CMSampleBuffer>) -> Result<(), String> {
        let at = unsafe { s.presentation_time_stamp() };
        let key = keyframe(&s);
        if self.writer.is_none() {
            if !key {
                return Ok(());
            }
            let format = unsafe { s.format_description() }.ok_or("a frame with no format")?;
            self.writer = Some(Writer::start(
                &self.path,
                &format,
                self.audio_format.as_deref(),
                at,
            )?);
            let first = seconds(at);
            self.first = Some(first);
            self.sound.held.retain(|&(k, _)| !before(k, first));
        }
        let length = unsafe { s.duration() };
        let length = if length.timescale > 0 {
            seconds(length)
        } else {
            0.0
        };
        self.last = self.last.max(seconds(at) + length);
        self.queue.push(s, key);
        self.write_held()
    }

    fn write_held(&mut self) -> Result<(), String> {
        let Some(w) = &self.writer else { return Ok(()) };
        self.queue.drain(
            || unsafe { w.video.isReadyForMoreMediaData() },
            |s| w.put(&w.video, &s),
        )?;
        self.write_sound()
    }

    /// Takes AAC packet number `k` of the encoder's sound, and writes what
    /// the writer can take. While it's busy, `k` waits; if it waits too long,
    /// it's left out and silence is written in its place.
    // A packet's time in the file is its `packet_start`.
    pub fn audio(&mut self, k: u64, packet: &[u8]) -> Result<(), String> {
        if self.audio_format.is_none() || self.first.is_some_and(|f| before(k, f)) {
            return Ok(());
        }
        self.sound.push(k, packet);
        self.write_sound()
    }

    fn write_sound(&mut self) -> Result<(), String> {
        let (Some(w), Some(format)) = (&self.writer, &self.audio_format) else {
            return Ok(());
        };
        let input = w.audio.as_ref().expect("a sound track with a format");
        let silence = &mut self.silence;
        self.sound.drain(
            || unsafe { input.isReadyForMoreMediaData() },
            |n, packet| {
                if packet.is_none() && silence.is_empty() {
                    *silence = silent_packet()?;
                }
                let at = unsafe { CMTime::new(packet_start(n), RATE as i32) };
                let s = audio_sample(packet.unwrap_or(silence), format, at)?;
                w.put(input, &s)
            },
        )
    }

    /// Finishes the file. A recording that never got its first keyframe
    /// leaves no file.
    // ponytail: frames and sound the writer still can't take at the end are
    // left out, about two seconds at most.
    pub fn finish(mut self) -> Result<(), String> {
        self.write_held()?;
        self.writer.map_or(Ok(()), Writer::finish)
    }

    /// Finishes the file on a thread of its own, so the frame loop doesn't
    /// wait the seconds a writer can take.
    pub fn finish_later(mut self) -> JoinHandle<Result<(), String>> {
        let held = self.write_held();
        let writer = self.writer.take().map(Finishing);
        std::thread::spawn(move || {
            let done = writer.map_or(Ok(()), |w| w.0.finish());
            held.and(done)
        })
    }
}

/// The stream's recording as the encoder process keeps it: the file being
/// written, and what the status says of it once it has stopped.
pub struct Recording {
    folder: PathBuf,
    path: PathBuf,
    rec: Option<Recorder>,
    /// The clock time of frame 0 of the encoder's clock.
    clock: Timestamp,
    /// The clock time of the `record` command.
    began: Timestamp,
    zero: Option<Timestamp>,
    seconds: f64,
    bytes: u64,
    dropped: u64,
    /// When and why it stopped before the stream ended.
    stopped: Option<(Timestamp, String)>,
    /// The file being finished after an early stop.
    finishing: Option<JoinHandle<Result<(), String>>>,
    quota: Option<u64>,
}

impl Recording {
    /// Starts recording into `folder`; `clock` is the clock time of the
    /// encoder's frame 0.
    pub fn start(
        folder: &Path,
        cookie: Option<&[u8]>,
        clock: Timestamp,
    ) -> Result<Recording, String> {
        let rec = Recorder::new(folder, cookie)?;
        Ok(Recording {
            folder: folder.to_path_buf(),
            path: rec.path.clone(),
            rec: Some(rec),
            clock,
            began: Timestamp::now(),
            zero: None,
            seconds: 0.0,
            bytes: 0,
            dropped: 0,
            stopped: None,
            finishing: None,
            quota: quota(),
        })
    }

    /// Writes frames of the main layout; a failure stops the recording.
    pub fn video(&mut self, frames: Vec<CFRetained<CMSampleBuffer>>) {
        let Some(rec) = &mut self.rec else { return };
        let r = frames.into_iter().try_for_each(|s| rec.video(s));
        if self.zero.is_none()
            && let Some(first) = rec.first()
        {
            self.zero = Some(self.clock + SignedDuration::from_secs_f64(first));
        }
        if let Err(e) = r {
            self.stop_early(e);
        }
    }

    /// Writes AAC packet number `k`; a failure stops the recording.
    pub fn audio(&mut self, k: u64, packet: &[u8]) {
        if let Some(Err(e)) = self.rec.as_mut().map(|r| r.audio(k, packet)) {
            self.stop_early(e);
        }
    }

    /// Whether the file is still being written.
    pub fn writing(&self) -> bool {
        self.rec.is_some()
    }

    /// Once a second: the length and size, and a clean stop before the
    /// disk fills. Notes the end of a file finished after an early stop.
    pub fn check(&mut self) {
        if self.finishing.as_ref().is_some_and(|h| h.is_finished()) {
            // Said in the log; the stop is already in the status.
            let _ = self.finished();
        }
        let Some(rec) = &self.rec else { return };
        (self.seconds, self.bytes, self.dropped) = (rec.seconds(), rec.bytes(), rec.dropped());
        let free = free(&self.folder).unwrap_or(u64::MAX);
        if too_full(free, self.bytes, self.quota) {
            let why = format!(
                "the disk was nearly full ({} MB free)",
                free.min(
                    self.quota
                        .map_or(u64::MAX, |q| q.saturating_sub(self.bytes))
                ) >> 20
            );
            self.stop_early(why);
        }
    }

    /// Stops the recording before the stream ends, and writes when and why
    /// to the stream's `[live]`. The encoder carries on.
    /// The file is finished on its own thread; `check` notes when.
    fn stop_early(&mut self, why: String) {
        eprintln!("encoder: the recording stops: {why}");
        if let Some(rec) = self.rec.take() {
            (self.seconds, self.dropped) = (rec.seconds(), rec.dropped());
            self.finishing = Some(rec.finish_later());
        }
        // With no frame written, the stop is the record command's time.
        let at = self.zero.unwrap_or(self.began) + SignedDuration::from_secs_f64(self.seconds);
        if let Err(e) = studio_core::live::recording_stopped(&self.folder, at, &why) {
            eprintln!("encoder: can't write the stop to the stream's [live]: {e}");
        }
        self.stopped = Some((at, why));
    }

    /// The early stop's file is finished: its size, and its error if any.
    fn finished(&mut self) -> Result<(), String> {
        let Some(h) = self.finishing.take() else {
            return Ok(());
        };
        let done = h
            .join()
            .unwrap_or_else(|_| Err("finishing the recording panicked".into()));
        if let Err(e) = &done {
            eprintln!("encoder: {e}");
        }
        self.bytes = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        done
    }

    /// Finishes the file, if it's still being written, or waits for an
    /// early stop's to be finished.
    pub fn finish(&mut self) -> Result<(), String> {
        let Some(rec) = self.rec.take() else {
            return self.finished();
        };
        (self.seconds, self.dropped) = (rec.seconds(), rec.dropped());
        let done = rec.finish();
        self.bytes = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        done
    }

    /// The status's `recording`.
    pub fn view(&self) -> Value {
        json!({
            "path": self.path,
            "record_zero": self.zero,
            // The clock time of the encoder's frame 0, which the test
            // source's clock counts from.
            "frame_zero": self.clock,
            "seconds": (self.seconds * 10.0).round() / 10.0,
            "bytes": self.bytes,
            "dropped": self.dropped,
            "writing": self.rec.is_some(),
            "stopped": self.stopped.as_ref().map(|(at, why)| json!({"at": at, "why": why})),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::Instant;

    use objc2_av_foundation::{
        AVAsset, AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput,
    };
    use objc2_core_audio_types::kAudioFormatLinearPCM;
    use objc2_foundation::{NSDictionary, NSNumber};

    use super::*;
    use crate::encode::FPS;
    use crate::sound::{Sound, pcm};

    #[test]
    fn the_recording_stops_before_the_disk_is_full() {
        assert!(!too_full(RESERVE * 4, 10 << 30, None));
        assert!(too_full(RESERVE - 1, 0, None));
        // A test's quota stands in for the disk.
        assert!(!too_full(RESERVE * 4, 999, Some(1000)));
        assert!(too_full(RESERVE * 4, 1000, Some(1000)));
    }

    /// The gateway's review of #187: a frame the writer can't take yet is
    /// held, not dropped; past the queue, every frame up to the next
    /// keyframe goes, so nothing is written without its keyframe.
    #[test]
    fn a_busy_writer_loses_no_frame_a_later_one_needs() {
        let mut q = Queue::new();
        let mut written = vec![];
        let write = |ready: bool, q: &mut Queue<u32>, written: &mut Vec<u32>| {
            q.drain(
                || ready,
                |f| {
                    written.push(f);
                    Ok(())
                },
            )
            .unwrap()
        };
        // Busy for three frames, then ready: all four go, in order.
        for f in 0..3 {
            q.push(f, f == 0);
            write(false, &mut q, &mut written);
        }
        q.push(3, false);
        write(true, &mut q, &mut written);
        assert_eq!(written, [0, 1, 2, 3]);
        assert_eq!(q.dropped, 0);

        // Busy past the queue: what's held goes, and so does every frame
        // until the next keyframe.
        written.clear();
        for f in 4..(4 + QUEUED as u32) {
            q.push(f, false);
        }
        q.push(70, false);
        q.push(71, false);
        q.push(90, true);
        q.push(91, false);
        write(true, &mut q, &mut written);
        assert_eq!(written, [90, 91]);
        assert_eq!(q.dropped, QUEUED as u64 + 2);
    }

    /// Holds packet `k`, then offers the writer what's waiting; it takes
    /// `takes` of them. Notes each number it was given, and whether that was
    /// silence.
    fn offer(w: &mut Waiting, k: u64, takes: usize, written: &mut Vec<(u64, bool)>) {
        w.push(k, &k.to_le_bytes());
        let left = Cell::new(takes);
        w.drain(
            || left.get() > 0,
            |n, packet| {
                left.set(left.get() - 1);
                if let Some(p) = packet {
                    assert_eq!(p, n.to_le_bytes());
                }
                written.push((n, packet.is_none()));
                Ok(())
            },
        )
        .unwrap();
    }

    /// `written` is every number from 0 to `last` in order, silence for those
    /// in `silent` and the packet itself for the rest.
    fn assert_written(written: &[(u64, bool)], last: u64, silent: std::ops::Range<u64>) {
        let want: Vec<_> = (0..=last).map(|n| (n, silent.contains(&n))).collect();
        assert_eq!(written, want);
    }

    /// Issue #223: the writer is busy once, then takes exactly one packet a
    /// call. Each one waits its turn; none is traded for silence.
    #[test]
    fn a_writer_taking_one_packet_a_call_loses_none() {
        let (mut w, mut written) = (Waiting::default(), vec![]);
        for k in 0..20 {
            offer(&mut w, k, (k != 1) as usize, &mut written);
        }
        assert_written(&written, 18, 0..0);
        assert_eq!(w.dropped, 0);
    }

    /// The writer's busy for longer than the queue holds: the packets that
    /// left it are silence, and every later one is in its own place.
    #[test]
    fn a_long_busy_writer_leaves_silence_where_sound_was() {
        let (mut w, mut written) = (Waiting::default(), vec![]);
        offer(&mut w, 0, 1, &mut written);
        let busy = HELD as u64 + 10;
        for k in 1..=busy {
            offer(&mut w, k, 0, &mut written);
        }
        for k in busy + 1..=busy + 3 {
            offer(&mut w, k, usize::MAX, &mut written);
        }
        // Ten while it was busy, and one more as the first of them is filled.
        assert_written(&written, busy + 3, 1..12);
        assert_eq!(w.dropped, 11);
    }

    /// Numbers that never came are filled a little at a time, and the packets
    /// that arrive meanwhile are written after them. What leaves the queue
    /// before the writer was offered any is neither filled nor counted.
    #[test]
    fn a_gap_is_filled_before_the_packets_that_follow_it() {
        let (mut w, mut written) = (Waiting::default(), vec![]);
        offer(&mut w, 0, usize::MAX, &mut written);
        let after = CATCH_UP as u64 + 10;
        offer(&mut w, after, usize::MAX, &mut written);
        assert_eq!(written.len(), 1 + CATCH_UP);
        offer(&mut w, after + 1, usize::MAX, &mut written);
        assert_written(&written, after + 1, 1..after);
        assert_eq!(w.dropped, 0);

        let (mut w, mut written) = (Waiting::default(), vec![]);
        for k in 0..HELD as u64 + 5 {
            w.push(k, &k.to_le_bytes());
        }
        offer(&mut w, HELD as u64 + 5, 1, &mut written);
        assert_eq!(written, [(6, false)]);
        assert_eq!(w.dropped, 0);
    }

    /// A recording with sound and no picture, as if its first frame were at
    /// 0, so a test needs no GPU.
    fn sound_only(name: &str, cookie: &[u8]) -> (PathBuf, Recorder) {
        let dir = std::env::temp_dir().join(format!("record-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rec = Recorder::new(&dir, Some(cookie)).unwrap();
        let url = NSURL::fileURLWithPath(&NSString::from_str(&rec.path.to_string_lossy()));
        let kind = unsafe { AVFileTypeQuickTimeMovie }.unwrap();
        let writer =
            unsafe { AVAssetWriter::assetWriterWithURL_fileType_error(&url, kind) }.unwrap();
        let format = rec.audio_format.as_deref().unwrap();
        let audio = input(unsafe { AVMediaTypeAudio }, format).unwrap();
        unsafe {
            writer.setMovieFragmentInterval(CMTime::new(2, 1));
            writer.addInput(&audio);
            assert!(writer.startWriting());
            writer.startSessionAtSourceTime(CMTime::new(0, RATE as i32));
        }
        rec.writer = Some(Writer {
            writer,
            video: audio.clone(),
            audio: Some(audio),
        });
        rec.first = Some(0.0);
        (dir, rec)
    }

    /// Waits for the writer, then gives it packet `k`.
    fn give(rec: &mut Recorder, k: usize, packet: &[u8]) {
        let began = Instant::now();
        while !unsafe { rec.writer.as_ref().unwrap().video.isReadyForMoreMediaData() } {
            assert!(began.elapsed() < Duration::from_secs(10), "stuck at {k}");
            std::thread::sleep(Duration::from_millis(1));
        }
        rec.audio(k as u64, packet).unwrap();
    }

    /// Where each tick starts in a file's sound, in seconds, as AVFoundation
    /// plays it.
    fn ticks(path: &Path) -> Vec<f64> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let asset = unsafe { AVAsset::assetWithURL(&url) };
        #[allow(deprecated)]
        let tracks = unsafe { asset.tracksWithMediaType(AVMediaTypeAudio.unwrap()) };
        let keys = [
            "AVFormatIDKey",
            "AVLinearPCMBitDepthKey",
            "AVLinearPCMIsFloatKey",
        ]
        .map(NSString::from_str);
        let values = [kAudioFormatLinearPCM, 32, 1].map(NSNumber::new_u32);
        let settings = NSDictionary::from_retained_objects(
            &keys.each_ref().map(|k| &**k),
            &values.map(|v| Retained::into_super(Retained::into_super(Retained::into_super(v)))),
        );
        let out = unsafe {
            AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                &tracks.objectAtIndex(0),
                Some(&settings),
            )
        };
        let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(&asset) }.unwrap();
        unsafe { reader.addOutput(&out) };
        assert!(unsafe { reader.startReading() });
        let mut found = vec![];
        while let Some(s) = unsafe { out.copyNextSampleBuffer() } {
            let at = seconds(unsafe { s.presentation_time_stamp() });
            for (i, p) in pcm(&s).unwrap().chunks(2).enumerate() {
                let t = at + i as f64 / RATE as f64;
                if p[0].abs() > 0.1 && found.last().is_none_or(|f| t - f > 0.5) {
                    found.push(t);
                }
            }
        }
        // A reader that gave up partway also stops giving samples.
        let status = unsafe { reader.status() };
        assert_eq!(status, AVAssetReaderStatus::Completed);
        found
    }

    /// Issue #202: the writer takes none of packets 100 to 104 (106.7 ms,
    /// 2.1 s in), and the ticks after them stay on the whole second.
    #[test]
    fn a_lost_packet_moves_no_later_sound() {
        let mut sound = Sound::test().unwrap();
        let mut packets = sound.until(8 * FPS as u64).unwrap();
        packets.extend(sound.finish().unwrap());
        let (dir, mut rec) = sound_only("gap", &sound.aac.cookie());
        for (k, p) in packets.iter().enumerate() {
            if !(100..105).contains(&k) {
                give(&mut rec, k, p);
            }
        }
        let path = rec.path.clone();
        rec.finish().unwrap();
        let at = ticks(&path);
        eprintln!("ticks at {at:.4?}");
        assert!(at.len() >= 7, "{at:?}");
        for t in &at {
            assert!((t - t.round()).abs() < 0.010, "a tick at {t:.4}: {at:.4?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Issue #198: the writer states the priming (`sgpd`) of packets from
    /// `audio_sample`. It doesn't without both of the keys, and one of them
    /// isn't in the SDK. Sound only, so no GPU.
    #[test]
    fn the_file_states_the_sounds_priming() {
        let mut sound = Sound::test().unwrap();
        let mut packets = sound.until(8 * FPS as u64).unwrap();
        packets.extend(sound.finish().unwrap());
        let (dir, mut rec) = sound_only("priming", &sound.aac.cookie());
        for (k, p) in packets.iter().enumerate() {
            give(&mut rec, k, p);
        }
        let path = rec.path.clone();
        rec.finish().unwrap();
        let file = std::fs::read(&path).unwrap();
        assert!(
            file.windows(4).any(|b| b == b"sgpd"),
            "the priming isn't in the file: ffmpeg plays the sound 44 ms late"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The gateway's review of #187: an encoder started again mid-stream
    /// writes `recording-2.mov`, never over the first.
    #[test]
    fn a_second_recording_gets_a_name_of_its_own() {
        let dir = std::env::temp_dir().join(format!("record-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir), dir.join("recording.mov"));
        std::fs::write(dir.join("recording.mov"), "").unwrap();
        assert_eq!(free_path(&dir), dir.join("recording-2.mov"));
        std::fs::write(dir.join("recording-2.mov"), "").unwrap();
        assert_eq!(free_path(&dir), dir.join("recording-3.mov"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

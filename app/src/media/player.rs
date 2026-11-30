//! Video and audio through `AVPlayer`. AVPlayer plays the sound and keeps
//! the clock; `AVPlayerItemVideoOutput` hands BGRA frames to an egui
//! texture on each repaint.

use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use block2::RcBlock;

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_av_foundation::{
    AVAssetImageGenerator, AVAssetReferenceRestrictions, AVPlayer, AVPlayerItem,
    AVPlayerItemStatus, AVPlayerItemVideoOutput, AVURLAsset, AVURLAssetReferenceRestrictionsKey,
};
use objc2_core_graphics::CGContext;
use objc2_core_media::{CMTime, CMTimeFlags, kCMTimeZero};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString, NSURL};

pub struct Player {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Retained<AVPlayerItemVideoOutput>,
    texture: Option<TextureHandle>,
    /// Paused and still waiting for the frame at a new position.
    waiting: bool,
    /// False while a seek is under way. Until it lands, the output still
    /// hands out frames from the old position.
    seeked: Arc<AtomicBool>,
}

impl Player {
    /// Opens a video or audio file, paused at the start. AVPlayer is a
    /// main-thread object, hence the marker.
    pub fn open(path: &Path, mtm: MainThreadMarker) -> Result<Self, String> {
        not_a_playlist(path)?;
        if !path.is_file() {
            return Err(format!("no file at {}", path.display()));
        }
        let asset = local_asset(path);
        // SAFETY: the dictionary's key is CoreVideo's pixel-format key, which
        // is toll-free bridged to NSString, and its value is an NSNumber.
        unsafe {
            let key = &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
            let bgra = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
            let value: &AnyObject = &bgra;
            let settings = NSDictionary::from_slices(&[key], &[value]);
            let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                AVPlayerItemVideoOutput::alloc(),
                Some(&settings),
            );
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            item.addOutput(&output);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            Ok(Self {
                player,
                item,
                output,
                texture: None,
                waiting: true,
                seeked: Arc::new(AtomicBool::new(true)),
            })
        }
    }

    pub fn play(&self) {
        // SAFETY: plain calls on a live player.
        unsafe { self.player.play() }
    }

    pub fn pause(&self) {
        // SAFETY: as above.
        unsafe { self.player.pause() }
    }

    pub fn is_playing(&self) -> bool {
        // SAFETY: as above.
        unsafe { self.player.rate() != 0.0 }
    }

    /// Seeks to the exact frame at `seconds`, with no tolerance either side.
    pub fn seek(&mut self, seconds: f64) {
        // Each seek gets its own flag, so one cut short by the next can't
        // mark the newer one done.
        let seeked = Arc::new(AtomicBool::new(false));
        self.seeked = seeked.clone();
        let done = RcBlock::new(move |_finished: Bool| seeked.store(true, Ordering::Release));
        // SAFETY: as above; kCMTimeZero is a constant, and the block only
        // touches an atomic, so it can be called from any thread.
        unsafe {
            self.player
                .seekToTime_toleranceBefore_toleranceAfter_completionHandler(
                    CMTime::with_seconds(seconds, 600),
                    kCMTimeZero,
                    kCMTimeZero,
                    &done,
                )
        }
        self.waiting = true;
    }

    /// Where playback is, in seconds.
    pub fn current_time(&self) -> f64 {
        // SAFETY: a getter on a live item.
        seconds(unsafe { self.item.currentTime() }).unwrap_or(0.0)
    }

    /// The length in seconds, once AVFoundation has read it.
    pub fn duration(&self) -> Option<f64> {
        // SAFETY: as above.
        seconds(unsafe { self.item.duration() })
    }

    /// Why the file can't be played, if it can't.
    pub fn error(&self) -> Option<String> {
        // SAFETY: getters on a live item.
        unsafe {
            if self.item.status() != AVPlayerItemStatus::Failed {
                return None;
            }
            let error = self.item.error()?;
            Some(error.localizedDescription().to_string())
        }
    }

    /// The frame for the current time, if it's one not handed out before.
    /// Always `None` for audio.
    pub fn frame(&self) -> Option<ColorImage> {
        if !self.seeked.load(Ordering::Acquire) {
            return None;
        }
        // SAFETY: calls on a live output, with a null display-time pointer,
        // which the method allows.
        unsafe {
            let now = self.item.currentTime();
            if !self.output.hasNewPixelBufferForItemTime(now) {
                return None;
            }
            let buffer = self
                .output
                .copyPixelBufferForItemTime_itemTimeForDisplay(now, ptr::null_mut())?;
            bgra_image(&buffer)
        }
    }

    /// The current frame as a texture, updated from `frame` on each call.
    /// Asks for repaints while playing, or while a seek's frame is on its way.
    pub fn texture(&mut self, ctx: &egui::Context) -> Option<&TextureHandle> {
        if let Some(image) = self.frame() {
            match &mut self.texture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ctx.load_texture("player", image, TextureOptions::LINEAR))
                }
            }
            self.waiting = false;
        }
        // SAFETY: getters on a live item.
        let (status, size) = unsafe { (self.item.status(), self.item.presentationSize()) };
        let audio_only = status == AVPlayerItemStatus::ReadyToPlay && size.width == 0.0;
        if audio_only {
            // Only the clock moves, so a few redraws a second do.
            if self.is_playing() {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        } else if self.is_playing() {
            // A redraw per video frame, not per screen refresh.
            ctx.request_repaint_after(Duration::from_secs_f32(1.0 / self.frame_rate()));
        } else if self.waiting && status != AVPlayerItemStatus::Failed {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.texture.as_ref()
    }

    /// The video's frame rate, or 60 until AVFoundation knows it.
    fn frame_rate(&self) -> f32 {
        // SAFETY: getters on a live item and its tracks.
        let tracks = unsafe { self.item.tracks() };
        let rate = tracks
            .iter()
            .map(|t| unsafe { t.currentVideoFrameRate() })
            .fold(0.0, f32::max);
        if rate > 0.0 { rate } else { 60.0 }
    }

    /// The current frame, as large as fits in the space given.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let space = ui.available_size();
        if let Some(texture) = self.texture(ui.ctx()) {
            let frame = texture.size_vec2();
            let size = frame * (space.x / frame.x).min(space.y / frame.y);
            ui.image((texture.id(), size));
        }
    }
}

/// The first frame of a video, at most `max` pixels on its longer side.
pub fn thumbnail(path: &Path, max: f64) -> Result<ColorImage, String> {
    not_a_playlist(path)?;
    // SAFETY: AVAssetImageGenerator may be used from any thread; a null
    // actual-time pointer is allowed.
    let image = unsafe {
        let asset = local_asset(path);
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(NSSize::new(max, max));
        // The async form needs a block and a wait; this one blocks, which
        // is what a caller on a worker thread wants.
        #[allow(deprecated)]
        generator.copyCGImageAtTime_actualTime_error(kCMTimeZero, ptr::null_mut())
    }
    .map_err(|e| {
        format!(
            "no first frame in {}: {}",
            path.display(),
            e.localizedDescription()
        )
    })?;
    let (w, h) = (
        objc2_core_graphics::CGImage::width(Some(&image)),
        objc2_core_graphics::CGImage::height(Some(&image)),
    );
    super::draw_rgba(w, h, |ctx| {
        let rect = NSRect::new(NSPoint::ZERO, NSSize::new(w as f64, h as f64));
        CGContext::draw_image(Some(ctx), rect, Some(&image));
    })
    .ok_or_else(|| format!("empty first frame in {}", path.display()))
}

/// The file as an asset that may not follow a reference to any other file
/// or URL, so a reference movie or playlist can't reach the network.
/// Refuses an HLS playlist: AVFoundation would fetch its segments from
/// wherever it points, and reference restrictions don't stop that.
fn not_a_playlist(path: &Path) -> Result<(), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("m3u8") || ext.eq_ignore_ascii_case("m3u") {
        return Err(format!(
            "{} is a playlist; open the video file itself",
            path.display()
        ));
    }
    Ok(())
}

fn local_asset(path: &Path) -> Retained<AVURLAsset> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let forbid = NSNumber::new_usize(AVAssetReferenceRestrictions::ForbidAll.0);
    let value: &AnyObject = &forbid;
    // SAFETY: the key is AVFoundation's constant and its documented value
    // type is an NSNumber of AVAssetReferenceRestrictions.
    unsafe {
        let options = NSDictionary::from_slices(&[AVURLAssetReferenceRestrictionsKey], &[value]);
        AVURLAsset::URLAssetWithURL_options(&url, Some(&options))
    }
}

fn seconds(time: CMTime) -> Option<f64> {
    let known = time.flags.contains(CMTimeFlags::Valid)
        && !time.flags.intersects(CMTimeFlags::ImpliedValueFlagsMask);
    // SAFETY: CMTimeGetSeconds reads a plain struct.
    known.then(|| unsafe { time.seconds() })
}

/// Copies a BGRA pixel buffer into an egui image. Video frames are opaque,
/// so the alpha byte is ignored.
fn bgra_image(buffer: &CVPixelBuffer) -> Option<ColorImage> {
    // SAFETY: a live buffer, locked here and unlocked below.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return None;
    }
    let (w, h) = (
        CVPixelBufferGetWidth(buffer),
        CVPixelBufferGetHeight(buffer),
    );
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
    let image = (!base.is_null()).then(|| {
        // SAFETY: while locked, the buffer holds `h` rows of `stride` bytes,
        // each starting with `w` BGRA pixels.
        let bytes = unsafe { std::slice::from_raw_parts(base, stride * h) };
        let mut pixels = Vec::with_capacity(w * h);
        for row in bytes.chunks_exact(stride) {
            pixels.extend(
                row[..w * 4]
                    .chunks_exact(4)
                    .map(|p| Color32::from_rgb(p[2], p[1], p[0])),
            );
        }
        ColorImage::new([w, h], pixels)
    });
    // SAFETY: locked above.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) };
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_playlists() {
        for name in ["live.m3u8", "LIVE.M3U8", "list.m3u", "list.M3u"] {
            let err = thumbnail(Path::new(name), 160.0).unwrap_err();
            assert!(err.contains("playlist"), "{name}: {err}");
        }
        assert!(not_a_playlist(Path::new("clip.mp4")).is_ok());
        assert!(not_a_playlist(Path::new("m3u8")).is_ok());
    }
}

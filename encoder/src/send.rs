//! The encoder's frames and sound as FLV packets for the outputs (core's
//! output.rs): the H.264 VideoToolbox made, as it made it, and the AAC.
//! Times are milliseconds since the stream went live.

use std::ffi::c_void;
use std::ptr::{NonNull, null, null_mut};

use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
};
use studio_core::flv::{self, Metadata};
use studio_core::output::Packet;
use studio_core::platform::Layout;

use crate::encode::FPS;

use crate::record::keyframe;
use crate::sound::{RATE, packet_start};

const SOUND_KBPS: u32 = 128;

/// Milliseconds from `base` to `at`, both in seconds on the encoder's
/// clock; None before `base`.
fn ms(at: f64, base: f64) -> Option<u32> {
    let ms = ((at - base) * 1000.0).round();
    (ms >= 0.0).then_some(ms as u32)
}

/// The AVCDecoderConfigurationRecord (`avcC`) of a frame's format: its
/// SPS and PPS with 4-byte NAL lengths, as VideoToolbox writes them.
fn avcc(desc: &CMFormatDescription) -> Option<Vec<u8>> {
    let (mut sps, mut pps) = (vec![], vec![]);
    let mut count = 1;
    let mut i = 0;
    while i < count {
        let (mut p, mut len): (*const u8, usize) = (null(), 0);
        let status = unsafe {
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                desc,
                i,
                &mut p,
                &mut len,
                &mut count,
                null_mut(),
            )
        };
        if status != 0 || p.is_null() {
            return None;
        }
        let set = unsafe { std::slice::from_raw_parts(p, len) }.to_vec();
        match set.first().map(|b| b & 0x1F) {
            Some(7) => sps.push(set),
            Some(8) => pps.push(set),
            _ => {}
        }
        i += 1;
    }
    let first = sps.first().filter(|s| s.len() >= 4)?;
    let mut out = vec![
        1,
        first[1],
        first[2],
        first[3],
        0xFF,
        0xE0 | sps.len() as u8,
    ];
    for s in &sps {
        out.extend_from_slice(&(s.len() as u16).to_be_bytes());
        out.extend_from_slice(s);
    }
    out.push(pps.len() as u8);
    for p in &pps {
        out.extend_from_slice(&(p.len() as u16).to_be_bytes());
        out.extend_from_slice(p);
    }
    Some(out)
}

/// The AudioSpecificConfig in the AAC encoder's magic cookie. The cookie
/// is an MPEG-4 ES descriptor (ISO/IEC 14496-1): the config is the body of
/// its DecoderSpecificInfo, tag 5, inside the DecoderConfigDescriptor, tag
/// 4, inside the ES_Descriptor, tag 3.
pub fn asc(cookie: &[u8]) -> Option<&[u8]> {
    let mut i = 0;
    loop {
        let tag = *cookie.get(i)?;
        i += 1;
        // The length: 7 bits a byte, the top bit set on all but the last.
        let mut len = 0;
        for _ in 0..4 {
            let b = *cookie.get(i)?;
            i += 1;
            len = len << 7 | (b & 0x7F) as usize;
            if b & 0x80 == 0 {
                break;
            }
        }
        match tag {
            5 => return cookie.get(i..i + len),
            // ES_ID, then flags that add a dependency, a URL or an OCR id.
            3 => {
                let flags = *cookie.get(i + 2)?;
                i += 3;
                if flags & 0x80 != 0 {
                    i += 2;
                }
                if flags & 0x40 != 0 {
                    i += 1 + *cookie.get(i)? as usize;
                }
                if flags & 0x20 != 0 {
                    i += 2;
                }
            }
            // Object and stream type, buffer size and two bitrates.
            4 => i += 13,
            _ => i += len,
        }
    }
}

/// One encoded frame as a video packet, or None if it's from before the
/// stream went live at `base` seconds.
pub fn video(s: &CMSampleBuffer, base: f64) -> Option<Packet> {
    let at = unsafe { s.presentation_time_stamp() };
    let time = ms(at.value as f64 / at.timescale as f64, base)?;
    let block = unsafe { s.data_buffer() }?;
    let len = unsafe { block.data_length() };
    let mut data = vec![0u8; len];
    let into = NonNull::new(data.as_mut_ptr() as *mut c_void)?;
    if unsafe { block.copy_data_bytes(0, len, into) } != 0 {
        return None;
    }
    let key = keyframe(s);
    // No B-frames: the composition offset is always 0.
    Some(Packet::new(
        flv::VIDEO,
        time,
        flv::avc_frame(key, 0, &data),
        key,
    ))
}

/// AAC packet `k` of the sound as an audio packet, or None if it starts
/// before `base`: an RTMP timestamp can't be negative.
// FLV: a tag's timestamp is when its data applies, so a packet's is when its
// decoded sound starts, the encoder's priming left out. A packet that starts
// before `base` isn't sent, and the first one sent has no predecessor to
// decode against, so up to about 43 ms of sound after `base` can be missing or
// faded in (by reading, not measured).
pub fn audio(k: u64, raw: &[u8], base: f64) -> Option<Packet> {
    let time = ms(packet_start(k) as f64 / RATE as f64, base)?;
    Some(Packet::new(flv::AUDIO, time, flv::aac_frame(raw), false))
}

/// What a connection is sent first for `layout`: the metadata, H.264's
/// configuration from `frame`, and AAC's, `asc`, when there's sound.
pub fn head(layout: &Layout, frame: &CMSampleBuffer, asc: Option<&[u8]>) -> Option<Vec<Packet>> {
    let desc = unsafe { frame.format_description() }?;
    let meta = flv::metadata(&Metadata {
        width: layout.width as u32,
        height: layout.height as u32,
        // Every layout runs on the encoder's one clock (pipeline.rs).
        fps: FPS as f64,
        video_kbps: layout.kbps as u32,
        audio_kbps: SOUND_KBPS,
        sample_rate: RATE as u32,
        stereo: true,
    });
    let mut out = vec![
        Packet::new(flv::SCRIPT, 0, meta, false),
        Packet::new(
            flv::VIDEO,
            0,
            flv::avc_sequence_header(&avcc(&desc)?),
            false,
        ),
    ];
    if let Some(asc) = asc {
        out.push(Packet::new(
            flv::AUDIO,
            0,
            flv::aac_sequence_header(asc),
            false,
        ));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cookie macOS 26's AAC encoder gave for 48 kHz stereo: its
    /// config is AAC-LC, 48 kHz, two channels.
    #[test]
    fn the_aac_config_comes_out_of_the_cookie() {
        let hex = "038080802200000004808080144014001800000000000001f40005808080021190068080800102";
        let cookie: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        assert_eq!(asc(&cookie), Some(&[0x11, 0x90][..]));
        assert_eq!(asc(&cookie[..20]), None);
        assert_eq!(asc(&[]), None);
    }

    #[test]
    fn times_count_from_going_live() {
        assert_eq!(ms(10.5, 10.0), Some(500));
        assert_eq!(ms(9.99, 10.0), None);
        // Packet 49's sound starts (49 × 1024 − 2112) / 48000 s in.
        let p = audio(49, &[1], 1.0).unwrap();
        assert_eq!(p.time, 1);
        assert_eq!(*p.body, [0xAF, 1, 1]);
        assert!(audio(48, &[1], 1.0).is_none());
        // Live from the first frame: the priming has no time to go at.
        assert!((0..3).all(|k| audio(k, &[1], 0.0).is_none()));
        assert_eq!(audio(3, &[1], 0.0).unwrap().time, 20);
    }
}

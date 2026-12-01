//! FLV tag bodies for H.264 and AAC, and the AMF0 values that carry the
//! metadata and RTMP's commands. Written from Adobe's FLV file format
//! specification (version 10.1, annex E) and the AMF0 specification.
//!
//! An RTMP audio or video message carries exactly an FLV tag's body, so
//! these are what `rtmp::Publisher` sends.

/// An AMF0 value. Only the types RTMP's commands and FLV's metadata use.
#[derive(Clone, Debug, PartialEq)]
pub enum Amf {
    Number(f64),
    Bool(bool),
    String(String),
    Object(Vec<(String, Amf)>),
    Null,
    Undefined,
    /// An ECMA array: an object with a count in front, used by onMetaData.
    Array(Vec<(String, Amf)>),
}

impl Amf {
    pub fn str(s: &str) -> Amf {
        Amf::String(s.to_string())
    }

    /// A property of an object or ECMA array.
    pub fn get(&self, key: &str) -> Option<&Amf> {
        match self {
            Amf::Object(p) | Amf::Array(p) => p.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Amf::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Amf::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Amf::Number(n) => {
                out.push(0x00);
                out.extend_from_slice(&n.to_be_bytes());
            }
            Amf::Bool(b) => out.extend_from_slice(&[0x01, *b as u8]),
            Amf::String(s) => {
                out.push(0x02);
                short_string(s, out);
            }
            Amf::Object(p) => {
                out.push(0x03);
                properties(p, out);
            }
            Amf::Null => out.push(0x05),
            Amf::Undefined => out.push(0x06),
            Amf::Array(p) => {
                out.push(0x08);
                out.extend_from_slice(&(p.len() as u32).to_be_bytes());
                properties(p, out);
            }
        }
    }

    /// Reads every value in `b`. Stops at the first type it doesn't know,
    /// keeping what came before: a server's reply may end in types the
    /// client never needs. Objects nested deeper than `MAX_DEPTH` are an
    /// error, so a hostile server can't exhaust the stack.
    pub fn decode_all(mut b: &[u8]) -> Result<Vec<Amf>, String> {
        let mut out = Vec::new();
        while let Some((v, rest)) = decode(b, 0)? {
            out.push(v);
            b = rest;
        }
        Ok(out)
    }
}

/// Encodes values one after another, as a command or data message does.
pub fn encode_all(values: &[Amf]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in values {
        v.encode(&mut out);
    }
    out
}

fn short_string(s: &str, out: &mut Vec<u8>) {
    let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
    out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    out.extend_from_slice(b);
}

fn properties(p: &[(String, Amf)], out: &mut Vec<u8>) {
    for (k, v) in p {
        short_string(k, out);
        v.encode(out);
    }
    out.extend_from_slice(&[0, 0, 0x09]);
}

fn take(b: &[u8], n: usize) -> Option<(&[u8], &[u8])> {
    (b.len() >= n).then(|| b.split_at(n))
}

fn read_string(b: &[u8], long: bool) -> Option<(String, &[u8])> {
    let (len, b) = if long {
        let (l, b) = take(b, 4)?;
        (u32::from_be_bytes(l.try_into().ok()?) as usize, b)
    } else {
        let (l, b) = take(b, 2)?;
        (u16::from_be_bytes([l[0], l[1]]) as usize, b)
    };
    let (s, b) = take(b, len)?;
    Some((String::from_utf8_lossy(s).into_owned(), b))
}

type Properties = Vec<(String, Amf)>;

/// How deep objects and arrays may nest.
pub const MAX_DEPTH: usize = 32;

/// `Ok(None)` is the end of what can be read.
type Decoded<'a, T> = Result<Option<(T, &'a [u8])>, String>;

fn read_properties(mut b: &[u8], depth: usize) -> Decoded<'_, Properties> {
    if depth >= MAX_DEPTH {
        return Err(format!("AMF objects nest deeper than {MAX_DEPTH}"));
    }
    let mut p = Vec::new();
    loop {
        if b.starts_with(&[0, 0, 0x09]) {
            return Ok(Some((p, &b[3..])));
        }
        let Some((k, rest)) = read_string(b, false) else {
            return Ok(None);
        };
        let Some((v, rest)) = decode(rest, depth + 1)? else {
            return Ok(None);
        };
        p.push((k, v));
        b = rest;
    }
}

fn decode(b: &[u8], depth: usize) -> Decoded<'_, Amf> {
    let Some((&t, b)) = b.split_first() else {
        return Ok(None);
    };
    match t {
        0x00 => Ok(
            take(b, 8).map(|(n, b)| (Amf::Number(f64::from_be_bytes(n.try_into().unwrap())), b))
        ),
        0x01 => Ok(take(b, 1).map(|(v, b)| (Amf::Bool(v[0] != 0), b))),
        0x02 | 0x0C => Ok(read_string(b, t == 0x0C).map(|(s, b)| (Amf::String(s), b))),
        0x03 => Ok(read_properties(b, depth)?.map(|(p, b)| (Amf::Object(p), b))),
        0x05 => Ok(Some((Amf::Null, b))),
        0x06 => Ok(Some((Amf::Undefined, b))),
        0x08 => match take(b, 4) {
            Some((_, b)) => Ok(read_properties(b, depth)?.map(|(p, b)| (Amf::Array(p), b))),
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

/// FLV's audio tag type.
pub const AUDIO: u8 = 8;
/// FLV's video tag type.
pub const VIDEO: u8 = 9;
/// FLV's script data tag type: the metadata.
pub const SCRIPT: u8 = 18;

/// The video tag that carries H.264's decoder configuration: the
/// AVCDecoderConfigurationRecord, the `avcC` box's content. Sent once,
/// before the first frame, and again after a reconnect.
pub fn avc_sequence_header(avcc: &[u8]) -> Vec<u8> {
    let mut out = vec![0x17, 0x00, 0, 0, 0];
    out.extend_from_slice(avcc);
    out
}

/// A video tag with one H.264 frame. `nalus` are length-prefixed NAL units
/// (AVCC form, 4-byte lengths). `cts_ms` is the composition time offset:
/// presentation time minus decode time, non-zero only with B-frames.
pub fn avc_frame(keyframe: bool, cts_ms: i32, nalus: &[u8]) -> Vec<u8> {
    let cts = cts_ms.to_be_bytes();
    let mut out = vec![if keyframe { 0x17 } else { 0x27 }, 0x01];
    out.extend_from_slice(&cts[1..]);
    out.extend_from_slice(nalus);
    out
}

/// AAC's sound byte: format 10 (AAC), 44 kHz, 16-bit, stereo. The spec
/// says AAC always uses these values; the real rate and channels are in
/// the AudioSpecificConfig.
const AAC: u8 = 0xAF;

/// The audio tag that carries AAC's AudioSpecificConfig. Sent once,
/// before the first frame.
pub fn aac_sequence_header(asc: &[u8]) -> Vec<u8> {
    let mut out = vec![AAC, 0x00];
    out.extend_from_slice(asc);
    out
}

/// An audio tag with one raw AAC frame (no ADTS header).
pub fn aac_frame(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![AAC, 0x01];
    out.extend_from_slice(raw);
    out
}

/// What the metadata tells a server about the stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Metadata {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Video bitrate in kbit/s.
    pub video_kbps: u32,
    /// Audio bitrate in kbit/s.
    pub audio_kbps: u32,
    pub sample_rate: u32,
    pub stereo: bool,
}

/// The onMetaData script tag as RTMP sends it, with `@setDataFrame` in
/// front so the server keeps it for viewers who join later.
pub fn metadata(m: &Metadata) -> Vec<u8> {
    let n = |v: f64| Amf::Number(v);
    encode_all(&[
        Amf::str("@setDataFrame"),
        Amf::str("onMetaData"),
        Amf::Array(vec![
            ("duration".into(), n(0.0)),
            ("width".into(), n(m.width.into())),
            ("height".into(), n(m.height.into())),
            ("videodatarate".into(), n(m.video_kbps.into())),
            ("framerate".into(), n(m.fps)),
            ("videocodecid".into(), n(7.0)),
            ("audiodatarate".into(), n(m.audio_kbps.into())),
            ("audiosamplerate".into(), n(m.sample_rate.into())),
            ("audiosamplesize".into(), n(16.0)),
            ("stereo".into(), Amf::Bool(m.stereo)),
            ("audiocodecid".into(), n(10.0)),
            ("encoder".into(), Amf::str("mockingbird-studio")),
        ]),
    ])
}

/// One tag of an FLV file.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub kind: u8,
    /// Decode time in milliseconds.
    pub time: u32,
    pub body: Vec<u8>,
}

/// Reads an FLV file's tags. Stops at the first tag that's cut short.
pub fn read_tags(file: &[u8]) -> Result<Vec<Tag>, String> {
    if file.len() < 9 || &file[..3] != b"FLV" {
        return Err("not an FLV file".into());
    }
    let start = u32::from_be_bytes(file[5..9].try_into().unwrap()) as usize;
    let mut b = file.get(start + 4..).unwrap_or_default();
    let mut tags = Vec::new();
    while b.len() >= 11 {
        let len = u32::from_be_bytes([0, b[1], b[2], b[3]]) as usize;
        let time = u32::from_be_bytes([b[7], b[4], b[5], b[6]]);
        let Some(body) = b.get(11..11 + len) else {
            break;
        };
        tags.push(Tag {
            kind: b[0] & 0x1F,
            time,
            body: body.to_vec(),
        });
        b = b.get(11 + len + 4..).unwrap_or_default();
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amf_round_trips() {
        let v = vec![
            Amf::str("connect"),
            Amf::Number(1.0),
            Amf::Object(vec![
                ("app".into(), Amf::str("live2")),
                ("ok".into(), Amf::Bool(true)),
            ]),
            Amf::Null,
            Amf::Array(vec![("w".into(), Amf::Number(1280.0))]),
            Amf::Undefined,
        ];
        assert_eq!(Amf::decode_all(&encode_all(&v)).unwrap(), v);
    }

    #[test]
    fn amf_stops_at_unknown_type_and_cut_input() {
        let mut b = encode_all(&[Amf::str("a"), Amf::Number(2.0)]);
        b.push(0x11);
        assert_eq!(Amf::decode_all(&b).unwrap().len(), 2);
        let b = encode_all(&[Amf::str("a"), Amf::Number(2.0)]);
        assert_eq!(
            Amf::decode_all(&b[..b.len() - 1]).unwrap(),
            vec![Amf::str("a")]
        );
    }

    #[test]
    fn amf_refuses_deep_nesting() {
        let mut v = Amf::Null;
        for _ in 0..MAX_DEPTH {
            v = Amf::Object(vec![("a".into(), v)]);
        }
        assert!(Amf::decode_all(&encode_all(&[v.clone()])).is_ok());
        let deeper = Amf::Array(vec![("a".into(), v)]);
        let e = Amf::decode_all(&encode_all(&[deeper])).unwrap_err();
        assert!(e.contains("deeper"), "{e}");
        // Far deeper than the stack would take, as bytes alone.
        let b: Vec<u8> = std::iter::repeat_n([0x03, 0, 1, b'a'], 1_000_000)
            .flatten()
            .collect();
        assert!(Amf::decode_all(&b).is_err());
    }

    #[test]
    fn video_and_audio_tags_follow_the_spec() {
        assert_eq!(avc_sequence_header(&[1, 2]), [0x17, 0, 0, 0, 0, 1, 2]);
        assert_eq!(avc_frame(true, 0, &[9]), [0x17, 1, 0, 0, 0, 9]);
        assert_eq!(avc_frame(false, 66, &[9]), [0x27, 1, 0, 0, 66, 9]);
        assert_eq!(avc_frame(false, -33, &[])[2..], [0xFF, 0xFF, 0xDF]);
        assert_eq!(aac_sequence_header(&[0x11, 0x90]), [0xAF, 0, 0x11, 0x90]);
        assert_eq!(aac_frame(&[7]), [0xAF, 1, 7]);
    }

    #[test]
    fn metadata_names_the_codecs() {
        let m = metadata(&Metadata {
            width: 1920,
            height: 1080,
            fps: 30.0,
            video_kbps: 6000,
            audio_kbps: 160,
            sample_rate: 48000,
            stereo: true,
        });
        let v = Amf::decode_all(&m).unwrap();
        assert_eq!(v[0], Amf::str("@setDataFrame"));
        assert_eq!(v[1], Amf::str("onMetaData"));
        assert_eq!(v[2].get("videocodecid"), Some(&Amf::Number(7.0)));
        assert_eq!(v[2].get("audiocodecid"), Some(&Amf::Number(10.0)));
        assert_eq!(v[2].get("height"), Some(&Amf::Number(1080.0)));
    }

    #[test]
    fn reads_tags_from_a_file() {
        let mut f = b"FLV\x01\x05\0\0\0\x09\0\0\0\0".to_vec();
        // A video tag: 3 bytes at 0x01_000002 ms (extended byte last).
        f.extend_from_slice(&[9, 0, 0, 3, 0, 0, 2, 1, 0, 0, 0, 0x17, 1, 0]);
        f.extend_from_slice(&14u32.to_be_bytes());
        f.extend_from_slice(&[8, 0, 0, 9]); // cut short
        let t = read_tags(&f).unwrap();
        assert_eq!(
            t,
            vec![Tag {
                kind: 9,
                time: 0x0100_0002,
                body: vec![0x17, 1, 0]
            }]
        );
        assert!(read_tags(b"nope").is_err());
    }
}

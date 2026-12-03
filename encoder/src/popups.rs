//! Chat pop-ups on the stream (docs/ENCODER.md, Chat): which messages are
//! up, where each goes in a layout's chat rectangle, and the picture of
//! them that the compositor lays over the frame. Up to three at once, the
//! newest at the bottom. One the streamer picked with `chat_show` stays,
//! at the bottom, until the next is picked.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::ptr::null;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use objc2::rc::{Retained, autoreleasepool};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColorSpace, CGContext, CGPath};
use objc2_core_image::{CIImage, kCIFormatRGBA8};
use objc2_foundation::NSData;
use serde_json::Value;
use studio_core::chat::{FILE, Popups as Settings};
use studio_core::platform::{Layout, Source};
use unicode_segmentation::UnicodeSegmentation;

use crate::text::{Block, draw_rgba};

/// Pop-ups up at once.
pub const MOST: usize = 3;
/// A message's text is cut at this many characters.
pub const CUT: usize = 200;

const TICK: Duration = Duration::from_millis(250);
const SETTINGS_EVERY: Duration = Duration::from_secs(1);

const TEXT_PX: f64 = 26.0;
const AUTHOR_PX: f64 = 22.0;
const PAD: f64 = 14.0;
const GAP: f64 = 10.0;
const WHITE: [f64; 4] = [1.0; 4];
const AUTHOR: [f64; 4] = [0.72, 0.66, 1.0, 1.0];

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub author: String,
    pub text: String,
}

impl Message {
    /// From a line of `chat.jsonl`, whole: hide words are looked for past
    /// the cut too.
    pub fn of(v: &Value) -> Option<Message> {
        Some(Message {
            id: v["id"].as_str()?.to_string(),
            author: v["author"].as_str().unwrap_or_default().to_string(),
            text: v["text"].as_str()?.to_string(),
        })
    }
}

/// Whether `text` is only a vote in a poll with `options` options: such a
/// message is counted, not popped up, while the poll is open. None open,
/// `options` is 0 and nothing is a vote.
pub fn is_vote(text: &str, options: usize) -> bool {
    // As core's count reads a vote: not "+1" or "01".
    matches!(text.trim(), "1" | "2" | "3" | "4")
        && text.trim().parse::<usize>().is_ok_and(|n| n <= options)
}

/// `text` as it's drawn: on one line before wrapping, cut at 200
/// characters as they're seen (grapheme clusters), and without the
/// direction overrides and isolates, so it's drawn in the order the hide
/// words were looked for in.
fn cut(text: &str) -> String {
    let text = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(
            |c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'),
            "",
        );
    match text.graphemes(true).count() > CUT {
        true => text.graphemes(true).take(CUT - 1).chain(["…"]).collect(),
        false => text,
    }
}

#[derive(Default)]
pub struct Popups {
    /// Each with the second it goes down at.
    auto: VecDeque<(Message, f64)>,
    picked: Option<Message>,
}

impl Popups {
    /// A new message at `now` seconds: up for `[chat] seconds` when
    /// `[chat] popups` is all. A fourth pushes the oldest off.
    pub fn arrived(&mut self, m: Message, now: f64, s: &Settings) {
        if s.show == "all" && !s.hides(&m.text, &m.author) {
            self.auto.push_back((m, now + s.seconds));
            if self.auto.len() > MOST {
                self.auto.pop_front();
            }
        }
    }

    /// `chat_show`: `m` stays up until the next, none takes it down.
    pub fn pick(&mut self, m: Option<Message>) {
        self.picked = m;
    }

    /// What's up at `now`, oldest first and the picked one last. Never a
    /// message with a hide word in its text or author, and nothing with
    /// pop-ups off.
    pub fn shown(&mut self, now: f64, s: &Settings) -> Vec<Message> {
        self.auto.retain(|(_, until)| *until > now);
        if s.show == "off" {
            return vec![];
        }
        let picked = self.picked.as_ref();
        let auto = self
            .auto
            .iter()
            .map(|(m, _)| m)
            .filter(|m| s.show == "all" && picked.is_none_or(|p| p.id != m.id));
        let mut up: Vec<Message> = auto
            .chain(picked)
            .filter(|m| !s.hides(&m.text, &m.author))
            .cloned()
            .collect();
        up.drain(..up.len().saturating_sub(MOST));
        up
    }
}

/// Where each box goes in a rectangle `room` tall: its top, from the
/// rectangle's top, stacked up from the bottom with `gap` between, the
/// last box lowest. Boxes that don't fit above are left out (`None`). The
/// last is always drawn, cut at the bottom if it's taller than the room.
pub fn stack(heights: &[f64], room: f64, gap: f64) -> Vec<Option<f64>> {
    let mut out = vec![None; heights.len()];
    let mut bottom = room;
    for (i, h) in heights.iter().enumerate().rev() {
        let y = bottom - h;
        if y < 0.0 && i + 1 < heights.len() {
            break;
        }
        out[i] = Some(y.max(0.0));
        bottom = y - gap;
    }
    out
}

/// `shown` as a `w`×`h` picture: premultiplied RGBA, top row first. Each
/// message is a dark box with its author over its text.
pub fn picture(shown: &[Message], w: usize, h: usize) -> Option<Vec<u8>> {
    let inner = w as f64 - 2.0 * PAD;
    // Too narrow for a letter: nothing is drawn.
    if inner < TEXT_PX {
        return None;
    }
    let blocks: Vec<(Block, Block)> = shown
        .iter()
        .filter_map(|m| {
            Some((
                Block::new(&cut(&m.author), AUTHOR_PX, inner, true, AUTHOR)?,
                Block::new(&cut(&m.text), TEXT_PX, inner, false, WHITE)?,
            ))
        })
        .collect();
    let heights: Vec<f64> = blocks
        .iter()
        .map(|(a, t)| a.height + 4.0 + t.height + 2.0 * PAD)
        .collect();
    let tops = stack(&heights, h as f64, GAP);
    let room = h as f64;
    draw_rgba(w, h, |ctx| {
        for (((a, t), bh), y) in blocks.iter().zip(&heights).zip(tops) {
            let Some(y) = y else { continue };
            let bw = (a.width.max(t.width) + 2.0 * PAD).min(w as f64);
            let rect = CGRect::new(CGPoint::new(0.0, room - y - bh), CGSize::new(bw, *bh));
            // SAFETY: a null transform; the corners fit, as the box is at
            // least twice PAD each way.
            let path = unsafe { CGPath::with_rounded_rect(rect, 12.0, 12.0, null()) };
            CGContext::set_rgb_fill_color(Some(ctx), 0.07, 0.07, 0.1, 0.9);
            CGContext::add_path(Some(ctx), Some(&path));
            CGContext::fill_path(Some(ctx));
            a.draw(ctx, PAD, y + PAD, room);
            t.draw(ctx, PAD, y + PAD + a.height + 4.0, room);
        }
    })
}

/// Premultiplied RGBA, top row first, as an image for the compositor with
/// its bottom left at the origin.
pub fn image(rgba: Vec<u8>, w: usize, h: usize) -> Option<Retained<CIImage>> {
    assert_eq!(rgba.len(), w * h * 4);
    let space = CGColorSpace::new_device_rgb()?;
    let data = NSData::from_vec(rgba);
    let size = CGSize::new(w as f64, h as f64);
    // SAFETY: `data` holds `h` rows of `w * 4` bytes of RGBA8.
    Some(unsafe {
        CIImage::imageWithBitmapData_bytesPerRow_size_format_colorSpace(
            &data,
            w * 4,
            size,
            kCIFormatRGBA8,
            Some(&space),
        )
    })
}

/// What to lay over the frames: for each layout, for each of its sources,
/// the source's rectangle as [`picture`] draws it. None for a source that
/// isn't chat, or with nothing up.
pub type Drawn = Vec<Vec<Option<Vec<u8>>>>;

pub fn draw(shown: &[Message], layouts: &[Layout]) -> Drawn {
    let one = |s: &Source| {
        (s.kind == "chat" && !shown.is_empty())
            .then(|| picture(shown, s.w as usize, s.h as usize))
            .flatten()
    };
    layouts
        .iter()
        .map(|l| l.source.iter().map(one).collect())
        .collect()
}

/// The pop-ups of one stream, on their own thread: reading `chat.jsonl`
/// and the settings and drawing the text never hold up a frame. The
/// thread ends when this is dropped.
pub struct Drawer {
    picks: Sender<Option<String>>,
    drawn: Receiver<Drawn>,
}

impl Drawer {
    /// For the stream in `folder`. Messages already in its `chat.jsonl`
    /// stay down: an encoder started again mid-stream doesn't show them
    /// twice. `settings` is asked once a second; while it has none, the
    /// last it gave hold, and with none yet nothing is shown. `voting` is
    /// the open poll's number of options, 0 with none: a message that's
    /// only a vote in it doesn't pop up.
    pub fn start(
        folder: &Path,
        layouts: &[Layout],
        mut settings: impl FnMut() -> Option<Settings> + Send + 'static,
        voting: impl Fn() -> usize + Send + 'static,
    ) -> Drawer {
        let (picks, picked) = mpsc::channel::<Option<String>>();
        let (out, drawn) = mpsc::channel::<Drawn>();
        let (file, layouts) = (folder.join(FILE), layouts.to_vec());
        let mut at = end_of(&file);
        std::thread::spawn(move || {
            let start = Instant::now();
            let mut popups = Popups::default();
            let mut now_set: Option<Settings> = None;
            let mut asked: Option<Instant> = None;
            let mut up = vec![];
            loop {
                let pick = match picked.recv_timeout(TICK) {
                    Ok(p) => Some(p),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if asked.is_none_or(|t| t.elapsed() >= SETTINGS_EVERY) {
                    asked = Some(Instant::now());
                    now_set = settings().or(now_set);
                }
                match pick {
                    Some(None) => popups.pick(None),
                    Some(Some(id)) => match find(&file, &id) {
                        Some(m) => popups.pick(Some(m)),
                        None => eprintln!("encoder: no chat message {id:?} to show"),
                    },
                    None => {}
                }
                let lines = new_lines(&file, &mut at);
                let Some(s) = &now_set else { continue };
                let now = start.elapsed().as_secs_f64();
                let options = voting();
                for m in lines.iter().filter_map(Message::of) {
                    if !is_vote(&m.text, options) {
                        popups.arrived(m, now, s);
                    }
                }
                let shown = popups.shown(now, s);
                if shown != up {
                    let drawn = autoreleasepool(|_| draw(&shown, &layouts));
                    up = shown;
                    if out.send(drawn).is_err() {
                        return;
                    }
                }
            }
        });
        Drawer { picks, drawn }
    }

    /// `chat_show`: the message `id` stays up until the next, none takes
    /// it down.
    pub fn pick(&self, id: Option<String>) {
        let _ = self.picks.send(id);
    }

    /// The newest pictures, if they changed since the last call. Doesn't
    /// wait.
    pub fn latest(&self) -> Option<Drawn> {
        self.drawn.try_iter().last()
    }
}

/// The message `id` in `chat.jsonl`.
fn find(path: &Path, id: &str) -> Option<Message> {
    new_lines(path, &mut 0)
        .iter()
        .find(|m| m["id"] == id)
        .and_then(Message::of)
}

/// Where `chat.jsonl`'s last whole line ends: the messages before it stay
/// down. Reads the file's tail only, and parses nothing.
fn end_of(path: &Path) -> u64 {
    const TAIL: u64 = 64 * 1024;
    let Ok(mut f) = File::open(path) else {
        return 0;
    };
    let Ok(len) = f.seek(SeekFrom::End(0)) else {
        return 0;
    };
    let from = len.saturating_sub(TAIL);
    let mut tail = vec![];
    if f.seek(SeekFrom::Start(from))
        .and_then(|_| f.read_to_end(&mut tail))
        .is_err()
    {
        return len;
    }
    // ponytail: a last line longer than TAIL starts mid-line; what's left
    // of it doesn't parse and is skipped, which an old message should be.
    from + tail.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1) as u64
}

/// `chat.jsonl`'s whole lines after byte `at`, which moves past them. A
/// line still being written is left for the next call.
fn new_lines(path: &Path, at: &mut u64) -> Vec<Value> {
    let mut bytes = vec![];
    let read = File::open(path).and_then(|mut f| {
        f.seek(SeekFrom::Start(*at))?;
        f.read_to_end(&mut bytes)
    });
    if read.is_err() {
        return vec![];
    }
    let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    *at += whole as u64;
    bytes[..whole]
        .split(|b| *b == b'\n')
        .filter_map(|l| serde_json::from_slice(l).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(show: &str, hide: &[&str]) -> Settings {
        Settings {
            show: show.into(),
            seconds: 8.0,
            hide: hide.iter().map(|w| w.to_string()).collect(),
        }
    }

    fn msg(id: &str, text: &str) -> Message {
        Message::of(&json!({"id": id, "author": "rifat", "text": text})).unwrap()
    }

    fn ids(v: &[Message]) -> Vec<&str> {
        v.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn three_at_once_each_for_its_seconds() {
        let s = settings("all", &[]);
        let mut p = Popups::default();
        for (i, at) in [0.0, 1.0, 2.0].into_iter().enumerate() {
            p.arrived(msg(&format!("m{i}"), "hi"), at, &s);
        }
        assert_eq!(ids(&p.shown(2.0, &s)), ["m0", "m1", "m2"]);
        // A fourth pushes the oldest off.
        p.arrived(msg("m3", "hi"), 3.0, &s);
        assert_eq!(ids(&p.shown(3.0, &s)), ["m1", "m2", "m3"]);
        // m1 went up at 1 s, so it's down at 9 s.
        assert_eq!(ids(&p.shown(8.9, &s)), ["m1", "m2", "m3"]);
        assert_eq!(ids(&p.shown(9.0, &s)), ["m2", "m3"]);
        assert!(p.shown(11.0, &s).is_empty());
    }

    #[test]
    fn a_picked_message_stays_until_the_next() {
        let all = settings("all", &[]);
        let mut p = Popups::default();
        p.arrived(msg("a", "hi"), 0.0, &all);
        p.arrived(msg("b", "hi"), 0.0, &all);
        p.arrived(msg("c", "hi"), 0.0, &all);
        // Picked, it's shown once, last, and with the newest two.
        p.pick(Some(msg("b", "hi")));
        assert_eq!(ids(&p.shown(1.0, &all)), ["a", "c", "b"]);
        p.pick(Some(msg("x", "hi")));
        assert_eq!(ids(&p.shown(1.0, &all)), ["b", "c", "x"]);
        assert_eq!(ids(&p.shown(100.0, &all)), ["x"]);
        p.pick(None);
        assert!(p.shown(100.0, &all).is_empty());
    }

    #[test]
    fn picked_shows_only_the_pick_and_off_nothing() {
        let picked = settings("picked", &[]);
        let mut p = Popups::default();
        p.arrived(msg("a", "hi"), 0.0, &picked);
        assert!(p.shown(0.0, &picked).is_empty());
        p.pick(Some(msg("b", "hi")));
        assert_eq!(ids(&p.shown(0.0, &picked)), ["b"]);
        // Messages that arrived under all go down when it's picked.
        let all = settings("all", &[]);
        p.arrived(msg("c", "hi"), 0.0, &all);
        assert_eq!(ids(&p.shown(0.0, &picked)), ["b"]);
        assert!(p.shown(0.0, &settings("off", &[])).is_empty());
    }

    #[test]
    fn a_hidden_word_is_never_shown_even_picked() {
        let s = settings("all", &["spam"]);
        let mut p = Popups::default();
        p.arrived(msg("a", "buy SPAMcoin"), 0.0, &s);
        p.arrived(msg("b", "hello"), 0.0, &s);
        // Hidden ones don't push a shown one off.
        for id in ["e", "f", "g"] {
            p.arrived(msg(id, "spam"), 0.0, &s);
        }
        assert_eq!(ids(&p.shown(0.0, &s)), ["b"]);
        p.pick(Some(msg("c", "spam!")));
        assert_eq!(ids(&p.shown(0.0, &s)), ["b"]);
        // An author's name counts too.
        let m = Message::of(&json!({"id": "d", "author": "SpamBot", "text": "hi"})).unwrap();
        p.pick(Some(m));
        assert_eq!(ids(&p.shown(0.0, &s)), ["b"]);
        // A word added mid-stream takes down what's up.
        assert!(
            p.shown(0.0, &settings("all", &["spam", "hello"]))
                .is_empty()
        );
    }

    #[test]
    fn a_bare_vote_is_a_vote_only_while_a_poll_takes_it() {
        assert!(is_vote(" 2 ", 3));
        assert!(!is_vote("2", 0), "no poll open");
        assert!(!is_vote("4", 3), "out of range");
        for not in ["+1", "01", "2!", "2 please", ""] {
            assert!(!is_vote(not, 4), "{not:?}");
        }
    }

    #[test]
    fn text_is_cut_at_200_characters() {
        let long = cut(&"ক".repeat(250));
        assert_eq!(long.chars().count(), 200);
        assert!(long.ends_with("ক…"));
        assert_eq!(cut(&"x".repeat(200)), "x".repeat(200));
        assert_eq!(cut("a\n\n\nb"), "a b");
        // Cut between what's seen as characters, never inside one.
        let long = cut(&"e\u{301}".repeat(250));
        assert_eq!(long, format!("{}…", "e\u{301}".repeat(199)));
        // Drawn in the order it was checked in: "maps", not "spam".
        assert_eq!(cut("\u{202e}maps\u{202c} \u{2067}x\u{2069}"), "maps x");
        // A hide word past the cut still hides it.
        let m = msg("a", &format!("{}spam", "x".repeat(250)));
        let mut p = Popups::default();
        p.pick(Some(m));
        assert!(p.shown(0.0, &settings("all", &["spam"])).is_empty());
        assert!(Message::of(&json!({"id": "c"})).is_none());
    }

    #[test]
    fn boxes_stack_up_from_the_bottom() {
        // Three that fit, 10 apart, the last lowest.
        assert_eq!(
            stack(&[50.0, 60.0, 70.0], 288.0, 10.0),
            [Some(88.0), Some(148.0), Some(218.0)]
        );
        // The oldest that doesn't fit is left out.
        assert_eq!(
            stack(&[150.0, 100.0, 100.0], 288.0, 10.0),
            [None, Some(78.0), Some(188.0)]
        );
        // One taller than the room is drawn from the top, cut.
        assert_eq!(stack(&[50.0, 400.0], 288.0, 10.0), [None, Some(0.0)]);
    }

    #[test]
    fn new_lines_leave_a_half_line() {
        let dir = std::env::temp_dir().join(format!("popups-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.jsonl");
        let mut at = 0;
        assert!(new_lines(&path, &mut at).is_empty());
        std::fs::write(&path, "{\"id\":\"a\"}\n{\"id\":\"b\"}\n{\"id\":").unwrap();
        let got = new_lines(&path, &mut at);
        assert_eq!(got.len(), 2);
        assert_eq!(at, 22);
        assert_eq!(end_of(&path), 22);
        assert_eq!(end_of(&dir.join("none")), 0);
        std::fs::write(&path, "{\"id\":\"a\"}\n{\"id\":\"b\"}\n{\"id\":\"c\"}\n").unwrap();
        assert_eq!(new_lines(&path, &mut at)[0]["id"], "c");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Old messages stay down, a new one pops up, and a pick is found by id.
    #[test]
    fn the_drawer_follows_the_file_and_the_picks() {
        let dir = std::env::temp_dir().join(format!("popups-drawer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let old = "{\"id\":\"old\",\"author\":\"x\",\"text\":\"hi\"}\n";
        std::fs::write(&path, old).unwrap();
        let layouts = studio_core::platform::layouts_of(&Default::default()).unwrap();
        let set = || Some(settings("all", &[]));
        let d = Drawer::start(&dir, &layouts, set, || 0);
        let next = |why: &str| {
            let from = Instant::now();
            loop {
                if let Some(v) = d.latest() {
                    return v;
                }
                assert!(from.elapsed().as_secs() < 5, "{why}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let up = |v: &Drawn| v.iter().flatten().flatten().count();
        std::thread::sleep(TICK * 2);
        assert!(d.latest().is_none(), "an old message popped up");
        let new = "{\"id\":\"new\",\"author\":\"x\",\"text\":\"yo\"}\n";
        std::fs::write(&path, format!("{old}{new}")).unwrap();
        // One chat rectangle in each of the two layouts.
        assert_eq!(up(&next("no pop-up")), 2);
        d.pick(Some("old".into()));
        assert_eq!(up(&next("no pick")), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A Bangla message and one with an emoji, drawn as the horizontal
    /// layout's chat rectangle (640×288). The pictures go to
    /// `$LAYOUT_PICTURES`, or the temp folder, for the pull request.
    #[test]
    #[ignore]
    fn bangla_and_emoji_pop_ups() {
        let dir = std::env::var("LAYOUT_PICTURES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        let shown = [
            msg("a", "ভাই এটা কিভাবে করলেন? স্ক্রিপ্ট আর ক্ষমতা দুটোই দেখান"),
            msg("b", "this is so good 🎉🔥 can you share the repo? 👀"),
        ];
        for (name, shown) in [("bangla", &shown[..1]), ("emoji", &shown[1..])] {
            let rgba = picture(shown, 640, 288).unwrap();
            assert!(rgba.chunks(4).any(|p| p[3] > 0), "nothing drawn");
            // Over a dark grey, as JPEG has no alpha.
            let rgb: Vec<u8> = rgba
                .chunks(4)
                .flat_map(|p| {
                    let under = 48 * (255 - p[3] as u16) / 255;
                    [0, 1, 2].map(|i| (p[i] as u16 + under) as u8)
                })
                .collect();
            let path = dir.join(format!("popup-{name}.jpg"));
            image::save_buffer(&path, &rgb, 640, 288, image::ExtendedColorType::Rgb8).unwrap();
            eprintln!("wrote {}", path.display());
        }
    }
}

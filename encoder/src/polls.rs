//! Polls on the stream (docs/ENCODER.md, Polls): the open poll's count,
//! drawn in each layout's poll rectangle with a bar per option, and its
//! result for 15 seconds after it closes. Core's `poll::tick`, once a
//! second, opens a poll when its section becomes current and closes one
//! whose seconds are up, writing its votes to `project.toml`. The count
//! is read from the chat the encoder reads (`chat.jsonl`).

use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGPath};
use serde_json::{Value, json};
use studio_core::chat::FILE;
use studio_core::platform::Layout;
use studio_core::poll::{self, Poll};

use crate::popups::Drawn;
use crate::text::{Block, draw_rgba};

/// How long a result stays up after its poll closes.
pub const RESULT: SignedDuration = SignedDuration::from_secs(15);
const TICK: Duration = Duration::from_secs(1);

const QUESTION_PX: f64 = 28.0;
const HINT_PX: f64 = 20.0;
const OPTION_PX: f64 = 24.0;
const PAD: f64 = 16.0;
const GAP: f64 = 12.0;
/// The tallest an option's row gets, however much room there is.
const ROW: f64 = 56.0;
const WHITE: [f64; 4] = [1.0; 4];
const DIM: [f64; 4] = [0.72, 0.72, 0.8, 1.0];

/// A poll as it's drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Up {
    pub question: String,
    pub options: Vec<String>,
    pub votes: Vec<u64>,
    /// Whole seconds left, for an open poll with seconds.
    pub left: Option<i64>,
    pub closed: bool,
}

/// What's up at `now`: the open poll, or else the one that closed last,
/// for 15 seconds.
fn shown(all: &[Poll], now: Timestamp) -> Option<&Poll> {
    all.iter().find(|p| p.is_open()).or_else(|| {
        all.iter()
            .filter(|p| p.closed.is_some_and(|c| now < c + RESULT))
            .max_by_key(|p| p.closed)
    })
}

/// "1, 2 or 3" for three options.
fn range(n: usize) -> String {
    let all: Vec<String> = (1..=n).map(|i| i.to_string()).collect();
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => all.concat(),
    }
}

/// Fills a rounded rectangle given by its top left, in a context `room`
/// pixels tall.
fn fill(ctx: &CGContext, (x, y, w, h): (f64, f64, f64, f64), room: f64, rgba: [f64; 4]) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = (h / 2.0).min(10.0).min(w / 2.0);
    let rect = CGRect::new(CGPoint::new(x, room - y - h), CGSize::new(w, h));
    // SAFETY: a null transform; the corners fit, as `r` is at most half
    // of each side.
    let path = unsafe { CGPath::with_rounded_rect(rect, r, r, null()) };
    let [cr, cg, cb, ca] = rgba;
    CGContext::set_rgb_fill_color(Some(ctx), cr, cg, cb, ca);
    CGContext::add_path(Some(ctx), Some(&path));
    CGContext::fill_path(Some(ctx));
}

/// `up` as a `w`×`h` picture: premultiplied RGBA, top row first. The
/// question, how to vote and the time left (or the total, once closed),
/// then each option on a bar as long as its share, with its count.
pub fn picture(up: &Up, w: usize, h: usize) -> Option<Vec<u8>> {
    let (wf, room) = (w as f64, h as f64);
    let inner = wf - 2.0 * PAD;
    // Too narrow for an option and its count: nothing is drawn.
    if inner < OPTION_PX * 6.0 {
        return None;
    }
    let total: u64 = up.votes.iter().sum();
    let hint = match (up.closed, up.left) {
        (true, _) => format!("Result · {total} vote{}", if total == 1 { "" } else { "s" }),
        (false, Some(l)) => format!(
            "Vote {} in chat · {}:{:02} left",
            range(up.options.len()),
            l / 60,
            l % 60
        ),
        (false, None) => format!("Vote {} in chat", range(up.options.len())),
    };
    let question = Block::new(&up.question, QUESTION_PX, inner, true, WHITE)?;
    let hint = Block::new(&hint, HINT_PX, inner, false, DIM)?;
    let top = PAD + question.height + 4.0 + hint.height + GAP;
    let n = up.options.len().max(1) as f64;
    let row = ((room - top - PAD) / n).min(ROW);
    let lead = up.votes.iter().copied().max().unwrap_or(0);
    draw_rgba(w, h, |ctx| {
        fill(ctx, (0.0, 0.0, wf, room), room, [0.07, 0.07, 0.1, 0.9]);
        question.draw(ctx, PAD, PAD, room);
        hint.draw(ctx, PAD, PAD + question.height + 4.0, room);
        for (i, option) in up.options.iter().enumerate() {
            let votes = up.votes.get(i).copied().unwrap_or(0);
            let y = top + i as f64 * row;
            let bar_h = (row - 6.0).max(1.0);
            fill(ctx, (PAD, y, inner, bar_h), room, [1.0, 1.0, 1.0, 0.08]);
            let share = votes as f64 / total.max(1) as f64;
            // The leader is brighter once the poll has closed.
            let alpha = if up.closed && votes == lead && votes > 0 {
                0.95
            } else {
                0.7
            };
            fill(
                ctx,
                (PAD, y, inner * share, bar_h),
                room,
                [0.45, 0.38, 0.95, alpha],
            );
            let Some(count) = Block::new(&votes.to_string(), OPTION_PX, inner, true, WHITE) else {
                continue;
            };
            let room_for_label = inner - count.width - 30.0;
            let text = format!("{}  {option}", i + 1);
            if let Some(label) = Block::new(&text, OPTION_PX, room_for_label, false, WHITE) {
                label.draw(ctx, PAD + 10.0, y + (bar_h - label.height) / 2.0, room);
            }
            let x = PAD + inner - 10.0 - count.width;
            count.draw(ctx, x, y + (bar_h - count.height) / 2.0, room);
        }
    })
}

/// For each layout, for each of its sources, the poll rectangle as
/// [`picture`] draws it; None for a source that isn't a poll, or with no
/// poll up.
pub fn draw(up: Option<&Up>, layouts: &[Layout]) -> Drawn {
    layouts
        .iter()
        .map(|l| {
            l.source
                .iter()
                .map(|s| {
                    let up = up.filter(|_| s.kind == "poll")?;
                    picture(up, s.w as usize, s.h as usize)
                })
                .collect()
        })
        .collect()
}

/// The count of the poll shown, read again only when `chat.jsonl` grows
/// or another poll is shown.
#[derive(Default)]
struct Counter {
    key: Option<(u64, Option<Timestamp>, u64)>,
    votes: Vec<u64>,
}

impl Counter {
    fn votes(&mut self, file: &Path, p: &Poll) -> Vec<u64> {
        let len = fs::metadata(file).map_or(0, |m| m.len());
        let key = Some((p.id, p.closed, len));
        if self.key != key {
            let chat = fs::read_to_string(file).unwrap_or_default();
            let opened = p.opened.expect("a poll shown has opened");
            self.votes = poll::count(&chat, p.options.len(), opened, p.closed);
            self.key = key;
        }
        self.votes.clone()
    }
}

/// The status's `poll`: the open poll with its count so far, or null.
fn view_of(p: Option<&Poll>, votes: &[u64]) -> Value {
    match p.filter(|p| p.is_open()) {
        Some(p) => json!({
            "id": p.id, "question": p.question, "options": p.options,
            "votes": votes, "ends": p.ends(),
        }),
        None => Value::Null,
    }
}

/// The polls of one stream, on their own thread: reading `project.toml`
/// and `chat.jsonl` and drawing never hold up a frame. The thread ends
/// when this is dropped.
pub struct Polls {
    wake: Sender<()>,
    drawn: Receiver<Drawn>,
    view: Arc<Mutex<Value>>,
}

impl Polls {
    /// For the stream in `folder`. An open poll there is taken up as it
    /// is: an encoder started again mid-stream goes on counting it.
    pub fn start(folder: &Path, layouts: &[Layout]) -> Polls {
        let (wake, woken) = mpsc::channel::<()>();
        let (out, drawn) = mpsc::channel::<Drawn>();
        let view = Arc::new(Mutex::new(Value::Null));
        let (folder, layouts, seen) = (folder.to_path_buf(), layouts.to_vec(), view.clone());
        std::thread::spawn(move || run(folder, layouts, woken, out, seen));
        Polls { wake, drawn, view }
    }

    /// A poll was started or ended: look now, not at the next second.
    pub fn wake(&self) {
        let _ = self.wake.send(());
    }

    /// The newest pictures, if they changed since the last call. Doesn't
    /// wait.
    pub fn latest(&self) -> Option<Drawn> {
        self.drawn.try_iter().last()
    }

    /// The status's `poll`.
    pub fn view(&self) -> Value {
        self.view.lock().unwrap().clone()
    }

    /// For the pop-ups: the open poll's number of options, 0 with none.
    pub fn voting(&self) -> impl Fn() -> usize + Send + 'static {
        let view = self.view.clone();
        move || {
            view.lock().unwrap()["options"]
                .as_array()
                .map_or(0, Vec::len)
        }
    }
}

fn run(
    folder: PathBuf,
    layouts: Vec<Layout>,
    woken: Receiver<()>,
    out: Sender<Drawn>,
    view: Arc<Mutex<Value>>,
) {
    let chat = folder.join(FILE);
    let mut counter = Counter::default();
    let (mut up, mut result, mut said): (Option<Up>, Option<u64>, Option<String>) =
        (None, None, None);
    loop {
        match woken.recv_timeout(TICK) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let now = Timestamp::now();
        let all = match poll::tick(&folder, now) {
            Ok(all) => all,
            Err(e) => {
                // Said once, not every second.
                if said.as_ref() != Some(&e) {
                    eprintln!("encoder: polls: {e}");
                    said = Some(e);
                }
                continue;
            }
        };
        said = None;
        let shown = shown(&all, now);
        // A result taken down is counted once more: the reader has written
        // the votes sent just before it closed by now.
        if let Some(id) = result.filter(|id| shown.is_none_or(|p| p.id != *id))
            && let Err(e) = poll::recount(&folder, id)
        {
            eprintln!("encoder: polls: {e}");
        }
        result = shown.filter(|p| p.closed.is_some()).map(|p| p.id);
        let votes = shown.map_or(vec![], |p| counter.votes(&chat, p));
        *view.lock().unwrap() = view_of(shown, &votes);
        let now_up = shown.map(|p| Up {
            question: p.question.clone(),
            options: p.options.clone(),
            votes,
            left: p
                .ends()
                .filter(|_| p.is_open())
                .map(|e| e.duration_since(now).as_secs().max(0)),
            closed: p.closed.is_some(),
        });
        if now_up != up {
            let drawn = autoreleasepool(|_| draw(now_up.as_ref(), &layouts));
            up = now_up;
            if out.send(drawn).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poll(id: u64, opened: &str, closed: Option<&str>) -> Poll {
        Poll {
            id,
            question: "What next?".into(),
            options: vec!["Shorts".into(), "Chat replay".into()],
            section: None,
            seconds: Some(60),
            opened: Some(opened.parse().unwrap()),
            closed: closed.map(|c| c.parse().unwrap()),
            votes: vec![],
            rest: Default::default(),
        }
    }

    fn t(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn the_open_poll_shows_then_its_result_for_15_seconds() {
        let open = poll(2, "2026-12-05T14:30:00Z", None);
        let done = poll(1, "2026-12-05T14:20:00Z", Some("2026-12-05T14:21:00Z"));
        let both = [done.clone(), open];
        assert_eq!(shown(&both, t("2026-12-05T14:21:05Z")).unwrap().id, 2);
        let one = [done];
        assert_eq!(shown(&one, t("2026-12-05T14:21:14Z")).unwrap().id, 1);
        assert!(shown(&one, t("2026-12-05T14:21:15Z")).is_none());
        assert_eq!(range(2), "1 or 2");
        assert_eq!(range(4), "1, 2, 3 or 4");
    }

    #[test]
    fn the_status_has_only_the_open_poll() {
        let open = poll(2, "2026-12-05T14:30:00Z", None);
        let v = view_of(Some(&open), &[3, 1]);
        assert_eq!(
            v,
            json!({"id": 2, "question": "What next?", "options": ["Shorts", "Chat replay"],
                "votes": [3, 1], "ends": "2026-12-05T14:31:00Z"})
        );
        let done = poll(1, "2026-12-05T14:20:00Z", Some("2026-12-05T14:21:00Z"));
        assert!(view_of(Some(&done), &[3, 1]).is_null());
    }

    /// Drawn only in poll rectangles: the horizontal layout's and the
    /// vertical's.
    #[test]
    fn a_poll_is_drawn_in_each_layouts_poll_rectangle() {
        let layouts = studio_core::platform::layouts_of(&Default::default()).unwrap();
        let up = Up {
            question: "What next?".into(),
            options: vec!["Shorts".into(), "Chat replay".into(), "Thumbnails".into()],
            votes: vec![12, 30, 4],
            left: Some(42),
            closed: false,
        };
        let drawn = draw(Some(&up), &layouts);
        for (l, pics) in layouts.iter().zip(&drawn) {
            for (s, p) in l.source.iter().zip(pics) {
                assert_eq!(p.is_some(), s.kind == "poll", "{} {}", l.name, s.kind);
            }
        }
        assert_eq!(drawn.iter().flatten().flatten().count(), 2);
        assert!(draw(None, &layouts).iter().flatten().all(Option::is_none));
    }

    /// The poll drawn as the horizontal and vertical layouts' poll
    /// rectangles, open and closed. The pictures go to `$LAYOUT_PICTURES`,
    /// or the temp folder, for the pull request.
    #[test]
    #[ignore]
    fn polls_in_both_layouts() {
        let dir = std::env::var("LAYOUT_PICTURES")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        let layouts = studio_core::platform::layouts_of(&Default::default()).unwrap();
        let open = Up {
            question: "পরের ভিডিও কোনটা? What next?".into(),
            options: vec!["Shorts".into(), "Chat replay".into(), "Thumbnails".into()],
            votes: vec![12, 30, 4],
            left: Some(42),
            closed: false,
        };
        let closed = Up {
            left: None,
            closed: true,
            ..open.clone()
        };
        for l in &layouts {
            let s = l.source.iter().find(|s| s.kind == "poll").unwrap();
            let (w, h) = (s.w as usize, s.h as usize);
            for (name, up) in [("open", &open), ("closed", &closed)] {
                let rgba = picture(up, w, h).unwrap();
                assert!(rgba.chunks(4).any(|p| p[3] > 0), "nothing drawn");
                let rgb: Vec<u8> = rgba
                    .chunks(4)
                    .flat_map(|p| {
                        let under = 48 * (255 - p[3] as u16) / 255;
                        [0, 1, 2].map(|i| (p[i] as u16 + under) as u8)
                    })
                    .collect();
                let path = dir.join(format!("poll-{}-{name}.jpg", l.name));
                image::save_buffer(
                    &path,
                    &rgb,
                    w as u32,
                    h as u32,
                    image::ExtendedColorType::Rgb8,
                )
                .unwrap();
                eprintln!("wrote {}", path.display());
            }
        }
    }
}

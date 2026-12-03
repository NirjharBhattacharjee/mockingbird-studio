//! The player's controls, the strip and the notes panel, shared by Review,
//! (M7-7a) a video's step page and Watch. Nothing here calls an operation: the
//! page writes what [`Marks::panel`] hands back with `note_add`, and the
//! `redo` [`send_back`] hands back.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align, Button, Context, Frame, Id, Key, Layout, Modal, Modifiers, Rect, RichText, Sense,
    Stroke, TextEdit, Ui, WidgetInfo, WidgetType, pos2, vec2,
};
use objc2::MainThreadMarker;
use serde_json::Value;
use studio_core::project::Note;

use super::theme;
use crate::media::player::Player;

thread_local! {
    /// The one player, kept off the page state because AVPlayer lives on the
    /// main thread. Closed by [`stop`] when the page changes.
    static PLAYER: RefCell<Option<(PathBuf, Player)>> = const { RefCell::new(None) };
    /// The file [`stop`] closed and where it was, so it opens there again.
    static STOPPED: RefCell<Option<(PathBuf, f64)>> = const { RefCell::new(None) };
}

/// Stops and closes the player, so nothing plays behind another page.
pub fn stop() {
    PLAYER.with_borrow_mut(|p| {
        if let Some((path, player)) = p.take() {
            player.pause();
            STOPPED.set(Some((path, player.current_time())));
        }
    });
}

/// Forgets where [`stop`] left the player, so the next file opened starts
/// at the beginning.
pub fn forget() {
    STOPPED.take();
}

/// Where playback is: the player's clock when there's a player, else where
/// the last seek put it. Headless tests have no player (AVPlayer needs the
/// main thread), so a click on the strip still moves the playhead there.
#[derive(Default)]
pub struct Playhead {
    path: Option<PathBuf>,
    at: f64,
    pub error: Option<String>,
}

impl Playhead {
    /// Opens `path` unless it's open already. After [`stop`], the same file
    /// opens again where it was.
    pub fn load(&mut self, path: &Path) {
        if self.path.as_deref() != Some(path) {
            self.path = Some(path.into());
            self.at = 0.0;
            self.error = None;
        }
        let open = PLAYER.with_borrow(|p| p.as_ref().is_some_and(|(at, _)| at == path));
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if open || self.error.is_some() {
            return;
        }
        if let Some((_, at)) = STOPPED.take().filter(|(p, _)| p == path) {
            self.at = at;
        }
        stop();
        match Player::open(path, mtm) {
            Ok(mut player) => {
                if self.at > 0.0 {
                    player.seek(self.at);
                }
                PLAYER.set(Some((path.into(), player)));
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// The file loaded, if any.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn with<R>(&self, f: impl FnOnce(&mut Player) -> R) -> Option<R> {
        PLAYER.with_borrow_mut(|p| match p {
            Some((path, player)) if Some(&*path) == self.path.as_ref() => Some(f(player)),
            _ => None,
        })
    }

    pub fn now(&self) -> f64 {
        self.with(|p| p.current_time()).unwrap_or(self.at)
    }

    pub fn seek(&mut self, seconds: f64) {
        self.at = seconds.max(0.0);
        self.with(|p| p.seek(seconds.max(0.0)));
    }

    pub fn playing(&self) -> bool {
        self.with(|p| p.is_playing()).unwrap_or(false)
    }

    pub fn toggle(&mut self) {
        self.with(|p| if p.is_playing() { p.pause() } else { p.play() });
    }

    pub fn pause(&mut self) {
        self.at = self.now();
        self.with(|p| p.pause());
    }

    /// The player's length, once it knows it.
    pub fn duration(&self) -> Option<f64> {
        self.with(|p| p.duration()).flatten()
    }

    /// The video, as large as fits, on a dark panel the size of `size`.
    pub fn show(&self, ui: &mut Ui, size: egui::Vec2) {
        Frame::new()
            .fill(theme::PANEL)
            .corner_radius(theme::RADIUS)
            .show(ui, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                ui.centered_and_justified(|ui| {
                    let shown = self.with(|p| {
                        p.error()
                            .map(|e| ui.label(RichText::new(e).color(theme::DIM)));
                        p.show(ui);
                    });
                    if shown.is_none() {
                        let why = self.error.as_deref().unwrap_or("No player here");
                        ui.label(RichText::new(why).color(theme::DIM));
                    }
                });
            });
    }

    /// Play or pause, and the time against the length.
    pub fn controls(&mut self, ui: &mut Ui, length: f64) {
        let label = if self.playing() {
            "⏸ Pause"
        } else {
            "▶ Play"
        };
        if ui.button(label).clicked() {
            self.toggle();
        }
        ui.label(RichText::new(format!("{} / {}", clock(self.now()), clock(length))).monospace());
    }
}

/// A part of a clip, from `submit`'s segments.
pub struct Segment {
    pub label: String,
    pub from: f64,
    pub to: f64,
}

/// An output's segments, as `status` lists them.
pub fn segments(output: &Value) -> Vec<Segment> {
    let list = output["segments"].as_array().cloned().unwrap_or_default();
    list.iter()
        .filter_map(|s| {
            Some(Segment {
                label: s["label"].as_str()?.into(),
                from: s["from"].as_f64()?,
                to: s["to"].as_f64()?,
            })
        })
        .collect()
}

/// "1:05", or "1:02:05" past an hour.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// The strip under the player: segments as ticks, notes as pins, a stretch
/// as a bar, and the playhead. Returns where a click asked to seek.
pub fn strip(
    ui: &mut Ui,
    length: f64,
    segments: &[Segment],
    notes: &[&Note],
    now: f64,
) -> Option<f64> {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Slider, true, "Timeline"));
    if length <= 0.0 {
        ui.painter().rect_filled(rect, 6.0, theme::PANEL);
        return None;
    }
    let x = |t: f64| rect.left() + (t.clamp(0.0, length) / length) as f32 * rect.width();
    let p = ui.painter();
    let mut tip = None;
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 8.0));
    p.rect_filled(track, 4.0, theme::RAISED);
    for s in segments {
        p.line_segment(
            [
                pos2(x(s.from), rect.top() + 6.0),
                pos2(x(s.from), rect.bottom() - 6.0),
            ],
            Stroke::new(1.0, theme::DIM),
        );
        if response
            .hover_pos()
            .is_some_and(|h| (h.x - x(s.from)).abs() < 4.0)
        {
            tip = Some(format!("{}, {}–{}", s.label, clock(s.from), clock(s.to)));
        }
    }
    for n in notes {
        let Some(at) = n.at else { continue };
        let hit = match n.to {
            Some(to) => {
                let bar = Rect::from_x_y_ranges(x(at)..=x(to), track.y_range());
                p.rect_filled(bar, 4.0, theme::ACCENT.gamma_multiply(0.6));
                bar.expand(4.0)
            }
            None => {
                let c = pos2(x(at), rect.top() + 6.0);
                p.circle_filled(c, 4.0, theme::ACCENT);
                Rect::from_center_size(c, vec2(10.0, 40.0))
            }
        };
        if response.hover_pos().is_some_and(|h| hit.contains(h)) {
            tip = Some(n.text.clone());
        }
    }
    p.line_segment(
        [pos2(x(now), rect.top()), pos2(x(now), rect.bottom())],
        Stroke::new(2.0, theme::TEXT),
    );
    let seek = response
        .clicked()
        .then(|| response.interact_pointer_pos())
        .flatten()
        .map(|pos| ((pos.x - rect.left()) / rect.width()) as f64 * length);
    if let Some(tip) = tip {
        response.on_hover_text(tip);
    }
    seek.map(|t| t.clamp(0.0, length))
}

/// A note to write: its words, and where in the file it starts and ends.
pub struct NewNote {
    pub text: String,
    pub at: Option<f64>,
    pub to: Option<f64>,
}

/// The stretch being marked with i and o, and the note being typed.
#[derive(Default)]
pub struct Marks {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub text: String,
    /// "Press i first", until the next key.
    pub hint: Option<&'static str>,
    focus: bool,
    /// A note handed back and not answered yet. The page clears it on the
    /// `note_add` reply.
    pub sending: bool,
}

impl Marks {
    /// A new file starts with nothing marked.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The stretch marked, only when it ends after it starts.
    fn stretch(&self) -> Option<(f64, f64)> {
        self.start.zip(self.end).filter(|(at, to)| to > at)
    }

    /// Space, i, o and n. A key typed into a text field isn't one of these.
    pub fn keys(&mut self, ui: &mut Ui, playhead: &mut Playhead, length: f64) {
        if ui.ctx().wants_keyboard_input() {
            return;
        }
        let pressed = |k| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if pressed(Key::Space) {
            playhead.toggle();
        }
        if pressed(Key::I) {
            self.hint = None;
            self.start = Some(playhead.now());
            self.end = None;
        }
        if pressed(Key::O) {
            // No later than the length `submit` measured, which the player
            // can pass by a hair.
            match self.start {
                None => self.hint = Some("Press i first"),
                Some(start) => {
                    let now = playhead.now();
                    let end = if length > 0.0 { now.min(length) } else { now };
                    if end > start {
                        self.hint = None;
                        self.end = Some(end);
                    } else {
                        self.hint = Some("Press o after the start");
                    }
                }
            }
        }
        if pressed(Key::N) {
            playhead.pause();
            self.hint = None;
            self.start = Some(playhead.now());
            self.end = None;
            self.focus = true;
        }
    }

    /// The note's words, given the focus after n.
    pub fn field(&mut self, ui: &mut Ui, hint: &str) -> egui::Response {
        let field = ui.add(
            TextEdit::singleline(&mut self.text)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus) {
            field.request_focus();
        }
        field
    }

    /// The notes on this file, each time a button that seeks; what i and o
    /// marked; the three usual notes and a free one. Returns where to seek
    /// and the note to write.
    pub fn panel(
        &mut self,
        ui: &mut Ui,
        title: &str,
        notes: &[&Note],
        now: f64,
    ) -> (Option<f64>, Option<NewNote>) {
        let (mut seek, mut add) = (None, None);
        ui.label(RichText::new(title).text_style(theme::section()));
        if notes.is_empty() {
            ui.label(RichText::new("No notes yet.").color(theme::DIM));
        }
        for n in notes {
            ui.horizontal_wrapped(|ui| {
                if let Some(at) = n.at {
                    let when = match n.to {
                        Some(to) => format!("{}–{}", clock(at), clock(to)),
                        None => clock(at),
                    };
                    if ui.button(RichText::new(when).monospace()).clicked() {
                        seek = Some(at);
                    }
                }
                ui.label(&n.text);
            });
        }
        ui.add_space(8.0);
        let mark = |t: Option<f64>| t.map_or("—".into(), clock);
        ui.label(
            RichText::new(format!(
                "[i] start {}   [o] end {}",
                mark(self.start),
                mark(self.end)
            ))
            .color(theme::DIM),
        );
        if let Some(hint) = self.hint {
            ui.label(RichText::new(hint).color(theme::WARN));
        }
        let field = self.field(ui, "What to change");
        let typed = self.text.trim().to_string();
        let said = |words: &str| {
            [words, &typed]
                .into_iter()
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(": ")
        };
        let ready = !self.sending;
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(ready, Button::new("Start here")).clicked() {
                add = Some((said("Start here"), Some(self.start.unwrap_or(now)), None));
            }
            if ui.add_enabled(ready, Button::new("End here")).clicked() {
                add = Some((said("End here"), Some(self.end.unwrap_or(now)), None));
            }
            let stretch = self.stretch();
            let cut = ui
                .add_enabled(ready && stretch.is_some(), Button::new("Cut this out"))
                .on_disabled_hover_text("Press i where the cut starts and o where it ends.");
            if let (true, Some((at, to))) = (cut.clicked(), stretch) {
                add = Some((said("Cut this out"), Some(at), Some(to)));
            }
        });
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            let button = ui.add_enabled(ready && !typed.is_empty(), Button::new("Add a note"));
            if (button.clicked() || enter) && ready && !typed.is_empty() {
                // A time only when it means something: marked, or played.
                let at = self.start.or((now > 0.0).then_some(now));
                add = Some((typed.clone(), at, self.stretch().map(|(_, to)| to)));
            }
        });
        self.sending |= add.is_some();
        // Cleared by the page once the note is written, so a refusal keeps it.
        (seek, add.map(|(text, at, to)| NewNote { text, at, to }))
    }
}

/// The Send back sheet: the notes that go back, each after `place` and its
/// times, and one optional overall note, else `fallback`. Returns the note
/// to send once Send back is clicked, and whether the sheet closes.
pub fn send_back(
    ctx: &Context,
    overall: &mut String,
    notes: &[Note],
    place: impl Fn(&Note) -> String,
    fallback: &str,
    busy: bool,
) -> (Option<String>, bool) {
    let (mut sent, mut close) = (None, false);
    let modal = Modal::new(Id::new("send back")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.label(RichText::new("Send back with notes").text_style(theme::section()));
        if notes.is_empty() {
            ui.label(RichText::new("No notes yet. Say what to change below.").color(theme::DIM));
        }
        for n in notes {
            let mut line = place(n);
            if let Some(at) = n.at {
                line += &format!(" {}", clock(at));
            }
            if let Some(to) = n.to {
                line += &format!("–{}", clock(to));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(line.trim()).monospace().color(theme::DIM));
                ui.label(&n.text);
            });
        }
        ui.add(
            TextEdit::multiline(overall)
                .hint_text("Anything else (optional)")
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            let note = match overall.trim() {
                "" if notes.is_empty() => None,
                "" => Some(fallback.to_string()),
                t => Some(t.to_string()),
            };
            let send = ui.add_enabled(note.is_some() && !busy, Button::new("Send back"));
            if send.clicked() {
                sent = note;
            }
            close = ui.button("Cancel").clicked();
        });
    });
    (sent, close || modal.should_close())
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn clock_reads_minutes_then_hours() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(clock(3725.0), "1:02:05");
    }
}

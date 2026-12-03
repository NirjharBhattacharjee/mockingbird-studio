//! Watch (DECEMBER.md C4): a made video in the player, notes pinned to its
//! moments, each about its sound or its picture, and Fix notes. Every change
//! goes through `make_notes`, as over MCP and the command line. The notes are
//! kept outside the video's folder, and each is saved as it's added, so
//! closing the window loses none. Fix notes hands them over and starts a job
//! that makes only the noted moments again (C5); Making follows it.

use std::path::Path;

use eframe::egui::{Button, Key, RichText, Ui, vec2};
use serde_json::{Value, json};
use studio_core::project::Note;

use super::activity::since;
use super::make::sentence;
use super::theme;
use super::timeline::{self, Marks, Playhead, clock};

/// `(label, make_notes's about)`.
const ABOUT: [(&str, &str); 2] = [("Picture", "picture"), ("Sound", "sound")];
const SIDE: f32 = 300.0;

#[derive(Default)]
pub struct Watch {
    pub playhead: Playhead,
    marks: Marks,
    /// What the note being typed is about, from [`ABOUT`].
    about: usize,
    /// `make_notes`'s latest answer, once it has come.
    notes: Option<Value>,
    /// The notes couldn't be read: why. Asked again only on Try again.
    failed: Option<String>,
    loading: bool,
    /// A remove or a fix sent and not answered yet.
    busy: bool,
    /// The last change refused, in the op's words.
    refused: Option<String>,
    /// Read the notes again: a fix ended.
    stale: bool,
}

impl Watch {
    /// Reads the notes again on the next frame, keeping these meanwhile.
    pub fn reload(&mut self) {
        self.stale = true;
    }

    /// Takes a `make_notes` reply: `notes` the first read, `note_add` and
    /// `notes_set` a change. Every answer is the whole list.
    pub fn take(&mut self, to: &str, result: Result<Value, String>) {
        match to {
            "notes" => self.loading = false,
            "note_add" => self.marks.sending = false,
            _ => self.busy = false,
        }
        match result {
            Ok(v) => {
                if to == "note_add" {
                    self.marks.clear();
                }
                self.notes = Some(v);
                self.failed = None;
                self.refused = None;
            }
            Err(e) if to == "notes" => self.failed = Some(e),
            Err(e) => self.refused = Some(e),
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: &str,
        video: &Path,
        send: &mut dyn FnMut(&str, Value, &'static str),
    ) {
        if (self.stale || self.notes.is_none() && self.failed.is_none()) && !self.loading {
            self.loading = true;
            self.stale = false;
            send("make_notes", json!({"id": id}), "notes");
        }
        self.playhead.load(video);
        let length = self.playhead.duration().unwrap_or(0.0);
        let notes: Vec<Note> = self
            .notes
            .as_ref()
            .and_then(|v| serde_json::from_value(v["notes"].clone()).ok())
            .unwrap_or_default();
        let fixes = self
            .notes
            .as_ref()
            .and_then(|v| v["fixes"].as_array().cloned())
            .unwrap_or_default();
        self.marks.keys(ui, &mut self.playhead, length);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                let width = (ui.available_width() - SIDE - 16.0).max(200.0);
                ui.set_width(width);
                self.playhead
                    .show(ui, vec2(width, (width * 9.0 / 16.0).min(360.0)));
                ui.horizontal(|ui| self.playhead.controls(ui, length));
                let pins: Vec<&Note> = notes.iter().collect();
                let now = self.playhead.now();
                if let Some(t) = timeline::strip(ui, length, &[], &pins, now) {
                    self.playhead.seek(t);
                }
                ui.label(
                    RichText::new("Space play · n note here · i o stretch · Enter add")
                        .color(theme::DIM),
                );
            });
            ui.vertical(|ui| {
                ui.set_width(SIDE);
                self.panel(ui, id, &notes, &fixes, length, send);
            });
        });
    }

    /// The notes, each time a button that seeks; a new note; Fix notes.
    fn panel(
        &mut self,
        ui: &mut Ui,
        id: &str,
        notes: &[Note],
        fixes: &[Value],
        length: f64,
        send: &mut dyn FnMut(&str, Value, &'static str),
    ) {
        // A fix whose job failed or was cancelled gives its notes back.
        let gave_back = |f: &Value| matches!(f["job_state"].as_str(), Some("failed" | "cancelled"));
        let handed: Vec<u64> = fixes
            .iter()
            .filter(|f| !gave_back(f))
            .flat_map(|f| f["notes"].as_array().cloned().unwrap_or_default())
            .filter_map(|n| n.as_u64())
            .collect();
        ui.label(RichText::new("Notes").text_style(theme::section()));
        if let Some(why) = self.failed.clone() {
            let why = format!("Couldn't read the notes: {why}");
            ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
            if ui.button("Try again").clicked() {
                self.failed = None;
            }
            return;
        }
        if self.notes.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Reading the notes…").color(theme::DIM));
            });
            return;
        }
        if notes.is_empty() {
            ui.label(
                RichText::new("No notes yet. Press n to pin one where the video is.")
                    .color(theme::DIM),
            );
        }
        // Each note: its time, what it's about and its button, then its words.
        for n in notes {
            ui.horizontal(|ui| {
                if let Some(at) = n.at {
                    let when = match n.to {
                        Some(to) => format!("{}–{}", clock(at), clock(to)),
                        None => clock(at),
                    };
                    if ui.button(RichText::new(when).monospace()).clicked() {
                        self.playhead.seek(at);
                    }
                }
                let about = ABOUT.iter().find(|a| a.1 == n.step).map_or("", |a| a.0);
                ui.label(RichText::new(about).color(theme::ACCENT_TEXT));
                if handed.contains(&n.id) {
                    ui.label(RichText::new("✓ handed over").color(theme::DIM));
                } else if ui
                    .add_enabled(!self.busy, Button::new("Remove").small())
                    .clicked()
                {
                    self.busy = true;
                    send("make_notes", json!({"id": id, "remove": n.id}), "notes_set");
                }
            });
            ui.label(&n.text);
            ui.add_space(8.0);
        }
        ui.add_space(12.0);
        let now = self.playhead.now();
        let at = self.marks.start.unwrap_or(now);
        // No later than the player's length, which its clock can pass by a hair.
        let at = if length > 0.0 { at.min(length) } else { at };
        let to = self.marks.start.and(self.marks.end).filter(|to| *to > at);
        let when = match to {
            Some(to) => format!("{}–{}", clock(at), clock(to)),
            None => clock(at),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("New note at {when}, about")).color(theme::DIM));
            for (i, (label, _)) in ABOUT.iter().enumerate() {
                ui.selectable_value(&mut self.about, i, *label);
            }
        });
        if let Some(hint) = self.marks.hint {
            ui.label(RichText::new(hint).color(theme::WARN));
        }
        let label = ui.label(RichText::new("What to change").color(theme::DIM));
        let field = self
            .marks
            .field(ui, "Too quiet here, or cut this shot")
            .labelled_by(label.id);
        let typed = self.marks.text.trim().to_string();
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let ready = !self.marks.sending && !typed.is_empty();
        let add = ui.add_enabled(
            ready,
            Button::new(if self.marks.sending {
                "Adding…"
            } else {
                "Add a note"
            }),
        );
        if (add.clicked() || enter) && ready {
            self.marks.sending = true;
            self.refused = None;
            let mut args = json!({"id": id, "text": typed, "about": ABOUT[self.about].1, "at": at});
            if let Some(to) = to {
                args["to"] = json!(to);
            }
            send("make_notes", args, "note_add");
        }
        if let Some(why) = &self.refused {
            ui.label(RichText::new(sentence(why)).color(theme::LIVE));
        }
        ui.add_space(12.0);
        let open = notes.iter().filter(|n| !handed.contains(&n.id)).count();
        let label = if self.busy { "Saving…" } else { "Fix notes" };
        let fix = ui
            .add_enabled(
                open > 0 && !self.busy,
                Button::new(label).min_size(theme::GO),
            )
            .on_disabled_hover_text("Add a note first.");
        if fix.clicked() {
            self.busy = true;
            self.refused = None;
            send("make_notes", json!({"id": id, "fix": "yes"}), "notes_set");
        }
        if let Some(last) = fixes.last() {
            let ago = last["at"]
                .as_str()
                .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                .map_or(String::new(), |t| format!(" {} ago", since(t.as_second())));
            let (said, colour) = match last["job_state"].as_str() {
                Some("done") => (
                    format!(
                        "Handed over{ago}. Only the noted moments were made again; the rest was measured against the video before and is unchanged."
                    ),
                    theme::DIM,
                ),
                Some("failed" | "cancelled") => {
                    let why = last["error"]
                        .as_str()
                        .map(|e| e.trim_start_matches("make: "))
                        .unwrap_or("it was cancelled");
                    (
                        sentence(&format!(
                            "The fix didn't go through: {why}. The video is as it was, and its notes are open again"
                        )),
                        theme::LIVE,
                    )
                }
                _ => (format!("Handed over{ago}."), theme::DIM),
            };
            ui.label(RichText::new(said).color(colour));
        }
    }
}

//! New video (DECEMBER.md C2): one line, a recording, a length and a
//! layout, then Make. Calls `look_setting` and `make`, as the MCP tools do;
//! the made video's job keeps going after the window closes.

use eframe::egui::{Button, RichText, TextEdit, Ui};
use serde_json::{Value, json};

use super::Page as Go;
use super::backend::{self, Page, page};
use super::theme;

/// `(label, the make op's length)`.
pub const LENGTHS: [(&str, &str); 3] = [
    ("Under a minute", "30-60"),
    ("1 to 3 minutes", "60-180"),
    ("3 to 10 minutes", "180-600"),
];
/// `(label, the make op's layout)`.
pub const LAYOUTS: [(&str, &str); 3] = [
    ("Wide 16:9", "16:9"),
    ("Tall 9:16", "9:16"),
    ("Square 1:1", "1:1"),
];

#[derive(Default)]
pub struct NewVideo {
    line: String,
    recording: String,
    length: usize,
    layout: usize,
    /// "Studio picks the look", once `look_setting` answers.
    look: Option<bool>,
    seen: Option<u64>,
    /// A `make` or `look_setting` on=yes sent and not answered yet.
    sending: bool,
    /// The last refusal, in the op's words.
    refused: Option<String>,
    /// `make`'s reply: the job and its folder.
    started: Option<Value>,
}

pub fn show(ui: &mut Ui) -> Option<Go> {
    let page = page::<NewVideo>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    for r in backend.replies() {
        state.take(r.to, r.result);
    }
    if backend::opened(&mut state.seen, ui.ctx()) {
        backend.load("look_setting", json!({}), "look", true);
    }
    let mut send = |op: &str, args: Value, to: &'static str| backend.send(op, args, to);
    state.ui(ui, &mut send)
}

impl NewVideo {
    /// A refusal is also a toast (see [`page`]).
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        if to != "look" {
            self.sending = false;
        }
        match (to, result) {
            ("look" | "look_on", Ok(v)) => {
                self.look = v["studio_picks"].as_bool();
                if to == "look_on" {
                    self.refused = None;
                }
            }
            ("make", Ok(v)) => self.started = Some(v),
            ("look", Err(_)) => {}
            (_, Err(e)) => self.refused = Some(e),
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) -> Option<Go> {
        ui.heading("New video");
        ui.label(
            RichText::new(
                "Say what the video should be, give it a recording, and Studio makes it.",
            )
            .color(theme::DIM),
        );
        ui.add_space(theme::GAP);
        if let Some(v) = &self.started {
            return self.done(ui, v.clone());
        }
        // A file dropped anywhere on the window while this page shows.
        let dropped = ui
            .ctx()
            .input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(p) = dropped.filter(|_| !self.sending) {
            self.recording = p.display().to_string();
        }
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let label = ui.label(RichText::new("What should it be?").color(theme::DIM));
            ui.add(
                TextEdit::singleline(&mut self.line)
                    .hint_text("A one-minute tip on cutting pauses, for beginners")
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            ui.add_space(12.0);
            let label = ui.label(RichText::new("The recording").color(theme::DIM));
            theme::inset().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
                let drop = if hovering {
                    "Let go to use this file"
                } else {
                    "Drop a recording on the window, or type its path"
                };
                ui.label(RichText::new(drop).color(theme::DIM));
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.recording)
                            .hint_text("/Users/you/Movies/recording.mov")
                            .desired_width(ui.available_width() - 100.0),
                    )
                    .labelled_by(label.id);
                    if ui.button("Choose…").clicked()
                        && let Some(at) = rfd::FileDialog::new()
                            .add_filter("Video", &["mov", "mp4", "m4v", "mkv"])
                            .pick_file()
                    {
                        self.recording = at.display().to_string();
                    }
                });
            });
            ui.add_space(12.0);
            choose(ui, "Length", &LENGTHS, &mut self.length);
            choose(ui, "Layout", &LAYOUTS, &mut self.layout);
        });
        ui.add_space(theme::GAP);
        let look_off = self.look == Some(false);
        if look_off {
            theme::inset().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label("Studio picks each video's look only if you let it. It's off, so nothing can be made yet.");
                if ui
                    .add_enabled(!self.sending, Button::new("Let Studio pick the look"))
                    .clicked()
                {
                    self.sending = true;
                    send("look_setting", json!({"on": "yes"}), "look_on");
                }
            });
            ui.add_space(8.0);
        }
        if let Some(why) = &self.refused {
            ui.label(RichText::new(sentence(why)).color(theme::LIVE));
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            let ready = !self.line.trim().is_empty() && !self.recording.trim().is_empty();
            let label = if self.sending { "Starting…" } else { "Make" };
            let make = ui
                .add_enabled(
                    ready && !look_off && !self.sending,
                    Button::new(label).min_size(theme::GO),
                )
                .on_disabled_hover_text(if look_off {
                    "Let Studio pick the look first"
                } else {
                    "Say what it should be and give a recording first"
                });
            if self.sending {
                ui.spinner();
            }
            if make.clicked() {
                self.sending = true;
                self.refused = None;
                let args = json!({
                    "line": self.line.trim(),
                    "recording": self.recording.trim(),
                    "length": LENGTHS[self.length].1,
                    "layout": LAYOUTS[self.layout].1,
                });
                send("make", args, "make");
            }
        });
        None
    }

    /// The job started: where it is, and where to follow it.
    fn done(&mut self, ui: &mut Ui, v: Value) -> Option<Go> {
        let mut go = None;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Started. Studio is making your video.")
                    .text_style(theme::section())
                    .color(theme::READY),
            );
            ui.label("It keeps going if you close this window.");
            let id = v["job"]["id"].as_str().unwrap_or_default();
            ui.label(RichText::new(format!("Job {id}")).color(theme::DIM));
            let folder = v["folder"].as_str().unwrap_or_default();
            ui.label(RichText::new(folder).monospace().color(theme::DIM));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Follow it in Activity").clicked() {
                    go = Some(Go::Activity);
                }
                if ui.button("Make another").clicked() {
                    *self = Self {
                        look: self.look,
                        seen: self.seen,
                        ..Default::default()
                    };
                }
            });
        });
        go
    }
}

/// A row of choices, one picked, each reachable with Tab.
fn choose(ui: &mut Ui, what: &str, options: &[(&str, &str)], picked: &mut usize) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [80.0, 20.0],
            eframe::egui::Label::new(RichText::new(what).color(theme::DIM)),
        );
        for (i, (label, _)) in options.iter().enumerate() {
            ui.selectable_value(picked, i, *label);
        }
    });
}

/// The op's refusal as the window says it: its first letter upper case and
/// a full stop at the end.
fn sentence(why: &str) -> String {
    let mut c = why.trim().chars();
    let mut s: String = c
        .next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default();
    if !s.ends_with(['.', '!', '?']) {
        s.push('.');
    }
    s
}

//! Clips: the streams whose clips are waiting for you, and Review, where
//! each clip is kept or dropped, noted, then approved or sent back (M7-5b).
//! Calls `projects`, `status`, `short_decide`, `note_add`, `approve` and
//! `redo`, as the old window did. Once approved, a kept clip is posted from
//! [`post`]'s panel.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, Context, Id, Key, Layout, Modal, Modifiers, RichText, ScrollArea, TextEdit,
    TextureHandle, TextureOptions, Ui, vec2,
};
use serde_json::{Value, json};
use studio_core::project::Note;

use super::backend::{self, Page, page};
use super::post;
use super::theme;
use super::timeline::{self, Marks, Playhead};
use crate::media::player;

/// The agent can submit a new round while the page is open.
const REFRESH: Duration = Duration::from_secs(2);
const STEP: &str = "clips";

#[derive(Default)]
pub struct Review {
    /// `(folder, title, state)` of each stream whose clips wait for you or
    /// are approved, to post.
    streams: Vec<(String, String, String)>,
    /// The stream being reviewed, and its last `status`.
    open: Option<String>,
    status: Value,
    clip: usize,
    playhead: Playhead,
    marks: Marks,
    /// The Send back sheet's overall note, while the sheet is open.
    sheet: Option<String>,
    asked: Option<Instant>,
    /// The pass the page was last drawn on.
    seen: Option<u64>,
    waiting: bool,
    /// The stream the `status` in flight is about, so a reply for a stream
    /// left meanwhile is dropped.
    asked_for: Option<String>,
    /// An Approve or Send back sent and not answered yet.
    deciding: bool,
    /// Each clip's first frame, or `None` when it has none.
    thumbs: HashMap<PathBuf, Option<TextureHandle>>,
}

/// One clip of the round, from `status`.
struct Clip {
    path: String,
    /// What plays: the preview copy when there is one.
    play: PathBuf,
    length: f64,
    output: Value,
    /// `keep`, `drop` or "".
    decision: String,
}

/// Opens the Clips page on `project`'s review rather than the list.
pub fn open(ctx: &Context, project: &str) {
    let page = page::<Review>(ctx);
    let mut page = page.lock().unwrap();
    page.state.open_on(project);
}

pub fn show(ui: &mut Ui) {
    let page = page::<Review>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    for r in backend.replies() {
        state.take(r.to, r.result);
    }
    let minimised = ui.ctx().input(|i| i.viewport().minimized == Some(true));
    let opened = backend::opened(&mut state.seen, ui.ctx());
    let due = opened || state.asked.is_none_or(|t| t.elapsed() >= REFRESH);
    if due && !state.waiting && !minimised {
        state.asked = Some(Instant::now());
        state.waiting = true;
        state.asked_for = state.open.clone();
        match &state.open {
            Some(p) => backend.load("status", json!({"project": p}), "status", opened),
            None => backend.load("projects", json!({}), "projects", opened),
        }
    }
    ui.ctx().request_repaint_after(REFRESH);
    let mut send = |op: &str, args: Value| backend.send(op, args, op_name(op));
    match state.open.clone() {
        Some(project) => state.review(ui, &project, &mut send),
        None => state.list(ui),
    }
}

/// A reply is addressed by a `&'static str`; these are the ops sent here.
fn op_name(op: &str) -> &'static str {
    ["short_decide", "note_add", "approve", "redo"]
        .into_iter()
        .find(|o| *o == op)
        .unwrap_or("other")
}

/// The Words table's name for a step's state.
fn says(state: &str) -> &str {
    match state {
        "todo" => "Not started",
        "review" => "Waiting for you",
        "approved" => "Approved",
        "done" => "Done",
        "redo" => "Sent back",
        other => other,
    }
}

impl Review {
    fn open_on(&mut self, project: &str) {
        self.open = Some(project.into());
        self.status = Value::Null;
        self.clip = 0;
        self.asked = None;
    }

    /// A refusal is already a toast (see [`page`]).
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        if matches!(to, "status" | "projects") {
            self.waiting = false;
        }
        if matches!(to, "approve" | "redo") {
            self.deciding = false;
        }
        let Ok(v) = result else { return };
        match to {
            "projects" => {
                let list = v["projects"].as_array().cloned().unwrap_or_default();
                // ponytail: every approved stream stays listed; hide the
                // ones with every kept clip posted if the list grows long.
                self.streams = list
                    .iter()
                    .filter_map(|p| {
                        let steps = p["steps"].as_array()?;
                        let step = steps.iter().find(|s| s["id"] == STEP)?;
                        let state = text(&step["state"]);
                        matches!(state.as_str(), "review" | "approved")
                            .then(|| (text(&p["project"]), text(&p["title"]), state))
                    })
                    .collect();
            }
            "status" if self.asked_for == self.open => self.status = v,
            "status" => self.asked = None,
            "note_add" => {
                let open = self.open.clone().unwrap_or_default();
                let clips = self.clips(&open);
                if clips.get(self.clip).map(|c| c.path.as_str()) == v["path"].as_str() {
                    self.marks.clear();
                }
                self.asked = None;
            }
            "redo" => {
                self.sheet = None;
                self.asked = None;
            }
            _ => self.asked = None,
        }
    }

    fn list(&mut self, ui: &mut Ui) {
        if self.streams.is_empty() {
            theme::empty(
                ui,
                "Clips",
                "No clips waiting for you",
                "After a stream, its clips show up here for you to keep or drop.",
            );
            return;
        }
        ui.heading("Clips");
        ui.label(
            RichText::new("Streams with clips waiting for you, or approved to post.")
                .color(theme::DIM),
        );
        ui.add_space(8.0);
        let mut picked = None;
        for (project, title, state) in &self.streams {
            ui.horizontal(|ui| {
                if ui.button(title).clicked() {
                    picked = Some(project.clone());
                }
                ui.label(RichText::new(says(state)).color(theme::DIM));
            });
        }
        if let Some(project) = picked {
            self.open_on(&project);
        }
    }

    fn step(&self) -> &Value {
        let steps = self.status["steps"].as_array();
        steps
            .and_then(|s| s.iter().find(|s| s["id"] == STEP))
            .unwrap_or(&Value::Null)
    }

    fn clips(&self, project: &str) -> Vec<Clip> {
        let outputs = self.step()["output"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        outputs
            .into_iter()
            .map(|o| {
                let path = text(&o["path"]);
                let at = |p: &str| Path::new(project).join(p);
                let proxy = o["proxy"].as_str().map(at).filter(|p| p.is_file());
                Clip {
                    play: proxy.unwrap_or_else(|| at(&path)),
                    length: o["duration"].as_f64().unwrap_or(0.0),
                    decision: text(&o["decision"]["decision"]),
                    path,
                    output: o,
                }
            })
            .collect()
    }

    fn notes(&self) -> Vec<Note> {
        let open = self.status["open_notes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        open.into_iter()
            .filter_map(|n| serde_json::from_value::<Note>(n).ok())
            .filter(|n| n.step == STEP)
            .collect()
    }

    fn review(&mut self, ui: &mut Ui, project: &str, send: &mut dyn FnMut(&str, Value)) {
        let clips = self.clips(project);
        let state = text(&self.step()["state"]);
        let in_review = state == "review";
        ui.horizontal(|ui| {
            if ui.button("← Clips").clicked() {
                timeline::stop();
                self.open = None;
                self.asked = None;
            }
            ui.heading(text(&self.status["title"]));
            ui.label(RichText::new(says(&state)).color(theme::DIM));
        });
        if clips.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No clips in this round").text_style(theme::section()));
                ui.label(
                    RichText::new("Your agent submits them when they're rendered.")
                        .color(theme::DIM),
                );
            });
            return;
        }
        self.clip = self.clip.min(clips.len() - 1);
        let count = |d: &str| clips.iter().filter(|c| c.decision == d).count();
        let (kept, dropped) = (count("keep"), count("drop"));
        let undecided = clips.len() - kept - dropped;
        let notes = self.notes();

        // The keys act only here, with a clip showing, and not while typing
        // or while the sheet is open.
        if self.sheet.is_none() && !ui.ctx().wants_keyboard_input() {
            let pressed = |k| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            if pressed(Key::ArrowLeft) {
                self.clip = self.clip.saturating_sub(1);
            }
            if pressed(Key::ArrowRight) {
                self.clip = (self.clip + 1).min(clips.len() - 1);
            }
            for (key, decision) in [(Key::K, "keep"), (Key::D, "drop")] {
                if pressed(key) && in_review {
                    let path = &clips[self.clip].path;
                    send(
                        "short_decide",
                        json!({"project": project, "path": path, "decision": decision}),
                    );
                }
            }
        }
        let clip = &clips[self.clip];
        if self.playhead.path() != Some(clip.play.as_path()) {
            self.marks.clear();
        }
        self.playhead.load(&clip.play);
        // The length `submit` measured, else the player's once it knows.
        let length = match clip.length {
            0.0 => self.playhead.duration().unwrap_or(0.0),
            l => l,
        };
        if self.sheet.is_none() {
            self.marks.keys(ui, &mut self.playhead, length);
        }

        ui.horizontal(|ui| {
            ui.label(format!(
                "{} clips · {kept} kept · {dropped} dropped · {undecided} undecided",
                clips.len()
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let approve = ui
                    .add_enabled(
                        in_review && undecided == 0 && !self.deciding,
                        Button::new("Approve"),
                    )
                    .on_disabled_hover_text("Keep or drop every clip first.");
                if approve.clicked() {
                    self.deciding = true;
                    send("approve", json!({"project": project, "step": STEP}));
                }
                if ui
                    .add_enabled(in_review, Button::new("Send back"))
                    .clicked()
                {
                    self.sheet = Some(String::new());
                }
            });
        });
        self.thumbnails(ui, &clips);
        let clip = &clips[self.clip];
        let on_clip: Vec<&Note> = notes
            .iter()
            .filter(|n| n.path.as_deref() == Some(clip.path.as_str()))
            .collect();
        ui.horizontal_top(|ui| {
            let side = 280.0;
            ui.vertical(|ui| {
                let width = ui.available_width() - side - 16.0;
                ui.set_width(width);
                self.playhead.show(ui, vec2(width, (width * 9.0 / 16.0).min(360.0)));
                ui.horizontal(|ui| self.playhead.controls(ui, length));
                let now = self.playhead.now();
                if let Some(t) = timeline::strip(ui, length, &timeline::segments(&clip.output), &on_clip, now) {
                    self.playhead.seek(t);
                }
                ui.horizontal(|ui| {
                    for (label, decision) in [("Keep", "keep"), ("Drop", "drop")] {
                        let b = Button::new(label).selected(clip.decision == decision);
                        if ui.add_enabled(in_review, b).clicked() {
                            send("short_decide", json!({"project": project, "path": clip.path, "decision": decision}));
                        }
                    }
                    ui.label(RichText::new("← → clips · K keep · D drop · Space play · i o stretch · n note").color(theme::DIM));
                });
            });
            ui.vertical(|ui| {
                ui.set_width(side);
                let approved = matches!(state.as_str(), "approved" | "done");
                if approved && clip.decision == "keep" {
                    if post::show(ui, project, &self.status, &clip.path) {
                        self.asked = None;
                    }
                    return;
                }
                let title = format!("Notes on clip {:02}", self.clip + 1);
                let (seek, add) = self.marks.panel(ui, &title, &on_clip, self.playhead.now());
                if let Some(t) = seek {
                    self.playhead.seek(t);
                }
                if let Some(n) = add {
                    let mut args = json!({"project": project, "step": STEP, "text": n.text, "path": clip.path});
                    if let Some(at) = n.at {
                        args["at"] = json!(at);
                    }
                    if let Some(to) = n.to {
                        args["to"] = json!(to);
                    }
                    send("note_add", args);
                }
            });
        });
        self.sheet(ui.ctx(), project, &clips, &notes, send);
    }

    /// One button per clip, its first frame when it has one, with its mark.
    fn thumbnails(&mut self, ui: &mut Ui, clips: &[Clip]) {
        ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, c) in clips.iter().enumerate() {
                    let mark = match c.decision.as_str() {
                        "keep" => " ✓",
                        "drop" => " ✖",
                        _ => "",
                    };
                    let label = match post::mark(&self.status, &c.path) {
                        "" => format!("{:02}{mark}", i + 1),
                        post => format!("{:02}{mark} {post}", i + 1),
                    };
                    // Not cached until the file is there, so a clip still
                    // rendering gets its frame once it lands.
                    let thumb = if c.play.is_file() {
                        self.thumbs.entry(c.play.clone()).or_insert_with(|| {
                            // ponytail: drawn on the UI thread, once per clip; a worker if rounds get long.
                            let image = player::thumbnail(&c.play, 160.0).ok()?;
                            Some(ui.ctx().load_texture(
                                c.path.clone(),
                                image,
                                TextureOptions::LINEAR,
                            ))
                        })
                    } else {
                        &None
                    };
                    let button = match thumb {
                        Some(t) => Button::image_and_text((t.id(), vec2(96.0, 54.0)), label),
                        None => Button::new(label).min_size(vec2(96.0, 54.0)),
                    };
                    if ui.add(button.selected(i == self.clip)).clicked() {
                        self.clip = i;
                    }
                }
            });
        });
    }

    /// Send back: the notes that go back, and one optional overall note.
    fn sheet(
        &mut self,
        ctx: &Context,
        project: &str,
        clips: &[Clip],
        notes: &[Note],
        send: &mut dyn FnMut(&str, Value),
    ) {
        let Some(overall) = &mut self.sheet else {
            return;
        };
        let mut close = false;
        let modal = Modal::new(Id::new("send back")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new("Send back with notes").text_style(theme::section()));
            if notes.is_empty() {
                ui.label(
                    RichText::new("No notes yet. Say what to change below.").color(theme::DIM),
                );
            }
            for n in notes {
                let clip = clips.iter().position(|c| Some(&c.path) == n.path.as_ref());
                let mut line = clip.map_or(String::new(), |i| format!("Clip {:02} ", i + 1));
                if let Some(at) = n.at {
                    line += &timeline::clock(at);
                }
                if let Some(to) = n.to {
                    line += &format!("–{}", timeline::clock(to));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(line).monospace().color(theme::DIM));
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
                    "" => Some("See the notes on the clips.".to_string()),
                    t => Some(t.to_string()),
                };
                if ui
                    .add_enabled(note.is_some() && !self.deciding, Button::new("Send back"))
                    .clicked()
                {
                    self.deciding = true;
                    send(
                        "redo",
                        json!({"project": project, "step": STEP, "note": note}),
                    );
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close || modal.should_close() {
            self.sheet = None;
        }
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

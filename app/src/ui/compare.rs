//! Compare (L2): two made videos side by side as A and B, with which is
//! which hidden until the person chooses. Every step goes through `pairs`,
//! as over MCP and the command line. Only one player plays at a time, so
//! the side not playing waits behind its Play button.

use std::path::PathBuf;

use eframe::egui::{Button, Frame, RichText, TextEdit, Ui, vec2};
use serde_json::{Value, json};

use super::backend::{self, Page, page};
use super::make::sentence;
use super::theme;
use super::timeline::Playhead;

const SIDES: [&str; 2] = ["A", "B"];
const PICKS: [&str; 3] = ["A", "B", "tie"];

#[derive(Default)]
pub struct Compare {
    /// `pairs next`'s answer, once it has come.
    pair: Option<Value>,
    /// The pair couldn't be read: why. Asked again only on Try again.
    failed: Option<String>,
    loading: bool,
    /// The side playing, from [`SIDES`].
    side: usize,
    playhead: Playhead,
    pick: Option<&'static str>,
    reason: String,
    /// Kept from pair to pair.
    by: String,
    sending: bool,
    /// The last choice refused, in the op's words.
    refused: Option<String>,
    /// `pairs choose`'s answer: the choice, and which was which.
    saved: Option<Value>,
    /// The pass the page was last drawn on.
    seen: Option<u64>,
}

pub fn show(ui: &mut Ui) {
    let page = page::<Compare>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    for r in backend.replies() {
        state.take(r.to, r.result);
    }
    // Opened again: ask again, as videos may have been made or the pair
    // chosen elsewhere since. A choice on screen stays until Next pair.
    if backend::opened(&mut state.seen, ui.ctx())
        && !state.loading
        && !state.sending
        && state.saved.is_none()
    {
        state.pair = None;
        state.failed = None;
    }
    let mut send = |op: &str, args: Value, to: &'static str| backend.send(op, args, to);
    state.ui(ui, &mut send);
}

impl Compare {
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        match (to, result) {
            ("next", Ok(v)) => {
                self.loading = false;
                self.pair = Some(v);
            }
            ("next", Err(e)) => {
                self.loading = false;
                self.failed = Some(e);
            }
            ("choose", Ok(v)) if v["saved"].is_object() => {
                super::timeline::stop();
                self.sending = false;
                self.saved = Some(v["saved"].clone());
                self.pick = None;
                self.reason.clear();
                self.refused = None;
            }
            ("choose", Ok(_)) => {
                self.sending = false;
                self.refused = Some("the choice came back without what was saved".into());
            }
            ("choose", Err(e)) => {
                self.sending = false;
                self.refused = Some(e);
            }
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        if self.pair.is_none() && self.failed.is_none() && !self.loading {
            self.loading = true;
            send("pairs", json!({"action": "next"}), "next");
        }
        if let Some(why) = self.failed.clone() {
            ui.heading("Compare");
            let why = format!("Couldn't pick a pair: {why}");
            ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
            if ui.button("Try again").clicked() {
                self.failed = None;
            }
            return;
        }
        let Some(pair) = self.pair.clone() else {
            ui.heading("Compare");
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Picking two videos…").color(theme::DIM));
            });
            return;
        };
        if let Some(saved) = self.saved.clone() {
            return self.done(ui, &saved);
        }
        let Some(id) = pair["pair"].as_str() else {
            theme::empty(
                ui,
                "Compare",
                "Two made videos are needed to compare",
                "Make another on New video, then come back.",
            );
            ui.vertical_centered(|ui| {
                if ui.button("New pair").clicked() {
                    self.reset();
                }
            });
            return;
        };
        ui.heading("Compare");
        ui.label(
            RichText::new("Watch both, then say which is better and why. Which video each is shows after you choose.")
                .color(theme::DIM),
        );
        ui.add_space(12.0);
        let width = ((ui.available_width() - 16.0) / 2.0).max(200.0);
        let size = vec2(width, (width * 9.0 / 16.0).min(320.0));
        ui.horizontal_top(|ui| {
            for (i, side) in SIDES.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.label(RichText::new(format!("Video {side}")).text_style(theme::section()));
                    let path = pair[side.to_lowercase()].as_str().map(PathBuf::from);
                    match path {
                        Some(path) if self.side == i => {
                            self.playhead.load(&path);
                            self.playhead.show(ui, size);
                            let length = self.playhead.duration().unwrap_or(0.0);
                            ui.horizontal(|ui| self.playhead.controls(ui, length));
                        }
                        _ => {
                            Frame::new()
                                .fill(theme::PANEL)
                                .corner_radius(theme::RADIUS)
                                .show(ui, |ui| {
                                    ui.set_min_size(size);
                                    ui.set_max_size(size);
                                    ui.centered_and_justified(|ui| {
                                        if ui.button(format!("▶ Watch {side}")).clicked() {
                                            self.playhead.pause();
                                            self.side = i;
                                        }
                                    });
                                });
                        }
                    }
                });
            }
        });
        ui.add_space(16.0);
        self.choice(ui, id, send);
    }

    fn choice(&mut self, ui: &mut Ui, id: &str, send: &mut dyn FnMut(&str, Value, &'static str)) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Better:").color(theme::DIM));
            for p in PICKS {
                let label = if p == "tie" { "Tie" } else { p };
                if ui.selectable_label(self.pick == Some(p), label).clicked() {
                    self.pick = Some(p);
                }
            }
        });
        let label = ui.label(RichText::new("Why").color(theme::DIM));
        ui.add(
            TextEdit::singleline(&mut self.reason)
                .hint_text("The cut is tighter and the sound is clearer")
                .desired_width(480.0),
        )
        .labelled_by(label.id);
        let label = ui.label(RichText::new("Your name").color(theme::DIM));
        ui.add(TextEdit::singleline(&mut self.by).desired_width(240.0))
            .labelled_by(label.id);
        ui.add_space(8.0);
        let ready = self.pick.is_some()
            && !self.reason.trim().is_empty()
            && !self.by.trim().is_empty()
            && !self.sending;
        let label = if self.sending { "Saving…" } else { "Choose" };
        let go = ui
            .add_enabled(ready, Button::new(label).min_size(theme::GO))
            .on_disabled_hover_text("Pick A, B or Tie, say why and give your name.");
        if go.clicked() {
            self.sending = true;
            self.refused = None;
            send(
                "pairs",
                json!({"action": "choose", "pair": id, "pick": self.pick,
                       "reason": self.reason.trim(), "by": self.by.trim()}),
                "choose",
            );
        }
        if let Some(why) = self.refused.clone() {
            ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
            if ui.button("New pair").clicked() {
                self.reset();
            }
        }
    }

    /// A new pair, keeping the name and when the page was last drawn.
    fn reset(&mut self) {
        super::timeline::stop();
        *self = Self {
            by: std::mem::take(&mut self.by),
            seen: self.seen,
            ..Self::default()
        };
    }

    /// Which was which, now that the choice is saved, and the next pair.
    fn done(&mut self, ui: &mut Ui, saved: &Value) {
        ui.heading("Compare");
        let pick = saved["pick"].as_str().unwrap_or_default();
        let said = if pick == "tie" {
            "Saved: a tie.".to_string()
        } else {
            format!("Saved: {pick} is better.")
        };
        ui.label(RichText::new(said).text_style(theme::section()));
        for side in SIDES {
            let video = saved[side.to_lowercase()]["video"].as_str().unwrap_or("?");
            ui.label(format!("{side} was video {video}"));
        }
        ui.add_space(12.0);
        if ui
            .add(Button::new("Next pair").min_size(theme::GO))
            .clicked()
        {
            self.reset();
        }
    }
}

//! Ideas: each niche's last scan and its shortlist (M7-8). Calls `niches`,
//! `topics`, `projects`, `scan` and `topic_pick`, as the old Today page did.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{Button, Context, Frame, Id, Modal, RichText, ScrollArea, Stroke, TextEdit, Ui};
use serde_json::{Value, json};
use studio_core::scan::Scan;

use super::backend::{self, Page, page, pages};
use super::theme;

/// The scheduled scan or the agent can change a shortlist while it's open.
const REFRESH: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Ideas {
    /// `(id, name)` of each niche, in the config's order.
    niches: Vec<(String, String)>,
    scans: Vec<Scan>,
    /// `(niche, why)` for a niche whose scan can't be read.
    errors: Vec<(String, String)>,
    /// The folder of the newest listed project, where a new one goes.
    near: Option<PathBuf>,
    asked: Option<Instant>,
    /// The pass the page was last drawn on.
    seen: Option<u64>,
    /// Replies to the last refresh still to come.
    waiting: usize,
    scanning: bool,
    /// The folder the last "Make a video" made.
    made: Option<String>,
    pick: Option<Pick>,
}

/// The "Make a video" sheet.
struct Pick {
    niche: String,
    day: String,
    topic: String,
    title: String,
    dir: String,
    sending: bool,
}

pub fn show(ui: &mut Ui) {
    let page = page::<Ideas>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    for r in backend.replies() {
        state.take(r.to, r.result, ui.ctx());
    }
    let minimised = ui.ctx().input(|i| i.viewport().minimized == Some(true));
    let opened = backend::opened(&mut state.seen, ui.ctx());
    let due = opened || state.asked.is_none_or(|t| t.elapsed() >= REFRESH);
    if due && state.waiting == 0 && !minimised {
        state.asked = Some(Instant::now());
        state.waiting = 3;
        for op in ["niches", "topics", "projects"] {
            backend.load(op, json!({}), op, opened);
        }
    }
    ui.ctx().request_repaint_after(REFRESH);
    let mut send = |op: &str, args: Value, to: &'static str| backend.send(op, args, to);
    state.ui(ui, &mut send);
}

impl Ideas {
    /// A refusal is already a toast (see [`page`]).
    fn take(&mut self, to: &str, result: Result<Value, String>, ctx: &Context) {
        if matches!(to, "niches" | "topics" | "projects") {
            self.waiting -= 1;
        }
        let Ok(v) = result else {
            if to == "topic_pick" {
                self.pick = None;
            }
            self.scanning &= to != "scan";
            return;
        };
        let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
        match to {
            "niches" => {
                self.niches = list("niches")
                    .iter()
                    .map(|n| (text(&n["id"]), text(&n["name"])))
                    .collect()
            }
            "topics" => {
                self.scans = list("scans")
                    .into_iter()
                    .filter_map(|s| serde_json::from_value(s).ok())
                    .collect();
                self.errors = list("errors")
                    .iter()
                    .map(|e| (text(&e["niche"]), text(&e["error"])))
                    .collect();
            }
            "projects" => {
                self.near = list("projects")
                    .last()
                    .and_then(|p| Path::new(&text(&p["project"])).parent().map(Into::into))
            }
            "scan" => {
                self.scanning = false;
                // A niche that couldn't be scanned: the others still were.
                let errors = list("errors")
                    .iter()
                    .map(|e| format!("{}: {}", text(&e["niche"]), text(&e["error"])))
                    .collect::<Vec<_>>();
                pages(ctx).lock().unwrap().errors.extend(errors);
                self.asked = None;
            }
            "topic_pick" => {
                self.pick = None;
                self.made = Some(format!(
                    "Made the video in {}. It's under Videos.",
                    text(&v["project"])
                ));
                self.asked = None;
            }
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        if self.niches.is_empty() {
            theme::empty(
                ui,
                "Ideas",
                "No ideas yet",
                "Add a niche and its feeds in Settings to get ideas here.",
            );
            return;
        }
        ui.horizontal(|ui| {
            ui.heading("Ideas");
            let label = if self.scanning {
                "Scanning…"
            } else {
                "Scan now"
            };
            if ui.add_enabled(!self.scanning, Button::new(label)).clicked() {
                self.scanning = true;
                self.made = None;
                send("scan", json!({}), "scan");
            }
            ui.label(
                RichText::new("Fetches your feeds only. Your agent picks the shortlist.")
                    .color(theme::DIM),
            );
        });
        if let Some(made) = &self.made {
            ui.label(RichText::new(made).color(theme::READY));
        }
        ui.add_space(8.0);
        ScrollArea::vertical().show(ui, |ui| {
            for (id, name) in self.niches.clone() {
                self.card(ui, &id, &name);
                ui.add_space(8.0);
            }
        });
        self.sheet(ui, send);
    }

    fn card(&mut self, ui: &mut Ui, id: &str, name: &str) {
        Frame::new()
            .fill(theme::PANEL)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(8)
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(name).text_style(theme::section()));
                for (_, e) in self.errors.iter().filter(|e| e.0 == id) {
                    ui.label(RichText::new(e).color(theme::WARN));
                }
                let Some(s) = self.scans.iter().find(|s| s.niche == id) else {
                    ui.label(RichText::new("Not scanned yet. Press Scan now.").color(theme::DIM));
                    return;
                };
                let by = match s.shortlist_by.as_deref() {
                    Some("command") => " · shortlist by your command",
                    Some("agent") => " · shortlist by your agent",
                    _ => "",
                };
                ui.label(
                    RichText::new(format!(
                        "Scanned {} ago · {} new items{by}",
                        super::activity::since(s.at.as_second()),
                        s.items.len()
                    ))
                    .color(theme::DIM),
                );
                for f in &s.feeds {
                    if let Some(e) = &f.error {
                        ui.label(RichText::new(format!("{}: {e}", f.url)).color(theme::WARN));
                    }
                }
                if let Some(e) = &s.error {
                    ui.label(
                        RichText::new(format!("The shortlist command failed: {e}"))
                            .color(theme::WARN),
                    );
                }
                if s.topics.is_empty() {
                    let why = if s.items.is_empty() {
                        "Nothing new in the feeds."
                    } else {
                        "No shortlist yet. Ask your agent to rank these items."
                    };
                    ui.label(RichText::new(why).color(theme::DIM));
                }
                for t in &s.topics {
                    ui.separator();
                    ui.label(RichText::new(&t.title).text_style(theme::section()));
                    if !t.why.is_empty() {
                        ui.label(&t.why);
                    }
                    for link in &t.items {
                        // Plain text: nothing from a feed becomes a link.
                        let item = s.items.iter().find(|i| i.link == *link);
                        let from = item.map_or(link.as_str(), |i| i.title.as_str());
                        ui.label(RichText::new(format!("From: {from} · {link}")).color(theme::DIM));
                    }
                    if let Some(p) = &t.project {
                        ui.label(
                            RichText::new(format!("Made into a video: {}", p.display()))
                                .color(theme::READY),
                        );
                    } else if ui
                        .button("Make a video…")
                        .on_hover_text(format!("Make a video from {}", t.title))
                        .clicked()
                    {
                        self.pick = Some(Pick {
                            niche: id.into(),
                            day: s.day.to_string(),
                            topic: t.id.clone(),
                            title: t.title.clone(),
                            dir: self.suggest(&t.title, &t.id).display().to_string(),
                            sending: false,
                        });
                    }
                }
            });
    }

    /// A folder named after the topic, next to the newest project, or in
    /// ~/Movies when there's none.
    fn suggest(&self, title: &str, id: &str) -> PathBuf {
        let near = self.near.clone().unwrap_or_else(|| {
            Path::new(&std::env::var("HOME").unwrap_or_default()).join("Movies")
        });
        near.join(slug(title, id))
    }

    fn sheet(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        let Some(p) = &mut self.pick else { return };
        let mut close = false;
        let modal = Modal::new(Id::new("make a video")).show(ui.ctx(), |ui| {
            ui.set_width(480.0);
            ui.label(RichText::new("Make a video").text_style(theme::section()));
            ui.label(&p.title);
            ui.label(RichText::new("Its folder").color(theme::DIM));
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut p.dir).desired_width(340.0));
                if ui.button("Choose…").clicked()
                    && let Some(at) = rfd::FileDialog::new().pick_folder()
                {
                    p.dir = at.join(slug(&p.title, &p.topic)).display().to_string();
                }
            });
            ui.horizontal(|ui| {
                let make = Button::new(if p.sending { "Making…" } else { "Make the video" });
                if ui
                    .add_enabled(!p.sending && !p.dir.trim().is_empty(), make)
                    .clicked()
                {
                    p.sending = true;
                    self.made = None;
                    let args = json!({"niche": p.niche, "day": p.day, "topic": p.topic, "dir": p.dir.trim()});
                    send("topic_pick", args, "topic_pick");
                }
                if ui.add_enabled(!p.sending, Button::new("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        if close || (modal.should_close() && !p.sending) {
            self.pick = None;
        }
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// The topic's title in lower case with dashes, or `topic-<id>`.
fn slug(title: &str, id: &str) -> String {
    let s: String = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let s: String = s.chars().take(60).collect();
    let s = s.trim_end_matches('-');
    if s.is_empty() {
        format!("topic-{id}")
    } else {
        s.to_string()
    }
}

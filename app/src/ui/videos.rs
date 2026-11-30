//! Videos: every listed project, and a project's page with its steps
//! (M7-7a, M7-7b). Calls `projects`, `project_new`, `project_add`,
//! `project_remove`, `status`, `round_text`, `sheet`, `note_add`,
//! `short_decide`, `approve`, `redo` and `unclaim`, as the old window did.
//! An upload step, a film's or a short's, is the posting panel in
//! [`post`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, ColorImage, Context, Frame, Id, Layout, Modal, RichText, ScrollArea, TextEdit,
    TextureHandle, TextureOptions, Ui, vec2,
};
use serde_json::{Value, json};
use studio_core::project::Note;

use super::activity::since;
use super::backend::{Page, page};
use super::post;
use super::theme;
use super::timeline::{self, Marks, Playhead};
use crate::media::pdf::Pdf;

/// The agent can submit or claim while the page is open.
const REFRESH: Duration = Duration::from_secs(2);
/// A claim older than this may be from a session that has gone.
const STALE: i64 = 30 * 60;
const SIDE: f32 = 280.0;

thread_local! {
    /// The PDF showing, kept off the page state because PDFKit's document
    /// isn't `Send`.
    /// Keyed `path|round`, like the images, so a new version reloads.
    static PDF: RefCell<Option<(String, Result<Pdf, String>)>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub struct Videos {
    /// The `projects` reply's entries.
    list: Vec<Value>,
    /// The project open, its last `status`, and the step and file picked.
    open: Option<String>,
    status: Value,
    step: Option<String>,
    file: Option<String>,
    /// The text showing (`round_text`), and the description sheet (`sheet`).
    text: Fetch,
    desc: Fetch,
    playhead: Playhead,
    marks: Marks,
    /// A note on a file with no timeline, being typed, and whether its
    /// `note_add` is in flight.
    note: String,
    noting: bool,
    /// The Send back sheet's overall note, while the sheet is open.
    back: Option<String>,
    add: Option<Add>,
    /// `(folder, title)` of the project Remove asks about.
    remove: Option<(String, String)>,
    asked: Option<Instant>,
    waiting: bool,
    /// The project the `status` in flight is about.
    asked_for: Option<String>,
    /// An Approve or Send back sent and not answered yet.
    deciding: bool,
    images: HashMap<String, Option<TextureHandle>>,
}

/// An op's reply for what's showing, asked once per version and one call at
/// a time, so a failure is the last ask's. A failed ask waits `REFRESH`
/// before it's sent again; another ask doesn't wait.
#[derive(Default)]
struct Fetch {
    got: Value,
    asked: Option<(Value, u64)>,
    out: bool,
    failed: Option<Instant>,
}

impl Fetch {
    /// The reply to `op` with `args` for `round`, or `None` while it's asked
    /// for. A reply echoes its args and names its round.
    fn get(
        &mut self,
        op: &str,
        args: Value,
        round: u64,
        send: &mut dyn FnMut(&str, Value),
    ) -> Option<Value> {
        let mut asked = args.as_object().into_iter().flatten();
        if self.got["round"] == round && asked.all(|(k, v)| self.got[k] == *v) {
            return Some(self.got.clone());
        }
        let want = Some((args.clone(), round));
        let wait = self.failed.is_none_or(|f| f.elapsed() < REFRESH);
        if self.out || (self.asked == want && wait) {
            return None;
        }
        self.asked = want;
        self.out = true;
        self.failed = None;
        send(op, args);
        None
    }

    fn take(&mut self, result: Result<Value, String>) {
        self.out = false;
        match result {
            Ok(v) => self.got = v,
            Err(_) => self.failed = Some(Instant::now()),
        }
    }
}

/// The New video or Add existing folder sheet.
struct Add {
    new: bool,
    title: String,
    dir: String,
    sending: bool,
}

pub fn show(ui: &mut Ui) {
    let page = page::<Videos>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    for r in backend.replies() {
        state.take(r.to, r.result);
    }
    let minimised = ui.ctx().input(|i| i.viewport().minimized == Some(true));
    let due = state.asked.is_none_or(|t| t.elapsed() >= REFRESH);
    if due && !state.waiting && !minimised {
        state.asked = Some(Instant::now());
        state.waiting = true;
        state.asked_for = state.open.clone();
        match &state.open {
            Some(p) => backend.send("status", json!({"project": p}), "status"),
            None => backend.send("projects", json!({}), "projects"),
        }
    }
    ui.ctx().request_repaint_after(REFRESH);
    let mut send = |op: &str, args: Value| backend.send(op, args, op_name(op));
    match state.open.clone() {
        Some(project) => state.project(ui, &project, &mut send),
        None => state.list(ui, &mut send),
    }
}

/// A reply is addressed by a `&'static str`; these are the ops sent here.
fn op_name(op: &str) -> &'static str {
    [
        "round_text",
        "sheet",
        "note_add",
        "short_decide",
        "approve",
        "redo",
        "unclaim",
        "project_new",
        "project_add",
        "project_remove",
    ]
    .into_iter()
    .find(|o| *o == op)
    .unwrap_or("other")
}

/// "Script" for `script`, "Short 01 upload" for `short_01_upload`.
fn name(id: &str) -> String {
    let words = id.replace('_', " ");
    let mut c = words.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The Words table's name for where a step is.
fn word(step: &Value) -> String {
    let state = text(&step["state"]);
    if step["claim"].is_object() && matches!(state.as_str(), "todo" | "redo") {
        return "Your agent is working on it".into();
    }
    says(&state).into()
}

/// The Words table's name for a step's state or a decision.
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

/// How long ago an RFC 3339 time was.
fn ago(t: &Value) -> Option<String> {
    let t: jiff::Timestamp = t.as_str()?.parse().ok()?;
    Some(format!("{} ago", since(t.as_second())))
}

impl Videos {
    /// A refusal is already a toast (see [`page`]).
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        match to {
            "status" | "projects" => self.waiting = false,
            "approve" | "redo" | "short_decide" => self.deciding = false,
            "note_add" => (self.noting, self.marks.sending) = (false, false),
            "round_text" => return self.text.take(result),
            "sheet" => return self.desc.take(result),
            "project_new" | "project_add" => {
                if let Some(a) = &mut self.add {
                    a.sending = false;
                }
            }
            _ => {}
        }
        let Ok(v) = result else { return };
        match to {
            "projects" => self.list = v["projects"].as_array().cloned().unwrap_or_default(),
            "status" if self.asked_for == self.open => self.status = v,
            "status" => self.asked = None,
            "note_add" => {
                if self.file.as_deref() == v["path"].as_str() {
                    self.marks.clear();
                    self.note.clear();
                }
                self.asked = None;
            }
            "redo" => {
                self.back = None;
                self.asked = None;
            }
            "project_new" | "project_add" => {
                self.add = None;
                self.asked = None;
            }
            "project_remove" => {
                self.remove = None;
                self.asked = None;
            }
            _ => self.asked = None,
        }
    }

    fn list(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value)) {
        if self.list.is_empty() {
            theme::empty(
                ui,
                "Videos",
                "No videos yet",
                "Make a new video, or add a project folder you already have.",
            );
            ui.add_space(16.0);
            ui.vertical_centered(|ui| ui.horizontal(|ui| self.buttons(ui)));
        } else {
            ui.horizontal(|ui| {
                ui.heading("Videos");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.buttons(ui));
            });
            ui.add_space(8.0);
            ScrollArea::vertical().show(ui, |ui| {
                for p in self.list.clone() {
                    self.card(ui, &p);
                    ui.add_space(8.0);
                }
            });
        }
        self.add_sheet(ui.ctx(), send);
        self.remove_sheet(ui.ctx(), send);
    }

    fn buttons(&mut self, ui: &mut Ui) {
        for (label, new) in [("Add existing folder", false), ("New video", true)] {
            if ui.button(label).clicked() {
                self.add = Some(Add {
                    new,
                    title: String::new(),
                    dir: String::new(),
                    sending: false,
                });
            }
        }
    }

    /// Title, workflow, the step waiting for you and when it last changed.
    fn card(&mut self, ui: &mut Ui, p: &Value) {
        let folder = text(&p["project"]);
        let title = p["title"].as_str().unwrap_or(&folder).to_string();
        Frame::new()
            .fill(theme::PANEL)
            .stroke((1.0, theme::BORDER))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let open = Button::new(RichText::new(&title).text_style(theme::section()))
                            .frame(false);
                        if ui.add(open).clicked() {
                            self.open_project(Some(folder.clone()));
                        }
                        let steps = p["steps"].as_array().cloned().unwrap_or_default();
                        let waiting = steps.iter().find(|s| s["state"] == "review");
                        let working = steps.iter().find(|s| s["claim"].is_object());
                        let doing = match (waiting, working) {
                            (Some(s), _) => format!("{} is waiting for you", name(&text(&s["id"]))),
                            (None, Some(s)) => {
                                format!("Your agent is working on {}", name(&text(&s["id"])))
                            }
                            (None, None) => "Nothing waiting for you".into(),
                        };
                        let mut line = vec![text(&p["workflow"]), doing];
                        line.extend(ago(&p["changed"]).map(|t| format!("changed {t}")));
                        line.retain(|l| !l.is_empty());
                        match p["error"].as_str() {
                            Some(e) => ui.label(RichText::new(e).color(theme::WARN)),
                            None => ui.label(RichText::new(line.join(" · ")).color(theme::DIM)),
                        };
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button("Remove")
                            .on_hover_text(format!("Take {title} off the list"))
                            .clicked()
                        {
                            self.remove = Some((folder.clone(), title.clone()));
                        }
                    });
                });
            });
    }

    fn add_sheet(&mut self, ctx: &Context, send: &mut dyn FnMut(&str, Value)) {
        let Some(a) = &mut self.add else { return };
        let mut close = false;
        let modal = Modal::new(Id::new("add a video")).show(ctx, |ui| {
            ui.set_width(480.0);
            let head = if a.new {
                "New video"
            } else {
                "Add existing folder"
            };
            ui.label(RichText::new(head).text_style(theme::section()));
            if a.new {
                let label = ui.label(RichText::new("Title").color(theme::DIM));
                ui.add(
                    TextEdit::singleline(&mut a.title)
                        .hint_text("Working title")
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label.id);
            }
            let what = if a.new {
                "Its folder: a new or empty one"
            } else {
                "The project's folder, with its project.toml"
            };
            let label = ui.label(RichText::new(what).color(theme::DIM));
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut a.dir)
                        .hint_text("/Users/you/Movies/my-video")
                        .desired_width(340.0),
                )
                .labelled_by(label.id);
                if ui.button("Choose…").clicked()
                    && let Some(at) = rfd::FileDialog::new()
                        .set_can_create_directories(a.new)
                        .pick_folder()
                {
                    a.dir = at.display().to_string();
                }
            });
            ui.horizontal(|ui| {
                let (label, op) = match (a.new, a.sending) {
                    (_, true) => ("Working…", ""),
                    (true, _) => ("Make the video", "project_new"),
                    (false, _) => ("Add", "project_add"),
                };
                let ready = !a.dir.trim().is_empty() && (!a.new || !a.title.trim().is_empty());
                if ui
                    .add_enabled(ready && !a.sending, Button::new(label))
                    .clicked()
                {
                    a.sending = true;
                    let mut args = json!({"dir": a.dir.trim()});
                    if a.new {
                        args["title"] = a.title.trim().into();
                    }
                    send(op, args);
                }
                if ui.add_enabled(!a.sending, Button::new("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        if close || (modal.should_close() && !a.sending) {
            self.add = None;
        }
    }

    /// Remove asks first, and says nothing on disk is deleted.
    fn remove_sheet(&mut self, ctx: &Context, send: &mut dyn FnMut(&str, Value)) {
        let Some((folder, title)) = &self.remove else {
            return;
        };
        let mut close = false;
        let modal = Modal::new(Id::new("remove a video")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(format!("Take {title} off the list?")).text_style(theme::section()));
            ui.label("Nothing is deleted. The folder and every file in it stay where they are, and Add existing folder puts it back.");
            ui.label(RichText::new(folder).monospace().color(theme::DIM));
            ui.horizontal(|ui| {
                if ui.button("Take it off the list").clicked() {
                    send("project_remove", json!({"project": folder}));
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close || modal.should_close() {
            self.remove = None;
        }
    }

    /// Open a project's page, or go back to the list, forgetting the last
    /// project's step, file, note and text.
    fn open_project(&mut self, project: Option<String>) {
        self.open = project;
        self.status = Value::Null;
        self.step = None;
        self.file = None;
        self.note.clear();
        self.text = Fetch::default();
        self.desc = Fetch::default();
        self.asked = None;
    }

    /// Show another file; a half-typed note was about the old one.
    fn pick_file(&mut self, file: Option<String>) {
        self.file = file;
        self.note.clear();
    }

    fn steps(&self) -> Vec<Value> {
        self.status["steps"].as_array().cloned().unwrap_or_default()
    }

    fn project(&mut self, ui: &mut Ui, project: &str, send: &mut dyn FnMut(&str, Value)) {
        ui.horizontal(|ui| {
            if ui.button("← Videos").clicked() {
                timeline::stop();
                self.open_project(None);
            }
            ui.heading(text(&self.status["title"]));
            ui.label(RichText::new(text(&self.status["workflow"])).color(theme::DIM));
        });
        let steps = self.steps();
        if steps.is_empty() {
            return;
        }
        // The step waiting for you first, else the first one.
        let picked = self
            .step
            .clone()
            .filter(|id| steps.iter().any(|s| s["id"] == *id));
        let id = picked.unwrap_or_else(|| {
            let s = steps.iter().find(|s| s["state"] == "review");
            text(&s.unwrap_or(&steps[0])["id"])
        });
        self.step = Some(id.clone());
        let step = steps.iter().find(|s| s["id"] == id).unwrap().clone();
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(200.0);
                ScrollArea::vertical().id_salt("steps").show(ui, |ui| {
                    for s in &steps {
                        let sid = text(&s["id"]);
                        let b =
                            Button::selectable(sid == id, name(&sid)).min_size(vec2(200.0, 28.0));
                        if ui.add(b).clicked() && sid != id {
                            timeline::stop();
                            self.step = Some(sid);
                            self.pick_file(None);
                        }
                        ui.label(RichText::new(word(s)).small().color(theme::DIM));
                        ui.add_space(4.0);
                    }
                });
            });
            ui.add_space(16.0);
            ui.vertical(|ui| self.step_view(ui, project, &step, send));
        });
        self.send_back(ui.ctx(), project, &id, send);
    }

    fn step_view(
        &mut self,
        ui: &mut Ui,
        project: &str,
        step: &Value,
        send: &mut dyn FnMut(&str, Value),
    ) {
        let id = text(&step["id"]);
        let in_review = step["state"] == "review";
        let round = step["round"].as_u64().unwrap_or(0);
        // An upload step is approved from the posting panel, which posts.
        let short = step["short"].as_str();
        let upload = id == "upload" || short.is_some();
        ui.horizontal(|ui| {
            let mut head = vec![name(&id)];
            if round > 0 {
                head.push(format!("version {round}"));
            }
            head.push(word(step));
            ui.label(RichText::new(head.join(" · ")).text_style(theme::section()));
            if upload {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ok = in_review && !self.deciding;
                if ui.add_enabled(ok, Button::new("Approve")).clicked() {
                    self.deciding = true;
                    send("approve", json!({"project": project, "step": id}));
                }
                if ui.add_enabled(ok, Button::new("Send back")).clicked() {
                    self.back = Some(String::new());
                }
            });
        });
        self.claim(ui, project, step, send);
        if let Some(s) = step["summary"].as_str() {
            ui.label(RichText::new(s).color(theme::DIM));
        }
        let d = &step["last_decision"];
        if let Some(said) = d["decision"].as_str() {
            let mut line = format!("{} {}", says(said), ago(&d["at"]).unwrap_or_default());
            if let Some(n) = d["note"].as_str() {
                line += &format!(": {n}");
            }
            ui.label(RichText::new(line).color(theme::DIM));
        }
        if upload {
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width().min(560.0));
                let refresh = match short {
                    Some(s) => post::show(ui, project, &self.status, s),
                    None => post::film(ui, project, &self.status),
                };
                if refresh {
                    self.asked = None;
                }
            });
            return;
        }
        let outputs = step["output"].as_array().cloned().unwrap_or_default();
        if outputs.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No files yet").text_style(theme::section()));
                ui.label(
                    RichText::new("Your agent submits this step's files when they're ready.")
                        .color(theme::DIM),
                );
            });
            return;
        }
        let paths: Vec<String> = outputs.iter().map(|o| text(&o["path"])).collect();
        if !self.file.as_ref().is_some_and(|f| paths.contains(f)) {
            self.pick_file(paths.first().cloned());
        }
        let file = self.file.clone().unwrap_or_default();
        ui.add_space(8.0);
        if self.has_film() && id == "shorts" {
            self.shorts(ui, project, &outputs, &file, in_review, send);
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Files").color(theme::DIM));
                for p in &paths {
                    if ui.add(Button::selectable(*p == file, p)).clicked() && *p != file {
                        timeline::stop();
                        self.pick_file(Some(p.clone()));
                    }
                }
            });
        }
        let output = outputs.iter().find(|o| o["path"] == file.as_str()).unwrap();
        let notes = self.notes(&id);
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            let width = ui.available_width() - SIDE - 16.0;
            let kind = text(&output["kind"]);
            if matches!(kind.as_str(), "audio" | "video") {
                self.media(ui, project, &id, output, &notes, width, send);
                return;
            }
            ui.vertical(|ui| {
                ui.set_width(width);
                self.preview(ui, project, &id, round, output, send);
            });
            ui.vertical(|ui| {
                ui.set_width(SIDE);
                self.note_box(ui, project, &id, &file, &notes, send);
            });
        });
    }

    /// A film's shorts are kept or dropped one by one, and posted one by one
    /// once the round is approved. One without a film is the project's video.
    fn has_film(&self) -> bool {
        self.steps().iter().any(|s| s["id"] == "film")
    }

    /// A row per short: its decision, and Keep and Drop while in review.
    fn shorts(
        &mut self,
        ui: &mut Ui,
        project: &str,
        outputs: &[Value],
        file: &str,
        in_review: bool,
        send: &mut dyn FnMut(&str, Value),
    ) {
        for o in outputs {
            let path = text(&o["path"]);
            ui.horizontal(|ui| {
                if ui.add(Button::selectable(path == file, &path)).clicked() && path != file {
                    timeline::stop();
                    self.pick_file(Some(path.clone()));
                }
                let d = &o["decision"];
                let mut said = match d["decision"].as_str() {
                    Some("keep") => "Kept".to_string(),
                    Some("drop") => "Dropped".to_string(),
                    _ => "Not decided".to_string(),
                };
                if let Some(n) = d["note"].as_str() {
                    said += &format!(": {n}");
                }
                ui.label(RichText::new(said).color(theme::DIM));
                if !in_review {
                    return;
                }
                for (decision, label) in [("keep", "Keep"), ("drop", "Drop")] {
                    let b = Button::selectable(d["decision"] == decision, label);
                    let b = ui.add_enabled(!self.deciding, b);
                    if b.on_hover_text(format!("{label} {path}")).clicked() {
                        self.deciding = true;
                        send(
                            "short_decide",
                            json!({"project": project, "path": path, "decision": decision}),
                        );
                    }
                }
            });
        }
    }

    /// "Your agent is working on it (claimed 4 min ago)", with Unclaim
    /// once the claim is old enough that its session may have gone.
    fn claim(
        &mut self,
        ui: &mut Ui,
        project: &str,
        step: &Value,
        send: &mut dyn FnMut(&str, Value),
    ) {
        let c = &step["claim"];
        let Some(by) = c["by"].as_str() else { return };
        let at = c["at"]
            .as_str()
            .and_then(|t| t.parse::<jiff::Timestamp>().ok());
        let old = at.map_or(0, |t| jiff::Timestamp::now().as_second() - t.as_second());
        ui.horizontal(|ui| {
            let when = ago(&c["at"]).map_or(String::new(), |t| format!(" {t}"));
            ui.label(format!(
                "Your agent is working on it (claimed by {by}{when})"
            ));
            if old >= STALE
                && ui
                    .button("Unclaim")
                    .on_hover_text("Let another session pick it up, if this one has gone.")
                    .clicked()
            {
                send("unclaim", json!({"project": project, "step": step["id"]}));
            }
        });
    }

    fn notes(&self, step: &str) -> Vec<Note> {
        let open = self.status["open_notes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        open.into_iter()
            .filter_map(|n| serde_json::from_value::<Note>(n).ok())
            .filter(|n| n.step == step)
            .collect()
    }

    /// Audio or video: the player, its controls, the strip, and the notes on
    /// this file, through the timeline Review uses.
    #[allow(clippy::too_many_arguments)]
    fn media(
        &mut self,
        ui: &mut Ui,
        project: &str,
        step: &str,
        output: &Value,
        notes: &[Note],
        width: f32,
        send: &mut dyn FnMut(&str, Value),
    ) {
        let path = text(&output["path"]);
        let at = |p: &str| Path::new(project).join(p);
        let video = output["kind"] == "video";
        let mut line = None;
        let play = match output["proxy"].as_str() {
            None => Some(at(&path)),
            Some(copy) if at(copy).is_file() => {
                line = Some("Preview copy, made because macOS can't play this file as it is. The original is unchanged.".to_string());
                Some(at(copy))
            }
            Some(copy) => {
                line = Some(
                    match (output["proxy_error"].as_str(), self.copy_failed(copy)) {
                        (Some(e), _) => format!("No preview copy: {e}"),
                        (None, Some(e)) => format!("No preview copy: {e}"),
                        (None, None) => {
                            "Making a preview copy: macOS can't play this file as it is.".into()
                        }
                    },
                );
                None
            }
        };
        let on_file: Vec<&Note> = notes
            .iter()
            .filter(|n| n.path.as_deref() == Some(&path))
            .collect();
        ui.vertical(|ui| {
            ui.set_width(width);
            if let Some(l) = &line {
                ui.label(RichText::new(l).color(theme::DIM));
            }
            let Some(play) = play else { return };
            if self.playhead.path() != Some(play.as_path()) {
                self.marks.clear();
            }
            self.playhead.load(&play);
            let length = output["duration"]
                .as_f64()
                .filter(|l| *l > 0.0)
                .or(self.playhead.duration())
                .unwrap_or(0.0);
            if self.back.is_none() {
                self.marks.keys(ui, &mut self.playhead, length);
            }
            let height = if video {
                (width * 9.0 / 16.0).min(360.0)
            } else {
                64.0
            };
            self.playhead.show(ui, vec2(width, height));
            ui.horizontal(|ui| self.playhead.controls(ui, length));
            let now = self.playhead.now();
            let segments = timeline::segments(output);
            if let Some(t) = timeline::strip(ui, length, &segments, &on_file, now) {
                self.playhead.seek(t);
            }
            ui.label(RichText::new("Space play · i o stretch · n note").color(theme::DIM));
        });
        ui.vertical(|ui| {
            ui.set_width(SIDE);
            let approved = self
                .steps()
                .iter()
                .any(|s| s["id"] == step && s["state"] == "approved");
            let kept = output["decision"]["decision"] == "keep";
            if step == "shorts" && approved && kept && self.has_film() {
                if post::show(ui, project, &self.status, &path) {
                    self.asked = None;
                }
                return;
            }
            let (seek, add) = self.marks.panel(ui, "Notes", &on_file, self.playhead.now());
            if let Some(t) = seek {
                self.playhead.seek(t);
            }
            if let Some(n) = add {
                let mut args =
                    json!({"project": project, "step": step, "text": n.text, "path": path});
                if let Some(at) = n.at {
                    args["at"] = json!(at);
                }
                if let Some(to) = n.to {
                    args["to"] = json!(to);
                }
                send("note_add", args);
            }
        });
    }

    /// Why the newest job making `copy` didn't, if it failed.
    fn copy_failed(&self, copy: &str) -> Option<String> {
        let jobs = self.status["jobs"].as_array()?;
        let job = jobs
            .iter()
            .filter(|j| j["kind"] == "proxy" && j["values"]["out"] == copy)
            .max_by_key(|j| text(&j["id"]))?;
        match text(&job["state"]).as_str() {
            "failed" | "cancelled" => {
                Some(job["error"].as_str().unwrap_or("the job stopped").into())
            }
            _ => None,
        }
    }

    /// Text as submitted this version, an image, or a PDF's pages.
    fn preview(
        &mut self,
        ui: &mut Ui,
        project: &str,
        step: &str,
        round: u64,
        output: &Value,
        send: &mut dyn FnMut(&str, Value),
    ) {
        let path = text(&output["path"]);
        let full = Path::new(project).join(&path);
        let box_frame = Frame::new()
            .fill(theme::PANEL)
            .corner_radius(8)
            .inner_margin(12);
        if step == "description" && path == "description/sheet.toml" {
            let got = self
                .desc
                .get("sheet", json!({"project": project}), round, send);
            box_frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical()
                    .max_height(480.0)
                    .show(ui, |ui| match got {
                        Some(s) => sheet(ui, &s),
                        None => dim(ui, "Loading…"),
                    });
            });
            return;
        }
        match output["kind"].as_str().unwrap_or_default() {
            "text" => {
                let args = json!({"project": project, "step": step, "path": path, "round": round});
                let got = self.text.get("round_text", args, round, send);
                box_frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| match got {
                            Some(t) => changes(ui, &t),
                            None => dim(ui, "Loading…"),
                        });
                });
            }
            "image" => {
                let key = format!("{}|{round}", full.display());
                let ctx = ui.ctx().clone();
                let image = self.images.entry(key.clone()).or_insert_with(|| {
                    let img = image::open(&full).ok()?.to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    let pixels = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    Some(ctx.load_texture(key, pixels, TextureOptions::LINEAR))
                });
                match image {
                    Some(t) => {
                        let s = t.size_vec2();
                        let scale = (ui.available_width() / s.x).min(420.0 / s.y).min(1.0);
                        ui.image((t.id(), s * scale));
                        // About as a feed shows it, beside the video's title.
                        if step == "thumbnail" {
                            ui.add_space(8.0);
                            ui.horizontal_top(|ui| {
                                ui.image((t.id(), vec2(168.0, 94.0)));
                                let title = text(&self.status["title"]);
                                ui.label(RichText::new(title).strong());
                            });
                        }
                    }
                    None => {
                        ui.label(
                            RichText::new(format!("No preview for {path}.")).color(theme::DIM),
                        );
                    }
                }
            }
            "pdf" => PDF.with_borrow_mut(|p| {
                let key = format!("{}|{round}", full.display());
                if p.as_ref().is_none_or(|(at, _)| *at != key) {
                    *p = Some((key, Pdf::open(&full)));
                }
                match &mut p.as_mut().unwrap().1 {
                    Ok(pdf) => {
                        ui.set_max_height(480.0);
                        pdf.show(ui);
                    }
                    Err(e) => {
                        ui.label(RichText::new(e.as_str()).color(theme::DIM));
                    }
                }
            }),
            _ => {
                ui.label(RichText::new(format!("No preview for {path}.")).color(theme::DIM));
            }
        }
    }

    /// The step's notes, and a field to add one on the file showing.
    fn note_box(
        &mut self,
        ui: &mut Ui,
        project: &str,
        step: &str,
        file: &str,
        notes: &[Note],
        send: &mut dyn FnMut(&str, Value),
    ) {
        ui.label(RichText::new("Notes").text_style(theme::section()));
        if notes.is_empty() {
            ui.label(RichText::new("No notes yet.").color(theme::DIM));
        }
        for n in notes {
            ui.horizontal_wrapped(|ui| {
                if let Some(p) = &n.path {
                    ui.label(RichText::new(p).monospace().color(theme::DIM));
                }
                ui.label(&n.text);
            });
        }
        ui.add_space(8.0);
        let label = ui.label(RichText::new("A note on this file").color(theme::DIM));
        ui.add(
            TextEdit::multiline(&mut self.note)
                .hint_text("What to change")
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(label.id);
        let typed = self.note.trim().to_string();
        if ui
            .add_enabled(!typed.is_empty() && !self.noting, Button::new("Add a note"))
            .clicked()
        {
            self.noting = true;
            send(
                "note_add",
                json!({"project": project, "step": step, "text": typed, "path": file}),
            );
        }
    }

    /// Send back: the notes that go back, and one optional overall note.
    fn send_back(
        &mut self,
        ctx: &Context,
        project: &str,
        step: &str,
        send: &mut dyn FnMut(&str, Value),
    ) {
        let notes = self.notes(step);
        let Some(overall) = &mut self.back else {
            return;
        };
        let place = |n: &Note| n.path.clone().unwrap_or_default();
        let (note, close) =
            timeline::send_back(ctx, overall, &notes, place, "See the notes.", self.deciding);
        if let Some(note) = note {
            self.deciding = true;
            send(
                "redo",
                json!({"project": project, "step": step, "note": note}),
            );
        }
        if close {
            self.back = None;
        }
    }
}

/// The description sheet as YouTube lays it out, each part with its count
/// against YouTube's limit and a Copy button.
fn sheet(ui: &mut Ui, s: &Value) {
    if s["kept"] == false {
        dim(
            ui,
            "As on disk now: this version was submitted before versions were kept.",
        );
    }
    if let Some(e) = s["error"].as_str() {
        ui.label(RichText::new(format!("YouTube would refuse this sheet: {e}")).color(theme::WARN));
    }
    let tags = s["tags"].as_array().into_iter().flatten();
    let tags: Vec<&str> = tags.filter_map(Value::as_str).collect();
    for (label, key, words) in [
        ("Title", "title", text(&s["title"])),
        ("Description", "description", text(&s["description"])),
        ("Tags", "tags", tags.join(", ")),
    ] {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).text_style(theme::section()));
            ui.label(post::count(s, key));
            let copy = ui.button("Copy").on_hover_text(format!("Copy the {label}"));
            if copy.clicked() {
                ui.ctx().copy_text(words.clone());
            }
        });
        ui.label(&words);
        ui.add_space(8.0);
    }
    let yes = |v: &Value| if v == true { "yes" } else { "no" };
    let mut line: Vec<String> = s["category"]
        .as_u64()
        .map(|c| format!("Category {c}"))
        .into_iter()
        .collect();
    line.push(format!("made for kids: {}", yes(&s["made_for_kids"])));
    line.push(format!(
        "altered or synthetic content: {}",
        yes(&s["altered_content"])
    ));
    dim(ui, &line.join(" · "));
}

/// A text as submitted this version and, after the first, each line marked
/// kept, gone (−) or new (+).
fn changes(ui: &mut Ui, t: &Value) {
    if t["kept"] == false {
        dim(
            ui,
            "As on disk now: this version was submitted before versions were kept.",
        );
    }
    let before = &t["previous_round"];
    if t["diff"] == "too large" {
        dim(
            ui,
            &format!("Too large to show the changes since version {before}."),
        );
    }
    let Some(lines) = t["changes"].as_array() else {
        ui.label(RichText::new(text(&t["text"])).monospace());
        return;
    };
    let count = |m: &str| lines.iter().filter(|l| l[0] == m).count();
    dim(
        ui,
        &format!(
            "Changes since version {before}: {} new, {} gone",
            count("+"),
            count("-")
        ),
    );
    for l in lines {
        let (mark, color) = match l[0].as_str() {
            Some("+") => ("+ ", theme::READY),
            Some("-") => ("− ", theme::LIVE),
            _ => ("  ", theme::TEXT),
        };
        let line = format!("{mark}{}", text(&l[1]));
        ui.label(RichText::new(line).monospace().color(color));
    }
}

fn dim(ui: &mut Ui, line: &str) {
    ui.label(RichText::new(line).color(theme::DIM));
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn reply(project: &str, text: &str) -> Value {
        json!({"project": project, "step": "script", "path": "script.md", "round": 1, "text": text})
    }

    fn ask(f: &mut Fetch, project: &str, send: &mut dyn FnMut(&str, Value)) -> Option<String> {
        let args = json!({"project": project, "step": "script", "path": "script.md", "round": 1});
        f.get("round_text", args, 1, send).map(|t| text(&t["text"]))
    }

    #[test]
    fn round_text_is_asked_again_for_another_project() {
        let mut f = Fetch::default();
        let sent = RefCell::new(Vec::new());
        let mut send = |_: &str, a: Value| sent.borrow_mut().push(a["project"].clone());
        assert_eq!(ask(&mut f, "A", &mut send), None);
        f.take(Ok(reply("A", "A's script")));
        assert_eq!(ask(&mut f, "A", &mut send).as_deref(), Some("A's script"));
        assert_eq!(ask(&mut f, "B", &mut send), None);
        // A's reply, late, isn't shown as B's.
        f.take(Ok(reply("A", "A's script")));
        assert_eq!(ask(&mut f, "B", &mut send), None);
        f.take(Ok(reply("B", "B's script")));
        assert_eq!(ask(&mut f, "B", &mut send).as_deref(), Some("B's script"));
        assert_eq!(*sent.borrow(), [json!("A"), json!("B")]);
    }

    #[test]
    fn a_failed_round_text_is_asked_again() {
        let mut f = Fetch::default();
        let sent = std::cell::Cell::new(0);
        let mut send = |_: &str, _: Value| sent.set(sent.get() + 1);
        ask(&mut f, "A", &mut send);
        ask(&mut f, "B", &mut send);
        assert_eq!(sent.get(), 1, "B asked while A was out");
        f.take(Err("busy".into()));
        ask(&mut f, "A", &mut send);
        assert_eq!(sent.get(), 1, "A asked again before REFRESH");
        // Only A failed: B doesn't wait.
        ask(&mut f, "B", &mut send);
        assert_eq!(sent.get(), 2);
        f.take(Err("busy".into()));
        f.failed = Some(Instant::now() - REFRESH);
        ask(&mut f, "B", &mut send);
        assert_eq!(sent.get(), 3);
    }

    #[test]
    fn a_field_over_its_limit_shows_its_count() {
        let s = json!({
            "kept": true,
            "title": "x".repeat(120),
            "description": "About it.",
            "tags": ["a"],
            "counts": {"title": 120, "description": 9, "tags": 1},
            "limits": {"title": 100, "description": 5000, "tags": 500},
            "category": 28,
        });
        let h = Harness::new_ui(|ui| {
            // theme::apply's style takes from the next frame.
            let section = eframe::egui::FontId::proportional(15.0);
            ui.style_mut().text_styles.insert(theme::section(), section);
            sheet(ui, &s);
        });
        h.get_by_label("120 / 100 characters, over the limit");
        h.get_by_label("9 / 5000 bytes");
        assert_eq!(h.get_all_by_label("Copy").count(), 3);
    }
}

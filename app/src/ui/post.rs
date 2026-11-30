//! Posting a kept clip (M7-6): Post adds the clip's upload step
//! (`short_upload`). Once the agent submits the clip and its sheet, the panel
//! shows the sheet's title, description and tags in fields. A changed field
//! goes back to the agent as a note (`redo`); "Approve and post" approves the
//! step (`approve`), which posts the sheet as the agent wrote it. A thumbnail
//! goes on through `short_thumbnail`. Progress is the step's `upload` and
//! its youtube job, from the `status` Review already polls. [`film`] is the
//! same panel for a film's own upload step, in Videos.

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{
    Button, ColorImage, Frame, RichText, Stroke, TextEdit, TextureHandle, TextureOptions, Ui, vec2,
};
use serde_json::{Value, json};

use super::backend::{Page, page};
use super::theme;

#[derive(Default)]
pub struct Post {
    /// `(project, step, round)` on screen, which the sheet and fields are
    /// from.
    from: Option<Key>,
    /// The sheet as submitted (`sheet`), once it's in.
    sheet: Option<Result<Value, String>>,
    /// What the `sheet` call in flight is for. One at a time, so a reply is
    /// matched to its ask.
    sheet_asked: Option<Key>,
    /// When the last `sheet` call failed: it's asked again after `RETRY`.
    sheet_failed: Option<Instant>,
    title: String,
    description: String,
    tags: String,
    note: String,
    /// Why the last thumbnail was refused.
    refused: Option<String>,
    /// Why an approval didn't post (`approve`'s `not_posted`).
    not_posted: Option<String>,
    /// A call that changes something, sent and not answered yet.
    busy: bool,
    /// The thumbnail's picture and its file. Dropped when another is attached.
    thumb: Option<(String, Option<TextureHandle>)>,
}

type Key = (String, String, u64);

const RETRY: Duration = Duration::from_secs(2);

/// The upload step of `clip`, once Post has added it.
fn step_of<'a>(status: &'a Value, clip: &str) -> Option<&'a Value> {
    let steps = status["steps"].as_array()?;
    steps.iter().find(|s| s["short"] == clip)
}

/// The newest youtube job for `step`.
fn job_of<'a>(status: &'a Value, step: &str) -> Option<&'a Value> {
    let jobs = status["jobs"].as_array()?;
    jobs.iter()
        .filter(|j| j["kind"] == "youtube" && j["step"] == step)
        .max_by_key(|j| j["id"].as_str().unwrap_or_default())
}

/// What a clip's thumbnail in Review says about its post: "posted",
/// "failed" or "".
pub fn mark(status: &Value, clip: &str) -> &'static str {
    step_of(status, clip).map_or("", |s| said(status, s))
}

/// "posted", "failed" or "" for an upload step.
fn said(status: &Value, s: &Value) -> &'static str {
    let posts = s["upload"]["posts"].as_array().cloned().unwrap_or_default();
    if posts.iter().any(|p| p["state"].is_null()) {
        return "posted";
    }
    let stopped = posts.iter().any(|p| p["live"] != true);
    let failed = job_of(status, text(&s["id"])).is_some_and(|j| j["state"] == "failed");
    if stopped || failed { "failed" } else { "" }
}

/// The panel for the kept clip or short `clip` of `project`. Returns true
/// when the page should ask for `status` again now.
pub fn show(ui: &mut Ui, project: &str, status: &Value, clip: &str) -> bool {
    let step = step_of(status, clip).cloned();
    panel(ui, project, status, step.as_ref(), clip, None)
}

/// The panel for a film's upload step. Its sheet is the description step's,
/// and its thumbnail the thumbnail step's, shown at feed size by the title.
pub fn film(ui: &mut Ui, project: &str, status: &Value) -> bool {
    let steps = status["steps"].as_array().cloned().unwrap_or_default();
    let find = |id: &str| steps.iter().find(|s| s["id"] == id);
    let mut step = find("upload").cloned().unwrap_or_default();
    step["upload"] = status["upload"].clone();
    let thumb = find("thumbnail")
        .and_then(image_of)
        .map(|o| text(&o["path"]));
    panel(ui, project, status, Some(&step), "", thumb)
}

/// The step's image output, its thumbnail.
fn image_of(step: &Value) -> Option<&Value> {
    let out = step["output"].as_array()?;
    out.iter().find(|o| o["kind"] == "image")
}

fn panel(
    ui: &mut Ui,
    project: &str,
    status: &Value,
    step: Option<&Value>,
    clip: &str,
    feed: Option<&str>,
) -> bool {
    let page = page::<Post>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    let mut refresh = false;
    for r in backend.replies() {
        refresh |= state.take(r.to, r.result);
    }
    let mut send = |op: &str, args: Value| backend.send(op, args, op_name(op));
    ui.label(RichText::new("Post to YouTube").text_style(theme::section()));
    let Some(step) = step else {
        ui.label(
            RichText::new(
                "Your agent writes its title, description and tags, then it's yours to post.",
            )
            .color(theme::DIM),
        );
        if ui.add_enabled(!state.busy, Button::new("Post")).clicked() {
            state.busy = true;
            send("short_upload", json!({"project": project, "path": clip}));
        }
        return refresh;
    };
    let id = text(&step["id"]);
    let round = step["round"].as_u64().unwrap_or_default();
    let key = Some((project.to_string(), id.to_string(), round));
    if state.from != key {
        state.from = key;
        state.sheet = None;
        state.sheet_failed = None;
        state.note.clear();
        state.not_posted = None;
        state.refused = None;
        state.thumb = None;
    }
    state.progress(ui, step);
    match text(&step["state"]) {
        "review" => state.review(ui, project, step, feed, &mut send),
        "redo" => dim(ui, "Sent back. Your agent is changing it."),
        "todo" => dim(
            ui,
            "Waiting for your agent to submit the clip and its sheet.",
        ),
        // Once posted, the job's state says nothing more.
        _ if said(status, step) == "posted" => {}
        _ => match job_of(status, id).map(|j| text(&j["state"])) {
            Some("queued") => dim(
                ui,
                "Queued to post. Nothing uploads while a stream is live: it waits for the stream to end.",
            ),
            Some("failed") => {
                let why = job_of(status, id).map(|j| text(&j["error"])).unwrap_or("");
                warn(ui, &format!("The upload failed. {why}"));
            }
            _ => {}
        },
    }
    refresh
}

fn op_name(op: &str) -> &'static str {
    [
        "short_upload",
        "short_thumbnail",
        "approve",
        "redo",
        "sheet",
    ]
    .into_iter()
    .find(|o| *o == op)
    .unwrap_or("other")
}

impl Post {
    /// A refusal is already a toast (see [`page`]). Returns whether the
    /// step changed.
    fn take(&mut self, to: &str, result: Result<Value, String>) -> bool {
        if to == "sheet" {
            // An answer for a step no longer on screen is dropped; the one
            // on screen is asked for next.
            if self.sheet_asked.take() != self.from {
                return false;
            }
            self.sheet_failed = result.is_err().then(Instant::now);
            let s = result.clone().unwrap_or_default();
            self.sheet = Some(result);
            self.title = text(&s["title"]).into();
            self.description = text(&s["description"]).into();
            self.tags = tags(&s);
            return false;
        }
        self.busy = false;
        match (to, result) {
            ("short_thumbnail", Err(e)) => self.refused = Some(e),
            ("short_thumbnail", Ok(_)) => (self.refused, self.thumb) = (None, None),
            ("approve", Ok(v)) => self.not_posted = v["not_posted"].as_str().map(Into::into),
            ("redo", Ok(_)) => self.note.clear(),
            _ => {}
        }
        true
    }

    /// What Google did with each post, and what core says is waiting.
    fn progress(&mut self, ui: &mut Ui, step: &Value) {
        let u = &step["upload"];
        let channel = text(&u["channel"]);
        for p in u["posts"].as_array().into_iter().flatten() {
            // Where it went, which is where it goes now only if unchanged.
            let channel = p["channel"].as_str().unwrap_or(channel);
            if !p["state"].is_null() {
                match p["live"] == true {
                    true => dim(ui, &format!("Uploading to {channel}…")),
                    false => warn(
                        ui,
                        &format!("Stopped: an upload to {channel} didn't finish."),
                    ),
                }
                continue;
            }
            let set = text(&p["visibility_set"]);
            ui.label(RichText::new(format!("Posted to {channel} as {set}")).color(theme::READY));
            ui.horizontal(|ui| {
                ui.label(RichText::new(text(&p["url"])).monospace());
                if ui.button("Copy link").clicked() {
                    ui.ctx().copy_text(text(&p["url"]).into());
                }
            });
            if p["visibility_set"] != p["visibility_asked"] {
                warn(
                    ui,
                    &format!(
                        "Google set it to {set}, not {}. YouTube keeps videos from an API project that hasn't passed its audit private.",
                        text(&p["visibility_asked"])
                    ),
                );
            }
            match text(&p["thumbnail"]) {
                "refused" => warn(
                    ui,
                    "YouTube refused the thumbnail. Custom thumbnails need a verified channel.",
                ),
                "failed" => warn(
                    ui,
                    "The thumbnail wasn't set. The job's log in Activity says why.",
                ),
                _ => {}
            }
        }
        if u["signed_in"] == false {
            warn(
                ui,
                &format!("{channel} isn't signed in. Sign in under Settings → YouTube."),
            );
        } else if let Some(why) = u["waiting"].as_str().or(u["error"].as_str()) {
            warn(ui, why);
        }
        if let Some(why) = &self.not_posted {
            warn(ui, &format!("Approved, not posted: {why}"));
        }
    }

    fn review(
        &mut self,
        ui: &mut Ui,
        project: &str,
        step: &Value,
        feed: Option<&str>,
        send: &mut dyn FnMut(&str, Value),
    ) {
        let id = text(&step["id"]);
        let retry = self.sheet_failed.is_some_and(|t| t.elapsed() >= RETRY);
        if (self.sheet.is_none() || retry) && self.sheet_asked.is_none() {
            self.sheet_asked = self.from.clone();
            self.sheet_failed = None;
            // A film's sheet is the description step's.
            let args = match step["short"].is_string() {
                true => json!({"project": project, "step": id}),
                false => json!({"project": project}),
            };
            send("sheet", args);
        }
        if self.sheet_failed.is_some() {
            ui.ctx().request_repaint_after(RETRY);
        }
        let u = &step["upload"];
        if let (Some(c), Some(v)) = (u["channel"].as_str(), u["visibility"].as_str()) {
            ui.label(format!("Goes to {c} as {v}."));
        }
        let sheet = match self.sheet.clone() {
            None => return drop(ui.spinner()),
            Some(Err(e)) => return warn(ui, &format!("Can't read the sheet: {e}")),
            Some(Ok(s)) => s,
        };
        if let Some(e) = sheet["error"].as_str() {
            warn(ui, &format!("YouTube would refuse this sheet: {e}"));
        }
        // The name labels its field; the count beside it is YouTube's limit.
        let field = |ui: &mut Ui, label: &str, key: &str| {
            ui.horizontal(|ui| {
                let name = ui.label(label).id;
                ui.label(count(&sheet, key));
                name
            })
            .inner
        };
        let name = field(ui, "Title", "title");
        ui.add(TextEdit::singleline(&mut self.title).desired_width(f32::INFINITY))
            .labelled_by(name);
        let name = field(ui, "Description", "description");
        ui.add(
            TextEdit::multiline(&mut self.description)
                .desired_rows(4)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(name);
        let name = field(ui, "Tags", "tags");
        ui.add(
            TextEdit::singleline(&mut self.tags)
                .hint_text("comma, separated")
                .desired_width(f32::INFINITY),
        )
        .labelled_by(name);
        let changed = self.changes(&sheet);
        if !changed.is_empty() {
            warn(
                ui,
                "Changed here only. Approve and post posts the sheet as your agent wrote it. Send back asks your agent to make these changes.",
            );
        }

        ui.add_space(8.0);
        // Only a stream's clip takes a thumbnail here; a film has its step.
        if step["after"] == json!(["clips"]) {
            self.thumbnail(ui, project, step, send);
        } else if let Some(path) = feed {
            ui.horizontal_top(|ui| {
                self.picture(ui, project, path);
                ui.label(RichText::new(&self.title).strong());
            });
        }

        ui.add_space(8.0);
        ui.add(
            TextEdit::multiline(&mut self.note)
                .hint_text("Note for your agent (optional)")
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        let signed_in = u["signed_in"] == true;
        ui.horizontal(|ui| {
            let approve = ui
                .add_enabled(!self.busy && signed_in, Button::new("Approve and post"))
                .on_disabled_hover_text("Sign in to the channel under Settings first.");
            if approve.clicked() {
                self.busy = true;
                send("approve", json!({"project": project, "step": id}));
            }
            let note = changed
                .into_iter()
                .chain(Some(self.note.trim().to_string()).filter(|n| !n.is_empty()));
            let note: Vec<String> = note.collect();
            if ui
                .add_enabled(!self.busy && !note.is_empty(), Button::new("Send back"))
                .clicked()
            {
                self.busy = true;
                // A film's sheet is the description step's: sending that
                // back sends the upload step back with it.
                let to = if step["short"].is_string() {
                    id
                } else {
                    "description"
                };
                send(
                    "redo",
                    json!({"project": project, "step": to, "note": note.join("\n")}),
                );
            }
        });
        dim(
            ui,
            "YouTube allows about 6 uploads a day on a new API project.",
        );
    }

    /// A line for the agent per field that differs from the sheet.
    fn changes(&self, sheet: &Value) -> Vec<String> {
        let mut out = vec![];
        if self.title != text(&sheet["title"]) {
            out.push(format!("Title: {}", self.title));
        }
        if self.description != text(&sheet["description"]) {
            out.push(format!("Description:\n{}", self.description));
        }
        if self.tags != tags(sheet) {
            out.push(format!("Tags: {}", self.tags));
        }
        out
    }

    /// The step's thumbnail, if it has one, and a drop zone or picker for
    /// another, checked by core.
    fn thumbnail(
        &mut self,
        ui: &mut Ui,
        project: &str,
        step: &Value,
        send: &mut dyn FnMut(&str, Value),
    ) {
        if let Some(path) = image_of(step).map(|o| text(&o["path"])) {
            self.picture(ui, project, path);
        }
        let (dropped, at) = ui.ctx().input(|i| {
            let file = i.raw.dropped_files.iter().find_map(|f| f.path.clone());
            (file, i.pointer.latest_pos())
        });
        let mut file = None;
        let zone = Frame::new()
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label("Drop a thumbnail here, or");
                    if ui.add_enabled(!self.busy, Button::new("Choose…")).clicked() {
                        file = rfd::FileDialog::new()
                            .add_filter("Image", &["png", "jpg", "jpeg"])
                            .pick_file();
                    }
                });
                dim(ui, "1280×720, PNG or JPEG, under 2 MB.");
                if let Some(why) = &self.refused {
                    ui.label(RichText::new(why).color(theme::LIVE));
                }
            });
        // Only a file dropped on the zone is a thumbnail.
        if let Some(d) = dropped {
            let on_zone = at.is_some_and(|p| zone.response.rect.contains(p));
            match (on_zone, self.busy) {
                (false, _) => self.refused = Some("Drop the thumbnail on this box.".into()),
                (true, true) => {
                    self.refused = Some("Still saving the last change. Drop it again.".into())
                }
                (true, false) => file = Some(d),
            }
        }
        if let Some(file) = file.filter(|_| !self.busy) {
            self.busy = true;
            send(
                "short_thumbnail",
                json!({"project": project, "step": text(&step["id"]), "file": file}),
            );
        }
    }
}

impl Post {
    /// The thumbnail at `path` at about the size a feed shows it.
    fn picture(&mut self, ui: &mut Ui, project: &str, path: &str) {
        if self.thumb.as_ref().is_none_or(|t| t.0 != path) {
            let picture = picture(ui, &Path::new(project).join(path));
            self.thumb = Some((path.to_string(), picture));
        }
        if let Some((_, Some(t))) = &self.thumb {
            ui.image((t.id(), vec2(160.0, 90.0)));
        }
    }
}

/// "15 / 100 characters" against YouTube's limit for `key` of a `sheet`
/// reply, and said when it's over.
pub fn count(sheet: &Value, key: &str) -> RichText {
    let n = sheet["counts"][key].as_u64().unwrap_or_default();
    let limit = sheet["limits"][key].as_u64().unwrap_or_default();
    let unit = if key == "description" {
        "bytes"
    } else {
        "characters"
    };
    match n > limit {
        true => RichText::new(format!("{n} / {limit} {unit}, over the limit")).color(theme::WARN),
        false => RichText::new(format!("{n} / {limit} {unit}")).color(theme::DIM),
    }
}

/// A small copy of the image at `path`, or `None` when it can't be read.
fn picture(ui: &Ui, path: &Path) -> Option<TextureHandle> {
    let rgba = image::open(path).ok()?.thumbnail(320, 180).to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let image = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Some(
        ui.ctx()
            .load_texture(path.display().to_string(), image, TextureOptions::LINEAR),
    )
}

fn tags(sheet: &Value) -> String {
    let tags = sheet["tags"].as_array().into_iter().flatten();
    tags.filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn dim(ui: &mut Ui, line: &str) {
    ui.label(RichText::new(line).color(theme::DIM));
}

fn warn(ui: &mut Ui, line: &str) {
    ui.label(RichText::new(line).color(theme::WARN));
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

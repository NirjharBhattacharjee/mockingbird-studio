//! New video (DECEMBER.md C2) and Making (C3). New video: one line, a
//! recording, a length, a layout and the brand ([`super::brand`]), then Make. Making: the step the job is
//! on, the frames its try has drawn, the time so far, and Cancel. It calls
//! `look_setting`, `brand`, `make`, `jobs`, `make_status` and `job_cancel`, as the
//! MCP tools do; the job keeps going after the window closes, and the page
//! finds a running one again when it opens. A made video opens in Watch
//! ([`super::watch`]); Home opens any video here with [`follow`]. Once the
//! mix passes its checks (C4a), Making plays it with the shared player while
//! the picture is made; the job runs in its own process, so playing never
//! holds it up.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{
    Button, ColorImage, Image, RichText, ScrollArea, TextEdit, TextureHandle, TextureOptions, Ui,
    vec2,
};
use serde_json::{Value, json};

use super::Page as Go;
use super::backend::{self, Page, page};
use super::brand::BrandCard;
use super::theme;
use super::timeline::{self, Playhead, clock};
use super::watch::Watch;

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

/// How often a running make's status is read.
const POLL: Duration = Duration::from_secs(1);
/// The steps a video goes through, as the harness names them, and as the
/// window says them: the row's word, and what's happening while it's on.
const STEPS: [(&str, &str, &str); 5] = [
    ("story", "Story", "Writing the story"),
    ("sound", "Sound", "Making the sound"),
    ("shots", "Shots", "Planning the shots"),
    ("making", "Picture", "Making the picture"),
    ("checking", "Checks", "Checking the video"),
];
const FRAME_WIDTH: f32 = 160.0;

#[derive(Default)]
pub struct NewVideo {
    line: String,
    recording: String,
    length: usize,
    layout: usize,
    /// The saved brand and its form (C7).
    brand: BrandCard,
    /// "Studio picks the look", once `look_setting` answers.
    look: Option<bool>,
    /// `look_setting` couldn't be read: why.
    look_failed: Option<String>,
    seen: Option<u64>,
    /// A `make` or `look_setting` on=yes sent and not answered yet.
    sending: bool,
    /// The last refusal, in the op's words.
    refused: Option<String>,
    /// The make job this page follows: the one it started, or one still
    /// running when the page opened.
    job: Option<String>,
    /// `make_status`'s latest answer for `job`.
    status: Option<Value>,
    /// `make_status` refused: why. Asked again only on Try again, so a
    /// broken job doesn't toast every second.
    status_failed: Option<String>,
    /// When `make_status` was last sent, and whether it's still out.
    asked: Option<Instant>,
    asking: bool,
    /// Cancel was pressed and the job hasn't ended yet.
    cancelling: bool,
    /// Frames loaded, by path; `None` when one couldn't be read.
    frames: HashMap<PathBuf, Option<TextureHandle>>,
    /// The made video and its notes (C4).
    watch: Watch,
    /// Fix notes started a job this page follows.
    fixing: bool,
    /// The mix, once it passed its checks (C4a).
    mix: Playhead,
    /// `run_report`'s answer once the make ended, and whether it was asked.
    run: Option<Value>,
    run_asked: bool,
}

/// Where a followed make is.
#[derive(Debug, PartialEq)]
enum Phase {
    Running,
    Ready,
    Failed(String),
    Cancelled,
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
        backend.load("brand", json!({}), "brand", true);
        if state.job.is_none() {
            backend.load("jobs", json!({}), "jobs", true);
        }
    }
    if let Some(id) = &state.job
        && state.phase() == Phase::Running
    {
        if !state.asking
            && state.status_failed.is_none()
            && state.asked.is_none_or(|t| t.elapsed() >= POLL)
        {
            state.asking = true;
            state.asked = Some(Instant::now());
            let first = state.status.is_none();
            backend.load("make_status", json!({"id": id}), "status", first);
        }
        // The next read, and the clock. Nothing to read while it's failed.
        if state.status_failed.is_none() {
            ui.ctx().request_repaint_after(POLL);
        }
    }
    // Its run, read once it ends; a fix that starts reads it again after.
    if state.phase() == Phase::Running {
        state.run_asked = false;
    } else if let Some(id) = &state.job
        && state.status.is_some()
        && !state.run_asked
    {
        state.run_asked = true;
        backend.quiet("run_report", json!({"id": id}), "run");
    }
    // A job that ended takes its mix's player with it: no Pause shows then.
    if state.phase() != Phase::Running && state.mix.path().is_some() {
        state.drop_mix();
    }
    let mut send = |op: &str, args: Value, to: &'static str| backend.send(op, args, to);
    state.ui(ui, &mut send)
}

/// Follows make `id` from Home: Making while it runs, Watch once it's ready.
pub fn follow(ctx: &eframe::egui::Context, id: &str) {
    let page = page::<NewVideo>(ctx);
    let mut page = page.lock().unwrap();
    // Nothing of the video followed before plays on.
    timeline::stop();
    // Answers and refusals about the video followed before, still on their
    // way, aren't this one's: they go to the old channel.
    page.backend = page.backend.fresh();
    page.state = NewVideo {
        job: Some(id.to_string()),
        look: page.state.look,
        ..Default::default()
    };
}

impl NewVideo {
    /// A refusal is also a toast (see [`page`]).
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        if matches!(to, "notes" | "note_add" | "notes_set") {
            if let Ok(v) = &result
                && v["id"].as_str() != self.job.as_deref()
            {
                return;
            }
            // Fix notes started a job on this video: follow it here.
            if let Ok(v) = &result
                && v.get("job").is_some()
            {
                self.status = None;
                self.status_failed = None;
                self.asked = None;
                self.fixing = true;
            }
            return self.watch.take(to, result);
        }
        if matches!(to, "brand" | "brand_save") {
            return self.brand.take(to, result);
        }
        if matches!(to, "make" | "look_on") {
            self.sending = false;
        }
        match (to, result) {
            ("look" | "look_on", Ok(v)) => {
                self.look = v["studio_picks"].as_bool();
                self.look_failed = None;
                if to == "look_on" {
                    self.refused = None;
                }
            }
            ("look", Err(e)) => self.look_failed = Some(e),
            ("jobs", Ok(v)) if self.job.is_none() => {
                // Oldest first: the newest make still going.
                let list = v["jobs"].as_array().cloned().unwrap_or_default();
                self.job = list
                    .iter()
                    .rev()
                    .find(|j| {
                        j["kind"] == "make" && (j["state"] == "running" || j["state"] == "queued")
                    })
                    // A fix follows the video it fixes.
                    .and_then(|j| {
                        let args = j["args"]
                            .as_str()
                            .and_then(|a| serde_json::from_str::<Value>(a).ok());
                        let of = args.and_then(|a| a["fix"]["video"].as_str().map(str::to_string));
                        of.or_else(|| j["id"].as_str().map(str::to_string))
                    });
            }
            ("jobs", _) => {}
            ("run", Ok(v)) => self.run = Some(v),
            ("make", Ok(v)) => {
                self.job = v["job"]["id"].as_str().map(str::to_string);
                // Shown at once, before the first make_status answers.
                self.status = Some(v);
            }
            ("status", r) => {
                self.asking = false;
                match r {
                    // The video's id: its newest job may be a fix of it.
                    Ok(v)
                        if v["id"].as_str().or(v["job"]["id"].as_str()) != self.job.as_deref() => {}
                    Ok(v) => {
                        self.status = Some(v);
                        self.status_failed = None;
                        // A fix ended: its notes' state changed.
                        if self.fixing && self.phase() != Phase::Running {
                            self.fixing = false;
                            self.watch.reload();
                        }
                    }
                    Err(e) => self.status_failed = Some(e),
                }
            }
            ("cancel", Err(e)) => {
                self.cancelling = false;
                self.refused = Some(e);
            }
            (_, Err(e)) => self.refused = Some(e),
            _ => {}
        }
    }

    fn phase(&self) -> Phase {
        let Some(s) = &self.status else {
            return Phase::Running;
        };
        match (s["state"].as_str(), s["job"]["state"].as_str()) {
            // A fix queued on a ready video: running, not ready yet.
            (_, Some("queued" | "running")) => Phase::Running,
            (Some("ready"), _) | (_, Some("done")) => Phase::Ready,
            (Some("failed"), _) | (_, Some("failed")) => Phase::Failed(
                s["fix"]
                    .as_str()
                    .or(s["job"]["error"].as_str())
                    .unwrap_or_default()
                    .to_string(),
            ),
            (Some("cancelled"), _) | (_, Some("cancelled")) => Phase::Cancelled,
            _ => Phase::Running,
        }
    }

    fn ui(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) -> Option<Go> {
        if self.job.is_some() {
            // Scrolls, so an open Run section fits under a ready video.
            return ScrollArea::vertical()
                .id_salt("making")
                .auto_shrink(false)
                .show(ui, |ui| self.making(ui, send))
                .inner;
        }
        // With the brand asked, the form can be taller than the window.
        ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| self.form(ui, send));
        None
    }

    /// New video's form.
    fn form(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        ui.heading("New video");
        ui.label(
            RichText::new(
                "Say what the video should be, give it a recording, and Studio makes it.",
            )
            .color(theme::DIM),
        );
        ui.add_space(theme::GAP);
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
        self.brand.ui(ui, send);
        ui.add_space(theme::GAP);
        let look_off = self.look == Some(false);
        if let Some(why) = &self.look_failed {
            let why = format!("Couldn't read the look setting: {why}");
            ui.horizontal(|ui| {
                ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
                if ui.button("Try again").clicked() {
                    self.look_failed = None;
                    send("look_setting", json!({}), "look");
                }
            });
            ui.add_space(8.0);
        } else if self.look.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Checking the look setting…").color(theme::DIM));
            });
            ui.add_space(8.0);
        }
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
            let unsaved = self.brand.unsaved();
            let ready =
                !self.line.trim().is_empty() && !self.recording.trim().is_empty() && !unsaved;
            let label = if self.sending { "Starting…" } else { "Make" };
            let mut make = ui.add_enabled(
                ready && !look_off && !self.sending,
                Button::new(label).min_size(theme::GO),
            );
            if !self.sending {
                make = make.on_disabled_hover_text(if look_off {
                    "Let Studio pick the look first"
                } else if unsaved {
                    "Save your brand first, or clear what you typed"
                } else {
                    "Say what it should be and give a recording first"
                });
            }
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
    }

    /// The followed make: its step, frames and time so far while it runs,
    /// and the video, the fix or "cancelled" once it ends.
    fn making(
        &mut self,
        ui: &mut Ui,
        send: &mut dyn FnMut(&str, Value, &'static str),
    ) -> Option<Go> {
        let mut go = None;
        let phase = self.phase();
        ui.heading(match phase {
            Phase::Running => "Making your video",
            Phase::Ready => "Your video is ready",
            Phase::Failed(_) => "Your video couldn't be made",
            Phase::Cancelled => "Cancelled",
        });
        let s = self.status.clone().unwrap_or_default();
        let line = s["job"]["args"]
            .as_str()
            .and_then(|a| serde_json::from_str::<Value>(a).ok())
            .and_then(|a| a["brief"]["line"].as_str().map(str::to_string));
        if let Some(line) = line {
            ui.label(RichText::new(line).color(theme::DIM));
        }
        ui.add_space(theme::GAP);
        if let Some(why) = self.status_failed.clone() {
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let why = format!("Couldn't read how the video is going: {why}");
                ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
                ui.add_space(8.0);
                if ui.button("Try again").clicked() {
                    self.status_failed = None;
                    self.asked = None;
                }
            });
            return None;
        }
        if self.status.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Reading how the video is going…").color(theme::DIM));
            });
            return None;
        }
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            match &phase {
                Phase::Running => self.progress(ui, &s),
                Phase::Ready => match (s["video"].as_str(), &self.job) {
                    (Some(path), Some(id)) => {
                        self.watch.show(ui, id, std::path::Path::new(path), send);
                    }
                    _ => {
                        ui.label("It's made, in the folder below.");
                    }
                },
                Phase::Failed(fix) => {
                    let fix = if fix.is_empty() {
                        "Nothing says why. Open Activity to see the job's log.".to_string()
                    } else {
                        sentence(fix)
                    };
                    ui.label(RichText::new(fix).color(theme::LIVE));
                }
                Phase::Cancelled => {
                    ui.label("You cancelled it. Nothing more is being made.");
                }
            }
            ui.add_space(8.0);
            if let Some(took) = took(&s, &phase) {
                ui.label(RichText::new(took).monospace().color(theme::DIM));
            }
            let folder = s["folder"].as_str().unwrap_or_default();
            ui.label(RichText::new(folder).monospace().color(theme::DIM));
        });
        ui.add_space(theme::GAP);
        if phase == Phase::Running {
            self.sound(ui, &s);
            ui.add_space(theme::GAP);
            self.frames(ui, &s);
            ui.add_space(theme::GAP);
        }
        if let Some(why) = &self.refused {
            ui.label(RichText::new(sentence(why)).color(theme::LIVE));
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if phase == Phase::Running {
                let label = if self.cancelling {
                    "Cancelling…"
                } else {
                    "Cancel"
                };
                if ui
                    .add_enabled(!self.cancelling, Button::new(label).min_size(theme::GO))
                    .clicked()
                    && let Some(id) = &self.job
                {
                    self.cancelling = true;
                    self.refused = None;
                    send("job_cancel", json!({"id": id}), "cancel");
                }
            } else if ui
                .add(Button::new("Make another").min_size(theme::GO))
                .clicked()
            {
                timeline::stop();
                *self = Self {
                    look: self.look,
                    brand: std::mem::take(&mut self.brand),
                    seen: self.seen,
                    ..Default::default()
                };
            }
            if ui.button("Follow it in Activity").clicked() {
                go = Some(Go::Activity);
            }
        });
        // Below the buttons, so its arrival doesn't move them.
        if phase != Phase::Running
            && let Some(run) = &self.run
        {
            ui.add_space(theme::GAP);
            ui.collapsing("Run: time and usage per step", |ui| {
                run_table(ui, &run["runs"][0]["run"])
            });
        }
        go
    }

    /// The steps, the one it's on in plain words, and what the agent last did.
    fn progress(&self, ui: &mut Ui, s: &Value) {
        let state = s["state"].as_str().unwrap_or("queued");
        // Redoing goes back over the picture and its checks.
        let on = if state == "redoing" { "making" } else { state };
        let at = STEPS.iter().position(|(id, ..)| *id == on);
        ui.horizontal(|ui| {
            for (i, (_, word, _)) in STEPS.iter().enumerate() {
                let (mark, colour) = match at {
                    Some(a) if i < a => ("✓", theme::READY),
                    Some(a) if i == a => ("●", theme::ACCENT_TEXT),
                    _ => ("○", theme::FAINT),
                };
                ui.label(RichText::new(format!("{mark} {word}")).color(colour));
                ui.add_space(12.0);
            }
        });
        ui.add_space(12.0);
        let words = match state {
            "redoing" => "Making again what failed its checks".to_string(),
            "queued" => "Waiting to start".to_string(),
            _ => STEPS
                .iter()
                .find(|(id, ..)| *id == state)
                .map_or_else(|| sentence(state), |s| s.2.to_string()),
        };
        let tries = s["tries"].as_u64().unwrap_or(0);
        let words = if tries > 1 {
            format!("{words}, try {tries}")
        } else {
            words
        };
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(words).text_style(theme::section()));
        });
        let doing = s["recent"].as_array().and_then(|r| {
            r.iter()
                .rev()
                .find(|e| e["kind"] == "progress")
                .and_then(|e| e["what"].as_str())
        });
        if let Some(doing) = doing {
            ui.label(RichText::new(doing).color(theme::DIM));
        }
    }

    /// Stops the mix and forgets it, so a new mix starts at 0:00.
    fn drop_mix(&mut self) {
        timeline::stop();
        timeline::forget();
        self.mix = Playhead::default();
    }

    /// The mix, to play while the picture is made, once it passed its
    /// checks. A new sound step takes it away, and stops it.
    fn sound(&mut self, ui: &mut Ui, s: &Value) {
        ui.label(RichText::new("The sound").text_style(theme::section()));
        ui.add_space(8.0);
        let Some(path) = s["mix"].as_str().map(std::path::Path::new) else {
            if self.mix.path().is_some() {
                self.drop_mix();
            }
            ui.label(RichText::new("It plays here once it passes its checks.").color(theme::DIM));
            return;
        };
        self.mix.load(path);
        if let Some(why) = &self.mix.error {
            let why = format!("Couldn't play the mix: {why}");
            ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
            return;
        }
        let length = self.mix.duration().unwrap_or(0.0);
        ui.horizontal(|ui| {
            self.mix.controls(ui, length);
            if length == 0.0 {
                ui.spinner();
            }
        });
        let now = self.mix.now();
        if let Some(t) = timeline::strip(ui, length, &[], &[], now) {
            self.mix.seek(t);
        }
        // The clock moves while it plays; the poll alone redraws once a second.
        if self.mix.playing() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    /// The pictures the try has drawn so far, as they appear.
    fn frames(&mut self, ui: &mut Ui, s: &Value) {
        ui.label(RichText::new("Frames so far").text_style(theme::section()));
        ui.add_space(8.0);
        let paths: Vec<PathBuf> = s["frames"]
            .as_array()
            .map(|f| {
                f.iter()
                    .filter_map(|p| p.as_str())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        if paths.is_empty() {
            ui.label(
                RichText::new("None yet. They show here as the picture is made.").color(theme::DIM),
            );
            return;
        }
        // Only the pictures still listed keep their textures.
        self.frames.retain(|p, _| paths.contains(p));
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            for path in paths {
                // ponytail: read on the UI thread, a dozen pictures at most,
                // once each; move to the backend if decoding shows.
                let tex = self.frames.entry(path.clone()).or_insert_with(|| {
                    // Shrunk once: a 1080p frame is drawn 160 points wide.
                    let side = (FRAME_WIDTH * 2.0) as u32;
                    let img = image::open(&path).ok()?.thumbnail(side, side).to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    let pixels = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    Some(ctx.load_texture(
                        path.display().to_string(),
                        pixels,
                        TextureOptions::LINEAR,
                    ))
                });
                match tex {
                    Some(t) => {
                        let s = t.size_vec2();
                        let size = vec2(FRAME_WIDTH, FRAME_WIDTH * s.y / s.x.max(1.0));
                        ui.add(Image::new((t.id(), size)).corner_radius(6));
                    }
                    None => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        ui.label(RichText::new(format!("{name} can't be shown")).color(theme::DIM));
                    }
                }
            }
        });
    }
}

/// "Time so far 1:05" while it runs, "Took 1:05" once it ended, from the
/// job's own times. Nothing before it starts: no time is made up.
fn took(s: &Value, phase: &Phase) -> Option<String> {
    let at = |k: &str| s["job"][k].as_str()?.parse::<jiff::Timestamp>().ok();
    let started = at("started")?;
    let (end, word) = match (phase, at("ended")) {
        (Phase::Running, _) => (jiff::Timestamp::now(), "Time so far"),
        (_, Some(ended)) => (ended, "Took"),
        (_, None) => return None,
    };
    let secs = end.duration_since(started).as_secs_f64();
    Some(format!("{word} {}", clock(secs)))
}

/// One run from `run_report`: each step's time and what its agent runs
/// reported, then the totals and the times to the first mix, the first
/// frame and the finished video. What wasn't reported says so.
fn run_table(ui: &mut Ui, run: &Value) {
    let time = |v: &Value| v.as_f64().map_or("not yet".to_string(), clock);
    ui.label(
        RichText::new(format!(
            "First mix {}   First frame {}   Finished {}",
            time(&run["first_mix"]),
            time(&run["first_frame"]),
            time(&run["finished"])
        ))
        .color(theme::DIM),
    );
    ui.add_space(4.0);
    let row = |ui: &mut Ui, name: &str, c: &Value| {
        ui.label(name);
        ui.label(RichText::new(clock(c["seconds"].as_f64().unwrap_or(0.0))).monospace());
        let runs = c["runs"].as_u64().unwrap_or(0);
        ui.label(RichText::new(runs.to_string()).monospace());
        for (key, usd) in [
            ("input_tokens", false),
            ("output_tokens", false),
            ("cost_usd", true),
        ] {
            let text = match (runs, c[key].as_f64()) {
                (0, _) => "–".to_string(),
                (_, None) => "not reported".to_string(),
                (_, Some(n)) if usd => format!("${n:.2}"),
                (_, Some(n)) => format!("{n}"),
            };
            ui.label(RichText::new(text).monospace());
        }
        ui.end_row();
    };
    eframe::egui::Grid::new("run")
        .num_columns(6)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            for h in [
                "Step",
                "Time",
                "Agent runs",
                "Tokens in",
                "Tokens out",
                "Cost",
            ] {
                ui.label(RichText::new(h).color(theme::DIM));
            }
            ui.end_row();
            for s in run["steps"].as_array().into_iter().flatten() {
                let name = s["step"].as_str().unwrap_or_default();
                let word = match name {
                    "queued" => "Waiting",
                    "redoing" => "Fixing",
                    _ => STEPS
                        .iter()
                        .find(|(n, ..)| *n == name)
                        .map_or(name, |(_, w, _)| w),
                };
                row(ui, word, s);
            }
            row(ui, "Total", &run["total"]);
        });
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
pub(super) fn sentence(why: &str) -> String {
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

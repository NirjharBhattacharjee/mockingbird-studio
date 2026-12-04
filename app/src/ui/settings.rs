//! Settings: stream, encoder, OBS, YouTube, ideas, your feedback and the setup checklist. Every
//! change is one operation; the page then shows what core read back.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{Color32, ComboBox, Context, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{Map, Value, json};

use super::backend::{self, Backend, page};
use super::{Page, card, platforms, theme};

/// How often the footer asks OBS what it's doing.
const OBS_EVERY: Duration = Duration::from_secs(10);

/// The mark keys' minutes, in the order shown.
pub const MINUTES: [&str; 3] = ["1", "3", "5"];

/// Every key in `[live] keys`, in the order shown, with its label.
pub const KEYS: [(&str, &str); 6] = [
    ("1", "Clip 1 min key"),
    ("3", "Clip 3 min key"),
    ("5", "Clip 5 min key"),
    ("next", "Next section key"),
    ("card", "Hide or show card key"),
    ("poll", "Open or close poll key"),
];

#[derive(Default)]
pub struct State {
    /// The last `live_settings` reply; `Null` until it comes.
    pub live: Value,
    /// The last `obs_check` reply; `Null` until it comes.
    pub obs: Value,
    pub channels: Vec<Value>,
    /// The channel and the `note` of its last sign-in, when Google granted
    /// less than was asked.
    channel_note: Option<(String, String)>,
    pub niches: Vec<Value>,
    /// The saved feedback, from `feedback`, oldest first.
    feedback: Vec<Value>,
    /// The scan time as set, from `scan_time`.
    pub scan: Value,
    /// The last `go_live_check` reply, for Welcome's permission rows.
    pub check: Value,
    /// Welcome reopened from Settings, shown even once setup is done.
    pub welcome: bool,
    /// Setup has been done once, so OBS going away later (mid-stream, say)
    /// doesn't turn the Stream page back into Welcome.
    pub setup_done: bool,
    /// Why the last change to the Stream group was refused.
    pub error: Option<String>,
    form: Form,
    /// The line's upload speed as typed, and why it was refused.
    line: String,
    line_error: Option<String>,
    scan_time: String,
    new_niche: String,
    new_feed: HashMap<String, String>,
    /// The niche whose typed feed is being added.
    adding_feed: Option<String>,
    edits: HashMap<String, Niche>,
    /// The niche or channel whose Remove is waiting for a second press.
    confirm: Option<String>,
    label: String,
    last_obs: Option<Instant>,
    /// The pass each page last showed on, to fetch again when it opens.
    seen_settings: Option<u64>,
    seen_welcome: Option<u64>,
}

/// The Stream group as typed, before Save.
#[derive(Default)]
struct Form {
    folder: String,
    keys: [String; 6],
    pad: String,
    language: String,
    model: String,
    instructions: String,
}

/// A niche's fields as typed, before Save.
#[derive(Default)]
struct Niche {
    name: String,
    workflow: String,
    visibility: String,
    channel: String,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

impl Form {
    fn from(live: &Value) -> Self {
        Self {
            folder: text(&live["folder"]),
            keys: KEYS.map(|(k, _)| text(&live["keys"][k])),
            pad: live["pad_seconds"]
                .as_f64()
                .map_or(String::new(), |p| p.to_string()),
            language: text(&live["language"]),
            model: text(&live["model"]),
            instructions: text(&live["instructions"]),
        }
    }
}

impl State {
    /// What Welcome needs before the stream page shows: the clips folder
    /// and valid keys. OBS isn't one: it's often off until the user goes
    /// live, so the plan page and the footer say it instead.
    pub fn folder_set(&self) -> bool {
        self.live["folder"].is_string()
    }

    /// Whether Studio, not OBS, is the encoder.
    pub fn studio(&self) -> bool {
        self.live["encoder"] == "studio"
    }

    pub fn obs_up(&self) -> bool {
        self.obs["reachable"] == true
    }

    pub fn keys_ok(&self) -> bool {
        self.live.is_object() && self.live["error"].is_null()
    }

    pub fn ready(&self) -> bool {
        self.folder_set() && self.keys_ok()
    }

    /// Whether Stream shows Welcome: until setup is first done, or when
    /// reopened from Settings.
    pub fn show_welcome(&mut self) -> bool {
        self.setup_done |= self.ready();
        !self.setup_done || self.welcome
    }
}

impl State {
    /// Takes a reply. A refusal is already a toast (see [`page`]); a
    /// refused save also stays under Save.
    fn take(&mut self, to: &str, result: Result<Value, String>, b: &Backend) {
        let v = match (to, result) {
            ("live", Err(e)) => return self.error = Some(e),
            ("line", Err(e)) => return self.line_error = Some(e),
            (_, Err(_)) => return,
            (_, Ok(v)) => v,
        };
        // Each save resets only its own fields, so an unsaved edit in the
        // other one stays. The load on opening resets both.
        if matches!(to, "live_settings" | "line") {
            self.line_error = None;
            self.line = v["upload_mbps"]
                .as_f64()
                .map_or(String::new(), |u| u.to_string());
        }
        if matches!(to, "live_settings" | "live") {
            self.error = None;
            self.form = Form::from(&v);
        }
        match to {
            // The card's switch resets no typed field: see above.
            "live_settings" | "live" | "line" | "card" => self.live = v,
            "encoder" => {
                self.live = v;
                b.quiet("go_live_check", json!({}), "check");
            }
            "obs" => self.obs = v,
            "check" => self.check = v,
            // A permission asked: Welcome's rows follow.
            "asked" => b.quiet("go_live_check", json!({}), "check"),
            "youtube_status" => {
                self.channels = v["channels"].as_array().cloned().unwrap_or_default()
            }
            "niches" => {
                self.niches = v["niches"].as_array().cloned().unwrap_or_default();
                self.edits.clear();
            }
            "feedback" => self.feedback = v["feedback"].as_array().cloned().unwrap_or_default(),
            "scan_time" => {
                self.scan_time = text(&v["time"]);
                self.scan = v;
            }
            "niche" => b.send("niches", json!({}), "niches"),
            // The typed text goes only once it's taken, so a refusal keeps it.
            "niche_added" => {
                self.new_niche.clear();
                b.send("niches", json!({}), "niches");
            }
            "feed_added" => {
                if let Some(id) = self.adding_feed.take() {
                    self.new_feed.remove(&id);
                }
                b.send("niches", json!({}), "niches");
            }
            "youtube" => {
                self.channel_note = v["note"].as_str().map(|n| (text(&v["label"]), n.into()));
                b.send("youtube_status", json!({}), "youtube_status");
            }
            _ => {}
        }
    }

    /// Reads everything again when a page that shows it opens. Settings
    /// shows "Working…" while it loads. Welcome, shown at launch, loads
    /// quietly, like the window's other checks.
    pub fn refresh(&mut self, which: Which, ctx: &Context, b: &Backend) {
        let (seen, counted) = match which {
            Which::Settings => (&mut self.seen_settings, true),
            Which::Welcome => (&mut self.seen_welcome, false),
        };
        if backend::opened(seen, ctx) {
            for op in ["live_settings", "youtube_status", "niches", "scan_time"] {
                b.load(op, json!({}), op, counted);
            }
            if matches!(which, Which::Settings) {
                b.load("feedback", json!({"action": "list"}), "feedback", counted);
            }
            b.load("obs_check", json!({}), "obs", counted);
            b.load("go_live_check", json!({}), "check", counted);
            self.last_obs = Some(Instant::now());
        }
    }
}

/// The pages that show the settings.
pub enum Which {
    Settings,
    Welcome,
}

/// The settings in egui's memory, shared by Settings, Welcome and the
/// footer, with the replies that came in taken first.
pub fn with<R>(ctx: &Context, f: impl FnOnce(&mut State, &Backend) -> R) -> R {
    let held = page::<State>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page { backend, state } = &mut *held;
    for reply in backend.replies() {
        state.take(reply.to, reply.result, backend);
    }
    f(state, backend)
}

/// The footer's OBS word and colour. Asks OBS again every 10 seconds
/// while the window isn't minimised.
pub fn footer(ctx: &Context) -> (&'static str, Color32) {
    let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
    with(ctx, |s, b| {
        if !minimised && s.last_obs.is_none_or(|t| t.elapsed() >= OBS_EVERY) {
            s.last_obs = Some(Instant::now());
            b.quiet("obs_check", json!({}), "obs");
        }
        ctx.request_repaint_after(OBS_EVERY);
        obs_word(&s.obs)
    })
}

/// The footer's word for what OBS is doing, and its colour.
pub fn obs_word(obs: &Value) -> (&'static str, Color32) {
    if obs.is_null() {
        ("—", theme::DIM)
    } else if obs["reachable"] != true {
        ("not reachable", theme::WARN)
    } else if obs["streaming"] == true {
        ("live", theme::LIVE)
    } else if obs["recording"] == true {
        ("recording", theme::LIVE)
    } else {
        ("ready", theme::READY)
    }
}

/// `Control+Alt+1` as the chip `⌃⌥1`.
pub fn chip(key: &str) -> String {
    key.split('+')
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "control" | "ctrl" => "⌃".into(),
            "alt" | "option" => "⌥".into(),
            "shift" => "⇧".into(),
            "command" | "cmd" | "super" | "meta" => "⌘".into(),
            "right" | "arrowright" => "→".into(),
            "left" | "arrowleft" => "←".into(),
            "up" | "arrowup" => "↑".into(),
            "down" | "arrowdown" => "↓".into(),
            _ => part
                .trim_start_matches("Digit")
                .trim_start_matches("Key")
                .to_string(),
        })
        .collect()
}

/// The OBS line both pages show: where it was tried and what it said.
pub fn obs_line(obs: &Value) -> String {
    let port = obs["port"]
        .as_u64()
        .map_or(String::new(), |p| format!(":{p}"));
    if obs.is_null() {
        "Checking…".into()
    } else if obs["reachable"] == true {
        let version = obs["version"].as_str().unwrap_or("?");
        format!("Ready on 127.0.0.1{port} · OBS {version}")
    } else {
        let why = obs["error"].as_str().unwrap_or("no answer");
        format!("Not reachable on 127.0.0.1{port}: {why}")
    }
}

/// A folder from the native picker, saved as the clips folder.
pub fn pick_folder(b: &Backend) {
    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
        let folder = dir.to_string_lossy();
        b.send("live_settings", json!({"folder": folder}), "live");
    }
}

pub fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).text_style(theme::section()));
        ui.add_space(8.0);
        add(ui);
    });
    ui.add_space(16.0);
}

/// A label and a one-line field it names, so tests find the field by it.
fn field(ui: &mut Ui, label: &str, value: &mut String, width: f32) {
    ui.horizontal(|ui| {
        let l = ui.add_sized([150.0, 20.0], eframe::egui::Label::new(label));
        ui.add(TextEdit::singleline(value).desired_width(width))
            .labelled_by(l.id);
    });
}

/// Settings. Returns the page to go to, if one was asked for.
pub fn show(ui: &mut Ui) -> Option<Page> {
    let ctx = ui.ctx().clone();
    with(&ctx, |s, b| {
        s.refresh(Which::Settings, &ctx, b);
        ui.heading("Settings");
        ui.add_space(16.0);
        let mut go = None;
        ScrollArea::vertical().show(ui, |ui| {
            stream(s, b, ui);
            encoder(s, b, ui);
            if !s.studio() {
                obs(s, b, ui);
            }
            youtube(s, b, ui);
            ideas(s, b, ui);
            feedback(s, b, ui);
            group(ui, "Setup checklist", |ui| {
                if ui.button("Open the setup checklist").clicked() {
                    s.welcome = true;
                    go = Some(Page::Stream);
                }
            });
        });
        go
    })
}

fn stream(s: &mut State, b: &Backend, ui: &mut Ui) {
    group(ui, "Stream", |ui| {
        let f = &mut s.form;
        let mut pick = false;
        ui.horizontal(|ui| {
            field(ui, "Clips folder", &mut f.folder, 360.0);
            pick = ui.button("Choose…").clicked();
        });
        for (i, (_, label)) in KEYS.iter().enumerate() {
            ui.horizontal(|ui| {
                field(ui, label, &mut f.keys[i], 200.0);
                ui.label(RichText::new(chip(&f.keys[i])).color(theme::ACCENT_TEXT));
            });
        }
        ui.label(
            RichText::new(
                "Typed as Control+Alt+1. Each key needs Control or Command, and no two are the same. Empty goes back to the default.",
            )
            .color(theme::DIM),
        );
        field(ui, "Padding (seconds)", &mut f.pad, 80.0);
        field(ui, "Language", &mut f.language, 120.0);
        field(ui, "Model", &mut f.model, 120.0);
        ui.label("Instructions for your agent");
        ui.add(
            TextEdit::multiline(&mut f.instructions)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        card_switch(s, b, ui);
        let backend = match (s.live["backend"].as_str(), s.live["backend_error"].as_str()) {
            (Some(b), _) => format!("Render backend: {b}. Set in config.toml."),
            (None, Some(e)) => format!("Render backend: {e}"),
            _ => "Render backend: —".into(),
        };
        ui.label(RichText::new(backend).color(theme::DIM));
        if let Some(e) = &s.error {
            ui.label(RichText::new(e).color(theme::WARN));
        }
        if ui.button("Save").clicked() {
            match changes(&s.form, &s.live) {
                Ok(args) => b.send("live_settings", args, "live"),
                Err(e) => s.error = Some(e),
            }
        }
        if pick {
            pick_folder(b);
        }
    });
}

/// The plan card's switch. Turning it on with OBS as the encoder asks
/// first, since OBS's capture can't leave the card out.
fn card_switch(s: &mut State, b: &Backend, ui: &mut Ui) {
    let set = |on: bool| json!({"card": if on { "on" } else { "off" }});
    let mut on = s.live["card"] == true;
    if ui
        .checkbox(&mut on, "Show the plan card while live")
        .changed()
    {
        if on && s.live["encoder"] != "studio" {
            s.confirm = Some("card".into());
        } else {
            b.send("live_settings", set(on), "card");
        }
    }
    if s.confirm.as_deref() == Some("card") {
        ui.label(RichText::new(card::WARNING).color(theme::WARN));
        ui.horizontal(|ui| {
            if ui.button("Turn the card on").clicked() {
                s.confirm = None;
                b.send("live_settings", set(true), "card");
            }
            if ui.button("Cancel").clicked() {
                s.confirm = None;
            }
        });
    }
}

/// The fields that differ from what core last read, as `live_settings` args.
fn changes(f: &Form, live: &Value) -> Result<Value, String> {
    let mut args = Map::new();
    for (k, typed) in [
        ("folder", &f.folder),
        ("language", &f.language),
        ("model", &f.model),
        ("instructions", &f.instructions),
    ] {
        if typed.trim() != text(&live[k]) {
            args.insert(k.into(), typed.trim().into());
        }
    }
    // Empty leaves the padding as it is.
    if !f.pad.trim().is_empty() {
        let pad: f64 = f
            .pad
            .trim()
            .parse()
            .map_err(|_| "Padding is a number of seconds, such as 2".to_string())?;
        if live["pad_seconds"].as_f64() != Some(pad) {
            args.insert("pad_seconds".into(), pad.into());
        }
    }
    let keys: Map<String, Value> = KEYS
        .iter()
        .zip(&f.keys)
        .filter(|((m, _), k)| k.trim() != text(&live["keys"][*m]))
        .map(|((m, _), k)| (m.to_string(), k.trim().into()))
        .collect();
    if !keys.is_empty() {
        args.insert("keys".into(), Value::Object(keys).to_string().into());
    }
    Ok(Value::Object(args))
}

/// An upload speed as typed, if it's a speed: a number over zero.
pub fn mbps(typed: &str) -> Option<f64> {
    typed
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|m| m.is_finite() && *m > 0.0)
}

fn encoder(s: &mut State, b: &Backend, ui: &mut Ui) {
    group(ui, "Encoder", |ui| {
        let studio = s.studio();
        ui.horizontal(|ui| {
            for (on, word, name) in [(!studio, "OBS", "obs"), (studio, "Studio", "studio")] {
                if ui.radio(on, word).clicked() && !on {
                    b.send("live_settings", json!({"encoder": name}), "encoder");
                }
            }
        });
        ui.add_space(8.0);
        ui.label("Platforms");
        platforms::show(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            field(ui, "Upload speed (Mbps)", &mut s.line, 80.0);
            if ui.button("Save speed").clicked() {
                match mbps(&s.line) {
                    Some(mbps) => b.send("live_settings", json!({"upload_mbps": mbps}), "line"),
                    None => {
                        s.line_error =
                            Some("The upload speed is a number of Mbps, such as 20".into())
                    }
                }
            }
        });
        ui.label(
            RichText::new("From your own speed test. Set up warns when the stream needs over three quarters of it.")
                .color(theme::DIM),
        );
        if let Some(e) = &s.line_error {
            ui.label(RichText::new(e).color(theme::WARN));
        }
    });
}

fn obs(s: &mut State, b: &Backend, ui: &mut Ui) {
    group(ui, "OBS", |ui| {
        ui.label(obs_line(&s.obs));
        ui.label(
            RichText::new("The app only talks to OBS on this Mac. The password stays in OBS or the Keychain and is never shown.")
                .color(theme::DIM),
        );
        if ui.button("Test connection").clicked() {
            b.send("obs_check", json!({}), "obs");
        }
    });
}

fn youtube(s: &mut State, b: &Backend, ui: &mut Ui) {
    group(ui, "YouTube", |ui| {
        if s.channels.is_empty() {
            ui.label(RichText::new("No channel yet. Posting is optional.").color(theme::DIM));
        }
        for c in s.channels.clone() {
            let label = text(&c["label"]);
            ui.horizontal(|ui| {
                let title = c["title"]
                    .as_str()
                    .map(|t| format!(" · {t}"))
                    .unwrap_or_default();
                let signed = if c["signed_in"] == true {
                    "signed in"
                } else {
                    "not signed in"
                };
                let chat = if c["chat"] == true { " · reads chat" } else { "" };
                ui.label(format!("{label}{title} · {signed}{chat}"));
                if c["signed_in"] == true
                    && c["chat"] != true
                    && ui
                        .button("Let Studio read this channel's chat")
                        .on_hover_text("Signs in again in your browser and asks Google to let Studio read the channel")
                        .clicked()
                {
                    b.send("youtube_connect", json!({"label": label, "chat": true}), "youtube");
                }
                let key = format!("channel {label}");
                if s.confirm.as_deref() == Some(&key) {
                    ui.label("Disconnect and revoke the token?");
                    if ui.button("Disconnect").clicked() {
                        s.confirm = None;
                        b.send("youtube_disconnect", json!({"label": label}), "youtube");
                    }
                    if ui.button("Cancel").clicked() {
                        s.confirm = None;
                    }
                } else if ui.button("Disconnect…").clicked() {
                    s.confirm = Some(key);
                }
            });
            if let Some((_, note)) = s.channel_note.as_ref().filter(|(l, _)| *l == label) {
                ui.label(RichText::new(note).color(theme::WARN));
            }
        }
        ui.horizontal(|ui| {
            field(ui, "Channel name", &mut s.label, 120.0);
            if ui.button("Choose client file and sign in…").clicked() {
                let file = rfd::FileDialog::new()
                    .add_filter("Google client file", &["json"])
                    .pick_file();
                if let Some(file) = file {
                    let label = s.label.trim().to_string();
                    let args = json!({"label": label, "client_file": file});
                    b.send("youtube_connect", args, "youtube");
                }
            }
        });
        ui.label(RichText::new("Sign-in opens Google's page in your browser. docs/YOUTUBE.md says how to get the client file.").color(theme::DIM));
    });
}

fn ideas(s: &mut State, b: &Backend, ui: &mut Ui) {
    group(ui, "Ideas", |ui| {
        ui.horizontal(|ui| {
            field(ui, "Daily scan time", &mut s.scan_time, 60.0);
            if ui.button("Set").clicked() {
                let time = s.scan_time.trim().to_string();
                b.send("scan_time", json!({"time": time}), "scan");
            }
            ui.label(RichText::new("HH:MM, empty for none").color(theme::DIM));
        });
        if let Some(w) = s.scan["warning"].as_str() {
            ui.label(RichText::new(w).color(theme::WARN));
        }
        for n in s.niches.clone() {
            niche(s, b, ui, &n);
        }
        ui.horizontal(|ui| {
            field(ui, "New niche", &mut s.new_niche, 200.0);
            if ui.button("Add niche").clicked() {
                let name = s.new_niche.trim().to_string();
                b.send("niche_add", json!({"name": name}), "niche_added");
            }
        });
    });
}

/// The saved feedback, each with Remove. A rejected choice isn't proposed
/// in a later video.
fn feedback(s: &mut State, b: &Backend, ui: &mut Ui) {
    group(ui, "Your feedback", |ui| {
        if s.feedback.is_empty() {
            ui.label(RichText::new("Nothing saved yet.").color(theme::DIM));
        }
        for e in &s.feedback {
            ui.horizontal(|ui| {
                let kind = text(&e["kind"]);
                let colour = match kind.as_str() {
                    "reject" => theme::WARN,
                    _ => theme::DIM,
                };
                ui.label(RichText::new(format!("{kind} · {}", text(&e["role"]))).color(colour));
                ui.label(text(&e["text"]));
                if ui.button("Forget").clicked() {
                    b.send(
                        "feedback",
                        json!({"action": "remove", "id": e["id"]}),
                        "feedback",
                    );
                }
            });
        }
        ui.label(
            RichText::new("Rejected choices aren't proposed in your next videos.")
                .color(theme::DIM),
        );
    });
}

fn niche(s: &mut State, b: &Backend, ui: &mut Ui, n: &Value) {
    let (id, name) = (text(&n["id"]), text(&n["name"]));
    theme::inset()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&name).text_style(theme::section()));
            for url in n["feeds"].as_array().into_iter().flatten() {
                let url = text(url);
                ui.horizontal(|ui| {
                    ui.label(&url);
                    if ui.small_button("✕").on_hover_text("Remove this feed").clicked() {
                        b.send("feed_remove", json!({"niche": id, "url": url}), "niche");
                    }
                });
            }
            ui.horizontal(|ui| {
                let typed = s.new_feed.entry(id.clone()).or_default();
                field(ui, &format!("New feed for {name}"), typed, 280.0);
                if ui.button("Add feed").clicked() {
                    let url = typed.trim().to_string();
                    s.adding_feed = Some(id.clone());
                    b.send("feed_add", json!({"niche": id, "url": url}), "feed_added");
                }
            });
            let e = s.edits.entry(id.clone()).or_insert_with(|| Niche {
                name: name.clone(),
                workflow: text(&n["workflow"]),
                visibility: n["visibility"].as_str().unwrap_or("private").into(),
                channel: text(&n["channel"]),
            });
            let mut save = None;
            ui.collapsing(format!("Settings for {name}"), |ui| {
                field(ui, "Name", &mut e.name, 200.0);
                field(ui, "Workflow", &mut e.workflow, 200.0);
                field(ui, "Channel", &mut e.channel, 200.0);
                ComboBox::new(("visibility", &id), "Visibility")
                    .selected_text(&e.visibility)
                    .show_ui(ui, |ui| {
                        for v in ["private", "unlisted", "public"] {
                            ui.selectable_value(&mut e.visibility, v.into(), v);
                        }
                    });
                if ui.button("Save niche").clicked() {
                    let args = json!({"niche": id, "name": e.name.trim(), "workflow": e.workflow.trim(), "visibility": e.visibility, "channel": e.channel.trim()});
                    save = Some(args);
                }
            });
            if let Some(args) = save {
                b.send("niche_set", args, "niche");
            }
            let key = format!("niche {id}");
            if s.confirm.as_deref() == Some(&key) {
                ui.horizontal(|ui| {
                    ui.label(format!("Remove {name} and its feed list? Videos that name it keep the name."));
                    if ui.button("Remove").clicked() {
                        s.confirm = None;
                        b.send("niche_remove", json!({"niche": id}), "niche");
                    }
                    if ui.button("Cancel").clicked() {
                        s.confirm = None;
                    }
                });
            } else if ui.button("Remove niche…").clicked() {
                s.confirm = Some(key);
            }
        });
    ui.add_space(8.0);
}

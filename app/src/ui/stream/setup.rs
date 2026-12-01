//! ② Set up: what the stream needs before it goes live. With OBS as the
//! encoder that's OBS's state, the clip keys and the clips folder, then
//! Go live. With Studio as the encoder it's ENCODER.md's second screen: a
//! preview per layout in use, the sources, the checks, the platform rows,
//! the upload against the line, where the recording goes, then Record only
//! and Go live.

use eframe::egui::{
    Button, Color32, Context, Frame, Label, Layout, RichText, Sense, TextEdit, Ui, vec2,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use super::super::backend::{self, Backend, page};
use super::super::keys;
use super::super::platforms;
use super::super::settings::{self, MINUTES};
use super::super::theme;
use super::State;

impl State {
    /// Go live: saves the plan, then starts the stream.
    pub(super) fn start(&mut self, b: &Backend) {
        self.going_live = true;
        self.start_error = None;
        if self.has_plan() {
            self.save(b, "plan_start");
        } else {
            b.send("stream_start", json!({"project": self.project()}), "start");
        }
    }
}

pub(super) fn show(s: &mut State, b: &Backend, ui: &mut Ui, ctx: &Context) {
    let (live, obs) = settings::with(ctx, |st, _| (st.live.clone(), st.obs.clone()));
    let folder = live["folder"]
        .as_str()
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    if live["encoder"] == "studio" {
        return studio(s, b, ui, ctx, &folder);
    }
    let (word, colour) = settings::obs_word(&obs);
    ui.heading("Set up");
    let new = s.view.is_null();
    settings::group(ui, "OBS", |ui| {
        ui.label(RichText::new(format!("● {word}")).color(colour));
        if live["card"] == true {
            let text = RichText::new(super::super::card::WARNING).color(theme::WARN);
            ui.add(Label::new(text).wrap());
        }
    });
    settings::group(ui, "Clips folder", |ui| {
        if new {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Goes in {folder}/")).color(theme::DIM));
                if ui.link("Change folder").clicked() {
                    settings::with(ctx, |_, sb| settings::pick_folder(sb));
                }
            });
        } else {
            let at = s.view["project"].as_str().unwrap_or_default();
            ui.label(RichText::new(format!("In {at}")).color(theme::DIM));
        }
    });
    let keys: Vec<String> = MINUTES
        .iter()
        .map(|m| settings::chip(live["keys"][m].as_str().unwrap_or_default()))
        .collect();
    settings::group(ui, "Clip keys", |ui| {
        ui.label(
            RichText::new(format!(
                "While live: {} mark the last 1, 3 or 5 minutes.",
                keys.join(" ")
            ))
            .color(theme::DIM),
        );
        // The stale folder is said above already.
        if let Some(why) = keys::with(ctx, |k| k.off.clone()).filter(|_| s.stale.is_none()) {
            let text = RichText::new(format!("Clip keys off: {why}")).color(theme::WARN);
            ui.add(Label::new(text).wrap());
        }
    });
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            let ready = !s.going_live && (!new || !folder.is_empty());
            let go = Button::new(RichText::new("● Go live").color(theme::TEXT))
                .fill(theme::ACCENT)
                .min_size(theme::GO);
            if ui.add_enabled(ready, go).clicked() {
                go_live(s, b, &folder);
            }
            if let Some(e) = &s.start_error {
                ui.add(Label::new(e.as_str()).wrap());
            }
        });
    });
}

/// The folder a new stream gets: `<folder>/<date> <title>`, with " 2" for
/// a second stream that day with the same title.
fn new_dir(folder: &str, title: &str) -> String {
    let date = TimeZone::system().to_datetime(Timestamp::now()).date();
    let base = format!("{folder}/{date} {}", title.replace('/', "-"));
    (1..)
        .map(|n| match n {
            1 => base.clone(),
            n => format!("{base} {n}"),
        })
        .find(|d| !std::path::Path::new(d).exists())
        .unwrap()
}

fn title(s: &State) -> &str {
    match s.title.trim() {
        "" => "Stream",
        t => t,
    }
}

/// Makes the stream's project if it has none yet, then starts it.
fn go_live(s: &mut State, b: &Backend, folder: &str) {
    if s.view.is_null() {
        let title = title(s).to_string();
        s.going_live = true;
        s.start_error = None;
        let args = json!({"dir": new_dir(folder, &title), "title": title, "workflow": "live"});
        b.send("project_new", args, "made");
    } else {
        s.start(b);
    }
}

/// Set up's own state with Studio as the encoder.
#[derive(Default)]
struct Studio {
    /// `go_live_check`'s last reply.
    check: Value,
    /// `stream_status`'s `encoder` block; `Null` while this build has no
    /// encoder.
    encoder: Value,
    /// The platform rows' change count the check was asked at.
    asked: Option<u64>,
    /// The line's speed as typed, while it's being changed.
    line: Option<String>,
    /// What Record only said.
    note: Option<String>,
    /// Why the line's speed as typed was refused.
    line_note: Option<String>,
    /// A new stream's folder, for the folder and title it was worked out
    /// from: finding it looks at the disk.
    dir: Option<((String, String), String)>,
    seen: Option<u64>,
}

impl Studio {
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        match (to, result) {
            ("check", Ok(v)) => self.check = v,
            ("status", Ok(v)) => self.encoder = v["encoder"].clone(),
            // The check is asked again with the line it read back.
            ("line", Ok(_)) => {
                self.line = None;
                self.asked = None;
            }
            _ => {}
        }
    }
}

/// `n` platform(s).
fn platforms_n(n: usize) -> String {
    match n {
        1 => "1 platform".into(),
        n => format!("{n} platforms"),
    }
}

/// A level from 0 to 1 as a small bar.
fn meter(ui: &mut Ui, level: f64) {
    let (r, _) = ui.allocate_exact_size(vec2(60.0, 8.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 2.0, theme::RAISED);
    let mut lit = r;
    lit.set_width(r.width() * level.clamp(0.0, 1.0) as f32);
    p.rect_filled(lit, 2.0, theme::READY);
}

/// A preview of one layout, sized to its shape, labelled with what it is
/// and the platforms it feeds.
fn preview(ui: &mut Ui, layout: &Value, feeds: &[String], height: f32) {
    let name = layout["name"].as_str().unwrap_or_default();
    let (w, h) = (
        layout["width"].as_f64().unwrap_or(16.0),
        layout["height"].as_f64().unwrap_or(9.0),
    );
    let width = height * (w / h) as f32;
    // ponytail: a frame with no picture; M9-7 draws the encoder's preview.
    Frame::new()
        .fill(Color32::BLACK)
        .stroke((1.0, theme::BORDER))
        .corner_radius(6)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_min_size(vec2(width - 24.0, height - 24.0));
            ui.set_max_width(width - 24.0);
            ui.vertical(|ui| {
                ui.label(format!("{} {w}×{h}", platforms::title(name)));
                ui.add(
                    Label::new(RichText::new(format!("→ {}", feeds.join(", "))).color(theme::DIM))
                        .wrap(),
                );
            });
        });
}

fn studio(s: &mut State, b: &Backend, ui: &mut Ui, ctx: &Context, folder: &str) {
    let changes = platforms::with(ctx, |p, _| p.changes);
    let held = page::<Studio>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page {
        backend: sb,
        state: st,
    } = &mut *held;
    for r in sb.replies() {
        st.take(r.to, r.result);
    }
    if backend::opened(&mut st.seen, ctx) {
        st.asked = None;
        st.dir = None;
        sb.quiet("stream_status", json!({}), "status");
    }
    if st.asked != Some(changes) {
        st.asked = Some(changes);
        let mut args = json!({});
        if s.view["project"].is_string() {
            args["project"] = s.project();
        }
        sb.quiet("go_live_check", args, "check");
    }
    let check = &st.check;
    let on: Vec<&Value> = check["platforms"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let feeds = |layout: &str| -> Vec<String> {
        on.iter()
            .filter(|p| p["layout"] == layout)
            .filter_map(|p| p["name"].as_str().map(str::to_string))
            .collect()
    };
    ui.heading("Set up");
    ui.horizontal_top(|ui| {
        for name in check["layouts"].as_array().into_iter().flatten() {
            let name = name.as_str().unwrap_or_default();
            let layout = platforms::with(ctx, |p, _| p.layout(name).cloned())
                .unwrap_or_else(|| json!({"name": name}));
            preview(ui, &layout, &feeds(name), 220.0);
        }
        ui.vertical(|ui| {
            ui.label(RichText::new("Sources").text_style(theme::section()));
            let src = &st.encoder["sources"];
            if st.encoder.is_null() {
                let why = "Studio's encoder isn't in this build yet, so there are no previews or sources.";
                ui.add(Label::new(RichText::new(why).color(theme::WARN)).wrap());
            }
            for (k, word) in [("screen", "Screen"), ("camera", "Camera"), ("mic", "Mic")] {
                let Some(name) = src[k]["name"].as_str() else {
                    continue;
                };
                ui.horizontal(|ui| {
                    ui.label(word);
                    let colour = if src[k]["ok"] == true { theme::TEXT } else { theme::WARN };
                    ui.label(RichText::new(name).color(colour));
                    if let Some(l) = src[k]["level"].as_f64() {
                        meter(ui, l);
                    }
                });
            }
            if src["system_sound"].is_object() {
                ui.horizontal(|ui| {
                    let on = src["system_sound"]["on"] == true;
                    ui.label(format!("System sound {}", if on { "on" } else { "off" }));
                    if let Some(l) = src["system_sound"]["level"].as_f64().filter(|_| on) {
                        meter(ui, l);
                    }
                });
            }
            ui.add_space(12.0);
            ui.label(RichText::new("Checks").text_style(theme::section()));
            // Under 10 GB, core warns instead.
            if let Some(free) = check["disk"]["free_bytes"].as_f64().filter(|f| *f >= 1e10) {
                ui.label(RichText::new(format!("✓ {:.0} GB free", free / 1e9)).color(theme::READY));
            }
            for p in check["problems"].as_array().into_iter().flatten() {
                let text = RichText::new(format!("✕ {}", p.as_str().unwrap_or_default())).color(theme::LIVE);
                ui.add(Label::new(text).wrap());
            }
            for w in check["warnings"].as_array().into_iter().flatten() {
                let text = RichText::new(format!("! {}", w.as_str().unwrap_or_default())).color(theme::WARN);
                ui.add(Label::new(text).wrap());
            }
        });
    });
    ui.add_space(16.0);
    settings::group(ui, "Platforms", platforms::show);
    let up = &check["upload"];
    ui.horizontal(|ui| {
        let n = platforms_n(on.len());
        let needed = format!(
            "Upload needed  about {:.1} Mbps for {n}",
            up["mbps"].as_f64().unwrap_or_default()
        );
        match up["share"].as_f64() {
            Some(share) if share > 0.75 => ui.label(
                RichText::new(format!(
                    "{needed}: {:.0}% of your line, over three quarters may drop frames",
                    share * 100.0
                ))
                .color(theme::WARN),
            ),
            _ => ui.label(needed),
        };
        ui.add_space(24.0);
        match &mut st.line {
            None => {
                let line = up["line_mbps"]
                    .as_f64()
                    .map_or("not set".into(), |l| format!("{l} Mbps up"));
                ui.label(RichText::new(format!("Your line: {line}")).color(theme::DIM));
                if ui.button("Change").clicked() {
                    st.line_note = None;
                    st.line = Some(
                        up["line_mbps"]
                            .as_f64()
                            .map_or(String::new(), |l| l.to_string()),
                    );
                }
            }
            Some(typed) => {
                let l = ui.label("Your line, Mbps up");
                ui.add(TextEdit::singleline(typed).desired_width(60.0))
                    .labelled_by(l.id);
                if ui.button("Save").clicked() {
                    st.line_note = match settings::mbps(typed) {
                        Some(mbps) => {
                            sb.send("live_settings", json!({"upload_mbps": mbps}), "line");
                            None
                        }
                        None => Some("Your line is a number, from your own speed test.".into()),
                    };
                }
                if let Some(n) = &st.line_note {
                    ui.label(RichText::new(n).color(theme::WARN));
                }
            }
        }
    });
    let dir = match s.view["project"].as_str() {
        Some(p) => p.to_string(),
        None => {
            let key = (folder.to_string(), title(s).to_string());
            if st.dir.as_ref().is_none_or(|(k, _)| *k != key) {
                st.dir = Some((key.clone(), new_dir(&key.0, &key.1)));
            }
            st.dir.as_ref().unwrap().1.clone()
        }
    };
    ui.label(RichText::new(format!("Recording to  {dir}/recording.mov")).color(theme::DIM));
    ui.add_space(16.0);
    let problems = check["problems"].as_array().is_none_or(|p| !p.is_empty());
    let new = s.view.is_null();
    let ready = !s.going_live && !st.encoder.is_null() && !problems && (!new || !folder.is_empty());
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            let word = match on.len() {
                0 => "● Go live".to_string(),
                n => format!("● Go live on {}", platforms_n(n)),
            };
            let go = Button::new(RichText::new(word).color(theme::TEXT))
                .fill(theme::ACCENT)
                .min_size(theme::GO);
            if ui.add_enabled(ready, go).clicked() {
                go_live(s, b, folder);
            }
            // ponytail: says so until M9-7 makes it call stream_start.
            if ui
                .add_enabled(ready, Button::new("Record only").min_size(theme::GO))
                .clicked()
            {
                st.note = Some("Record only comes with Studio's encoder.".into());
            }
            let why = if problems && !check.is_null() {
                Some("Fix what's marked ✕ above to go live.")
            } else if st.encoder.is_null() {
                Some("Studio's encoder isn't in this build yet.")
            } else {
                None
            };
            for line in [s.start_error.as_deref(), st.note.as_deref(), why]
                .into_iter()
                .flatten()
            {
                ui.add(Label::new(line).wrap());
            }
        });
    });
}

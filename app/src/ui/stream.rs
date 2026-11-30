//! Stream, the home page: its plan and live states (M7-4a), and the LIVE
//! pill the sidebar shows on every page. After the stream and review come
//! with M7-5a.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{
    Button, ComboBox, Context, Frame, Label, Layout, RichText, ScrollArea, TextEdit, Ui, vec2,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use super::backend::{self, Backend, page};
use super::settings::{self, MINUTES};
use super::theme;

const POLL: Duration = Duration::from_secs(2);
/// How long the agent can be quiet before the page asks about `/loop`.
const QUIET: i64 = 10 * 60;
const FLASH: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct State {
    /// The stream shown, as `stream_status` (or the op that changed it)
    /// last said. `Null` until there is one.
    pub view: Value,
    /// The plan as typed. Saved with `plan_set`.
    items: Vec<Item>,
    /// An item changed since the last save.
    dirty: bool,
    title: String,
    /// Why Go live was refused, said by the button.
    start_error: Option<String>,
    /// Why End stream was refused, said by the button.
    end_error: Option<String>,
    /// End stream needs the recording picked.
    pick_recording: bool,
    /// OBS didn't start recording with the stream, or a mark said it isn't.
    pub warning: Option<String>,
    /// Marks' labels as typed, by id.
    labels: HashMap<u64, String>,
    /// The mark whose remove waits for a second press.
    confirm: Option<u64>,
    /// The clip button last pressed, and when, for its flash.
    flash: Option<(u64, Instant)>,
    /// Go live is waiting on `project_new` or `plan_set`.
    going_live: bool,
    polled: Option<Instant>,
    polling: bool,
    /// The newest stream not started yet has been looked for.
    looked: bool,
}

#[derive(Default)]
struct Item {
    id: Option<u64>,
    title: String,
    minutes: String,
}

/// Unix seconds of one of core's times.
fn secs(v: &Value) -> Option<i64> {
    v.as_str()?.parse::<Timestamp>().ok().map(|t| t.as_second())
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

/// `1:23:45`.
pub fn hms(s: i64) -> String {
    let s = s.max(0);
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

impl State {
    fn project(&self) -> Value {
        self.view["project"].clone()
    }

    pub fn live(&self) -> bool {
        self.view["live"]["state"] == "live"
    }

    fn started(&self) -> i64 {
        secs(&self.view["live"]["started"]).unwrap_or_else(now)
    }

    /// Shows `v`, a stream's view. A new stream brings its plan in.
    fn show(&mut self, v: Value) {
        if v["project"] != self.view["project"] {
            self.items = v["plan"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| Item {
                    id: i["id"].as_u64(),
                    title: i["title"].as_str().unwrap_or_default().into(),
                    minutes: i["minutes"]
                        .as_u64()
                        .map_or(String::new(), |m| m.to_string()),
                })
                .collect();
            self.labels.clear();
        }
        if v["obs"]["recording"] == true {
            self.warning = None;
        }
        self.view = v;
    }

    fn plan_args(&self) -> Value {
        let items: Vec<Value> = self
            .items
            .iter()
            .filter(|i| !i.title.trim().is_empty())
            .map(|i| {
                let mut v = json!({"title": i.title.trim()});
                if let Some(id) = i.id {
                    v["id"] = id.into();
                }
                if let Ok(m) = i.minutes.trim().parse::<u64>() {
                    v["minutes"] = m.into();
                }
                v
            })
            .collect();
        json!({"project": self.project(), "items": items})
    }

    fn save(&mut self, b: &Backend) {
        self.dirty = false;
        if self.project().is_string() {
            b.send("plan_set", self.plan_args(), "plan");
        }
    }

    /// `stream_status` every 2 seconds whatever page shows, for the pill.
    fn poll(&mut self, ctx: &Context, b: &Backend) {
        let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
        if !self.polling && !minimised && self.polled.is_none_or(|t| t.elapsed() >= POLL) {
            self.polled = Some(Instant::now());
            self.polling = true;
            b.quiet("stream_status", json!({}), "poll");
        }
        // The timer ticks each second.
        ctx.request_repaint_after(if self.live() {
            Duration::from_secs(1)
        } else {
            POLL
        });
    }

    /// Takes a reply. A refusal is already a toast (see [`page`]).
    fn take(&mut self, to: &str, result: Result<Value, String>, b: &Backend) {
        if to == "poll" {
            self.polling = false;
        }
        let v = match result {
            Ok(v) => v,
            Err(e) => {
                match to {
                    "made" | "plan_start" | "start" => {
                        self.going_live = false;
                        self.start_error = Some(format!("Can't go live: {e}"));
                    }
                    "end" => self.end_refused(e),
                    _ => {}
                }
                return;
            }
        };
        match to {
            // The live stream; else, once, the newest one not started yet.
            "poll" if v["project"].is_string() => self.show(v),
            "poll" if self.live() => {
                b.quiet("stream_status", json!({"project": self.project()}), "view")
            }
            "poll" if self.view.is_null() && !self.looked => {
                self.looked = true;
                b.quiet("projects", json!({}), "projects");
            }
            "projects" => {
                let todo = |p: &&Value| {
                    p["steps"].as_array().is_some_and(|s| {
                        s.iter().any(|s| s["id"] == "cuts" && s["state"] == "todo")
                    })
                };
                let list = v["projects"].as_array().cloned().unwrap_or_default();
                if let Some(p) = list.iter().rev().find(todo) {
                    let args = json!({"project": p["project"]});
                    b.quiet("stream_status", args, "found");
                }
            }
            "found" if v["live"].is_null() && self.view.is_null() => self.show(v),
            "made" => {
                self.view = json!({"project": v["project"], "live": null, "plan": []});
                self.start(b);
            }
            "plan" | "plan_start" => {
                let plan = v["plan"].as_array().cloned().unwrap_or_default();
                let typed = self.items.iter_mut().filter(|i| !i.title.trim().is_empty());
                for (item, p) in typed.zip(&plan) {
                    item.id = p["id"].as_u64();
                }
                self.view = v;
                if to == "plan_start" {
                    b.send("stream_start", json!({"project": self.project()}), "start");
                }
            }
            "start" => {
                self.going_live = false;
                self.start_error = None;
                self.warning = v["obs"]["error"]
                    .as_str()
                    .map(|e| format!("OBS isn't recording: {e}."));
                self.show(v);
            }
            "mark" => {
                self.warning = v["warning"].as_str().map(str::to_string);
                if let Some(list) = self.view["markers"].as_array_mut() {
                    list.push(v["marker"].clone());
                }
            }
            "marker" => {
                self.labels.clear();
                self.show(v);
            }
            "end" => {
                self.end_error = None;
                self.pick_recording = false;
                self.show(v);
            }
            "view" | "tick" => self.show(v),
            _ => {}
        }
    }

    /// Go live: saves the plan, then starts the stream.
    fn start(&mut self, b: &Backend) {
        self.going_live = true;
        self.start_error = None;
        if self.items.iter().any(|i| !i.title.trim().is_empty()) {
            b.send("plan_set", self.plan_args(), "plan_start");
        } else {
            b.send("stream_start", json!({"project": self.project()}), "start");
        }
    }

    fn end_refused(&mut self, e: String) {
        self.end_error = Some(if e.contains("broadcasting") {
            "Stop the stream in OBS first.".into()
        } else if e.contains("give recording") {
            self.pick_recording = true;
            "OBS didn't say which file it recorded. Choose the recording.".into()
        } else {
            format!("Can't end the stream: {e}")
        });
    }
}

/// The stream page's state, with its replies taken and the poll run.
pub fn with<R>(ctx: &Context, f: impl FnOnce(&mut State, &Backend) -> R) -> R {
    let held = page::<State>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page { backend, state } = &mut *held;
    for r in backend.replies() {
        state.take(r.to, r.result, backend);
    }
    state.poll(ctx, backend);
    f(state, backend)
}

/// How long the live stream has run, for the LIVE pill; None when no
/// stream is live.
pub fn live_for(ctx: &Context) -> Option<i64> {
    with(ctx, |s, _| s.live().then(|| now() - s.started()))
}

pub fn show(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    with(&ctx, |s, b| {
        ScrollArea::vertical().show(ui, |ui| match s.view["live"]["state"].as_str() {
            Some("live") => live(s, b, ui),
            Some(_) => ended(s, ui),
            None => plan(s, b, ui, &ctx),
        });
    });
}

fn plan(s: &mut State, b: &Backend, ui: &mut Ui, ctx: &Context) {
    let (live, obs) = settings::with(ctx, |st, _| (st.live.clone(), st.obs.clone()));
    let (word, colour) = settings::obs_word(&obs);
    ui.horizontal(|ui| {
        ui.heading("Next stream");
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("● {word}")).color(colour));
            ui.label(RichText::new("OBS").color(theme::DIM));
        });
    });
    let folder = live["folder"]
        .as_str()
        .unwrap_or_default()
        .trim_end_matches('/');
    let new = s.view.is_null();
    settings::group(ui, "Stream", |ui| {
        if new {
            ui.label(RichText::new("No stream planned yet").color(theme::DIM));
            ui.horizontal(|ui| {
                let l = ui.label("Title");
                ui.add(
                    TextEdit::singleline(&mut s.title)
                        .hint_text("Building the clip editor live")
                        .desired_width(420.0),
                )
                .labelled_by(l.id);
            });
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
    let total: u64 = s
        .items
        .iter()
        .filter_map(|i| i.minutes.trim().parse::<u64>().ok())
        .sum();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Plan").text_style(theme::section()));
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("total {total} min")).color(theme::DIM));
        });
    });
    let (mut save, mut moved, mut gone) = (false, None, None);
    let n = s.items.len();
    for (i, item) in s.items.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(i > 0, Button::new("↑").small())
                .on_hover_text("Move up")
                .clicked()
            {
                moved = Some((i, i - 1));
            }
            if ui
                .add_enabled(i + 1 < n, Button::new("↓").small())
                .on_hover_text("Move down")
                .clicked()
            {
                moved = Some((i, i + 1));
            }
            let l = ui.label(format!("{}", i + 1));
            let t = ui
                .add(TextEdit::singleline(&mut item.title).desired_width(360.0))
                .labelled_by(l.id);
            let m = ui
                .add(TextEdit::singleline(&mut item.minutes).desired_width(32.0))
                .on_hover_text("Minutes planned, optional");
            ui.label("min");
            s.dirty |= t.changed() || m.changed();
            save |= t.lost_focus() || m.lost_focus();
            if ui
                .small_button("×")
                .on_hover_text("Delete this item")
                .clicked()
            {
                gone = Some(i);
            }
        });
    }
    if let Some((a, z)) = moved {
        s.items.swap(a, z);
        s.dirty = true;
        save = true;
    }
    if let Some(i) = gone {
        s.items.remove(i);
        s.dirty = true;
        save = true;
    }
    if ui.button("+ Add an item").clicked() {
        s.items.push(Item::default());
    }
    if save && s.dirty {
        s.save(b);
    }
    ui.add_space(16.0);
    let keys: Vec<String> = MINUTES
        .iter()
        .map(|m| settings::chip(live["keys"][m].as_str().unwrap_or_default()))
        .collect();
    ui.label(
        RichText::new(format!(
            "While live: {} mark the last 1, 3 or 5 minutes.",
            keys.join(" ")
        ))
        .color(theme::DIM),
    );
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        let ready = !s.going_live && (!new || !folder.is_empty());
        let go = Button::new(RichText::new("● Go live").color(theme::TEXT))
            .fill(theme::ACCENT)
            .min_size(vec2(120.0, 36.0));
        if ui.add_enabled(ready, go).clicked() {
            if new {
                let title = match s.title.trim() {
                    "" => "Stream",
                    t => t,
                };
                let date = TimeZone::system().to_datetime(Timestamp::now()).date();
                let dir = format!("{folder}/{date} {}", title.replace('/', "-"));
                s.going_live = true;
                s.start_error = None;
                let args = json!({"dir": dir, "title": title, "workflow": "live"});
                b.send("project_new", args, "made");
            } else {
                s.start(b);
            }
        }
        if let Some(e) = &s.start_error {
            ui.add(Label::new(e.as_str()).wrap());
        }
    });
}

fn live(s: &mut State, b: &Backend, ui: &mut Ui) {
    let project = s.project();
    let obs = s.view["obs"].clone();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("● LIVE")
                .color(theme::LIVE)
                .text_style(theme::section()),
        );
        ui.label(RichText::new(hms(now() - s.started())).text_style(theme::timer()));
        ui.add_space(16.0);
        if obs["error"].is_string() {
            ui.label(RichText::new("OBS ● not answering").color(theme::WARN));
        } else if obs.is_object() {
            let dot = |on: bool| if on { theme::LIVE } else { theme::DIM };
            ui.label(RichText::new("OBS recording").color(theme::DIM));
            ui.label(RichText::new("●").color(dot(obs["recording"] == true)));
            ui.label(RichText::new("streaming").color(theme::DIM));
            ui.label(RichText::new("●").color(dot(obs["streaming"] == true)));
        }
    });
    let not_recording = obs.is_object() && obs["error"].is_null() && obs["recording"] != true;
    // On a line of its own: OBS's errors can be long.
    let warning = s.warning.clone().or_else(|| {
        let e = obs["error"]
            .as_str()
            .map(|e| format!("OBS doesn't answer: {e}"));
        e.or_else(|| obs["warning"].as_str().map(str::to_string))
            .or_else(|| {
                not_recording
                    .then(|| "OBS isn't recording. Clip marks get the clock time only.".into())
            })
    });
    if let Some(w) = warning {
        ui.add(Label::new(RichText::new(w).color(theme::WARN)).wrap());
    }
    ui.add_space(8.0);
    ui.columns(3, |c| {
        for (ui, m) in c.iter_mut().zip([1u64, 3, 5]) {
            let lit = s
                .flash
                .is_some_and(|(f, at)| f == m && at.elapsed() < FLASH);
            let text = RichText::new(format!("Clip {m} min")).text_style(theme::section());
            let button = Button::new(text)
                .fill(if lit { theme::ACCENT } else { theme::RAISED })
                .min_size(vec2(ui.available_width(), 72.0));
            if ui.add(button).clicked() {
                s.flash = Some((m, Instant::now()));
                ui.ctx().request_repaint_after(FLASH);
                b.send("mark", json!({"minutes": m, "project": project}), "mark");
            }
        }
    });
    ui.add_space(16.0);
    ui.columns(3, |c| {
        plan_ticks(s, b, &mut c[0]);
        marks(s, b, &mut c[1]);
        agent(s, &mut c[2]);
    });
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        if ui.button("End stream").clicked() {
            s.end_error = None;
            b.send("stream_end", json!({"project": project}), "end");
        }
        if let Some(e) = &s.end_error {
            ui.label(e.as_str());
        }
        if s.pick_recording
            && ui.button("Choose the recording…").clicked()
            && let Some(file) = rfd::FileDialog::new().pick_file()
        {
            b.send(
                "stream_end",
                json!({"project": project, "recording": file}),
                "end",
            );
        }
    });
}

/// The plan, ticked with one click. Each ticked item shows the time it
/// took against its plan, and so does the one under way.
fn plan_ticks(s: &mut State, b: &Backend, ui: &mut Ui) {
    ui.label(RichText::new("Plan").text_style(theme::section()));
    let plan = s.view["plan"].as_array().cloned().unwrap_or_default();
    if plan.is_empty() {
        ui.label(RichText::new("No plan for this stream.").color(theme::DIM));
    }
    let (mut since, mut current) = (s.started(), true);
    for i in &plan {
        let done = secs(&i["done"]);
        let spent = match done {
            Some(d) => Some(d - since),
            None if current => Some(now() - since),
            None => None,
        };
        current &= done.is_some();
        since = done.unwrap_or(since);
        let planned = i["minutes"].as_u64();
        ui.horizontal(|ui| {
            let mut ticked = done.is_some();
            let title = i["title"].as_str().unwrap_or_default();
            if ui.checkbox(&mut ticked, title).changed() {
                let mut args = json!({"project": s.project(), "id": i["id"]});
                if !ticked {
                    args["undo"] = true.into();
                }
                b.send("plan_tick", args, "tick");
            }
            let mins = spent.map_or(String::new(), |t| (t / 60).to_string());
            let of = planned.map_or(String::new(), |p| format!("/{p}"));
            let over = matches!((spent, planned), (Some(t), Some(p)) if t > p as i64 * 60);
            let colour = if over { theme::WARN } else { theme::DIM };
            ui.label(RichText::new(format!("{mins}{of}")).color(colour));
        });
    }
}

fn marks(s: &mut State, b: &Backend, ui: &mut Ui) {
    let markers = s.view["markers"].as_array().cloned().unwrap_or_default();
    ui.label(RichText::new(format!("Clip marks ({})", markers.len())).text_style(theme::section()));
    if markers.is_empty() {
        ui.label(
            RichText::new("Press a Clip button or a clip key to mark a moment.").color(theme::DIM),
        );
    }
    let project = s.project();
    let started = s.started();
    for m in markers.iter().rev() {
        let Some(id) = m["id"].as_u64() else { continue };
        let at = secs(&m["at"]).map_or(String::new(), |t| hms(t - started));
        let label = m["label"].as_str().unwrap_or_default();
        ui.horizontal(|ui| {
            let l = ui.label(format!("#{id}"));
            ui.label(RichText::new(at).monospace().color(theme::DIM));
            let mut minutes = m["minutes"].as_u64().unwrap_or(1);
            ComboBox::from_id_salt(("mark minutes", id))
                .width(64.0)
                .selected_text(format!("{minutes} min"))
                .show_ui(ui, |ui| {
                    for n in [1u64, 3, 5] {
                        if ui
                            .selectable_value(&mut minutes, n, format!("{n} min"))
                            .clicked()
                        {
                            let args = json!({"project": project, "id": id, "minutes": n});
                            b.send("marker_set", args, "marker");
                        }
                    }
                });
            let typed = s.labels.entry(id).or_insert_with(|| label.into());
            let edit = ui
                .add(
                    TextEdit::singleline(typed)
                        .hint_text("label")
                        // Room for ×, so it stays inside the column.
                        .desired_width((ui.available_width() - 40.0).max(60.0)),
                )
                .labelled_by(l.id);
            if edit.lost_focus() && typed.trim() != label {
                let args = json!({"project": project, "id": id, "label": typed.trim()});
                b.send("marker_set", args, "marker");
            }
            if ui
                .small_button("×")
                .on_hover_text("Remove this clip mark")
                .clicked()
            {
                s.confirm = Some(id);
            }
        });
        // On a line of its own, so it fits the column.
        if s.confirm == Some(id) {
            ui.horizontal(|ui| {
                ui.label(format!("Remove clip mark #{id}?"));
                if ui.button("Remove").clicked() {
                    s.confirm = None;
                    let args = json!({"project": project, "id": id});
                    b.send("marker_remove", args, "marker");
                }
                if ui.button("Cancel").clicked() {
                    s.confirm = None;
                }
            });
        }
    }
}

fn agent(s: &State, ui: &mut Ui) {
    ui.label(RichText::new("From your agent").text_style(theme::section()));
    let list = s.view["suggestions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let last = list
        .last()
        .and_then(|x| secs(&x["at"]))
        .unwrap_or(s.started());
    if now() - last >= QUIET {
        ui.label(
            RichText::new("Your agent hasn't said anything for 10 min. Is /loop running?")
                .color(theme::DIM),
        );
    } else if list.is_empty() {
        ui.label(RichText::new("Nothing yet.").color(theme::DIM));
    }
    for x in list.iter().rev() {
        Frame::new()
            .fill(theme::RAISED)
            .corner_radius(8)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(x["text"].as_str().unwrap_or_default());
            });
    }
}

/// Until M7-5a shows the clips on their way.
fn ended(s: &mut State, ui: &mut Ui) {
    ui.heading("The stream has ended");
    ui.label(
        RichText::new("Its clips are being cut. Activity shows how far along they are.")
            .color(theme::DIM),
    );
    if ui.button("Plan the next stream").clicked() {
        *s = State::default();
    }
}

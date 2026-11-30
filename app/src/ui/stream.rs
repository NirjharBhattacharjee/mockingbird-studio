//! Stream, the home page: its plan and live states (M7-4a), what happens
//! after the stream (M7-5a), and the LIVE pill the sidebar shows on every
//! page. Review itself is on the Clips page.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{
    Button, ComboBox, Context, Frame, Label, Layout, RichText, ScrollArea, TextEdit, Ui, vec2,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use super::Page;
use super::backend::{self, Backend, page};
use super::keys;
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
    /// Streams not started yet, newest first, still to be looked at.
    candidates: Vec<Value>,
    /// A `found` look is in flight. [`Self::reset`] clears it, so a late
    /// reply doesn't fill the next stream's plan.
    finding: bool,
    /// The live file names a folder with no project in it: the folder, and
    /// core's words for it.
    pub stale: Option<(String, String)>,
    /// The live file names no project: core's words for it.
    nameless: Option<String>,
    /// A `plan_set` is on its way. The next waits for it.
    saving: bool,
    /// The plan changed while a save was on its way: save again after.
    resave: bool,
    /// Go live waits for the save on its way.
    start_after: bool,
    /// The arguments of the save on its way.
    sent: Value,
    /// The ended stream's last `status`, for the stages after it.
    status: Value,
    /// When `status` was last asked for, and whether it's on its way.
    asked: Option<Instant>,
    asking: bool,
    /// The pass the ended stream was last drawn on.
    seen: Option<u64>,
}

#[derive(Default)]
struct Item {
    id: Option<u64>,
    title: String,
    minutes: String,
}

/// Core's refusal to go live while an upload or a render runs, in plain
/// words. Anything else as core said it.
fn plain(e: &str) -> String {
    if !e.contains("before going live") {
        e.to_string()
    } else if e.contains("the youtube job") {
        "An upload is running. Wait for it, or cancel it on Activity, then go live.".into()
    } else if e.contains("the render job") {
        "A render is running. Wait for it, or cancel it on Activity, then go live.".into()
    } else {
        e.to_string()
    }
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

    /// Whether the clip keys go on: Ok while the stream found is live,
    /// `Err(None)` when no stream is live, and why not when the live file
    /// names a folder with no project, or no project at all.
    pub fn keys(&self) -> Result<(), Option<String>> {
        if let Some((_, why)) = &self.stale {
            return Err(Some(why.clone()));
        }
        if let Some(why) = &self.nameless {
            return Err(Some(why.clone()));
        }
        if self.live() { Ok(()) } else { Err(None) }
    }

    fn started(&self) -> i64 {
        secs(&self.view["live"]["started"]).unwrap_or_else(now)
    }

    /// Shows `v`, a stream's view. A new stream brings its plan in.
    fn show(&mut self, mut v: Value) {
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
            self.status = Value::Null;
        } else if v.get("obs").is_none()
            && let Some(obs) = self.view.get("obs")
        {
            v["obs"] = obs.clone();
        }
        // A label typed here goes once core has it, or its mark is gone.
        let markers = v["markers"].as_array().cloned().unwrap_or_default();
        self.labels.retain(|id, typed| {
            markers
                .iter()
                .find(|m| m["id"] == *id)
                .is_some_and(|m| m["label"].as_str().unwrap_or_default() != typed.trim())
        });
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

    /// Saves the plan, one save at a time, so a late reply never lands on
    /// a plan that has moved since. `to` is "plan_start" for Go live.
    fn save(&mut self, b: &Backend, to: &'static str) {
        self.dirty = false;
        if !self.project().is_string() {
            return;
        }
        if self.saving {
            self.resave = true;
            self.start_after |= to == "plan_start";
            return;
        }
        self.saving = true;
        self.sent = self.plan_args();
        b.send("plan_set", self.sent.clone(), to);
    }

    /// Back to no stream shown, keeping the poll going.
    fn reset(&mut self) {
        *self = State {
            polled: self.polled,
            polling: self.polling,
            looked: true,
            stale: self.stale.take(),
            ..State::default()
        };
    }

    /// `stream_status` every 2 seconds whatever page shows, for the pill.
    /// It runs while the window is minimised too: the clip keys register
    /// and drop through it.
    fn poll(&mut self, ctx: &Context, b: &Backend) {
        if !self.polling && self.polled.is_none_or(|t| t.elapsed() >= POLL) {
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
        match to {
            "poll" => self.polling = false,
            "plan" | "plan_start" => self.saving = false,
            "status" => self.asking = false,
            _ => {}
        }
        let v = match result {
            Ok(v) => v,
            Err(e) => {
                match to {
                    "made" | "plan_start" | "start" => {
                        self.going_live = false;
                        self.start_after = false;
                        self.start_error = Some(format!("Can't go live: {}", plain(&e)));
                    }
                    "end" => self.end_refused(e),
                    _ => {}
                }
                if to == "plan" && self.resave {
                    self.resave = false;
                    let next = if self.start_after {
                        "plan_start"
                    } else {
                        "plan"
                    };
                    self.start_after = false;
                    self.save(b, next);
                }
                return;
            }
        };
        // A reply about another stream than the one shown is old news.
        let other = v["project"].is_string() && v["project"] != self.project();
        match to {
            "poll" => self.polled(v, b),
            "projects" => {
                // Streams whose clips aren't approved yet: not started, or
                // ended with their clips on the way.
                let open = |p: &&Value| {
                    let steps = p["steps"].as_array().cloned().unwrap_or_default();
                    let state = |id: &str| {
                        steps
                            .iter()
                            .find(|s| s["id"] == id)
                            .map(|s| s["state"].clone())
                    };
                    state("cuts").is_some()
                        && !matches!(state("clips"), Some(c) if c == "approved" || c == "done")
                };
                let list = v["projects"].as_array().cloned().unwrap_or_default();
                self.candidates = list.iter().filter(open).cloned().collect();
                self.next_candidate(b);
            }
            "found" if !self.finding => {}
            // Live meanwhile: the poll shows it. The next newest, then.
            "found" if v["live"]["state"] == "live" => self.next_candidate(b),
            "found" if self.view.is_null() => {
                self.finding = false;
                self.show(v);
            }
            "made" => {
                self.view = json!({"project": v["project"], "live": null, "plan": []});
                self.start(b);
            }
            "cleared" => {
                self.stale = None;
                self.reset();
            }
            _ if other => {}
            "plan" | "plan_start" => {
                // The ids go onto the items only if the plan hasn't changed
                // since this save was sent.
                if self.plan_args() == self.sent {
                    let plan = v["plan"].as_array().cloned().unwrap_or_default();
                    let typed = self.items.iter_mut().filter(|i| !i.title.trim().is_empty());
                    for (item, p) in typed.zip(&plan) {
                        item.id = p["id"].as_u64();
                    }
                }
                self.show(v);
                let start = to == "plan_start" || self.start_after;
                if self.resave {
                    self.resave = false;
                    self.start_after = false;
                    self.save(b, if start { "plan_start" } else { "plan" });
                } else if start {
                    self.start_after = false;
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
            "end" => {
                self.end_error = None;
                self.pick_recording = false;
                self.show(v);
            }
            "marker" | "view" | "tick" => self.show(v),
            "status" => self.status = v,
            _ => {}
        }
    }

    /// The poll's reply: the live stream, a stale live file, or neither.
    fn polled(&mut self, v: Value, b: &Backend) {
        self.stale = v["stale"]
            .as_str()
            .map(|d| (d.into(), v["error"].as_str().unwrap_or_default().into()));
        // Core's `held` says the live file's path, in words about jobs.
        self.nameless = v["held"]
            .as_str()
            .filter(|_| v["project"].is_null() && self.stale.is_none())
            .map(|held| {
                let file = held
                    .strip_prefix("jobs wait while ")
                    .and_then(|r| r.split_once(" exists"))
                    .map_or("the live file", |(f, _)| f);
                format!("the live file names no project. Remove {file}.")
            });
        if v["project"].is_string() {
            self.show(v);
        } else if let Some((dir, _)) = &self.stale {
            // The live stream's folder is gone: say so once, on the plan
            // page, rather than polling a project that isn't there.
            if self.live() || self.view["project"].as_str() == Some(dir) {
                self.reset();
            }
        } else if self.live() {
            b.quiet("stream_status", json!({"project": self.project()}), "view");
        } else if self.view.is_null() && !self.looked {
            self.looked = true;
            b.quiet("projects", json!({}), "projects");
        }
    }

    /// Looks at the newest stream not started yet that's left.
    fn next_candidate(&mut self, b: &Backend) {
        self.finding = !self.candidates.is_empty();
        if let Some(p) = self.candidates.pop() {
            b.quiet("stream_status", json!({"project": p["project"]}), "found");
        }
    }

    /// Go live: saves the plan, then starts the stream.
    fn start(&mut self, b: &Backend) {
        self.going_live = true;
        self.start_error = None;
        if self.items.iter().any(|i| !i.title.trim().is_empty()) {
            self.save(b, "plan_start");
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

/// The page, and the page a link on it asks for.
pub fn show(ui: &mut Ui) -> Option<Page> {
    let ctx = ui.ctx().clone();
    with(&ctx, |s, b| {
        ScrollArea::vertical()
            .show(ui, |ui| match s.view["live"]["state"].as_str() {
                Some("live") => {
                    live(s, b, ui);
                    None
                }
                Some(_) => ended(s, b, ui),
                None => {
                    plan(s, b, ui, &ctx);
                    None
                }
            })
            .inner
    })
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
    if let Some((dir, why)) = s.stale.clone() {
        ui.add(
            Label::new(
                RichText::new(format!("The live stream's folder is gone: {why}"))
                    .color(theme::WARN),
            )
            .wrap(),
        );
        if ui.button("End that stream").clicked() {
            b.send("stream_end", json!({"project": dir}), "cleared");
        }
    }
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
        s.save(b, "plan");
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
    // The stale folder is said above already.
    if let Some(why) = keys::with(ctx, |k| k.off.clone()).filter(|_| s.stale.is_none()) {
        let text = RichText::new(format!("Clip keys off: {why}")).color(theme::WARN);
        ui.add(Label::new(text).wrap());
    }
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
                let base = format!("{folder}/{date} {}", title.replace('/', "-"));
                // A second stream that day with the same title gets " 2".
                let dir = (1..)
                    .map(|n| match n {
                        1 => base.clone(),
                        n => format!("{base} {n}"),
                    })
                    .find(|d| !std::path::Path::new(d).exists())
                    .unwrap();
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
    let (on, off, failed) = keys::with(ui.ctx(), |k| {
        (k.on.clone(), k.off.clone(), k.failed.clone())
    });
    let line = match (on.is_empty(), off) {
        (false, _) => {
            let chips: Vec<String> = on.iter().map(|(_, t)| settings::chip(t)).collect();
            RichText::new(format!("Clip keys on: {}", chips.join(" "))).color(theme::DIM)
        }
        (true, Some(why)) => RichText::new(format!("Clip keys off: {why}")).color(theme::WARN),
        (true, None) => RichText::new("Clip keys off").color(theme::DIM),
    };
    ui.add(Label::new(line).wrap());
    if let Some(e) = failed {
        ui.add(Label::new(RichText::new(e).color(theme::WARN)).wrap());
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
            Some(d) => Some((d - since).max(0)),
            None if current => Some((now() - since).max(0)),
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

/// What the page tells the user to say to their agent once the clips are
/// cut. The app never calls an LLM.
pub const SENTENCE: &str = "Edit my stream clips";

/// How far one stage after the stream has got.
#[derive(Clone, Copy)]
enum Mark {
    Done,
    Doing,
    Failed,
    Waiting,
}

fn mark(ui: &mut Ui, m: Mark, text: &str) {
    let (glyph, colour) = match m {
        Mark::Done => ("✓", theme::READY),
        Mark::Doing => ("●", theme::ACCENT),
        Mark::Failed => ("×", theme::LIVE),
        Mark::Waiting => ("○", theme::DIM),
    };
    ui.label(RichText::new(glyph).color(colour));
    let text = RichText::new(text);
    ui.label(match m {
        Mark::Waiting => text.color(theme::DIM),
        _ => text,
    });
}

/// A stage that a job runs: `words` says it waiting, running and done. A
/// failed job shows the end of its log, which core puts in its error.
fn job_row(ui: &mut Ui, job: &Value, words: [&str; 3], go: &mut Option<Page>) {
    let state = job["state"].as_str().unwrap_or_default();
    let (m, text) = match state {
        "queued" | "running" => (Mark::Doing, words[1].to_string()),
        "done" => (Mark::Done, words[2].to_string()),
        "failed" => (Mark::Failed, format!("{} failed", words[0])),
        "cancelled" => (Mark::Failed, format!("{} was cancelled", words[0])),
        _ => (Mark::Waiting, words[0].to_string()),
    };
    ui.horizontal(|ui| {
        mark(ui, m, &text);
        if !matches!(m, Mark::Waiting | Mark::Done) && ui.link("Activity ›").clicked() {
            *go = Some(Page::Activity);
        }
    });
    if let Some(e) = job["error"].as_str().filter(|_| state == "failed") {
        ui.indent(("failed", words[0]), |ui| {
            ui.add(Label::new(RichText::new(e).color(theme::WARN)).wrap());
        });
    }
}

/// After the stream: one row per stage, from the stream's `status`.
fn ended(s: &mut State, b: &Backend, ui: &mut Ui) -> Option<Page> {
    let ctx = ui.ctx().clone();
    let opened = backend::opened(&mut s.seen, &ctx);
    let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
    if !s.asking && !minimised && (opened || s.asked.is_none_or(|t| t.elapsed() >= POLL)) {
        s.asked = Some(Instant::now());
        s.asking = true;
        b.load("status", json!({"project": s.project()}), "status", opened);
    }
    let st = &s.status;
    let step = |id: &str| {
        st["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| x["id"] == id)
            .cloned()
            .unwrap_or_default()
    };
    let past = |id: &str| {
        matches!(
            step(id)["state"].as_str(),
            Some("review" | "approved" | "done")
        )
    };
    // The newest job of a kind: `jobs` lists them oldest first.
    let job = |kind: &str| {
        st["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .rfind(|j| j["kind"] == kind)
            .cloned()
            .unwrap_or_default()
    };
    let mut go = None;
    ui.horizontal(|ui| {
        ui.heading(match step("clips")["state"].as_str() {
            Some("review") => "Your clips are ready",
            _ => "Your clips are on their way",
        });
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            let at = s.view["live"]["ended"]
                .as_str()
                .and_then(|t| t.parse::<Timestamp>().ok())
                .map(|t| {
                    TimeZone::system()
                        .to_datetime(t)
                        .strftime("%H:%M")
                        .to_string()
                });
            let long = s.view["seconds"].as_i64().map(hms);
            let text = [at.map(|a| format!("ended {a}")), long]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            ui.label(RichText::new(text).color(theme::DIM));
        });
    });
    ui.add_space(8.0);
    if past("cuts") {
        let n = step("cuts")["output"].as_array().map_or(0, Vec::len);
        ui.horizontal(|ui| {
            mark(
                ui,
                Mark::Done,
                &format!("Cut {n} stretches from the recording"),
            )
        });
    } else {
        let words = [
            "Cut and transcribe",
            "Cutting and transcribing",
            "Cut and transcribed",
        ];
        job_row(ui, &job("prep"), words, &mut go);
    }
    let edit = "Your agent edits each clip";
    if past("edits") {
        ui.horizontal(|ui| mark(ui, Mark::Done, "Your agent edited the clips"));
    } else if !step("edits")["claim"].is_null() {
        ui.horizontal(|ui| mark(ui, Mark::Doing, "Your agent is editing"));
    } else if step("edits")["ready"] == true {
        ui.horizontal(|ui| mark(ui, Mark::Doing, edit));
        ui.indent("tell", |ui| {
            ui.label(RichText::new("Waiting for your agent.").color(theme::DIM));
            ui.horizontal(|ui| {
                ui.label(format!("Tell it: \"{SENTENCE}\""));
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(SENTENCE.into());
                }
            });
        });
    } else {
        ui.horizontal(|ui| mark(ui, Mark::Waiting, edit));
    }
    if !past("edits") {
        // An earlier round's render job isn't this round's.
        ui.horizontal(|ui| mark(ui, Mark::Waiting, "Render"));
    } else if past("clips") {
        ui.horizontal(|ui| mark(ui, Mark::Done, "Rendered"));
    } else {
        let render = job("render");
        let doing = match render["tool"].as_str() {
            Some("local") => "Rendering on this Mac",
            _ => "Rendering on your render backend",
        };
        job_row(ui, &render, ["Render", doing, "Rendered"], &mut go);
    }
    match step("clips")["state"].as_str() {
        Some("review") => {
            ui.horizontal(|ui| {
                mark(ui, Mark::Doing, "Ready for you");
                if ui.button("Review the clips ›").clicked() {
                    if let Some(p) = s.view["project"].as_str() {
                        super::review::open(ui.ctx(), p);
                    }
                    go = Some(Page::Clips);
                }
            });
        }
        Some("approved" | "done") => {
            ui.horizontal(|ui| mark(ui, Mark::Done, "Approved"));
        }
        _ => {
            ui.horizontal(|ui| mark(ui, Mark::Waiting, "Ready for you"));
        }
    }
    ui.add_space(16.0);
    if ui.button("Plan the next stream").clicked() {
        s.reset();
    }
    go
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_found_reply_after_reset_is_dropped() {
        let b = Backend::new(Context::default(), |_, _| Ok(Value::Null));
        let mut s = State {
            candidates: vec![json!({"project": "/old"})],
            ..State::default()
        };
        s.next_candidate(&b);
        s.reset();
        let found = json!({"project": "/old", "live": null, "plan": [{"id": 1, "title": "old"}]});
        s.take("found", Ok(found), &b);
        assert!(s.view.is_null());
        assert!(s.items.is_empty());
    }
}

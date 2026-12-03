//! Stream, the home page, in steps: Plan, Set up, Live, After and Clips
//! (M8-3). This file holds the page's state, which step shows, the steps
//! line, and the LIVE pill the sidebar shows on every page. Each step is
//! drawn by its own file. Review itself is on the Clips page.

mod after;
pub mod live;
mod plan;
mod poll;
mod setup;

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{
    Button, ColorImage, Context, Frame, Label, RichText, ScrollArea, Sense, Stroke, TextureHandle,
    TextureOptions, TopBottomPanel, Ui, vec2,
};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::Page;
use super::backend::{self, Backend, page};
use super::theme;

pub use after::SENTENCE;

const POLL: Duration = Duration::from_secs(2);

/// How long closing the window waits, at most: starting the encoder takes
/// up to 10 seconds, and stopping one that hangs about 10.
const QUIT: Duration = Duration::from_secs(20);

#[derive(Default)]
pub struct State {
    /// The stream shown, as `stream_status` (or the op that changed it)
    /// last said. `Null` until there is one.
    pub view: Value,
    /// Set up shows rather than Plan, while the stream hasn't started.
    setup: bool,
    /// The plan as typed. Saved with `plan_set`.
    items: Vec<plan::Item>,
    /// An item changed since the last save.
    dirty: bool,
    /// The polls planned, as typed, and Live's Start and End.
    polls: poll::Polls,
    title: String,
    /// Why Go live was refused, said by the button.
    start_error: Option<String>,
    /// Why End stream was refused, said by the button.
    end_error: Option<String>,
    /// Why starting a stopped encoder again mid-stream was refused.
    restart_error: Option<String>,
    /// A restart was asked for and hasn't answered yet.
    restarting: bool,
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
    /// Record only was pressed, not Go live.
    record_only: bool,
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
    /// The live page's tab.
    pub tab: live::Tab,
    /// Chat's messages taken so far, oldest first.
    pub chat: Vec<Value>,
    /// The last line of `chat.jsonl` taken, `chat`'s `after` next time.
    chat_last: u64,
    /// When `chat` was last asked, and whether it's on its way.
    chat_polled: Option<Instant>,
    chat_asking: bool,
    /// The message put up on the stream with Show.
    shown: Option<String>,
    /// `[chat] popups`: empty while `live_settings` is asked.
    popups: Option<String>,
    /// Rows Core Text drew, by message id: the width and colour drawn at
    /// and the picture (none when it couldn't draw).
    pictures: HashMap<String, live::Picture>,
    /// The encoder's preview pictures by path, with when each was written.
    frames: Frames,
}

/// The encoder's preview pictures by path, with when each was written.
type Frames = HashMap<String, (SystemTime, TextureHandle)>;

/// The encoder's picture at `path`, read again each time the file changes.
/// The encoder writes it whole, by rename, so a read never sees half.
fn picture(ctx: &Context, frames: &mut Frames, path: &str) -> Option<TextureHandle> {
    let at = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    if frames.get(path).is_none_or(|(t, _)| *t != at)
        && let Ok(img) = image::open(path)
    {
        let rgba = img.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let img = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        match frames.get_mut(path) {
            Some((t, tex)) => {
                *t = at;
                tex.set(img, TextureOptions::LINEAR);
            }
            None => {
                let tex = ctx.load_texture(path, img, TextureOptions::LINEAR);
                frames.insert(path.to_string(), (at, tex));
            }
        }
    }
    frames.get(path).map(|(_, t)| t.clone())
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

    /// Whether a preview's picture has been read.
    pub fn pictured(&self) -> bool {
        !self.frames.is_empty()
    }

    fn started(&self) -> i64 {
        secs(&self.view["live"]["started"]).unwrap_or_else(now)
    }

    /// Shows `v`, a stream's view. A new stream brings its plan in.
    fn show(&mut self, mut v: Value) {
        if v["project"] != self.view["project"] {
            self.items = plan::items(&v);
            self.polls = poll::Polls::of(&v);
            self.labels.clear();
            self.status = Value::Null;
            self.chat.clear();
            self.chat_last = 0;
            self.shown = None;
            self.pictures.clear();
        } else {
            // A tick's or a mark's reply doesn't say OBS's or the encoder's
            // state, or that the stream records only.
            // `section` isn't carried: without it Now is worked out from the
            // plan the reply has, which is newer.
            for k in ["obs", "encoder", "record_only"] {
                if v.get(k).is_none()
                    && let Some(x) = self.view.get(k)
                {
                    v[k] = x.clone();
                }
            }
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
        self.polls_seen();
    }

    /// Plan or Set up. The plan is saved on the way, as leaving its fields
    /// would.
    fn go_to(&mut self, setup: bool, b: &Backend) {
        if self.dirty {
            self.save(b, "plan");
        }
        self.setup = setup;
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
            "polls" => return self.polls_saved(result, b),
            "poll_op" => return self.poll_moved(result),
            _ => {}
        }
        match to {
            "poll" => self.polling = false,
            "plan" | "plan_start" => self.saving = false,
            "status" => self.asking = false,
            "chat" => self.chat_asking = false,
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
                    // Read it again, so a failed write doesn't stay shown.
                    "popups" => self.popups = None,
                    "restart" => {
                        self.restarting = false;
                        self.restart_error = Some(format!("Can't start it again: {}", plain(&e)))
                    }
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
                self.saved(&v);
                self.show(v);
                let start = to == "plan_start" || self.start_after;
                if self.resave {
                    self.resave = false;
                    self.start_after = false;
                    self.save(b, if start { "plan_start" } else { "plan" });
                } else if start {
                    self.start_after = false;
                    b.send("stream_start", self.start_args(), "start");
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
            "restart" => {
                self.restarting = false;
                self.restart_error = None;
                self.show(v);
            }
            "end" => {
                self.end_error = None;
                self.pick_recording = false;
                self.show(v);
            }
            "marker" | "view" | "tick" => self.show(v),
            "status" => self.status = v,
            "chat" => self.chatted(v),
            "shown" => self.shown = v["shown"].as_str().map(String::from),
            "popups" => self.popups = v["popups"].as_str().map(String::from),
            _ => {}
        }
    }

    /// `chat`'s reply: the oldest messages after the last line taken. A
    /// full page means more are waiting: ask again at once.
    fn chatted(&mut self, v: Value) {
        let last = self.chat_last;
        let newer = v["messages"].as_array().map_or(&[][..], Vec::as_slice);
        if newer.len() >= live::CHAT_PAGE {
            self.chat_polled = None;
        }
        self.chat.extend(
            newer
                .iter()
                .filter(|m| m["n"].as_u64().is_some_and(|n| n > last))
                .cloned(),
        );
        // ponytail: drops the oldest past 1000, which moves a list scrolled
        // to the top; page through chat.jsonl if streams get that long.
        let over = self.chat.len().saturating_sub(1000);
        if over > 0 {
            self.chat.drain(..over);
            let kept: std::collections::HashSet<&str> =
                self.chat.iter().filter_map(|m| m["id"].as_str()).collect();
            self.pictures.retain(|id, _| kept.contains(id.as_str()));
        }
        self.chat_last = v["last"].as_u64().unwrap_or(last).max(last);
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
    setup::left(state, ctx);
    f(state, backend)
}

/// The window closes: lets a start in flight settle, then stops Set up's
/// preview unless the stream is live.
pub fn quit(ctx: &Context) {
    let held = page::<State>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page { backend, state } = &mut *held;
    let end = Instant::now() + QUIT;
    while state.going_live {
        match backend.wait(end) {
            Some(r) => state.take(r.to, r.result, backend),
            None => return,
        }
    }
    setup::quit(state, ctx, end);
}

/// How long the live stream has run, for the LIVE pill; None when no
/// stream is live.
pub fn live_for(ctx: &Context) -> Option<i64> {
    with(ctx, |s, _| s.live().then(|| now() - s.started()))
}

/// What the plan card shows while a stream is live: the section under way
/// and the agent's latest suggestion. None when no stream is live, or every
/// section is ticked.
pub fn card(ctx: &Context) -> Option<Value> {
    with(ctx, |s, _| {
        let mut c = s.live().then(|| live::section(s)).flatten()?;
        c["suggestion"] = s.view["suggestions"]
            .as_array()
            .and_then(|l| l.last())
            .map_or(Value::Null, |x| x["text"].clone());
        Some(c)
    })
}

/// What the `next` key does: ticks the section under way, as the Next
/// button does, so the reply moves the card on at once. Nothing when no
/// section with an id is under way.
pub fn tick(ctx: &Context) {
    with(ctx, |s, b| {
        if let Some(sec) = s.live().then(|| live::section(s)).flatten()
            && sec["id"].is_number()
        {
            b.send(
                "plan_tick",
                json!({"project": s.project(), "id": sec["id"]}),
                "tick",
            );
        }
    });
}

/// What the `poll` key does: ends the open poll, or starts the current
/// section's planned one, or one planned for any time. Nothing when no
/// stream is live.
pub fn poll_key(ctx: &Context) {
    with(ctx, |s, b| {
        if s.live() {
            s.poll_press(b, true);
        }
    });
}

/// The page, and the page a link on it asks for.
pub fn show(ui: &mut Ui) -> Option<Page> {
    let ctx = ui.ctx().clone();
    with(&ctx, |s, b| {
        // The clip buttons, Now and End stream stay in view however long
        // the lists above get.
        if s.live() {
            TopBottomPanel::bottom("live controls")
                .frame(Frame::new())
                .show_inside(ui, |ui| live::controls(s, b, ui));
        }
        ScrollArea::vertical()
            .show(ui, |ui| {
                steps(s, b, ui);
                ui.add_space(8.0);
                match s.view["live"]["state"].as_str() {
                    Some("live") => live::show(s, b, ui),
                    Some(_) => after::show(s, b, ui),
                    None => {
                        stale(s, b, ui);
                        if s.setup {
                            setup::show(s, b, ui, &ctx);
                        } else {
                            plan::show(s, b, ui, &ctx);
                        }
                        None
                    }
                }
            })
            .inner
    })
}

/// The steps the stream goes through.
const STEPS: [&str; 5] = ["① Plan", "② Set up", "③ Live", "④ After", "⑤ Clips"];

/// The steps line: where the stream is. Plan and Set up can be clicked to
/// go back and forth until the stream starts.
fn steps(s: &mut State, b: &Backend, ui: &mut Ui) {
    let clips = s.status["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["id"] == "clips")
        .and_then(|x| x["state"].as_str())
        .is_some_and(|c| matches!(c, "review" | "approved" | "done"));
    let at = match s.view["live"]["state"].as_str() {
        None => usize::from(s.setup),
        Some("live") => 2,
        Some(_) if clips => 4,
        Some(_) => 3,
    };
    ui.horizontal(|ui| {
        for (i, name) in STEPS.iter().enumerate() {
            if i > 0 {
                // A drawn line: SF Pro has no box-drawing glyphs.
                let (r, _) = ui.allocate_exact_size(vec2(32.0, 12.0), Sense::hover());
                ui.painter()
                    .hline(r.x_range(), r.center().y, Stroke::new(1.0, theme::FAINT));
            }
            let colour = match i.cmp(&at) {
                std::cmp::Ordering::Less => theme::DIM,
                std::cmp::Ordering::Equal => theme::ACCENT_TEXT,
                std::cmp::Ordering::Greater => theme::FAINT,
            };
            let text = RichText::new(*name).color(colour);
            if at < 2 && i < 2 && i != at {
                if ui.add(Button::new(text).frame(false)).clicked() {
                    s.go_to(i == 1, b);
                }
            } else {
                ui.label(text);
            }
        }
    });
}

/// The live file names a stream whose folder is gone: said above Plan and
/// Set up, with a way to end it.
fn stale(s: &State, b: &Backend, ui: &mut Ui) {
    if let Some((dir, why)) = &s.stale {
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

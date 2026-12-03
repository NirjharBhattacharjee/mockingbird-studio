//! ② Set up: what the stream needs before it goes live. With OBS as the
//! encoder that's OBS's state, the clip keys and the clips folder, then
//! Go live. With Studio as the encoder it's ENCODER.md's second screen: a
//! preview per layout in use, the sources, the checks, the platform rows,
//! the upload against the line, where the recording goes, then Record only
//! and Go live. While it shows, the encoder runs in its preview state.

use std::time::{Duration, Instant};

use eframe::egui::{
    Button, Color32, ComboBox, Context, Image, Label, Layout, RichText, Sense, StrokeKind,
    TextEdit, TextureHandle, Ui, vec2,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use studio_core::platform::RECORDED;
use studio_core::sources::screen_name;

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
            b.send("stream_start", self.start_args(), "start");
        }
    }

    pub(super) fn start_args(&self) -> Value {
        let mut args = json!({"project": self.project()});
        if self.record_only {
            args["record_only"] = json!(true);
        }
        args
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
                go_live(s, b, &folder, false);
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
fn go_live(s: &mut State, b: &Backend, folder: &str, record_only: bool) {
    s.record_only = record_only;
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

/// How often the preview is asked to keep going: well inside the ten
/// minutes it runs unasked.
const RENEW: Duration = Duration::from_secs(60);

/// How often the encoder's status is read, for the meters.
const STATUS: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq)]
enum Call {
    Start,
    Stop,
}

/// Set up's own state with Studio as the encoder.
#[derive(Default)]
struct Studio {
    /// `go_live_check`'s last reply.
    check: Value,
    /// The encoder's status, as `preview` last said.
    encoder: Value,
    /// `sources`' last reply: what can be chosen, and what is.
    sources: Value,
    /// This page asked for the preview, and hasn't stopped it. A start
    /// that failed counts: its encoder may hang, or come up late.
    previewing: bool,
    /// The `preview` call in flight. One at a time: `on=no` before the
    /// encoder holds its lock does nothing, so it waits for `on=yes`.
    calling: Option<Call>,
    /// The encoder reads its sources and layouts when it starts, and one of
    /// them changed: stop it, then start it again.
    restart: bool,
    /// When `preview` was last asked to keep going.
    renewed: Option<Instant>,
    /// Why the preview stopped under the page, until it runs again.
    lost: Option<String>,
    /// When it was last started again after that.
    revived: Option<Instant>,
    /// The status on its way was asked with no `preview` call in flight
    /// since, so it's about the encoder this page has.
    settled: bool,
    /// `go_live_check`s and source choices on their way.
    checking: usize,
    choosing: usize,
    /// The layouts in use when the check last said: besides the recorded
    /// one, which is always drawn.
    layouts: Option<Vec<String>>,
    /// When the status was last asked for, and whether it's on its way.
    polled: Option<Instant>,
    polling: bool,
    /// Why the preview was refused, in plain words.
    refused: Option<String>,
    /// Why the last check errored. Asked again only when told to, or on a
    /// change: the check can have macOS ask about the Keychain.
    check_error: Option<String>,
    /// The platform rows' change count the check was asked at.
    asked: Option<u64>,
    /// The line's speed as typed, while it's being changed.
    line: Option<String>,
    /// Why the line's speed as typed was refused.
    line_note: Option<String>,
    /// A new stream's folder, for the folder and title it was worked out
    /// from: finding it looks at the disk.
    dir: Option<((String, String), String)>,
    seen: Option<u64>,
}

impl Studio {
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        match to {
            "status" => self.polling = false,
            "preview" | "off" => self.calling = None,
            "check" => self.checking -= 1,
            "chose" => self.choosing -= 1,
            _ => {}
        }
        match (to, result) {
            ("check", Err(e)) => self.check_error = Some(e),
            ("check", Ok(v)) => {
                self.check_error = None;
                let used: Vec<String> = v["layouts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l.as_str())
                    .filter(|l| *l != RECORDED)
                    .map(String::from)
                    .collect();
                let same = self.layouts.as_ref().is_none_or(|old| {
                    old.len() == used.len() && old.iter().all(|l| used.contains(l))
                });
                self.restart |= !same;
                self.layouts = Some(used);
                self.check = v;
            }
            ("status", Ok(v)) => {
                self.encoder = v;
                if self.settled && self.previewing && self.calling.is_none() {
                    self.died();
                }
            }
            ("preview", Ok(v)) => {
                self.refused = None;
                self.lost = None;
                self.encoder = v;
            }
            ("preview", Err(e)) => self.refused = Some(refused(&e)),
            // Started again at once if the page still shows.
            ("off", _) => {
                self.previewing = false;
                self.restart = false;
                self.renewed = None;
            }
            ("chose", Ok(v)) => {
                self.sources = v;
                self.asked = None;
                self.restart = true;
            }
            ("sources", Ok(v)) => self.sources = v,
            ("asked", Ok(v)) => {
                self.asked = None;
                let had = &self.check["permissions"];
                self.restart |= ["camera", "mic"]
                    .iter()
                    .any(|k| v[k] == "allowed" && had[k] != "allowed");
            }
            ("asked", _) => self.asked = None,
            // The check is asked again with the line it read back.
            ("line", Ok(_)) => {
                self.line = None;
                self.asked = None;
            }
            _ => {}
        }
    }

    /// The preview stopped with nobody asking: started again at once, the
    /// second time within a minute only when told to.
    fn died(&mut self) {
        let state = &self.encoder["state"];
        if self.refused.is_some() || state != "failed" && state != "stopped" {
            return;
        }
        let why = self.encoder["error"].as_str().unwrap_or("it stopped");
        if self.revived.is_some_and(|t| t.elapsed() < RENEW) {
            self.refused = Some(format!("No preview: {why}"));
        } else {
            self.lost = Some(format!("The preview stopped: {why}. Starting it again."));
            self.revived = Some(Instant::now());
            // Stopped first: an encoder that only stopped answering still
            // holds the lock.
            self.restart = true;
        }
    }

    /// Makes the preview's next call, if one is due and none is in flight.
    /// While a stream is on its way nothing is: the encoder is its, or
    /// this page's again if the start is refused.
    fn drive(&mut self, sb: &Backend, s: &State, showing: bool) {
        if s.live() {
            self.previewing = false;
        }
        self.restart &= self.previewing;
        if s.going_live || s.live() || self.calling.is_some() {
            return;
        }
        let (on, to) = if self.previewing && (self.restart || !showing) {
            self.calling = Some(Call::Stop);
            ("no", "off")
        } else if showing
            && self.refused.is_none()
            && self.renewed.is_none_or(|t| t.elapsed() >= RENEW)
        {
            self.renewed = Some(Instant::now());
            self.previewing = true;
            self.calling = Some(Call::Start);
            ("yes", "preview")
        } else {
            return;
        };
        self.settled = false;
        sb.quiet("preview", json!({"on": on}), to);
    }
}

/// A preview refused because an upload or a render is running, in plain
/// words with the job; anything else as core said it.
fn refused(e: &str) -> String {
    let job = e
        .split_once("the ")
        .and_then(|(_, r)| r.split_once(" is running"))
        .map(|(j, _)| j);
    match job {
        Some(j) if j.starts_with("youtube job") => {
            format!("No preview while an upload runs ({j}). Wait for it, or cancel it on Activity.")
        }
        Some(j) if j.starts_with("render job") => {
            format!("No preview while a render runs ({j}). Wait for it, or cancel it on Activity.")
        }
        // Core's own start, "no preview now: " or "no preview while ".
        _ => match e.strip_prefix("no preview") {
            Some(why) => format!("No preview{why}"),
            None => format!("No preview: {e}"),
        },
    }
}

/// Takes the replies whatever page shows, and stops the preview once Set
/// up is left, unless the stream it set up is live (or on its way), which
/// took the preview over.
pub(super) fn left(s: &State, ctx: &Context) {
    let held = page::<Studio>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page {
        backend: sb,
        state: st,
    } = &mut *held;
    for r in sb.replies() {
        st.take(r.to, r.result);
    }
    if st.seen.is_none_or(|p| p + 1 < ctx.cumulative_pass_nr()) {
        st.drive(sb, s, false);
    }
}

/// The window closes: the preview stops, unless its stream is live. Waits
/// for the calls it takes, until `end`.
pub(super) fn quit(s: &State, ctx: &Context, end: Instant) {
    let held = page::<Studio>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page {
        backend: sb,
        state: st,
    } = &mut *held;
    loop {
        st.drive(sb, s, false);
        if st.calling.is_none() {
            return;
        }
        match sb.wait(end) {
            Some(r) => st.take(r.to, r.result),
            None => return,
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

/// A preview of one layout, sized to its shape, with the encoder's
/// picture of it when there is one, labelled with what it is and the
/// platforms it feeds.
fn preview(
    ui: &mut Ui,
    layout: &Value,
    feeds: &[String],
    height: f32,
    picture: Option<TextureHandle>,
) {
    let name = layout["name"].as_str().unwrap_or_default();
    let (w, h) = (
        layout["width"].as_f64().unwrap_or(16.0),
        layout["height"].as_f64().unwrap_or(9.0),
    );
    let size = vec2(height * (w / h) as f32, height);
    ui.vertical(|ui| {
        ui.set_max_width(size.x.max(120.0));
        match picture {
            Some(t) => {
                ui.add(Image::new(&t).fit_to_exact_size(size).corner_radius(6));
            }
            None => {
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect(
                    r,
                    6,
                    Color32::BLACK,
                    (1.0, theme::BORDER),
                    StrokeKind::Inside,
                );
            }
        }
        ui.label(format!("{} {w}×{h}", platforms::title(name)));
        let to = match feeds {
            [] => "Recorded only".to_string(),
            f => format!("→ {}", f.join(", ")),
        };
        ui.add(Label::new(RichText::new(to).color(theme::DIM)).wrap());
    });
}

/// A menu of `choices` (value, words), calling `sources` with `key` set
/// to the one picked. Answers whether one was.
fn menu(
    ui: &mut Ui,
    sb: &Backend,
    word: &str,
    key: &str,
    chosen: &str,
    choices: &[(String, String)],
) -> bool {
    let mut picked = false;
    let shown = match choices.iter().find(|(v, _)| v == chosen) {
        Some((_, w)) => w.clone(),
        None if chosen.is_empty() => "None".into(),
        None if key == "screen" => format!("{} (not connected)", screen_name(chosen)),
        None => format!("{chosen} (not connected)"),
    };
    ui.horizontal(|ui| {
        let l = ui.label(word);
        ComboBox::from_id_salt(key)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (v, w) in choices {
                    if ui.selectable_label(v == chosen, w).clicked() && v != chosen {
                        let mut args = json!({});
                        args[key] = json!(v);
                        sb.send("sources", args, "chose");
                        picked = true;
                    }
                }
            })
            .response
            .labelled_by(l.id);
    });
    picked
}

fn studio(s: &mut State, b: &Backend, ui: &mut Ui, ctx: &Context, folder: &str) {
    let changes = platforms::with(ctx, |p, _| p.changes);
    let held = page::<Studio>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page {
        backend: sb,
        state: st,
    } = &mut *held;
    if backend::opened(&mut st.seen, ctx) {
        st.asked = None;
        st.dir = None;
        st.refused = None;
        st.renewed = None;
        st.lost = None;
        st.revived = None;
        st.layouts = None;
        sb.quiet("sources", json!({}), "sources");
    }
    // Started on showing, then kept going, so it isn't stopped under the
    // page. A refusal waits for Try again.
    st.drive(sb, s, true);
    if !st.polling && st.polled.is_none_or(|t| t.elapsed() >= STATUS) {
        st.polled = Some(Instant::now());
        st.polling = true;
        st.settled = st.calling.is_none();
        sb.quiet("preview", json!({}), "status");
    }
    // The pictures change five times a second.
    ctx.request_repaint_after(Duration::from_millis(200));
    // One check at a time: two could answer out of order, and the older
    // list of layouts would be the one kept.
    if st.checking == 0 && st.asked != Some(changes) {
        st.asked = Some(changes);
        let mut args = json!({});
        if s.view["project"].is_string() {
            args["project"] = s.project();
        }
        st.checking += 1;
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
    // The recorded one from the start, even with no platform on, so its
    // picture moves nothing when it comes, and the layouts in use.
    let drawn: Vec<(&str, Option<Value>)> = std::iter::once(RECORDED)
        .chain(
            check["layouts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n.as_str())
                .filter(|n| *n != RECORDED),
        )
        .map(|n| (n, platforms::with(ctx, |p, _| p.layout(n).cloned())))
        .collect();
    // Until each one's size is known, its preview would move what's beside
    // it under a click.
    let sized = !check.is_null() && drawn.iter().all(|(_, l)| l.is_some());
    ui.heading("Set up");
    ui.horizontal_top(|ui| {
        if let Some(why) = st.refused.clone() {
            // Where the previews would be.
            ui.vertical(|ui| {
                ui.set_max_width(400.0);
                ui.add(Label::new(RichText::new(why).color(theme::WARN)).wrap());
                if ui.button("Try again").clicked() {
                    st.refused = None;
                    st.renewed = None;
                    st.revived = None;
                    // Stopped first: what was refused may be one that hangs.
                    st.restart = true;
                }
            });
        } else if let Some(why) = &st.lost {
            ui.vertical(|ui| {
                ui.set_max_width(400.0);
                ui.add(Label::new(RichText::new(why).color(theme::WARN)).wrap());
            });
        } else {
            let running = matches!(
                st.encoder["state"].as_str(),
                Some("preview" | "live" | "starting")
            );
            for (name, layout) in drawn {
                let layout =
                    layout.unwrap_or_else(|| json!({"name": name, "width": 1920, "height": 1080}));
                let picture = st.encoder["layouts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|l| running && l["name"] == name)
                    .and_then(|l| l["preview"].as_str())
                    .and_then(|p| super::picture(ctx, &mut s.frames, p));
                preview(ui, &layout, &feeds(name), 220.0, picture);
            }
        }
        ui.vertical(|ui| {
            ui.label(RichText::new("Sources").text_style(theme::section()));
            let src = &st.encoder["sources"];
            let list = |k: &str| -> Vec<String> {
                st.sources[k]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            };
            let chosen = |k: &str| {
                st.sources["chosen"][k]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            };
            let mut screens: Vec<(String, String)> = st.sources["displays"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| {
                    (
                        d["id"].as_str().unwrap_or_default().into(),
                        d["name"].as_str().unwrap_or_default().into(),
                    )
                })
                .collect();
            screens.extend(
                list("apps")
                    .into_iter()
                    .map(|a| (format!("window:{a}"), format!("{a}'s window"))),
            );
            let none = || vec![(String::new(), "None".to_string())];
            let named = |k: &str| {
                let mut v = none();
                v.extend(list(k).into_iter().map(|n| (n.clone(), n)));
                v
            };
            // A stream on its way has read them: nothing here changes it.
            ui.add_enabled_ui(!s.going_live, |ui| {
                if !st.sources.is_object() || !sized {
                    return;
                }
                for (word, key, choices) in [
                    ("Screen", "screen", &screens),
                    ("Camera", "camera", &named("cameras")),
                    ("Mic", "mic", &named("mics")),
                ] {
                    let picked = menu(ui, sb, word, key, &chosen(key), choices);
                    st.choosing += usize::from(picked);
                }
                let mut on = st.sources["chosen"]["system_sound"] == true;
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut on, "System sound").changed() {
                        let yes = if on { "yes" } else { "no" };
                        sb.send("sources", json!({"system_sound": yes}), "chose");
                        st.choosing += 1;
                    }
                    if let Some(l) = src["system_sound"]["level"].as_f64().filter(|_| on) {
                        meter(ui, l);
                    }
                });
            });
            // What the encoder has: a source it can't get, and the levels.
            for (k, word) in [("screen", "Screen"), ("camera", "Camera"), ("mic", "Mic")] {
                let Some(name) = src[k]["name"].as_str() else {
                    continue;
                };
                let level = src[k]["level"].as_f64();
                if src[k]["ok"] == true && level.is_none() {
                    continue;
                }
                ui.horizontal(|ui| {
                    let colour = if src[k]["ok"] == true {
                        theme::TEXT
                    } else {
                        theme::WARN
                    };
                    ui.label(RichText::new(format!("{word}: {name}")).color(colour));
                    if let Some(l) = level {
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
                let text = RichText::new(format!("✕ {}", p.as_str().unwrap_or_default()))
                    .color(theme::LIVE);
                ui.add(Label::new(text).wrap());
            }
            // The encoder's own, such as a [[layout]] it couldn't draw.
            let own = st.encoder["warning"].as_str().map(|w| json!(w));
            for w in check["warnings"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(own.as_ref())
            {
                let text = RichText::new(format!("! {}", w.as_str().unwrap_or_default()))
                    .color(theme::WARN);
                ui.add(Label::new(text).wrap());
            }
            // Nothing else has macOS ask: Studio asks only when told to.
            for (k, word) in [("camera", "camera"), ("mic", "microphone")] {
                if sized
                    && check["permissions"][k] == "not_asked"
                    && ui.button(format!("Ask for the {word}")).clicked()
                {
                    sb.send("permission_ask", json!({"what": k}), "asked");
                }
            }
        });
    });
    ui.add_space(16.0);
    settings::group(ui, "Platforms", |ui| {
        ui.add_enabled_ui(!s.going_live, platforms::show);
    });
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
    // A stream started while the preview stops would lose its encoder, and
    // one started before it stops would keep the old sources. So would one
    // started before a choice or a change of layout is in and checked.
    let settled = !st.restart
        && st.calling != Some(Call::Stop)
        && st.choosing == 0
        && st.checking == 0
        && st.check_error.is_none()
        && platforms::with(ctx, |p, _| p.pending == 0 && st.asked == Some(p.changes));
    let ready = !s.going_live && settled && !problems && (!new || !folder.is_empty());
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            // One with no key is sent nothing.
            let word = match on.iter().filter(|p| p["key"] == true).count() {
                0 => "● Go live".to_string(),
                n => format!("● Go live on {}", platforms_n(n)),
            };
            let go = Button::new(RichText::new(word).color(theme::TEXT))
                .fill(theme::ACCENT)
                .min_size(theme::GO);
            if ui.add_enabled(ready, go).clicked() {
                go_live(s, b, folder, false);
            }
            if ui
                .add_enabled(ready, Button::new("Record only").min_size(theme::GO))
                .clicked()
            {
                go_live(s, b, folder, true);
            }
            let why =
                (problems && !check.is_null()).then_some("Fix what's marked ✕ above to go live.");
            let unchecked = st.check_error.as_ref().map(|e| format!("Can't check: {e}"));
            let unlisted = platforms::with(ctx, |p, _| p.error().map(String::from))
                .map(|e| format!("Can't list the platforms and layouts: {e}"));
            if (unchecked.is_some() || unlisted.is_some()) && ui.button("Check again").clicked() {
                st.asked = None;
                platforms::with(ctx, |p, b| p.load(b));
            }
            let lines = [
                s.start_error.as_deref(),
                unchecked.as_deref(),
                unlisted.as_deref(),
                why,
            ];
            for line in lines.into_iter().flatten() {
                ui.add(Label::new(line).wrap());
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_no_preview_once() {
        for (e, said) in [
            (
                "no preview now: the disk is full",
                "No preview now: the disk is full",
            ),
            (
                "no preview while a stream is live: wait",
                "No preview while a stream is live: wait",
            ),
            (
                "the encoder didn't start",
                "No preview: the encoder didn't start",
            ),
        ] {
            assert_eq!(refused(e), said);
        }
    }
}

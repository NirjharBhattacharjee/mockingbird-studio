//! ③ Live (M8-6): the health line, the preview and meters with Studio's
//! encoder, the tabs (Chat, Plan, Marks, Agent), the clip buttons, Now and
//! Next, and End stream. With OBS: OBS's line, the same tabs, no preview,
//! outputs or chat. Chat (M12-4) is asked every 2 seconds while its tab
//! shows; rows with Bangla are drawn by Core Text, which egui can't shape.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, Color32, ComboBox, Frame, Image, Label, Layout, RichText, ScrollArea, Sense,
    TextEdit, TextStyle, TextureHandle, Ui, WidgetInfo, WidgetType, vec2,
};
use serde_json::{Value, json};

use super::super::Page;
use super::super::backend::Backend;
use super::super::card;
use super::super::keys;
use super::super::platforms;
use super::super::settings;
use super::super::theme;
use super::{Frames, POLL, State, hms, now, secs};
use crate::media::text;

/// How long the agent can be quiet before the page asks about `/loop`.
const QUIET: i64 = 10 * 60;
const FLASH: Duration = Duration::from_millis(300);

impl State {
    pub(super) fn end_refused(&mut self, e: String) {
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

/// Which list shows beside the preview.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Tab {
    Chat,
    #[default]
    Plan,
    Marks,
    Agent,
}

pub(super) fn show(s: &mut State, b: &Backend, ui: &mut Ui) -> Option<Page> {
    let project = s.project();
    let obs = s.view["obs"].clone();
    // Studio's encoder: there with it, absent with OBS.
    let enc = s.view["encoder"].clone();
    let studio = enc.is_object();
    if !studio && s.tab == Tab::Chat {
        s.tab = Tab::Plan;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("● LIVE")
                .color(theme::LIVE)
                .text_style(theme::section()),
        );
        ui.label(RichText::new(hms(now() - s.started())).text_style(theme::timer()));
        ui.add_space(16.0);
        if studio {
            health(&enc, ui);
        } else if obs["error"].is_string() {
            ui.label(RichText::new("OBS ● not answering").color(theme::WARN));
        } else if obs.is_object() {
            let dot = |on: bool| if on { theme::LIVE } else { theme::DIM };
            ui.label(RichText::new("OBS recording").color(theme::DIM));
            ui.label(RichText::new("●").color(dot(obs["recording"] == true)));
            ui.label(RichText::new("streaming").color(theme::DIM));
            ui.label(RichText::new("●").color(dot(obs["streaming"] == true)));
        }
    });
    let not_recording =
        !studio && obs.is_object() && obs["error"].is_null() && obs["recording"] != true;
    // On a line of its own: OBS's errors can be long.
    // With Studio's encoder, OBS has nothing to say.
    let warning = (!studio)
        .then(|| {
            s.warning.clone().or_else(|| {
                let e = obs["error"]
                    .as_str()
                    .map(|e| format!("OBS doesn't answer: {e}"));
                e.or_else(|| obs["warning"].as_str().map(str::to_string))
                    .or_else(|| {
                        not_recording.then(|| {
                            "OBS isn't recording. Clip marks get the clock time only.".into()
                        })
                    })
            })
        })
        .flatten();
    if let Some(w) = warning {
        ui.add(Label::new(RichText::new(w).color(theme::WARN)).wrap());
    }
    if let Some(w) = s.view["record_only"].as_str() {
        let w = format!("{}.", platforms::title(w));
        ui.add(Label::new(RichText::new(w).color(theme::WARN)).wrap());
    }
    // The encoder stopped (died, or a restart that failed left it
    // stopped): the stream stays live, and it can start again into a
    // second file. One restart at a time.
    let down = enc["state"]
        .as_str()
        .is_some_and(|st| !matches!(st, "live" | "starting"));
    if studio && down && enc["closing"] == true {
        ui.label(RichText::new("The encoder is closing.").color(theme::DIM));
    } else if studio && down {
        let why = enc["error"].as_str().unwrap_or("it stopped");
        let line =
            format!("The encoder stopped: {why}. Nothing is recorded until it starts again.");
        ui.add(Label::new(RichText::new(line).color(theme::LIVE)).wrap());
        ui.horizontal(|ui| {
            let again = Button::new("Start the encoder again");
            if ui.add_enabled(!s.restarting, again).clicked() {
                s.restart_error = None;
                s.restarting = true;
                b.send("stream_start", json!({"project": project}), "restart");
            }
            if let Some(e) = &s.restart_error {
                ui.add(Label::new(RichText::new(e).color(theme::WARN)).wrap());
            }
        });
    }
    if let Some(w) = enc["warning"].as_str() {
        ui.add(Label::new(RichText::new(w).color(theme::WARN)).wrap());
    }
    for o in enc["outputs"].as_array().into_iter().flatten() {
        if let Some((text, colour)) = output_error(o).filter(|_| o["state"] != "stopped") {
            ui.add(Label::new(RichText::new(text).color(colour)).wrap());
        }
        // A key pasted here has it try again.
        if o["state"] == "failed"
            && let Some(name) = o["platform"].as_str()
        {
            ui.horizontal(|ui| platforms::key(ui, name));
        }
    }
    let (on, off, failed) = keys::with(ui.ctx(), |k| {
        (k.on.clone(), k.off.clone(), k.failed.clone())
    });
    let line = match (on.is_empty(), off) {
        (false, _) => {
            let chips: Vec<String> = on
                .iter()
                .filter(|(m, _)| settings::MINUTES.contains(m))
                .map(|(_, t)| settings::chip(t))
                .collect();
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
    if studio
        && s.tab == Tab::Chat
        && !s.chat_asking
        && s.chat_polled.is_none_or(|t| t.elapsed() >= POLL)
    {
        s.chat_polled = Some(Instant::now());
        s.chat_asking = true;
        let args = json!({"project": project, "after": s.chat_last});
        b.quiet("chat", args, "chat");
    }
    if studio {
        ui.columns(2, |c| {
            previews(&enc, &mut s.frames, &mut c[0]);
            meters(&enc, &mut c[0]);
            poll(&enc, &mut c[0]);
            tabs(s, b, &enc, &mut c[1])
        })
    } else {
        tabs(s, b, &enc, ui)
    }
}

/// The clip buttons, Now and Next, and End stream: pinned under the page.
pub(super) fn controls(s: &mut State, b: &Backend, ui: &mut Ui) {
    let project = s.project();
    ui.add_space(8.0);
    ui.columns(3, |c| {
        for (ui, m) in c.iter_mut().zip([1u64, 3, 5]) {
            let lit = s
                .flash
                .is_some_and(|(f, at)| f == m && at.elapsed() < FLASH);
            let text = RichText::new(format!("Clip {m} min")).text_style(theme::section());
            let button = Button::new(text)
                .fill(if lit { theme::ACCENT } else { theme::RAISED })
                .min_size(vec2(ui.available_width(), theme::CLIP_HEIGHT));
            if ui.add(button).clicked() {
                s.flash = Some((m, Instant::now()));
                ui.ctx().request_repaint_after(FLASH);
                b.send("mark", json!({"minutes": m, "project": project}), "mark");
            }
        }
    });
    ui.add_space(8.0);
    now_next(s, b, ui);
    ui.add_space(8.0);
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
    ui.add_space(4.0);
}

/// A platform's name as people write it.
fn platform(name: &str) -> String {
    match name {
        "youtube" => "YouTube".into(),
        "tiktok" => "TikTok".into(),
        "x" => "X".into(),
        "instagram" => "Instagram".into(),
        "facebook" => "Facebook".into(),
        "twitch" => "Twitch".into(),
        _ => name.into(),
    }
}

/// `12 s`, `4 min`.
fn ago(s: i64) -> String {
    let s = s.max(0);
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min", s / 60)
    }
}

/// One output on the health line: its words and colour. Reconnecting is
/// amber and failed is red, each with how long it's been so.
fn output(o: &Value, at: i64) -> (String, Color32) {
    let name = platform(o["platform"].as_str().unwrap_or_default());
    let long = secs(&o["since"]).map_or(String::new(), |t| format!(", {}", ago(at - t)));
    match o["state"].as_str().unwrap_or_default() {
        "live" => {
            let mbps = o["kbps"].as_f64().unwrap_or(0.0) / 1000.0;
            (format!("{name} ● {mbps:.1} Mbps"), theme::READY)
        }
        "reconnecting" => (format!("{name} ● reconnecting{long}"), theme::WARN),
        "failed" => (format!("{name} ● failed{long}"), theme::LIVE),
        other => (format!("{name} ● {other}"), theme::DIM),
    }
}

/// An output's error in its colour, for under the health line and for
/// After. Core's words start with the platform's name in the files.
pub(super) fn output_error(o: &Value) -> Option<(String, Color32)> {
    let e = o["error"].as_str()?;
    let raw = o["platform"].as_str().unwrap_or_default();
    let e = e
        .strip_prefix(raw)
        .and_then(|e| e.strip_prefix(": "))
        .unwrap_or(e);
    let name = platform(raw);
    let colour = if o["state"] == "failed" {
        theme::LIVE
    } else {
        theme::WARN
    };
    Some((format!("{name}: {e}"), colour))
}

/// The rest of the health line with Studio's encoder: the recording, each
/// output, and the late frames.
fn health(enc: &Value, ui: &mut Ui) {
    let rec = &enc["recording"];
    let rec = rec.is_object() && rec["writing"] != false && rec["error"].is_null();
    ui.label(RichText::new("REC").color(theme::DIM));
    ui.label(RichText::new("●").color(if rec { theme::LIVE } else { theme::DIM }));
    let at = now();
    for o in enc["outputs"].as_array().into_iter().flatten() {
        let (text, colour) = output(o, at);
        ui.add_space(8.0);
        ui.label(RichText::new(text).color(colour));
    }
    let late = enc["layouts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l["late"].as_f64())
        .fold(0.0, f64::max);
    let colour = if late > 0.01 { theme::WARN } else { theme::DIM };
    ui.add_space(8.0);
    ui.label(RichText::new(format!("late {:.1}%", late * 100.0)).color(colour));
}

/// Each layout's picture, the first large and the rest small, saying which
/// platforms get it.
fn previews(enc: &Value, frames: &mut Frames, ui: &mut Ui) {
    let outputs = enc["outputs"].as_array().cloned().unwrap_or_default();
    let layouts = enc["layouts"].as_array().cloned().unwrap_or_default();
    let mut frame = |l: &Value, ui: &mut Ui, main: bool| {
        let name = l["name"].as_str().unwrap_or_default();
        let short = match name {
            "horizontal" => "Horizontal".to_string(),
            "vertical" => "Vertical".to_string(),
            n => n.to_string(),
        };
        let mut title = short.clone();
        let gets: Vec<String> = outputs
            .iter()
            .filter(|o| o["layout"] == name)
            .map(|o| platform(o["platform"].as_str().unwrap_or_default()))
            .collect();
        if !gets.is_empty() {
            let verb = if gets.len() > 1 { "get" } else { "gets" };
            title = format!("{title} · what {} {verb}", gets.join(" and "));
        }
        // Height over width, kept off zero so a frame has a width.
        let tall = (l["height"].as_f64().unwrap_or(9.0)
            / l["width"].as_f64().unwrap_or(16.0).max(1.0))
        .max(0.1) as f32;
        let size = if main {
            let h = (ui.available_width() * tall).min(260.0);
            vec2(h / tall, h)
        } else {
            vec2(120.0 / tall, 120.0)
        };
        let (r, hover) = ui.allocate_exact_size(size, Sense::hover());
        let shown = l["preview"]
            .as_str()
            .and_then(|p| super::picture(ui.ctx(), frames, p));
        // A small frame has room for the layout's name only.
        let text = RichText::new(if main { title.clone() } else { short }).color(theme::DIM);
        match shown {
            // Under the picture, so it hides nothing.
            Some(t) => {
                Image::new(&t).corner_radius(8).paint_at(ui, r);
                ui.label(text);
            }
            None => {
                ui.painter().rect_filled(r, 8, theme::RAISED);
                ui.put(r.shrink(4.0), Label::new(text));
            }
        }
        hover.on_hover_text(title);
    };
    let Some((first, rest)) = layouts.split_first() else {
        return;
    };
    // The pictures change five times a second.
    ui.ctx().request_repaint_after(Duration::from_millis(200));
    frame(first, ui, true);
    ui.horizontal(|ui| {
        for l in rest {
            ui.vertical(|ui| frame(l, ui, false));
        }
    });
}

/// A level from 0 to 1, as a bar.
fn meter(ui: &mut Ui, name: &str, level: f64) {
    ui.label(RichText::new(name).color(theme::DIM));
    let (r, _) = ui.allocate_exact_size(vec2(80.0, 8.0), Sense::hover());
    ui.painter().rect_filled(r, 2, theme::RAISED);
    let mut lit = r;
    lit.set_width(r.width() * level.clamp(0.0, 1.0) as f32);
    ui.painter().rect_filled(lit, 2, theme::READY);
}

fn meters(enc: &Value, ui: &mut Ui) {
    let src = &enc["sources"];
    ui.horizontal(|ui| {
        if let Some(l) = src["mic"]["level"].as_f64() {
            meter(ui, "Mic", l);
        }
        if src["system_sound"]["on"] == true {
            meter(
                ui,
                "System",
                src["system_sound"]["level"].as_f64().unwrap_or(0.0),
            );
        }
    });
}

/// The open poll, with its count so far.
// ponytail: read-only; M13-3 adds End poll.
fn poll(enc: &Value, ui: &mut Ui) {
    let p = &enc["poll"];
    if !p.is_object() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Poll").text_style(theme::section()));
        ui.label(p["question"].as_str().unwrap_or_default());
        if let Some(end) = secs(&p["ends"]) {
            let left = (end - now()).max(0);
            ui.label(
                RichText::new(format!("{}:{:02} left", left / 60, left % 60)).color(theme::DIM),
            );
        }
    });
    let votes: Vec<u64> = p["votes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| v.as_u64().unwrap_or(0))
        .collect();
    let most = votes.iter().copied().max().unwrap_or(0).max(1);
    for (i, o) in p["options"].as_array().into_iter().flatten().enumerate() {
        let n = votes.get(i).copied().unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label(format!("{} {}", i + 1, o.as_str().unwrap_or_default()));
            let (r, _) = ui.allocate_exact_size(vec2(120.0, 8.0), Sense::hover());
            let mut lit = r;
            lit.set_width(r.width() * n as f32 / most as f32);
            ui.painter().rect_filled(lit, 2, theme::ACCENT);
            ui.label(n.to_string());
        });
    }
}

/// The tabs and the list under the one chosen.
fn tabs(s: &mut State, b: &Backend, enc: &Value, ui: &mut Ui) -> Option<Page> {
    let marked = s.view["markers"].as_array().map_or(0, Vec::len);
    let said = s.view["suggestions"].as_array().map_or(0, Vec::len);
    let mut list = vec![
        (Tab::Plan, "Plan".to_string()),
        (Tab::Marks, format!("Marks {marked}")),
        (Tab::Agent, format!("Agent {said}")),
    ];
    if enc.is_object() {
        let chat = enc["chat"]["count"].as_u64().unwrap_or(0);
        list.insert(0, (Tab::Chat, format!("Chat {chat}")));
    }
    ui.horizontal(|ui| {
        for (tab, text) in list {
            ui.selectable_value(&mut s.tab, tab, text);
        }
    });
    ui.separator();
    match s.tab {
        Tab::Chat => return chat(s, b, enc, ui),
        Tab::Plan => plan_ticks(s, b, ui),
        Tab::Marks => marks(s, b, ui),
        Tab::Agent => agent(s, ui),
    }
    None
}

/// The chat reader's state in plain words, its colour, and whether a new
/// sign-in in Settings is the way out.
fn chat_line(c: &Value) -> (String, Color32, bool) {
    let e = c["error"].as_str().unwrap_or_default();
    let why = |lead: &str| match e {
        "" => format!("{lead}."),
        e => format!("{lead}: {e}"),
    };
    match c["state"].as_str().unwrap_or_default() {
        // No chat in the encoder's status yet.
        "" if e.is_empty() => ("Chat isn't being read".into(), theme::DIM, false),
        _ if e.contains("quotaExceeded") => (
            "YouTube's chat allowance for today is used up. Chat comes back after midnight Pacific time."
                .into(),
            theme::WARN,
            false,
        ),
        _ if e.contains("Sign in again") => (
            "Sign in again to let Studio read your chat.".into(),
            theme::WARN,
            true,
        ),
        "reading" => ("Reading YouTube's chat".into(), theme::DIM, false),
        "waiting" => (
            "Waiting for YouTube to start the broadcast".into(),
            theme::DIM,
            false,
        ),
        "stopped" => (
            "Chat is read once the stream reaches YouTube".into(),
            theme::DIM,
            false,
        ),
        "off" => (why("Chat is off"), theme::DIM, false),
        _ => (why("Can't read chat"), theme::WARN, false),
    }
}

const POPUPS: [(&str, &str); 3] = [("all", "All"), ("picked", "Picked"), ("off", "Off")];

/// Viewers' messages, the newest at the bottom, each with Show. Strangers
/// wrote them: plain text, never a link.
fn chat(s: &mut State, b: &Backend, enc: &Value, ui: &mut Ui) -> Option<Page> {
    let mut go = None;
    let (line, colour, sign_in) = chat_line(&enc["chat"]);
    ui.horizontal_wrapped(|ui| {
        ui.add(Label::new(RichText::new(line).color(colour)).wrap());
        if sign_in && ui.link("Settings ›").clicked() {
            go = Some(Page::Settings);
        }
    });
    if s.popups.is_none() {
        s.popups = Some(String::new());
        b.quiet("live_settings", json!({}), "popups");
    }
    let popups = s.popups.clone().unwrap_or_default();
    ui.horizontal(|ui| {
        let l = ui.label(RichText::new("Pop-ups on the stream").color(theme::DIM));
        let name = POPUPS.iter().find(|p| p.0 == popups).map_or("…", |p| p.1);
        ComboBox::from_id_salt("chat popups")
            .selected_text(name)
            .show_ui(ui, |ui| {
                for (value, name) in POPUPS {
                    if ui.selectable_label(popups == value, name).clicked() {
                        s.popups = Some(value.into());
                        b.send("live_settings", json!({"popups": value}), "popups");
                    }
                }
            })
            .response
            .labelled_by(l.id);
    });
    if s.chat.is_empty() {
        ui.label(RichText::new("No chat yet.").color(theme::DIM));
    }
    let project = s.project();
    let (list, shown, pictures) = (&s.chat, &s.shown, &mut s.pictures);
    // Follows the newest unless scrolled up.
    ScrollArea::vertical()
        .id_salt("chat list")
        .max_height(360.0)
        .auto_shrink([false, true])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for m in list {
                let id = m["id"].as_str().unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        let (label, mut args) = if shown.as_deref() == Some(id) {
                            ("Hide", json!({}))
                        } else {
                            ("Show", json!({"id": id}))
                        };
                        args["project"] = project.clone();
                        if ui.small_button(label).clicked() {
                            b.send("chat_show", args, "shown");
                        }
                        let wrap = Layout::left_to_right(Align::Min).with_main_wrap(true);
                        ui.with_layout(wrap, |ui| {
                            let author = m["author"].as_str().unwrap_or_default();
                            ui.label(RichText::new(author).color(theme::DIM));
                            message(ui, pictures, id, m["text"].as_str().unwrap_or_default());
                        });
                    });
                });
            }
        });
    go
}

/// `chat`'s page size: a reply this long means more are waiting.
pub(super) const CHAT_PAGE: usize = 100;

/// A row Core Text drew: the width in pixels and colour it was drawn at,
/// and the picture, none when it couldn't draw.
pub(super) type Picture = (u32, Color32, Option<TextureHandle>);

/// A message's text: a label, or for Bangla a picture Core Text drew,
/// which screen readers read as the text.
fn message(ui: &mut Ui, pictures: &mut HashMap<String, Picture>, id: &str, text: &str) {
    if !text::needs_shaping(text) {
        ui.add(Label::new(text).wrap());
        return;
    }
    // Too narrow a space left on the line, and it goes on the next.
    let width = ui.available_width().max(200.0);
    let scale = ui.ctx().pixels_per_point();
    let px = (width * scale).round() as u32;
    let colour = ui.visuals().text_color();
    // Drawn again when the width in pixels or the text colour changes.
    let drawn = pictures
        .get(id)
        .filter(|(w, c, _)| *w == px && *c == colour);
    let picture = match drawn {
        Some((_, _, p)) => p.clone(),
        None => {
            let points = TextStyle::Body.resolve(ui.style()).size;
            let p = text::picture(text, points, width, scale, colour).map(|img| {
                ui.ctx()
                    .load_texture(format!("chat {id}"), img, Default::default())
            });
            pictures.insert(id.to_string(), (px, colour, p.clone()));
            p
        }
    };
    let Some(tex) = picture else {
        ui.add(Label::new(text).wrap());
        return;
    };
    let size = tex.size_vec2() / scale;
    let r = ui.add(Image::new((tex.id(), size)));
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, text));
}

/// The section under way: `stream_status`'s `section`, or worked out from
/// the plan when it doesn't say (OBS before M11-1).
pub(super) fn section(s: &State) -> Option<Value> {
    // Null: nothing is under way.
    if let Some(sec) = s.view.get("section") {
        return sec.is_object().then(|| sec.clone());
    }
    let plan = s.view["plan"].as_array()?;
    let mut since = s.started();
    for (i, item) in plan.iter().enumerate() {
        match secs(&item["done"]) {
            Some(d) => since = d,
            None => {
                return Some(json!({
                    "id": item["id"],
                    "title": item["title"],
                    "points": item["points"],
                    "spent": (now() - since).max(0),
                    "planned": item["minutes"].as_u64().map(|m| m * 60),
                    "next": plan.get(i + 1).map(|n| n["title"].clone()),
                }));
            }
        }
    }
    None
}

/// Now and Next, as the card shows them, and Next to tick the section.
fn now_next(s: &mut State, b: &Backend, ui: &mut Ui) {
    let Some(sec) = section(s) else { return };
    let spent = sec["spent"].as_i64().unwrap_or(0);
    let planned = sec["planned"].as_i64();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Now").color(theme::DIM));
        ui.label(
            RichText::new(sec["title"].as_str().unwrap_or_default()).text_style(theme::section()),
        );
        let (time, colour) = card::clock(spent, planned, theme::DIM);
        ui.label(RichText::new(time).color(colour));
    });
    for p in sec["points"].as_array().into_iter().flatten() {
        ui.label(format!("• {}", p.as_str().unwrap_or_default()));
    }
    ui.horizontal(|ui| {
        if let Some(next) = sec["next"].as_str() {
            ui.label(RichText::new("Next").color(theme::DIM));
            ui.label(next);
        }
        if sec["id"].is_number() && ui.button("Next").clicked() {
            let args = json!({"project": s.project(), "id": sec["id"]});
            b.send("plan_tick", args, "tick");
        }
    });
}

/// The plan, ticked with one click. Each ticked item shows the time it
/// took against its plan, and so does the one under way.
fn plan_ticks(s: &mut State, b: &Backend, ui: &mut Ui) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ago: i64) -> String {
        jiff::Timestamp::from_second(1_000_000 - ago)
            .unwrap()
            .to_string()
    }

    #[test]
    fn an_output_says_its_state_and_how_long_in_its_colour() {
        let o = |state: &str| json!({"platform": "instagram", "state": state, "kbps": 5980, "since": at(12)});
        assert_eq!(
            output(&o("reconnecting"), 1_000_000),
            ("Instagram ● reconnecting, 12 s".into(), theme::WARN)
        );
        assert_eq!(
            output(&o("failed"), 1_000_000 + 120),
            ("Instagram ● failed, 2 min".into(), theme::LIVE)
        );
        assert_eq!(
            output(&o("live"), 1_000_000),
            ("Instagram ● 6.0 Mbps".into(), theme::READY)
        );
        for state in ["connecting", "stopped"] {
            assert_eq!(
                output(&o(state), 1_000_000),
                (format!("Instagram ● {state}"), theme::DIM)
            );
        }
    }

    #[test]
    fn a_stopped_outputs_old_error_isnt_shown() {
        let o = |state: &str| json!({"platform": "x", "state": state, "error": "it dropped"});
        assert_eq!(
            output_error(&o("reconnecting")),
            Some(("X: it dropped".into(), theme::WARN))
        );
        assert_eq!(
            output_error(&o("failed")),
            Some(("X: it dropped".into(), theme::LIVE))
        );
        assert_eq!(output_error(&json!({"platform": "x", "error": null})), None);
    }
}

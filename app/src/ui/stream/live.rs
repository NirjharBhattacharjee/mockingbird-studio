//! ③ Live: the stream's line, the clip buttons, the plan ticked as it
//! goes, the clip marks and what the agent says.

use std::time::{Duration, Instant};

use eframe::egui::{Button, ComboBox, Frame, Label, RichText, TextEdit, Ui, vec2};
use serde_json::json;

use super::super::backend::Backend;
use super::super::keys;
use super::super::settings;
use super::super::theme;
use super::{State, hms, now, secs};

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

pub(super) fn show(s: &mut State, b: &Backend, ui: &mut Ui) {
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
                .min_size(vec2(ui.available_width(), theme::CLIP_HEIGHT));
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

//! ② Set up: what the stream needs before it goes live. With OBS as the
//! encoder that's OBS's state, the clip keys and the clips folder, then
//! Go live.

use eframe::egui::{Button, Context, Label, Layout, RichText, Ui};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::json;

use super::super::backend::Backend;
use super::super::keys;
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
    let (word, colour) = settings::obs_word(&obs);
    ui.heading("Set up");
    let folder = live["folder"]
        .as_str()
        .unwrap_or_default()
        .trim_end_matches('/');
    let new = s.view.is_null();
    settings::group(ui, "OBS", |ui| {
        ui.label(RichText::new(format!("● {word}")).color(colour));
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
    });
}

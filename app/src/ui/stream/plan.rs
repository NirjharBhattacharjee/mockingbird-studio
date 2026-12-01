//! ① Plan: the stream's title and its plan, saved as it's typed.

use eframe::egui::{Button, Context, Layout, RichText, TextEdit, Ui};
use serde_json::{Value, json};

use super::super::backend::Backend;
use super::super::settings;
use super::super::theme;
use super::State;

/// A plan item as typed.
#[derive(Default)]
pub(super) struct Item {
    id: Option<u64>,
    title: String,
    minutes: String,
}

/// A stream view's plan, as items to type in.
pub(super) fn items(v: &Value) -> Vec<Item> {
    v["plan"]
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
        .collect()
}

impl State {
    /// A save's reply. The ids go onto the items only if the plan hasn't
    /// changed since this save was sent.
    pub(super) fn saved(&mut self, v: &Value) {
        if self.plan_args() == self.sent {
            let plan = v["plan"].as_array().cloned().unwrap_or_default();
            let typed = self.items.iter_mut().filter(|i| !i.title.trim().is_empty());
            for (item, p) in typed.zip(&plan) {
                item.id = p["id"].as_u64();
            }
        }
    }

    /// Whether any item has a title.
    pub(super) fn has_plan(&self) -> bool {
        self.items.iter().any(|i| !i.title.trim().is_empty())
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
    pub(super) fn save(&mut self, b: &Backend, to: &'static str) {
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
}

pub(super) fn show(s: &mut State, b: &Backend, ui: &mut Ui, ctx: &Context) {
    let obs = settings::with(ctx, |st, _| st.obs.clone());
    let (word, colour) = settings::obs_word(&obs);
    ui.horizontal(|ui| {
        ui.heading("Next stream");
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("● {word}")).color(colour));
            ui.label(RichText::new("OBS").color(theme::DIM));
        });
    });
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
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            let next = Button::new(RichText::new("Set up the stream →").color(theme::TEXT))
                .fill(theme::ACCENT)
                .min_size(theme::GO);
            if ui.add(next).clicked() {
                s.go_to(true, b);
            }
        });
    });
}

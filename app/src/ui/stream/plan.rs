//! ① Plan: the stream's title and its sections, each with its points,
//! saved as they're typed (ENCODER.md, "1. Plan").

use eframe::egui::{
    Align, Button, Context, Frame, Id, Label, Layout, RichText, Sense, TextEdit, Ui,
};
use serde_json::{Value, json};

use super::super::backend::Backend;
use super::super::settings;
use super::super::theme;
use super::{State, poll};

/// The most points a section holds, and the longest point: core's limits.
const POINTS: usize = 8;
const POINT_CHARS: usize = 120;

/// A plan item, a section in the window, as typed.
#[derive(Default)]
pub(super) struct Item {
    id: Option<u64>,
    title: String,
    minutes: String,
    points: Vec<String>,
    /// The points were changed here since the last save. Only then are
    /// they sent, so a save from the window keeps points the agent set.
    points_edited: bool,
}

impl Item {
    fn minutes(&self) -> Option<u64> {
        self.minutes.trim().parse().ok()
    }
}

/// When each section starts, in minutes from the start: the sum of the
/// minutes before it. None for a section with no minutes, and for every
/// section after one.
fn starts(items: &[Item]) -> Vec<Option<u64>> {
    let mut at = Some(0u64);
    items
        .iter()
        .map(|i| {
            let start = at.filter(|_| i.minutes().is_some());
            at = start.zip(i.minutes()).map(|(a, m)| a.saturating_add(m));
            start
        })
        .collect()
}

/// `0:35`, hours and minutes.
fn hm(m: u64) -> String {
    format!("{}:{:02}", m / 60, m % 60)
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
            points: i["points"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect(),
            points_edited: false,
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
                item.points_edited = false;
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
                match i.id {
                    // Core keeps an item's points when they aren't sent.
                    Some(id) if !i.points_edited => v["id"] = id.into(),
                    id => {
                        if let Some(id) = id {
                            v["id"] = id.into();
                        }
                        let points: Vec<&str> = i
                            .points
                            .iter()
                            .map(|p| p.trim())
                            .filter(|p| !p.is_empty())
                            .collect();
                        v["points"] = points.into();
                    }
                }
                if let Some(m) = i.minutes() {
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
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
    let total = s
        .items
        .iter()
        .filter_map(Item::minutes)
        .fold(0u64, u64::saturating_add);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Sections").text_style(theme::section()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(format!("total {total} min")).color(theme::DIM));
        });
    });
    // Which section the card shows, and which refused a ninth point: the
    // page's own, kept in egui's memory for this stream.
    let at = s.project().to_string();
    let (sel_id, full_id) = (Id::new(("plan.selected", &at)), Id::new(("plan.full", &at)));
    let mut selected: usize = ui.data(|d| d.get_temp(sel_id)).unwrap_or(0);
    let mut full: Option<usize> = ui.data(|d| d.get_temp(full_id)).flatten();
    let (mut save, mut moved, mut gone) = (false, None, None);
    let mut polls_save = false;
    let n = s.items.len();
    let starts = starts(&s.items);
    for (i, item) in s.items.iter_mut().enumerate() {
        let stroke = if i == selected {
            theme::ACCENT
        } else {
            theme::BORDER
        };
        Frame::new()
            .fill(theme::PANEL)
            .stroke((1.0, stroke))
            .corner_radius(6)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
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
                    let l = ui.add(Label::new(format!("{}", i + 1)).sense(Sense::click()));
                    let t = ui
                        .add(
                            TextEdit::singleline(&mut item.title)
                                .hint_text("What this section covers")
                                .desired_width(360.0),
                        )
                        .labelled_by(l.id);
                    let m = ui
                        .add(TextEdit::singleline(&mut item.minutes).desired_width(32.0))
                        .on_hover_text("Minutes planned, optional");
                    ui.label("min");
                    let when = match (starts[i], i > 0 && starts[i - 1].is_none()) {
                        (Some(at), _) => format!("starts {}", hm(at)),
                        (None, true) => "after the previous one".into(),
                        (None, false) => String::new(),
                    };
                    ui.label(RichText::new(when).color(theme::DIM));
                    if l.clicked() || t.has_focus() || m.has_focus() {
                        selected = i;
                    }
                    s.dirty |= t.changed() || m.changed();
                    save |= t.lost_focus() || m.lost_focus();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text("Delete this section")
                            .clicked()
                        {
                            gone = Some(i);
                        }
                    });
                });
                let mut drop = None;
                for (k, point) in item.points.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(64.0);
                        let l = ui.label("•");
                        let p = ui
                            .add(
                                TextEdit::singleline(point)
                                    .hint_text("one line")
                                    .char_limit(POINT_CHARS)
                                    .desired_width(420.0),
                            )
                            .labelled_by(l.id);
                        if p.has_focus() {
                            selected = i;
                        }
                        item.points_edited |= p.changed();
                        s.dirty |= p.changed();
                        save |= p.lost_focus();
                        if ui
                            .small_button("×")
                            .on_hover_text("Delete this point")
                            .clicked()
                        {
                            drop = Some(k);
                        }
                    });
                }
                if let Some(k) = drop {
                    item.points.remove(k);
                    item.points_edited = true;
                    full = None;
                    s.dirty = true;
                    save = true;
                }
                polls_save |= poll::plan(&mut s.polls, item.id, ui);
                ui.horizontal(|ui| {
                    ui.add_space(64.0);
                    let titled = !item.title.trim().is_empty();
                    if ui
                        .add_enabled(titled, Button::new("+ point").small())
                        .on_disabled_hover_text("Give the section a title first")
                        .clicked()
                    {
                        selected = i;
                        if item.points.len() < POINTS {
                            item.points.push(String::new());
                            item.points_edited = true;
                            full = None;
                        } else {
                            full = Some(i);
                        }
                    }
                    poll::add(&mut s.polls, item.id, ui);
                    if full == Some(i) {
                        ui.label(
                            RichText::new(format!(
                                "A section holds at most {POINTS} points. Delete one to add another."
                            ))
                            .color(theme::WARN),
                        );
                    }
                });
            });
        ui.add_space(4.0);
    }
    if let Some((a, z)) = moved {
        s.items.swap(a, z);
        if selected == a {
            selected = z;
        } else if selected == z {
            selected = a;
        }
        full = None;
        s.dirty = true;
        save = true;
    }
    if let Some(i) = gone {
        let item = s.items.remove(i);
        s.drop_polls_of(item.id, b);
        if i < selected {
            selected -= 1;
        }
        full = None;
        s.dirty = true;
        save = true;
    }
    if polls_save {
        s.save_polls(b);
    }
    poll::plan_rest(s, b, ui);
    if ui.button("+ Add a section").clicked() {
        s.items.push(Item::default());
        selected = s.items.len() - 1;
    }
    selected = selected.min(s.items.len().saturating_sub(1));
    ui.data_mut(|d| {
        d.insert_temp(sel_id, selected);
        d.insert_temp(full_id, full);
    });
    if let Some(item) = s.items.get(selected) {
        ui.with_layout(Layout::top_down(Align::Max), |ui| card(ui, item));
    }
    if save && s.dirty {
        s.save(b, "plan");
    }
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let next = Button::new(RichText::new("Set up the stream →").color(theme::TEXT))
                .fill(theme::ACCENT)
                .min_size(theme::GO);
            if ui.add(next).clicked() {
                s.go_to(true, b);
            }
        });
    });
}

/// The selected section as the card will show it while live: its title,
/// the minutes spent of those planned, and its points, one line each.
fn card(ui: &mut Ui, item: &Item) {
    ui.label(RichText::new("The card, as you'll see it").color(theme::DIM));
    Frame::new()
        .fill(theme::RAISED)
        .stroke((1.0, theme::BORDER))
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(260.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    let title = item.title.trim();
                    let of = item.minutes().map_or(String::new(), |m| format!("0/{m}"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(of).color(theme::DIM));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(RichText::new(title).strong()).truncate());
                        });
                    });
                });
                for p in item
                    .points
                    .iter()
                    .map(|p| p.trim())
                    .filter(|p| !p.is_empty())
                {
                    ui.add(Label::new(format!("• {p}")).truncate());
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(minutes: &str) -> Item {
        Item {
            minutes: minutes.into(),
            ..Item::default()
        }
    }

    #[test]
    fn starts_add_the_minutes_before_and_stop_at_a_section_without() {
        let items = [item("15"), item("20"), item(""), item("5")];
        assert_eq!(starts(&items), [Some(0), Some(15), None, None]);
        assert_eq!(hm(95), "1:35");
    }
}

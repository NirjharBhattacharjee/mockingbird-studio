//! The platform rows: where the stream goes. Each row has a switch, a
//! layout, the layout's bitrate, the key's state and a field to paste a
//! new key, which is sent to the Keychain and never shown again. Set up
//! draws them, and Settings can too.

use std::collections::HashMap;

use eframe::egui::text_edit::TextEditState;
use eframe::egui::{Button, ComboBox, Context, RichText, TextEdit, Ui};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::backend::{self, Backend, page};
use super::theme;

/// A key older than this says so: Instagram and TikTok give a new key for
/// every stream.
const DAY: i64 = 24 * 60 * 60;

#[derive(Default)]
pub struct State {
    /// `platforms`' list.
    platforms: Vec<Value>,
    /// `layouts`' list.
    layouts: Vec<Value>,
    /// Keys as pasted, by platform. Emptied as soon as they're sent.
    keys: HashMap<String, String>,
    /// The new platform's name and URL, while the form is open.
    adding: Option<(String, String)>,
    /// The platform whose Remove waits for a second press.
    confirm: Option<String>,
    /// Goes up with every change core took, so a screen that draws from
    /// the platforms (Set up's check) knows to ask again.
    pub changes: u64,
    /// Changes on their way to core.
    pub pending: usize,
    seen: Option<u64>,
    /// Goes up each time the rows open. The key fields' ids carry it, so a
    /// new visit's fields start with no undo history.
    visit: u64,
}

impl State {
    fn take(&mut self, to: &str, result: Result<Value, String>, b: &Backend) {
        if !matches!(to, "platforms" | "layouts") {
            self.pending -= 1;
        }
        // A refusal is already a toast; the next load shows what core has.
        let Ok(v) = result else {
            b.quiet("platforms", json!({}), "platforms");
            return;
        };
        match to {
            "platforms" => self.platforms = v["platforms"].as_array().cloned().unwrap_or_default(),
            "layouts" => self.layouts = v["layouts"].as_array().cloned().unwrap_or_default(),
            "added" => {
                self.adding = None;
                self.changed(b);
            }
            _ => self.changed(b),
        }
    }

    fn changed(&mut self, b: &Backend) {
        self.changes += 1;
        b.quiet("platforms", json!({}), "platforms");
    }

    /// A layout's `layouts` entry.
    pub fn layout(&self, name: &str) -> Option<&Value> {
        self.layouts.iter().find(|l| l["name"] == name)
    }
}

/// The rows' state, with its replies taken. Loads when first drawn after
/// not being shown.
pub fn with<R>(ctx: &Context, f: impl FnOnce(&mut State, &Backend) -> R) -> R {
    let held = page::<State>(ctx);
    let mut held = held.lock().unwrap();
    let backend::Page { backend, state } = &mut *held;
    for r in backend.replies() {
        state.take(r.to, r.result, backend);
    }
    f(state, backend)
}

/// `horizontal` as `Horizontal`.
pub fn title(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The key's state in words, and its colour.
fn key_state(p: &Value) -> (String, eframe::egui::Color32) {
    if p["key"] != true {
        return ("no key".into(), theme::WARN);
    }
    let set = p["key_set"]
        .as_str()
        .and_then(|t| t.parse::<Timestamp>().ok());
    match set.map(|t| (Timestamp::now().as_second() - t.as_second()) / DAY) {
        Some(0) | None => ("key ✓".into(), theme::READY),
        Some(1) => ("key from yesterday".into(), theme::WARN),
        Some(d) => (format!("key from {d} days ago"), theme::WARN),
    }
}

/// The rows, then "+ Add a platform".
pub fn show(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    with(&ctx, |s, b| {
        if backend::opened(&mut s.seen, &ctx) {
            // A key typed and left unsaved doesn't wait for the next visit.
            s.keys.clear();
            s.visit += 1;
            b.quiet("platforms", json!({}), "platforms");
            b.quiet("layouts", json!({}), "layouts");
        }
        let names: Vec<String> = s
            .layouts
            .iter()
            .filter_map(|l| l["name"].as_str().map(str::to_string))
            .collect();
        for i in 0..s.platforms.len() {
            let p = &s.platforms[i];
            let name = p["name"].as_str().unwrap_or_default().to_string();
            let layout = p["layout"].as_str().unwrap_or_default().to_string();
            let mut on = p["on"] == true;
            let kbps = s.layout(&layout).and_then(|l| l["kbps"].as_f64());
            let (state, colour) = key_state(p);
            let hint = if p["key"] == true {
                "Paste a new key"
            } else {
                "Paste key"
            };
            ui.horizontal(|ui| {
                let switch = ui.checkbox(&mut on, &name);
                if switch.changed() {
                    s.platforms[i]["on"] = on.into();
                    let on = if on { "yes" } else { "no" };
                    s.pending += 1;
                    b.send("platform_set", json!({"name": name, "on": on}), "set");
                }
                ComboBox::from_id_salt(("layout", &name))
                    .selected_text(title(&layout))
                    .show_ui(ui, |ui| {
                        for l in &names {
                            if ui.selectable_label(*l == layout, title(l)).clicked() && *l != layout
                            {
                                s.platforms[i]["layout"] = l.as_str().into();
                                let args = json!({"name": name, "layout": l});
                                s.pending += 1;
                                b.send("platform_set", args, "set");
                            }
                        }
                    });
                let rate = kbps.map_or("—".into(), |k| format!("{:.1} Mbps", k / 1000.0));
                ui.label(RichText::new(rate).color(theme::DIM));
                ui.label(RichText::new(state).color(colour));
                // The field shows dots and is emptied when sent: the key is
                // never drawn.
                let typed = s.keys.entry(name.clone()).or_default();
                let field = ui
                    .add(
                        TextEdit::singleline(typed)
                            .id_salt(("key", &name, s.visit))
                            .password(true)
                            .hint_text(hint)
                            .desired_width(140.0),
                    )
                    .labelled_by(switch.id);
                if ui
                    .add_enabled(!typed.trim().is_empty(), Button::new("Save key"))
                    .clicked()
                {
                    let key = std::mem::take(typed);
                    // Undo would bring the key back into the field.
                    if let Some(mut t) = TextEditState::load(ui.ctx(), field.id) {
                        t.clear_undoer();
                        t.store(ui.ctx(), field.id);
                    }
                    s.pending += 1;
                    b.send("platform_key_set", json!({"name": name, "key": key}), "key");
                }
                let asking = s.confirm.as_deref() == Some(name.as_str());
                let remove = if asking {
                    "Remove it and its key"
                } else {
                    "Remove"
                };
                if ui.button(remove).clicked() {
                    if asking {
                        s.confirm = None;
                        s.pending += 1;
                        b.send("platform_remove", json!({"name": name}), "removed");
                    } else {
                        s.confirm = Some(name.clone());
                    }
                }
            });
        }
        match &mut s.adding {
            None => {
                if ui.link("+ Add a platform").clicked() {
                    s.adding = Some(Default::default());
                }
            }
            Some((name, url)) => {
                let cancel = ui.horizontal(|ui| {
                    let n = ui.label("Name");
                    ui.add(TextEdit::singleline(name).desired_width(100.0))
                        .labelled_by(n.id);
                    let u = ui.label("URL");
                    ui.add(
                        TextEdit::singleline(url)
                            .hint_text("rtmps://…")
                            .desired_width(280.0),
                    )
                    .labelled_by(u.id);
                    if ui.button("Add").clicked() {
                        let args = json!({"name": name.trim(), "url": url.trim()});
                        s.pending += 1;
                        b.send("platform_set", args, "added");
                    }
                    ui.button("Cancel").clicked()
                });
                if cancel.inner {
                    s.adding = None;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_older_than_a_day_says_so() {
        let ago = |d: i64| {
            let t = Timestamp::from_second(Timestamp::now().as_second() - d * DAY - 60).unwrap();
            json!({"key": true, "key_set": t.to_string()})
        };
        assert_eq!(key_state(&ago(0)).0, "key ✓");
        assert_eq!(key_state(&ago(1)).0, "key from yesterday");
        assert_eq!(key_state(&ago(2)).0, "key from 2 days ago");
        assert_eq!(key_state(&json!({"key": false})).0, "no key");
    }
}

//! The platform rows: where the stream goes. Each row has a switch, a
//! layout, the layout's bitrate, the key's state and a field to paste a
//! new key, which is sent to the Keychain and never shown again. Set up
//! draws them, and Settings can too.

use std::collections::HashMap;

use eframe::egui::text_edit::TextEditState;
use eframe::egui::{Button, ComboBox, Context, Id, Label, RichText, TextEdit, Ui};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::backend::{self, Backend, page};
use super::{open_file, theme, welcome};

/// A key older than this says so: Instagram and TikTok give a new key for
/// every stream.
const DAY: i64 = 24 * 60 * 60;

/// A platform "+ Add a platform" can fill in. Never its address: no platform
/// publishes one, and a wrong one would be sent the key, so it's pasted.
struct Preset {
    word: &'static str,
    name: &'static str,
    layout: &'static str,
    /// Where the platform shows its URL and key.
    shown: &'static str,
}

const PRESETS: [Preset; 5] = [
    Preset {
        word: "YouTube",
        name: "youtube",
        layout: "horizontal",
        shown: "In YouTube Studio: Create, Go live, then the Stream tab of Live Control Room. Click the lock by Stream URL so it starts with rtmps://, and copy it and the stream key.",
    },
    Preset {
        word: "Instagram",
        name: "instagram",
        layout: "vertical",
        shown: "On instagram.com: add a post, then Live. Live Producer shows the stream URL and a key, a new key each time. Copy them if the URL starts with rtmps://.",
    },
    Preset {
        word: "TikTok",
        name: "tiktok",
        layout: "vertical",
        shown: "TikTok gives a server URL and a stream key only to accounts it has approved. Copy the ones it shows you. The URL has to start with rtmps://.",
    },
    Preset {
        word: "X",
        name: "x",
        layout: "horizontal",
        shown: "In X's Live Studio: make an RTMP source, and copy its RTMPS URL and its stream key. You start the broadcast there once Studio connects.",
    },
    Preset {
        word: "Another",
        name: "",
        layout: "horizontal",
        shown: "Copy the URL that starts with rtmps:// and the stream key from the platform.",
    },
];

/// The new platform, while the form is open.
#[derive(Default)]
struct Adding {
    name: String,
    url: String,
    /// Its place in [`PRESETS`].
    preset: Option<usize>,
}

#[derive(Default)]
pub struct State {
    /// `platforms`' list.
    platforms: Vec<Value>,
    /// `layouts`' list.
    layouts: Vec<Value>,
    /// Keys as pasted, by platform. Emptied as soon as they're sent.
    keys: HashMap<String, String>,
    /// Why each list's last load failed.
    platforms_error: Option<String>,
    layouts_error: Option<String>,
    adding: Option<Adding>,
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
        let v = match result {
            Ok(v) => v,
            // Not loaded again by itself, which would go on forever.
            Err(e) if to == "platforms" => {
                self.platforms_error = Some(e);
                return;
            }
            Err(e) if to == "layouts" => {
                self.layouts_error = Some(e);
                return;
            }
            Err(_) => {
                b.quiet("platforms", json!({}), "platforms");
                return;
            }
        };
        match to {
            "platforms" => self.platforms_error = None,
            "layouts" => self.layouts_error = None,
            _ => {}
        }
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

    /// Why a list failed to load, until one that works.
    pub fn error(&self) -> Option<&str> {
        let e = self.platforms_error.as_ref();
        e.or(self.layouts_error.as_ref()).map(String::as_str)
    }

    /// Loads both lists.
    pub fn load(&self, b: &Backend) {
        b.quiet("platforms", json!({}), "platforms");
        b.quiet("layouts", json!({}), "layouts");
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

/// Loads, when first drawn after not being shown.
fn open(s: &mut State, b: &Backend, ctx: &Context) {
    if backend::opened(&mut s.seen, ctx) {
        // A key typed and left unsaved doesn't wait for the next visit.
        s.keys.clear();
        s.visit += 1;
        s.load(b);
    }
}

/// The field a platform's key is pasted into, and Save key. It shows dots
/// and is emptied when sent: the key is never drawn.
fn key_field(ui: &mut Ui, s: &mut State, b: &Backend, name: &str, hint: &str, label: Id) {
    let typed = s.keys.entry(name.to_string()).or_default();
    let field = ui
        .add(
            TextEdit::singleline(typed)
                .id_salt(("key", name, s.visit))
                .password(true)
                .hint_text(hint)
                .desired_width(140.0),
        )
        .labelled_by(label);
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
}

/// A key field on its own, for a platform that failed while live: core has
/// the encoder try it again once the key is set.
pub fn key(ui: &mut Ui, name: &str) {
    let ctx = ui.ctx().clone();
    with(&ctx, |s, b| {
        open(s, b, &ctx);
        let l = ui.label(RichText::new(format!("New key for {name}")).color(theme::DIM));
        key_field(ui, s, b, name, "Paste a new key", l.id);
    });
}

/// The form for a new platform. Answers whether it was cancelled.
fn add(ui: &mut Ui, s: &mut State, b: &Backend) -> bool {
    let Some(a) = &mut s.adding else { return false };
    ui.horizontal(|ui| {
        for (i, p) in PRESETS.iter().enumerate() {
            let picked = a.preset == Some(i);
            if ui.selectable_label(picked, p.word).clicked() && !picked {
                // Another platform's address isn't this one's.
                if a.preset.replace(i).is_some() {
                    a.url.clear();
                }
                // A name that's taken would change that platform.
                a.name = (1..)
                    .map(|n| match n {
                        1 => p.name.to_string(),
                        n => format!("{}-{n}", p.name),
                    })
                    .find(|n| s.platforms.iter().all(|x| x["name"] != n.as_str()))
                    .unwrap();
            }
        }
    });
    let preset = a.preset.map(|i| &PRESETS[i]);
    if let Some(p) = preset {
        ui.add(Label::new(RichText::new(p.shown).color(theme::DIM)).wrap());
    }
    ui.horizontal(|ui| {
        let n = ui.label("Name");
        ui.add(TextEdit::singleline(&mut a.name).desired_width(100.0))
            .labelled_by(n.id);
        let u = ui.label("URL");
        ui.add(
            TextEdit::singleline(&mut a.url)
                .hint_text("rtmps://…")
                .desired_width(280.0),
        )
        .labelled_by(u.id);
        if ui.button("Add").clicked() {
            let mut args = json!({"name": a.name.trim(), "url": a.url.trim()});
            if let Some(p) = preset {
                args["layout"] = json!(p.layout);
            }
            s.pending += 1;
            b.send("platform_set", args, "added");
        }
        ui.button("Cancel").clicked()
    })
    .inner
}

/// The rows, then "+ Add a platform".
pub fn show(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    with(&ctx, |s, b| {
        open(s, b, &ctx);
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
                key_field(ui, s, b, &name, hint, switch.id);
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
        // Not without the list: a name that's taken would change that one.
        if s.adding.is_some() && s.platforms_error.is_none() {
            if add(ui, s, b) {
                s.adding = None;
            }
        } else if s.platforms_error.is_none() && ui.link("+ Add a platform").clicked() {
            s.adding = Some(Adding::default());
        }
        if ui.link("How?").clicked()
            && let Err(e) = welcome::doc("STREAMING.md").and_then(|p| open_file(&p))
        {
            backend::pages(ui.ctx()).lock().unwrap().errors.push(e);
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

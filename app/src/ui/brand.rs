//! The brand on the New video screen (C7): asked inline the first time, then
//! shown with Edit. It calls `brand`, as the MCP tool does.

use eframe::egui::{Button, RichText, TextEdit, Ui, vec2};
use serde_json::{Value, json};

use super::make::sentence;
use super::theme;

/// `(the brand op's argument, the field's label, its hint)`.
const FIELDS: [(&str, &str, &str); 3] = [
    ("name", "Brand name", "Your channel or product"),
    ("colours", "Colours, if any", "#ff6600 and black"),
    ("tone", "Tone, if any", "Plain and friendly, no hype"),
];

#[derive(Default)]
pub struct BrandCard {
    /// `brand`'s latest answer: null while none is saved.
    saved: Option<Value>,
    /// `brand` couldn't be read: why.
    failed: Option<String>,
    /// The form, open while none is saved or after Edit.
    draft: Option<[String; 3]>,
    saving: bool,
    /// The last refused save, in the op's words.
    refused: Option<String>,
}

impl BrandCard {
    pub fn take(&mut self, to: &str, result: Result<Value, String>) {
        let save = to == "brand_save";
        self.saving &= !save;
        match result {
            Ok(v) => {
                let brand = v["brand"].clone();
                // Nothing typed: the form follows what's saved.
                if save || (!self.unsaved() && !brand.is_null()) {
                    self.draft = None;
                }
                if brand.is_null() {
                    self.draft.get_or_insert_default();
                }
                self.saved = Some(brand);
                self.failed = None;
                self.refused = None;
            }
            Err(e) if save => self.refused = Some(e),
            Err(e) => self.failed = Some(e),
        }
    }

    /// The saved brand's fields, empty where there's none.
    fn fields(&self) -> [String; 3] {
        FIELDS.map(|(key, ..)| {
            let v = self.saved.as_ref().and_then(|b| b[key].as_str());
            v.unwrap_or_default().to_string()
        })
    }

    /// Something typed that isn't saved yet: Make waits for it, so no video
    /// is made without it.
    pub fn unsaved(&self) -> bool {
        self.saving || self.draft.as_ref().is_some_and(|d| *d != self.fields())
    }

    pub fn ui(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Your brand").text_style(theme::section()));
            if let Some(why) = &self.failed {
                let why = format!("Couldn't read your brand: {why}");
                ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
                if ui.button("Read it again").clicked() {
                    self.failed = None;
                    send("brand", json!({}), "brand");
                }
                return;
            }
            let Some(saved) = &self.saved else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Reading your brand…").color(theme::DIM));
                });
                return;
            };
            let none = saved.is_null();
            let fields = self.fields();
            let Some(draft) = &mut self.draft else {
                ui.horizontal_wrapped(|ui| {
                    for (i, text) in fields.iter().enumerate() {
                        if !text.is_empty() {
                            let text = RichText::new(text);
                            ui.label(if i == 0 { text } else { text.color(theme::DIM) });
                            ui.add_space(12.0);
                        }
                    }
                    if ui.button("Edit").clicked() {
                        self.draft = Some(fields.clone());
                    }
                });
                return;
            };
            if none {
                ui.label(RichText::new("Asked once, then used for every video.").color(theme::DIM));
            }
            for ((_, label, hint), text) in FIELDS.iter().zip(draft.iter_mut()) {
                ui.horizontal(|ui| {
                    let label = ui.add_sized(
                        vec2(120.0, 20.0),
                        eframe::egui::Label::new(RichText::new(*label).color(theme::DIM)),
                    );
                    ui.add(
                        TextEdit::singleline(text)
                            .hint_text(*hint)
                            .char_limit(500)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label.id);
                });
            }
            if let Some(why) = &self.refused {
                ui.label(RichText::new(sentence(why)).color(theme::LIVE));
            }
            let mut close = false;
            ui.horizontal(|ui| {
                let named = !draft[0].trim().is_empty();
                let label = if self.saving {
                    "Saving…"
                } else {
                    "Save brand"
                };
                if ui
                    .add_enabled(named && !self.saving, Button::new(label))
                    .on_disabled_hover_text("A brand needs a name")
                    .clicked()
                {
                    self.saving = true;
                    self.refused = None;
                    let args = json!({"name": draft[0], "colours": draft[1], "tone": draft[2]});
                    send("brand", args, "brand_save");
                }
                if self.saving {
                    ui.spinner();
                } else if !none {
                    close = ui.button("Keep as it was").clicked();
                }
            });
            if close {
                self.draft = None;
                self.refused = None;
            }
        });
    }
}

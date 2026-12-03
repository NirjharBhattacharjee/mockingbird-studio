//! Home (DECEMBER.md C6): the videos Studio has made or is making, newest
//! first, each a thumbnail from its last try's pictures. It calls
//! `make_list`, as over MCP and the command line. A click opens the video
//! on Making ([`super::make`]): its progress while it runs, Watch once it's
//! ready.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    Button, Color32, ColorImage, Context, Image, RichText, ScrollArea, Sense, TextureHandle,
    TextureOptions, Ui, vec2,
};
use serde_json::{Value, json};

use super::Page as Go;
use super::activity::since;
use super::backend::{self, Page, page};
use super::make::{self, sentence};
use super::theme;

/// How often the list is read while Home shows: a make moves on its own.
const POLL: Duration = Duration::from_secs(2);
const WIDTH: f32 = 240.0;
const HEIGHT: f32 = WIDTH * 9.0 / 16.0;

/// Decoded pictures by path; `None` when one couldn't be read.
type Pictures = Arc<Mutex<HashMap<PathBuf, Option<TextureHandle>>>>;

#[derive(Default)]
pub struct Home {
    seen: Option<u64>,
    /// `make_list`'s latest answer.
    videos: Option<Vec<Value>>,
    /// `make_list` refused: why. Asked again only on Try again.
    failed: Option<String>,
    asked: Option<Instant>,
    asking: bool,
    pictures: Pictures,
    /// Pictures whose decoding has started.
    started: HashSet<PathBuf>,
}

pub fn show(ui: &mut Ui) -> Option<Go> {
    let page = page::<Home>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    for r in backend.replies() {
        state.asking = false;
        match r.result {
            Ok(v) => {
                state.videos = v["videos"].as_array().cloned();
                state.forget_failed();
                state.failed = None;
            }
            Err(e) => state.failed = Some(e),
        }
    }
    let opened = backend::opened(&mut state.seen, ui.ctx());
    let due = state.asked.is_none_or(|t| t.elapsed() >= POLL);
    if !state.asking && state.failed.is_none() && (opened || due) {
        state.asking = true;
        state.asked = Some(Instant::now());
        backend.load("make_list", json!({}), "list", opened);
    }
    ui.ctx().request_repaint_after(POLL);
    state.ui(ui)
}

impl Home {
    fn ui(&mut self, ui: &mut Ui) -> Option<Go> {
        if let Some(why) = &self.failed {
            ui.heading("Home");
            let why = format!("Couldn't read your videos: {why}");
            ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
            if ui.button("Try again").clicked() {
                self.failed = None;
            }
            return None;
        }
        let Some(videos) = self.videos.clone() else {
            ui.heading("Home");
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Reading your videos…").color(theme::DIM));
            });
            return None;
        };
        if videos.is_empty() {
            theme::empty(
                ui,
                "Home",
                "No videos made yet",
                "Your videos show here once Studio starts making them.",
            );
            let mut go = None;
            ui.vertical_centered(|ui| {
                ui.add_space(12.0);
                if ui
                    .add(Button::new("Make a video").min_size(theme::GO))
                    .clicked()
                {
                    go = Some(Go::NewVideo);
                }
            });
            return go;
        }
        ui.heading("Home");
        ui.label(RichText::new("Your videos, newest first.").color(theme::DIM));
        ui.add_space(theme::GAP);
        let mut open = None;
        ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
                for v in &videos {
                    if self.tile(ui, v) {
                        open = v["id"].as_str().map(str::to_string);
                    }
                }
            });
        });
        let id = open?;
        make::follow(ui.ctx(), &id);
        Some(Go::NewVideo)
    }

    /// One video: its thumbnail, its line and where it is. True when clicked.
    fn tile(&mut self, ui: &mut Ui, v: &Value) -> bool {
        let picture = v["picture"].as_str().map(PathBuf::from);
        let line = v["line"].as_str().unwrap_or("A video");
        let mut clicked = false;
        ui.vertical(|ui| {
            ui.set_width(WIDTH);
            let tex = picture.and_then(|p| self.picture(ui.ctx(), p));
            let thumb = match tex {
                Some(t) => ui.add(
                    Image::new((t.id(), t.size_vec2()))
                        .fit_to_exact_size(vec2(WIDTH, HEIGHT))
                        .maintain_aspect_ratio(true)
                        .corner_radius(6)
                        .sense(Sense::click()),
                ),
                None => {
                    let (rect, r) = ui.allocate_exact_size(vec2(WIDTH, HEIGHT), Sense::click());
                    ui.painter().rect_filled(rect, 6, theme::RAISED);
                    ui.painter().text(
                        rect.center(),
                        eframe::egui::Align2::CENTER_CENTER,
                        "▶",
                        eframe::egui::FontId::proportional(28.0),
                        theme::FAINT,
                    );
                    r
                }
            };
            // The line is the tile's button, so Tab and Enter reach it.
            let button = Button::new(RichText::new(line).strong())
                .frame(false)
                .wrap();
            clicked = thumb.clicked() | ui.add(button).clicked();
            let (word, colour) = state(v);
            let ago = v["created"]
                .as_str()
                .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                .map_or(String::new(), |t| {
                    format!(" · {} ago", since(t.as_second()))
                });
            ui.horizontal(|ui| {
                ui.label(RichText::new(word).color(colour));
                ui.label(RichText::new(ago).color(theme::DIM));
            });
            // Ready again after a fix that didn't go through: say why.
            if let (Some("ready"), Some(fix)) = (v["state"].as_str(), v["fix"].as_str()) {
                let why = format!("The last fix didn't go through: {fix}");
                ui.label(RichText::new(sentence(&why)).color(theme::LIVE));
            }
        });
        clicked
    }

    /// Pictures that couldn't be read are tried again: one may have been
    /// read while it was still being written.
    fn forget_failed(&mut self) {
        let mut pictures = self.pictures.lock().unwrap();
        pictures.retain(|p, t| {
            let failed = t.is_none();
            if failed {
                self.started.remove(p);
            }
            !failed
        });
    }

    /// `path`'s thumbnail once it's decoded, off the UI thread.
    fn picture(&mut self, ctx: &Context, path: PathBuf) -> Option<TextureHandle> {
        if let Some(t) = self.pictures.lock().unwrap().get(&path) {
            return t.clone();
        }
        if self.started.insert(path.clone()) {
            let (pictures, ctx) = (self.pictures.clone(), ctx.clone());
            std::thread::spawn(move || {
                let side = (WIDTH * 2.0) as u32;
                let tex = image::open(&path).ok().map(|img| {
                    let img = img.thumbnail(side, side).to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    let pixels = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    ctx.load_texture(path.display().to_string(), pixels, TextureOptions::LINEAR)
                });
                pictures.lock().unwrap().insert(path, tex);
                ctx.request_repaint();
            });
        }
        None
    }
}

/// Where a video is, in a word and its colour.
fn state(v: &Value) -> (&'static str, Color32) {
    match (v["state"].as_str(), v["job"].as_str()) {
        _ if v["video"].is_string() => ("Ready", theme::READY),
        (Some("failed"), _) | (_, Some("failed")) => ("Couldn't be made", theme::LIVE),
        (Some("cancelled"), _) | (_, Some("cancelled")) => ("Cancelled", theme::DIM),
        (_, Some("queued")) => ("Waiting to start", theme::DIM),
        _ => ("Making…", theme::ACCENT_TEXT),
    }
}

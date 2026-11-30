//! Videos: the news-video pipeline's projects and their steps (M7-7a, M7-7b).

use eframe::egui::Ui;

pub fn show(ui: &mut Ui) {
    super::theme::empty(
        ui,
        "Videos",
        "No videos yet",
        "Make a video from an idea, or add a project folder you already have.",
    );
}

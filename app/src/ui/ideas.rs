//! Ideas: each niche's last scan and its shortlist (M7-8).

use eframe::egui::Ui;

pub fn show(ui: &mut Ui) {
    super::theme::empty(
        ui,
        "Ideas",
        "No ideas yet",
        "Add a niche and its feeds in Settings to get ideas here.",
    );
}

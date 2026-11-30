//! Activity: running and finished jobs, with their logs (M7-8).

use eframe::egui::Ui;

pub fn show(ui: &mut Ui) {
    super::theme::empty(
        ui,
        "Activity",
        "Nothing running",
        "Cuts, transcriptions, renders and uploads show up here while they run.",
    );
}

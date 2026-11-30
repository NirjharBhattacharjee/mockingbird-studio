//! Settings: stream, OBS, YouTube, ideas and the setup checklist (M7-3b).

use eframe::egui::Ui;

pub fn show(ui: &mut Ui) {
    super::theme::empty(
        ui,
        "Settings",
        "Nothing to set here yet",
        "The clips folder, clip keys, OBS and YouTube come here next.",
    );
}

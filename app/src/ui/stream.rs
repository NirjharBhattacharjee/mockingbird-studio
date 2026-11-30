//! Stream, the home page: plan, live, after the stream and review (M7-4a, M7-5a).

use eframe::egui::Ui;

pub fn show(ui: &mut Ui) {
    super::theme::empty(
        ui,
        "Stream",
        "No stream planned yet",
        "Mark the best moments while you're live. When the stream ends, your clips are cut, edited by your agent and waiting here for your yes.",
    );
}

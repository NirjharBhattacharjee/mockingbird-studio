//! Clips: the streams whose clips are waiting for you, and Review (M7-5b).

use eframe::egui::Ui;

pub fn show(ui: &mut Ui) {
    super::theme::empty(
        ui,
        "Clips",
        "No clips waiting for you",
        "After a stream, its clips show up here for you to keep or drop.",
    );
}

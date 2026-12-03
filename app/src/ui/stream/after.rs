//! ④ After the stream, and ⑤ Clips: one row per stage, from the stream's
//! `status`, up to the clips ready for review.

use std::time::Instant;

use eframe::egui::{Label, Layout, RichText, Ui};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

use super::super::Page;
use super::super::backend::{self, Backend};
use super::super::theme;
use super::{POLL, State, hms};

/// What the page tells the user to say to their agent once the clips are
/// cut. The app never calls an LLM.
pub const SENTENCE: &str = "Edit my stream clips";

/// How far one stage after the stream has got.
#[derive(Clone, Copy)]
enum Mark {
    Done,
    Doing,
    Failed,
    Waiting,
}

fn mark(ui: &mut Ui, m: Mark, text: &str) {
    let (glyph, colour) = match m {
        Mark::Done => ("✓", theme::READY),
        Mark::Doing => ("●", theme::ACCENT_TEXT),
        Mark::Failed => ("×", theme::LIVE),
        Mark::Waiting => ("○", theme::DIM),
    };
    ui.label(RichText::new(glyph).color(colour));
    let text = RichText::new(text);
    ui.label(match m {
        Mark::Waiting => text.color(theme::DIM),
        _ => text,
    });
}

/// A stage that a job runs: `words` says it waiting, running and done. A
/// failed job shows the end of its log, which core puts in its error.
fn job_row(ui: &mut Ui, job: &Value, words: [&str; 3], go: &mut Option<Page>) {
    let state = job["state"].as_str().unwrap_or_default();
    let (m, text) = match state {
        "queued" | "running" => (Mark::Doing, words[1].to_string()),
        "done" => (Mark::Done, words[2].to_string()),
        "failed" => (Mark::Failed, format!("{} failed", words[0])),
        "cancelled" => (Mark::Failed, format!("{} was cancelled", words[0])),
        _ => (Mark::Waiting, words[0].to_string()),
    };
    ui.horizontal(|ui| {
        mark(ui, m, &text);
        if !matches!(m, Mark::Waiting | Mark::Done) && ui.link("Activity ›").clicked() {
            *go = Some(Page::Activity);
        }
    });
    if let Some(e) = job["error"].as_str().filter(|_| state == "failed") {
        ui.indent(("failed", words[0]), |ui| {
            ui.add(Label::new(RichText::new(e).color(theme::WARN)).wrap());
        });
    }
}

/// "Recording saved", its length and its size.
fn recording(rec: &Value) -> String {
    let long = rec["seconds"].as_f64().map(|s| hms(s as i64));
    let size = rec["bytes"].as_f64().map(|b| match b {
        // 999.7 MB rounds to "1000 MB", so it's shown in GB.
        b if b >= 999.5e6 => format!("{:.1} GB", b / 1e9),
        b => format!("{:.0} MB", b / 1e6),
    });
    [Some("Recording saved".to_string()), long, size]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Shows `path` selected in a Finder window.
fn reveal(path: &str) -> Result<(), String> {
    crate::ui::open(&["-R".as_ref(), path.as_ref()])
        .map_err(|e| format!("can't show {path} in Finder: {e}"))
}

/// After the stream: one row per stage, from the stream's `status`.
pub(super) fn show(s: &mut State, b: &Backend, ui: &mut Ui) -> Option<Page> {
    let ctx = ui.ctx().clone();
    let opened = backend::opened(&mut s.seen, &ctx);
    let minimised = ctx.input(|i| i.viewport().minimized == Some(true));
    if !s.asking && !minimised && (opened || s.asked.is_none_or(|t| t.elapsed() >= POLL)) {
        s.asked = Some(Instant::now());
        s.asking = true;
        b.load("status", json!({"project": s.project()}), "status", opened);
    }
    let st = &s.status;
    let step = |id: &str| {
        st["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| x["id"] == id)
            .cloned()
            .unwrap_or_default()
    };
    let past = |id: &str| {
        matches!(
            step(id)["state"].as_str(),
            Some("review" | "approved" | "done")
        )
    };
    // The newest job of a kind: `jobs` lists them oldest first.
    let job = |kind: &str| {
        st["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .rfind(|j| j["kind"] == kind)
            .cloned()
            .unwrap_or_default()
    };
    let mut go = None;
    ui.horizontal(|ui| {
        ui.heading(match step("clips")["state"].as_str() {
            Some("review") => "Your clips are ready",
            _ => "Your clips are on their way",
        });
        ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
            let at = s.view["live"]["ended"]
                .as_str()
                .and_then(|t| t.parse::<Timestamp>().ok())
                .map(|t| {
                    TimeZone::system()
                        .to_datetime(t)
                        .strftime("%H:%M")
                        .to_string()
                });
            let long = s.view["seconds"].as_i64().map(hms);
            let text = [at.map(|a| format!("ended {a}")), long]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            ui.label(RichText::new(text).color(theme::DIM));
        });
    });
    ui.add_space(8.0);
    let rec = &s.view["encoder"]["recording"];
    if let Some(path) = rec["path"].as_str() {
        ui.horizontal(|ui| {
            mark(ui, Mark::Done, &recording(rec));
            if ui.link("Show in Finder").clicked()
                && let Err(e) = reveal(path)
            {
                backend::pages(ui.ctx()).lock().unwrap().errors.push(e);
            }
        });
    }
    for o in s.view["encoder"]["outputs"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some((text, _)) = super::live::output_error(o) {
            ui.horizontal_wrapped(|ui| mark(ui, Mark::Failed, &text));
        }
    }
    // ponytail: looks for the file each frame; cheap next to drawing.
    let chat = s.view["project"]
        .as_str()
        .map(|p| std::path::Path::new(p).join("chat.jsonl"))
        .filter(|c| c.exists());
    if let Some(chat) = chat {
        let path = chat.display().to_string();
        ui.horizontal(|ui| {
            mark(ui, Mark::Done, &format!("Chat saved in {path}"));
            if ui.link("Show the chat in Finder").clicked()
                && let Err(e) = reveal(&path)
            {
                backend::pages(ui.ctx()).lock().unwrap().errors.push(e);
            }
        });
    }
    super::poll::results(s, ui);
    ui.add_space(8.0);
    if past("cuts") {
        let n = step("cuts")["output"].as_array().map_or(0, Vec::len);
        ui.horizontal(|ui| {
            mark(
                ui,
                Mark::Done,
                &format!("Cut {n} stretches from the recording"),
            )
        });
    } else {
        let words = [
            "Cut and transcribe",
            "Cutting and transcribing",
            "Cut and transcribed",
        ];
        job_row(ui, &job("prep"), words, &mut go);
    }
    let edit = "Your agent edits each clip";
    if past("edits") {
        ui.horizontal(|ui| mark(ui, Mark::Done, "Your agent edited the clips"));
    } else if !step("edits")["claim"].is_null() {
        ui.horizontal(|ui| mark(ui, Mark::Doing, "Your agent is editing"));
    } else if step("edits")["ready"] == true {
        ui.horizontal(|ui| mark(ui, Mark::Doing, edit));
        ui.indent("tell", |ui| {
            ui.label(RichText::new("Waiting for your agent.").color(theme::DIM));
            ui.horizontal(|ui| {
                ui.label(format!("Tell it: \"{SENTENCE}\""));
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(SENTENCE.into());
                }
            });
        });
    } else {
        ui.horizontal(|ui| mark(ui, Mark::Waiting, edit));
    }
    if !past("edits") {
        // An earlier round's render job isn't this round's.
        ui.horizontal(|ui| mark(ui, Mark::Waiting, "Render"));
    } else if past("clips") {
        ui.horizontal(|ui| mark(ui, Mark::Done, "Rendered"));
    } else {
        let render = job("render");
        let doing = match render["tool"].as_str() {
            Some("local") => "Rendering on this Mac",
            _ => "Rendering on your render backend",
        };
        job_row(ui, &render, ["Render", doing, "Rendered"], &mut go);
    }
    match step("clips")["state"].as_str() {
        Some("review") => {
            ui.horizontal(|ui| {
                mark(ui, Mark::Doing, "Ready for you");
                if ui.button("Review the clips ›").clicked() {
                    if let Some(p) = s.view["project"].as_str() {
                        super::super::review::open(ui.ctx(), p);
                    }
                    go = Some(Page::Clips);
                }
            });
        }
        Some("approved" | "done") => {
            ui.horizontal(|ui| mark(ui, Mark::Done, "Approved"));
        }
        _ => {
            ui.horizontal(|ui| mark(ui, Mark::Waiting, "Ready for you"));
        }
    }
    ui.add_space(16.0);
    if ui.button("Plan the next stream").clicked() {
        s.reset();
    }
    go
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_that_rounds_to_1000_mb_is_shown_in_gb() {
        let size = |b: f64| recording(&json!({ "bytes": b }));
        assert_eq!(size(999.7e6), "Recording saved · 1.0 GB");
        assert_eq!(size(999.4e6), "Recording saved · 999 MB");
    }
}

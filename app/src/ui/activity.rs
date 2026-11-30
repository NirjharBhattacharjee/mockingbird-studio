//! Activity: running and finished jobs, with their logs (M7-8). Calls
//! `jobs`, `job` and `job_cancel`, as the old Jobs page did.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{Button, Frame, Id, Modal, RichText, ScrollArea, Stroke, Ui};
use serde_json::{Value, json};
use studio_core::jobs::{Job, JobState};

use super::backend::{self, Page, page};
use super::theme;

const POLL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Activity {
    /// Running, then waiting, then finished newest first.
    jobs: Vec<Job>,
    /// Whether a live stream holds the runner.
    held: bool,
    selected: Option<String>,
    /// The selected job's id and the end of its log.
    log: Option<(String, String)>,
    asked: Option<Instant>,
    /// The pass the page was last drawn on.
    seen: Option<u64>,
    waiting: bool,
    /// The job the "Stop it?" sheet is about.
    stop: Option<Job>,
    /// Jobs asked to stop that haven't yet.
    stopping: HashSet<String>,
}

pub fn show(ui: &mut Ui) {
    let page = page::<Activity>(ui.ctx());
    let mut page = page.lock().unwrap();
    let Page { backend, state } = &mut *page;
    for r in backend.replies() {
        state.take(r.to, r.result);
        if r.to == "jobs"
            && let Some(id) = &state.selected
        {
            backend.quiet("job", json!({"id": id}), "job");
        }
    }
    let minimised = ui.ctx().input(|i| i.viewport().minimized == Some(true));
    let opened = backend::opened(&mut state.seen, ui.ctx());
    let due = opened || state.asked.is_none_or(|t| t.elapsed() >= POLL);
    if due && !state.waiting && !minimised {
        state.asked = Some(Instant::now());
        state.waiting = true;
        backend.load("jobs", json!({}), "jobs", opened);
    }
    ui.ctx().request_repaint_after(POLL);
    let mut send = |op: &str, args: Value, to: &'static str| backend.send(op, args, to);
    state.ui(ui, &mut send);
}

impl Activity {
    fn take(&mut self, to: &str, result: Result<Value, String>) {
        if to == "jobs" {
            self.waiting = false;
        }
        // A refusal is already a toast (see [`page`]).
        let Ok(v) = result else { return };
        match to {
            "jobs" => {
                let mut jobs: Vec<Job> = v["jobs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|j| serde_json::from_value(j.clone()).ok())
                    .collect();
                // Oldest first from core: newest first, then by state.
                jobs.reverse();
                jobs.sort_by_key(|j| match j.state {
                    JobState::Running => 0,
                    JobState::Queued => 1,
                    _ => 2,
                });
                self.stopping
                    .retain(|id| jobs.iter().any(|j| j.id == *id && active(j)));
                if !jobs.iter().any(|j| Some(&j.id) == self.selected.as_ref()) {
                    self.selected = jobs.first().map(|j| j.id.clone());
                }
                self.held = !v["held"].is_null();
                self.jobs = jobs;
            }
            "job" => {
                let id = v["id"].as_str().unwrap_or_default().to_string();
                if Some(&id) == self.selected.as_ref() {
                    self.log = Some((id, v["log"].as_str().unwrap_or_default().into()));
                }
            }
            "job_cancel" => {
                self.stopping
                    .insert(v["id"].as_str().unwrap_or_default().into());
                self.asked = None;
            }
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        if self.jobs.is_empty() {
            theme::empty(
                ui,
                "Activity",
                "Nothing running",
                "Cuts, transcriptions, renders and uploads show up here while they run.",
            );
            self.banner(ui);
            return;
        }
        ui.heading("Activity");
        self.banner(ui);
        ui.columns(2, |c| {
            ScrollArea::vertical()
                .id_salt("jobs")
                .show(&mut c[0], |ui| self.list(ui, send));
            self.log(&mut c[1]);
        });
        self.sheet(ui, send);
    }

    /// While a stream is live, says why queued jobs wait and lists them.
    fn banner(&self, ui: &mut Ui) {
        if !self.held {
            return;
        }
        Frame::new()
            .fill(theme::RAISED)
            .stroke(Stroke::new(1.0, theme::LIVE))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Heavy jobs wait until the stream ends.").strong());
                for j in self.jobs.iter().filter(|j| j.state == JobState::Queued) {
                    ui.label(RichText::new(format!("Waiting: {}", what(j))).color(theme::DIM));
                }
            });
        ui.add_space(8.0);
    }

    fn list(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        let mut heading = None;
        for j in &self.jobs {
            let group = match j.state {
                JobState::Running => "Running",
                JobState::Queued => "Waiting",
                _ => "Finished",
            };
            if heading != Some(group) {
                heading = Some(group);
                ui.label(RichText::new(group).text_style(theme::section()));
            }
            ui.horizontal(|ui| {
                let picked = self.selected.as_ref() == Some(&j.id);
                let row = Button::selectable(picked, what(j)).right_text(format!(
                    "{} · {}",
                    word(j.state),
                    when(j)
                ));
                if ui.add(row).clicked() && !picked {
                    self.selected = Some(j.id.clone());
                    self.log = None;
                    send("job", json!({"id": j.id}), "job");
                }
                if self.stopping.contains(&j.id) {
                    ui.label(RichText::new("Stopping…").color(theme::DIM));
                } else if active(j)
                    && ui
                        .button("Cancel")
                        .on_hover_text(format!("Stop {}", what(j)))
                        .clicked()
                {
                    self.stop = Some(j.clone());
                }
            });
            if let Some(e) = &j.error {
                ui.label(RichText::new(e).color(theme::WARN));
            }
        }
    }

    /// The selected job's log, following new lines unless scrolled up.
    fn log(&self, ui: &mut Ui) {
        let Some((id, log)) = &self.log else {
            ui.label(RichText::new("Pick a job to see its log.").color(theme::DIM));
            return;
        };
        ui.label(RichText::new(format!("Log · {id}")).text_style(theme::section()));
        Frame::new()
            .fill(theme::PANEL)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt(id)
                    .stick_to_bottom(true)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let text = if log.is_empty() {
                            "No output yet."
                        } else {
                            log
                        };
                        ui.label(RichText::new(text).monospace());
                    });
            });
    }

    fn sheet(&mut self, ui: &mut Ui, send: &mut dyn FnMut(&str, Value, &'static str)) {
        let Some(j) = &self.stop else { return };
        let mut close = false;
        let modal = Modal::new(Id::new("stop a job")).show(ui.ctx(), |ui| {
            ui.set_width(400.0);
            ui.label(format!("Stop {}? It can't be resumed.", what(j)));
            ui.horizontal(|ui| {
                if ui.button("Stop it").clicked() {
                    send("job_cancel", json!({"id": j.id}), "job_cancel");
                    close = true;
                }
                close |= ui.button("Keep it running").clicked();
            });
        });
        if close || modal.should_close() {
            self.stop = None;
        }
    }
}

fn active(j: &Job) -> bool {
    matches!(j.state, JobState::Queued | JobState::Running)
}

/// The tool, the project's folder name and the step.
fn what(j: &Job) -> String {
    let project = j
        .project
        .as_deref()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned());
    [Some(j.tool.clone()), project, j.step.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn word(s: JobState) -> &'static str {
    match s {
        JobState::Queued => "Waiting",
        JobState::Running => "Running",
        JobState::Done => "Done",
        JobState::Failed => "Failed",
        JobState::Cancelled => "Cancelled",
    }
}

fn when(j: &Job) -> String {
    match (j.started, j.ended) {
        (_, Some(end)) => format!("ended {} ago", since(end.as_second())),
        (Some(start), None) => format!("for {}", since(start.as_second())),
        (None, None) => format!("for {}", since(j.created.as_second())),
    }
}

/// How long ago `t` (Unix seconds) was, such as "45 s", "12 min" or
/// "2 h 5 min".
pub(super) fn since(t: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let s = (now.as_secs() as i64 - t).max(0);
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

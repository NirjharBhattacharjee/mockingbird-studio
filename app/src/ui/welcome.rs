//! Welcome, the setup checklist: shown instead of Stream until the clips
//! folder is set and the clip keys are valid, never over a live or ended
//! stream.

use std::path::{Path, PathBuf};

use eframe::egui::{Button, Grid, Label, RichText, Ui, WidgetText};
use serde_json::json;

use super::settings::{self, MINUTES, State, Which};
use super::{Page, backend, stream, theme};

/// A file in `docs/`: the copy in the app's Resources, or the checkout's.
pub fn doc(name: &str) -> Result<PathBuf, String> {
    let checkout = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs"));
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.parent()?.join("Resources")));
    bundled
        .into_iter()
        .chain([checkout])
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .ok_or(format!("can't find docs/{name} in the app or the checkout"))
}

/// The command that adds this app's MCP server to Claude Code.
pub fn agent_command() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    format!("claude mcp add mockingbird-studio -- {} mcp", exe.display())
}

/// The start of a System Settings privacy pane's address.
const PANE: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_";

/// Studio's required rows: the permission as `go_live_check` names it,
/// the row's name, and the pane of System Settings that changes it.
const PERMISSIONS: [(&str, &str, &str); 3] = [
    (
        "screen",
        "Screen Recording",
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
    ),
    (
        "camera",
        "Camera",
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
    ),
    (
        "mic",
        "Microphone",
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
    ),
];

/// A permission's state in words: `allowed`, `not_asked` or `refused`.
fn permission(state: Option<&str>) -> &'static str {
    match state {
        Some("allowed") => "Allowed",
        Some("refused") => "Refused. Turn it on in System Settings, then reopen the app.",
        Some("not_asked") => "Not asked yet. Until it's allowed, the stream goes out without it.",
        _ => "Not checked yet.",
    }
}

/// `✓` done, `●` required and not done, `○` optional and not done.
fn mark(ui: &mut Ui, done: bool, required: bool) {
    let (m, c) = match (done, required) {
        (true, _) => ("✓", theme::READY),
        (false, true) => ("●", theme::WARN),
        (false, false) => ("○", theme::DIM),
    };
    ui.label(RichText::new(m).color(c));
}

/// A row's description, wrapped to its column so the buttons stay on screen.
fn info(ui: &mut Ui, text: impl Into<WidgetText>) -> eframe::egui::Response {
    ui.add(Label::new(text).wrap())
}

/// Whether Stream shows Welcome (see [`State::show_welcome`]). A live or
/// ended stream always shows its own page. Asked each pass Stream shows, so
/// it fetches the settings Welcome needs: the clip keys need them too, even
/// when Welcome doesn't show.
pub fn shown(ctx: &eframe::egui::Context) -> bool {
    let stream = stream::with(ctx, |s, _| s.view["live"]["state"].is_string());
    settings::with(ctx, |s, b| {
        s.refresh(Which::Welcome, ctx, b);
        !stream && s.show_welcome()
    })
}

/// Welcome. Returns the page to go to, if one was asked for.
pub fn show(ui: &mut Ui, open_file: fn(&Path) -> Result<(), String>) -> Option<Page> {
    let ctx = ui.ctx().clone();
    settings::with(&ctx, |s, b| checklist(ui, s, b, open_file))
}

fn checklist(
    ui: &mut Ui,
    s: &mut State,
    b: &backend::Backend,
    open_file: fn(&Path) -> Result<(), String>,
) -> Option<Page> {
    ui.heading("Clip your live streams without leaving the stream.");
    ui.label(
        RichText::new("Mark a moment with a key. After the stream your agent edits the clips and you approve them here.")
            .color(theme::DIM),
    );
    ui.add_space(24.0);
    let studio = s.studio();
    let waiting = if studio { &s.check } else { &s.obs };
    if s.live.is_null() || waiting.is_null() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Checking your setup…").color(theme::DIM));
        });
        return None;
    }
    let (folder, obs, keys) = (s.folder_set(), s.obs_up(), s.keys_ok());
    let mut go = None;
    Grid::new("welcome")
        .num_columns(4)
        .max_col_width(440.0)
        .spacing([16.0, 12.0])
        .show(ui, |ui| {
            mark(ui, folder, true);
            ui.label("Clips folder");
            info(ui, s.live["folder"].as_str().unwrap_or("Not set"));
            if ui
                .button(if folder { "Change" } else { "Choose…" })
                .clicked()
            {
                go = Some("folder");
            }
            ui.end_row();

            if studio {
                for (k, word, pane) in PERMISSIONS {
                    let state = s.check["permissions"][k].as_str();
                    mark(ui, state == Some("allowed"), true);
                    ui.label(word);
                    info(ui, permission(state));
                    ui.horizontal(|ui| {
                        // Nothing else has macOS ask: Studio asks only when told to.
                        if k != "screen"
                            && state == Some("not_asked")
                            && ui
                                .button(format!("Ask for {}", word.to_lowercase()))
                                .clicked()
                        {
                            go = Some(k);
                        }
                        if ui.button(format!("Open {word} settings")).clicked() {
                            go = Some(pane);
                        }
                    });
                    ui.end_row();
                }
            } else {
                mark(ui, obs, true);
                ui.label("OBS");
                info(ui, settings::obs_line(&s.obs));
                ui.horizontal(|ui| {
                    if ui.button("Test again").clicked() {
                        go = Some("obs");
                    }
                    if ui.link("How?").clicked() {
                        go = Some("how");
                    }
                });
                ui.end_row();
            }

            mark(ui, keys, true);
            ui.label("Clip keys");
            let chips: Vec<String> = MINUTES
                .iter()
                .map(|m| settings::chip(s.live["keys"][*m].as_str().unwrap_or("?")))
                .collect();
            match s.live["error"].as_str() {
                Some(e) => info(ui, RichText::new(e).color(theme::WARN)),
                None => info(
                    ui,
                    RichText::new(chips.join("  ")).color(theme::ACCENT_TEXT),
                ),
            };
            if ui.button("Change keys").clicked() {
                go = Some("settings");
            }
            ui.end_row();

            let language = s.live["language"].as_str();
            mark(ui, language.is_some(), false);
            ui.label("Transcription (optional)");
            info(
                ui,
                match (language, s.live["model"].as_str()) {
                    (None, None) => "mockingbird's default".to_string(),
                    (l, m) => format!(
                        "{} · {}",
                        l.unwrap_or("any language"),
                        m.unwrap_or("default model")
                    ),
                },
            );
            if ui.button("Choose").clicked() {
                go = Some("settings");
            }
            ui.end_row();

            mark(ui, false, false);
            ui.label("Your agent (optional)");
            info(ui, RichText::new(agent_command()).monospace());
            if ui.button("Copy").clicked() {
                go = Some("copy");
            }
            ui.end_row();

            let signed = s.channels.iter().find(|c| c["signed_in"] == true);
            mark(ui, signed.is_some(), false);
            ui.label("YouTube (optional)");
            info(
                ui,
                signed.map_or("Not signed in".into(), |c| {
                    format!("Signed in as {}", c["label"].as_str().unwrap_or("?"))
                }),
            );
            if ui.button("Sign in").clicked() {
                go = Some("settings");
            }
            ui.end_row();
        });
    ui.add_space(24.0);
    let ready = s.ready();
    if ui
        .add_enabled(
            ready,
            Button::new("Plan my first stream →").fill(theme::ACCENT),
        )
        .clicked()
    {
        s.welcome = false;
    }
    if !ready {
        ui.label(
            RichText::new(
                "The clips folder and the clip keys are needed first. The rest is optional.",
            )
            .color(theme::DIM),
        );
    }
    let opened = match go {
        Some("folder") => {
            settings::pick_folder(b);
            Ok(())
        }
        Some("obs") => {
            b.send("obs_check", json!({}), "obs");
            Ok(())
        }
        Some("how") => doc("OBS.md").and_then(|p| open_file(&p)),
        Some(what @ ("camera" | "mic")) => {
            b.send("permission_ask", json!({"what": what}), "asked");
            Ok(())
        }
        Some(pane) if pane.starts_with(PANE) => open_file(Path::new(pane)),
        Some("copy") => {
            ui.ctx().copy_text(agent_command());
            Ok(())
        }
        Some(_) => return Some(Page::Settings),
        None => Ok(()),
    };
    if let Err(e) = opened {
        backend::pages(ui.ctx()).lock().unwrap().errors.push(e);
    }
    None
}

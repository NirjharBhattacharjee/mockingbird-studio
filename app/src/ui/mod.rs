//! The window: the sidebar, the page showing, the 2-second poll and the
//! toasts. Pages call operations only through [`backend`].

pub mod backend;
pub mod keys;
pub mod theme;

mod activity;
mod brand;
pub mod card;
mod compare;
mod home;
mod ideas;
mod make;
mod platforms;
mod post;
mod review;
pub mod settings;
pub mod stream;
mod timeline;
mod videos;
mod watch;
mod welcome;

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Button, CentralPanel, Context, Frame, Label, Layout, RichText, Sense,
    SidePanel, Stroke, ViewportBuilder,
};
use serde_json::{Value, json};

use backend::{Backend, Dispatch, Reply};

const POLL: Duration = Duration::from_secs(2);
const TOAST: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Stream,
    Clips,
    NewVideo,
    Videos,
    Ideas,
    Activity,
    Compare,
    Settings,
}

/// The sidebar's entries: the page, its icon and its name. The button's
/// label is `"{icon}  {name}"`, followed by the count when there is one.
/// The first six are the videos' pages, the two after them Streaming's.
pub const PAGES: [(Page, &str, &str); 9] = [
    (Page::Home, "🏠", "Home"),
    (Page::NewVideo, "+", "New video"),
    (Page::Videos, "▶", "Videos"),
    (Page::Ideas, "💡", "Ideas"),
    (Page::Activity, "≡", "Activity"),
    (Page::Compare, "⚖", "Compare"),
    (Page::Stream, "⏺", "Stream"),
    (Page::Clips, "▣", "Clips"),
    (Page::Settings, "⚙", "Settings"),
];

pub struct App {
    pub page: Page,
    backend: Backend,
    /// Streams whose `clips` step is waiting for you, from the poll.
    pub clips: usize,
    /// Running jobs, from the poll.
    pub running: usize,
    /// Errors on screen, each with when it came in.
    pub toasts: Vec<(String, Instant)>,
    /// Calls sent with [`Self::send`] that haven't answered yet.
    pub working: usize,
    last_poll: Option<Instant>,
    /// Poll replies still to come.
    polling: usize,
    /// Each poll op's failure already shown, so the same one isn't shown
    /// again every 2 seconds. A good reply clears it.
    poll_failed: HashMap<&'static str, String>,
    /// Whether SF Pro loaded, or egui's own font stands in.
    pub sf_pro: bool,
    /// Opens a file on this Mac. Tests put their own in.
    pub open_file: fn(&Path) -> Result<(), String>,
    /// Registers the clip keys with macOS: [`keys::register`] in the
    /// window, [`keys::pretend`] until [`run`] puts it in, so tests never
    /// take the keys.
    pub register_keys: keys::Register,
}

impl App {
    pub fn new(ctx: &Context, dispatch: Dispatch) -> Self {
        Self {
            page: Page::Home,
            backend: Backend::new(ctx.clone(), dispatch),
            clips: 0,
            running: 0,
            toasts: Vec::new(),
            working: 0,
            last_poll: None,
            polling: 0,
            poll_failed: HashMap::new(),
            sf_pro: theme::apply(ctx),
            open_file,
            register_keys: keys::pretend,
        }
    }

    /// Runs `op` off the UI thread. A refusal comes back as a toast.
    pub fn send(&mut self, op: &str, args: Value) {
        self.working += 1;
        self.backend.send(op, args, "page");
    }

    pub fn ui(&mut self, ctx: &Context) {
        for reply in self.backend.replies() {
            self.take(reply);
        }
        // The clip keys need the settings Welcome reads, even when the
        // window opens on Home.
        if self.last_poll.is_none() {
            welcome::shown(ctx);
        }
        let errors = std::mem::take(&mut backend::pages(ctx).lock().unwrap().errors);
        errors.into_iter().for_each(|e| self.toast(e));
        self.poll(ctx);
        keys::sync(ctx, self.register_keys);
        ctx.layer_painter(egui::LayerId::background()).rect_filled(
            ctx.content_rect(),
            0.0,
            theme::APP,
        );
        self.sidebar(ctx);
        CentralPanel::default()
            .frame(Frame::new().fill(theme::APP).inner_margin(theme::GAP))
            .show(ctx, |ui| {
                let go = match self.page {
                    Page::Home => home::show(ui),
                    Page::Stream if welcome::shown(ctx) => welcome::show(ui, self.open_file),
                    Page::Stream => stream::show(ui),
                    Page::Clips => {
                        review::show(ui);
                        None
                    }
                    Page::NewVideo => make::show(ui),
                    Page::Videos => {
                        videos::show(ui);
                        None
                    }
                    Page::Ideas => {
                        ideas::show(ui);
                        None
                    }
                    Page::Activity => {
                        activity::show(ui);
                        None
                    }
                    Page::Compare => {
                        compare::show(ui);
                        None
                    }
                    Page::Settings => settings::show(ui),
                };
                if let Some(page) = go {
                    self.go(page);
                }
            });
        self.toasts(ctx);
        card::show(ctx);
    }

    fn take(&mut self, reply: Reply) {
        let poll = matches!(reply.to, "projects" | "jobs");
        if poll {
            self.polling -= 1;
        } else {
            self.working -= 1;
        }
        let value = match reply.result {
            Ok(v) => v,
            Err(e) if poll => {
                self.count(reply.to, 0);
                if self.poll_failed.get(reply.to) != Some(&e) {
                    self.poll_failed.insert(reply.to, e.clone());
                    self.toast(e);
                }
                return;
            }
            Err(e) => return self.toast(e),
        };
        self.poll_failed.remove(reply.to);
        let list = |key: &str| value[key].as_array().cloned().unwrap_or_default();
        let count = match reply.to {
            "projects" => list("projects")
                .iter()
                .filter(|p| {
                    p["steps"].as_array().is_some_and(|steps| {
                        steps
                            .iter()
                            .any(|s| s["id"] == "clips" && s["state"] == "review")
                    })
                })
                .count(),
            "jobs" => list("jobs")
                .iter()
                .filter(|j| j["state"] == "running")
                .count(),
            _ => return,
        };
        self.count(reply.to, count);
    }

    fn count(&mut self, op: &str, n: usize) {
        match op {
            "projects" => self.clips = n,
            "jobs" => self.running = n,
            _ => {}
        }
    }

    /// `projects` and `jobs` every 2 seconds while the window isn't
    /// minimised. A poll waits for the last one to answer.
    fn poll(&mut self, ctx: &Context) {
        if self.polling > 0 || ctx.input(|i| i.viewport().minimized == Some(true)) {
            return;
        }
        if let Some(wait) = self.last_poll.and_then(|t| POLL.checked_sub(t.elapsed())) {
            ctx.request_repaint_after(wait);
            return;
        }
        self.last_poll = Some(Instant::now());
        self.polling = 2;
        self.backend.send("projects", json!({}), "projects");
        self.backend.send("jobs", json!({}), "jobs");
        ctx.request_repaint_after(POLL);
    }

    /// Shows `text`, unless it's showing already: then it keeps its time.
    fn toast(&mut self, text: String) {
        if !self.toasts.iter().any(|(t, _)| *t == text) {
            self.toasts.push((text, Instant::now()));
        }
    }

    fn sidebar(&mut self, ctx: &Context) {
        let working = self.working + backend::pages(ctx).lock().unwrap().working;
        SidePanel::left("sidebar")
            .exact_width(208.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .inner_margin(18)
                    .stroke(Stroke::new(1.0, theme::BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(theme::ACCENT));
                    ui.label(RichText::new("mockingbird").text_style(theme::section()));
                });
                ui.add_space(theme::GAP);
                if let Some(secs) = stream::live_for(ctx) {
                    let text = RichText::new(format!("● LIVE {}", stream::hms(secs)))
                        .color(theme::TEXT)
                        .strong();
                    let pill = Button::new(text)
                        .fill(theme::LIVE)
                        .min_size(egui::vec2(ui.available_width(), 36.0));
                    if ui.add(pill).on_hover_text("Back to the stream").clicked() {
                        self.go(Page::Stream);
                    }
                    ui.add_space(8.0);
                }
                for &(page, _, _) in &PAGES[..6] {
                    self.entry(ui, page);
                }
                ui.add_space(12.0);
                ui.label(RichText::new("Streaming").color(theme::DIM).small());
                for &(page, _, _) in &PAGES[6..8] {
                    self.entry(ui, page);
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    // ponytail: `status` is per project, so the agent's last
                    // call isn't cheap to find; add an op for it if wanted.
                    ui.label(RichText::new("Agent  —").color(theme::DIM));
                    let (word, colour) = settings::footer(ctx);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("OBS").color(theme::DIM));
                        ui.label(RichText::new(format!("● {word}")).color(colour));
                    });
                    // The row keeps its height when idle, so Settings above
                    // it doesn't move as calls start and end.
                    ui.horizontal(|ui| {
                        if working > 0 {
                            ui.spinner();
                            ui.label(RichText::new("Working…").color(theme::DIM));
                        } else {
                            ui.allocate_space(egui::vec2(0.0, ui.spacing().interact_size.y));
                        }
                    });
                    ui.add_space(8.0);
                    self.entry(ui, Page::Settings);
                });
            });
    }

    fn entry(&mut self, ui: &mut egui::Ui, page: Page) {
        let (_, icon, name) = PAGES.iter().find(|p| p.0 == page).unwrap();
        let count = match page {
            Page::Clips => self.clips,
            Page::Activity => self.running,
            _ => 0,
        };
        let mut button = Button::selectable(self.page == page, format!("{icon}  {name}"))
            .min_size(egui::vec2(ui.available_width(), 36.0));
        if count > 0 {
            button = button.right_text(RichText::new(count.to_string()).color(theme::ACCENT_TEXT));
        }
        if ui.add(button).clicked() {
            self.go(page);
        }
    }

    /// Shows `page`. Leaving a page stops its player.
    fn go(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            timeline::stop();
        }
    }

    fn toasts(&mut self, ctx: &Context) {
        self.toasts.retain(|(_, at)| at.elapsed() < TOAST);
        let Some(oldest) = self.toasts.first().map(|t| t.1) else {
            return;
        };
        ctx.request_repaint_after(TOAST.saturating_sub(oldest.elapsed()));
        let mut gone = None;
        egui::Area::new("toasts".into())
            .anchor(Align2::RIGHT_BOTTOM, [-16.0, -16.0])
            .show(ctx, |ui| {
                for (i, (text, _)) in self.toasts.iter().enumerate() {
                    theme::inset()
                        .stroke(Stroke::new(1.0, theme::LIVE))
                        .show(ui, |ui| {
                            ui.set_max_width(360.0);
                            let label = Label::new(text.as_str()).sense(Sense::click());
                            if ui.add(label).on_hover_text("Click to close").clicked() {
                                gone = Some(i);
                            }
                        });
                }
            });
        if let Some(i) = gone {
            self.toasts.remove(i);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.ui(ctx);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        stream::quit(&self.backend.ctx);
    }

    /// Clear, so the plan card's window can be translucent. The main window
    /// paints its own background over the whole of itself.
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
}

/// Opens `path` with the app macOS picks for it: a file, or one of
/// Welcome's fixed System Settings panes (`x-apple.systempreferences:…`).
/// Never a web address.
fn open_file(path: &Path) -> Result<(), String> {
    open(&[path.as_os_str()]).map_err(|e| format!("can't open {}: {e}", path.display()))
}

/// Runs `/usr/bin/open` with `args`. A thread waits on it, so no click
/// leaves a zombie behind.
fn open(args: &[&std::ffi::OsStr]) -> std::io::Result<()> {
    let mut child = std::process::Command::new("/usr/bin/open")
        .args(args)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens the window and returns when it's closed.
pub fn run() -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("mockingbird studio")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([900.0, 600.0])
            // Always: the GL surface of every window follows this one's,
            // and the plan card, which may open mid-run, is translucent.
            .with_transparent(true),
        // The bundle is LSUIElement, so the encoder it starts shows no Dock
        // icon; the window is an ordinary app, with its icon and menu.
        event_loop_builder: Some(Box::new(|b| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            b.with_activation_policy(ActivationPolicy::Regular);
        })),
        ..Default::default()
    };
    let opened = eframe::run_native(
        "mockingbird-studio",
        options,
        Box::new(|cc| {
            let mut app = App::new(&cc.egui_ctx, backend::window);
            app.register_keys = keys::register;
            keys::listen(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    );
    match opened {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("can't open the window: {e}");
            ExitCode::FAILURE
        }
    }
}

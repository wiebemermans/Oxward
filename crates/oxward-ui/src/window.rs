//! The native window. It draws the latest snapshot and nothing else: the
//! app shell builds snapshots on another thread and hands them over through
//! a [`Feed`], which wakes the window. No network calls happen here; what the
//! user asks for goes back to the shell as a [`Command`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use eframe::egui;

use crate::model::{Command, Snapshot};
use crate::settings::Settings;
use crate::{icon, screens, style};

/// The latest snapshot, shared between the thread that builds snapshots and
/// the window.
#[derive(Clone, Default)]
pub struct Feed(Arc<Shared>);

#[derive(Default)]
struct Shared {
    latest: Mutex<Arc<Snapshot>>,
    /// Set once the window exists, to wake it for a new snapshot. Until
    /// then the window reads the latest one when it first draws.
    window: OnceLock<egui::Context>,
}

impl Feed {
    /// Replaces the snapshot on screen. Cheap; callable from any thread.
    pub fn publish(&self, snapshot: Snapshot) {
        *self.0.latest.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(snapshot);
        if let Some(ctx) = self.0.window.get() {
            ctx.request_repaint();
        }
    }

    fn latest(&self) -> Arc<Snapshot> {
        Arc::clone(&self.0.latest.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What the app shell hands the window besides the snapshots.
pub struct Launch {
    /// As saved last time (or the defaults).
    pub settings: Settings,
    /// A file to keep the window's position and size in, so it opens where
    /// it was left. `None` forgets them.
    pub window_state: Option<PathBuf>,
    /// Called when the user asks for something; must not block.
    pub on_command: Box<dyn Fn(Command) + Send>,
    /// Called with the new settings after each change, to save them.
    pub on_settings_changed: Box<dyn FnMut(&Settings)>,
}

/// Opens the window and returns once it is closed.
pub fn run(feed: Feed, launch: Launch) -> eframe::Result {
    let Launch {
        settings,
        window_state,
        on_command,
        on_settings_changed,
    } = launch;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Oxward")
        .with_app_id("Oxward")
        // Narrow, to fit beside the League client.
        .with_inner_size([380.0, 640.0])
        .with_min_inner_size([320.0, 360.0])
        .with_icon(icon::window_icon());
    if settings.always_on_top {
        viewport = viewport.with_always_on_top();
    }
    let options = eframe::NativeOptions {
        viewport,
        persist_window: window_state.is_some(),
        persistence_path: window_state,
        ..Default::default()
    };
    eframe::run_native(
        "Oxward",
        options,
        Box::new(move |cc| {
            style::apply(&cc.egui_ctx, settings.theme);
            let _ = feed.0.window.set(cc.egui_ctx.clone());
            Ok(Box::new(App {
                feed,
                settings,
                page: Page::Main,
                on_command,
                on_settings_changed,
            }))
        }),
    )
}

/// What the middle of the window shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Settings,
}

struct App {
    feed: Feed,
    settings: Settings,
    page: Page,
    on_command: Box<dyn Fn(Command) + Send>,
    on_settings_changed: Box<dyn FnMut(&Settings)>,
}

impl App {
    /// Puts a change of settings to work, and has it saved.
    fn settings_changed(&mut self, ctx: &egui::Context, before: &Settings) {
        if self.settings.always_on_top != before.always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                if self.settings.always_on_top {
                    egui::viewport::WindowLevel::AlwaysOnTop
                } else {
                    egui::viewport::WindowLevel::Normal
                },
            ));
        }
        if self.settings.theme != before.theme {
            style::set_theme(ctx, self.settings.theme);
        }
        (self.on_settings_changed)(&self.settings);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let snapshot = self.feed.latest();
        let now = Instant::now();
        let settings_open = self.page == Page::Settings;
        let clicks = egui::Panel::bottom("status")
            .show(ui, |ui| screens::status_bar(ui, &snapshot, settings_open))
            .inner;

        let before = self.settings.clone();
        egui::CentralPanel::default().show(ui, |ui| match self.page {
            Page::Main => screens::main(ui, &snapshot, now),
            Page::Settings => {
                if screens::settings(ui, &mut self.settings) {
                    self.page = Page::Main;
                }
            }
        });

        if clicks.reload_key {
            (self.on_command)(Command::ReloadKey);
        }
        if clicks.settings {
            self.page = if settings_open {
                Page::Main
            } else {
                Page::Settings
            };
        }
        if self.settings != before {
            self.settings_changed(ui.ctx(), &before);
        }
        // Only a running clock needs a repaint without a new snapshot.
        if let Some(wait) = screens::next_tick(&snapshot, now) {
            ui.ctx().request_repaint_after(wait);
        }
    }

    /// The window's own position and size are kept (see [`Launch`]); egui's
    /// memory (open collapsing headers, scroll positions, ...) is not, so
    /// the file stays small.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    /// The colour behind the panels follows the theme, so resizing the
    /// window doesn't flash dark in the light theme.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

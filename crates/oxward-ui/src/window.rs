//! The native window. It draws the latest snapshot and nothing else: the
//! app shell builds snapshots on another thread and hands them over through
//! a [`Feed`], which wakes the window. No network calls happen here; what the
//! user asks for goes back to the shell as a [`Command`].
//!
//! Closing the window hides it in the tray; "Quit" in the tray's menu ends
//! the program. Without a tray (its icon could not be made) closing quits,
//! or the window could never be reached again.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use eframe::egui::viewport::WindowLevel;
use eframe::egui::{self, ViewportCommand};
use tracing::{debug, warn};

use crate::model::{Command, Snapshot};
use crate::resize_watch::{self, ResizeWatch};
use crate::settings::Settings;
use crate::textures::{Pictures, Textures};
use crate::tray::Tray;
use crate::{icon, screens, style};

/// The window can only be resized in whole steps of this many points (32
/// pixels at 200 %). The graphics driver keeps about 1 MB for every frame
/// drawn at a new size and only frees it some 20 s after the drag, so private
/// memory spikes while the window is resized. Steps merge the sizes of a slow
/// drag into fewer frames and cut the peak of a 20 s test drag by 38 % (642 to
/// 397 MB); a fast drag still draws nearly every frame at a new size, so the
/// spike stays. It is a known limitation: see docs/resize-spike.md.
const RESIZE_STEP: f32 = 16.0;

/// The widest that egui may make a texture, in pixels. It makes the one for its
/// letters as wide as the graphics card can handle, often 16384: 2 MB, nearly
/// all of it empty, in Oxward and in the driver. All letters on screen fit a
/// much smaller one, which saves over 3 MB while waiting for the client (see
/// docs/measurements.md).
const MAX_TEXTURE: usize = 2048;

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
    /// Start in the tray even if the setting is off (`--minimized`).
    pub start_minimized: bool,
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
        start_minimized,
        window_state,
        on_command,
        on_settings_changed,
    } = launch;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Oxward")
        .with_app_id("Oxward")
        // Narrow, to fit beside the League client, and large enough to show the
        // ten players of a game without scrolling or crowding.
        .with_inner_size([560.0, 720.0])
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
            let requests = Arc::new(Requests::default());
            // Made here because this runs on the thread of the window's event
            // loop, which is also the one that delivers the tray's clicks.
            let tray = start_tray(&cc.egui_ctx, &requests);
            // Never start hidden without a way back.
            let start_hidden = (start_minimized || settings.start_minimized) && tray.is_some();
            Ok(Box::new(App {
                feed,
                settings,
                page: Page::Main,
                on_command,
                on_settings_changed,
                tray,
                requests,
                textures: Textures::default(),
                first_pass: true,
                start_hidden,
                hidden: false,
                quitting: false,
                in_champ_select: false,
                resize: ResizeWatch::default(),
                steps_sent_at: None,
            }))
        }),
    )
}

/// What the tray asked for. Its handlers run in the event loop, outside any
/// frame, so they leave a note here and wake the window, which acts on it in
/// [`App::logic`]. The window is then the only one to send window commands.
#[derive(Default)]
struct Requests {
    show: AtomicBool,
    quit: AtomicBool,
}

/// `None`, with a warning, if the icon can't be made: Oxward still works,
/// but closing the window then quits.
fn start_tray(ctx: &egui::Context, requests: &Arc<Requests>) -> Option<Tray> {
    let asking = |ask: fn(&Requests) -> &AtomicBool| {
        let (ctx, requests) = (ctx.clone(), Arc::clone(requests));
        move || {
            ask(&requests).store(true, Ordering::Relaxed);
            ctx.request_repaint();
        }
    };
    match Tray::new(asking(|r| &r.show), asking(|r| &r.quit)) {
        Ok(tray) => Some(tray),
        Err(e) => {
            warn!("No tray icon, so closing the window quits Oxward: {e}");
            None
        }
    }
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
    /// Alive for as long as the icon should be; `None` if it could not be made.
    tray: Option<Tray>,
    requests: Arc<Requests>,
    /// The icons on the graphics card.
    textures: Textures,
    /// Until the first pass, when `start_hidden` is acted on.
    first_pass: bool,
    start_hidden: bool,
    /// Hidden in the tray. Tracked here because egui doesn't notice a window
    /// that was hidden (on Windows).
    hidden: bool,
    /// "Quit" was chosen, so the next close request is not a hide.
    quitting: bool,
    /// Whether the last snapshot had a champ select, to see one begin.
    in_champ_select: bool,
    /// What happens to the window's size, for the log (see `resize_watch`).
    resize: ResizeWatch,
    /// The `pixels_per_point` at which [`RESIZE_STEP`] was last sent.
    steps_sent_at: Option<f32>,
}

impl App {
    fn hide(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.hidden = true;
    }

    /// Brings the window back from the tray or the taskbar; false if it was
    /// on screen already. A command is only sent when it's needed:
    /// `Minimized(false)` also restores a maximized window.
    fn reveal(&mut self, ctx: &egui::Context) -> bool {
        let was_hidden = std::mem::take(&mut self.hidden);
        if was_hidden {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        }
        let was_minimized = ctx.input(|i| i.viewport().minimized) == Some(true);
        if was_minimized {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        }
        was_hidden || was_minimized
    }

    /// Puts the window above the others without activating it. Windows shows
    /// a window that wasn't asked to take focus behind the one that has it,
    /// which is the League client. Briefly on top, then back to its level.
    fn raise(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
        self.send_window_level(ctx);
    }

    fn send_window_level(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(
            if self.settings.always_on_top {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            },
        ));
    }

    /// Puts a change of settings to work, and has it saved.
    fn settings_changed(&mut self, ctx: &egui::Context, before: &Settings) {
        if self.settings.always_on_top != before.always_on_top {
            self.send_window_level(ctx);
        }
        if self.settings.theme != before.theme {
            style::set_theme(ctx, self.settings.theme);
        }
        (self.on_settings_changed)(&self.settings);
    }

    /// Makes the window resize in whole steps of [`RESIZE_STEP`] (winit does
    /// it while Windows sizes the window). egui-winit turns the points into
    /// pixels at the scale of the moment it applies them, so this is sent in
    /// the first pass and again whenever the scale changes (the window moved
    /// to another monitor).
    fn send_resize_steps(&mut self, ctx: &egui::Context) {
        let scale = ctx.pixels_per_point();
        if self.steps_sent_at == Some(scale) {
            return;
        }
        self.steps_sent_at = Some(scale);
        ctx.send_viewport_cmd(ViewportCommand::ResizeIncrements(Some(egui::vec2(
            RESIZE_STEP,
            RESIZE_STEP,
        ))));
        debug!("Resize steps of {RESIZE_STEP} points sent at {scale} px/pt.");
    }

    /// Logs what happens to the window's size and the font atlas, as a
    /// permanent diagnostic for the resize memory spike (see [`RESIZE_STEP`]):
    /// every change at debug level, and one line at info level when a run of
    /// changes (dragging a corner) is over. Frames are only asked for while
    /// such a run goes on, to close it after the user lets go: an idle window
    /// stays idle.
    fn watch_resize(&mut self, ctx: &egui::Context, now: Instant) {
        let scale = ctx.pixels_per_point();
        // `None` while minimized.
        if let Some(inner) = ctx.input(|i| i.viewport().inner_rect) {
            let pixels = inner.size() * scale;
            let size = [pixels.x.round() as u32, pixels.y.round() as u32];
            let report = self.resize.frame(now, size, scale);
            report.log();
        }
        if self.resize.burst_going() {
            ctx.request_repaint_after(resize_watch::CLOSE_AFTER);
        }
        if tracing::enabled!(tracing::Level::DEBUG) {
            let atlas = ctx.fonts(|fonts| fonts.font_image_resolution());
            self.resize.log_font_atlas(atlas);
        }
    }
}

impl eframe::App for App {
    /// Everything that has to work while the window is hidden: `ui` isn't
    /// reliably called then, but this is, whenever a repaint is requested (a
    /// new snapshot, a click in the tray).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Hiding is the first pass's job, not the window's creation: eframe
        // shows the window after its first frame whatever it was built with.
        if std::mem::take(&mut self.first_pass) && self.start_hidden {
            self.hide(ctx);
        }
        self.send_resize_steps(ctx);

        if self.requests.quit.swap(false, Ordering::Relaxed) {
            self.quitting = true;
            // The close request this makes comes back next pass.
            ctx.send_viewport_cmd(ViewportCommand::Close);
            ctx.request_repaint();
        }
        let has_tray = self.tray.is_some();
        if ctx.input(|i| i.viewport().close_requested()) && closing_hides(has_tray, self.quitting) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide(ctx);
        }

        if self.requests.show.swap(false, Ordering::Relaxed) {
            self.reveal(ctx);
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        let in_champ_select = self.feed.latest().champ_select.is_some();
        let wanted = self.settings.show_on_champ_select && has_tray;
        // No `Focus`: the League client has it, and keeps it. A window that
        // is on screen already is left where it is.
        if pops_up(self.in_champ_select, in_champ_select, wanted) && self.reveal(ctx) {
            self.raise(ctx);
        }
        self.in_champ_select = in_champ_select;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let snapshot = self.feed.latest();
        let now = Instant::now();
        let settings_open = self.page == Page::Settings;
        let before = self.settings.clone();
        let settings_page = |ui: &mut egui::Ui| {
            if screens::settings(ui, &mut self.settings, self.tray.is_some()) {
                self.page = Page::Main;
            }
        };
        let clicks = contents(
            ui,
            &snapshot,
            &mut self.textures,
            now,
            settings_open.then_some(settings_page),
        );

        if let Some(command) = clicks.command {
            (self.on_command)(command);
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
        self.watch_resize(ui.ctx(), now);
    }

    /// Runs before each frame. The first one tells egui what the graphics card
    /// can handle.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        limit_textures(input);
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

/// Everything in the window: the status bar, and in the middle either the
/// settings page, if it is open, or what the snapshot says is going on. Apart
/// from [`App`], so tests can draw a snapshot without opening a window.
pub(crate) fn contents(
    ui: &mut egui::Ui,
    snapshot: &Snapshot,
    textures: &mut Textures,
    now: Instant,
    settings_page: Option<impl FnOnce(&mut egui::Ui)>,
) -> screens::Clicks {
    let settings_open = settings_page.is_some();
    let mut clicks = egui::Panel::bottom("status")
        .show(ui, |ui| screens::status_bar(ui, snapshot, settings_open))
        .inner;

    let mut pictures = Pictures::new(textures, &snapshot.icons);
    let command = egui::CentralPanel::default().show(ui, |ui| match settings_page {
        Some(page) => {
            page(ui);
            None
        }
        None => screens::main(ui, snapshot, &mut pictures, now),
    });
    clicks.command = clicks.command.or(command.inner);

    // A frame that drew no icon (a champ select that ended, or the settings
    // page) frees their texture.
    textures.end_frame();
    clicks
}

fn limit_textures(input: &mut egui::RawInput) {
    if let Some(side) = &mut input.max_texture_side {
        *side = (*side).min(MAX_TEXTURE);
    }
}

/// The close button hides the window in the tray, unless "Quit" was chosen or
/// there is no tray to find it in.
fn closing_hides(has_tray: bool, quitting: bool) -> bool {
    has_tray && !quitting
}

/// The window comes up when champ select begins, if the user wants that.
fn pops_up(was_in_champ_select: bool, in_champ_select: bool, wanted: bool) -> bool {
    wanted && in_champ_select && !was_in_champ_select
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_stay_small_whatever_the_graphics_card_can_handle() {
        let limited = |max_texture_side| {
            let mut input = egui::RawInput {
                max_texture_side,
                ..egui::RawInput::default()
            };
            limit_textures(&mut input);
            input.max_texture_side
        };
        assert_eq!(limited(Some(16384)), Some(MAX_TEXTURE));
        assert_eq!(limited(Some(1024)), Some(1024));
        // Only the first frame says it.
        assert_eq!(limited(None), None);
    }

    #[test]
    fn closing_hides_only_with_a_tray_and_no_quit() {
        assert!(closing_hides(true, false));
        assert!(!closing_hides(true, true));
        assert!(!closing_hides(false, false));
        assert!(!closing_hides(false, true));
    }

    #[test]
    fn pops_up_once_when_champ_select_begins() {
        assert!(pops_up(false, true, true));
        // Already in champ select, or none yet, or not wanted.
        assert!(!pops_up(true, true, true));
        assert!(!pops_up(false, false, true));
        assert!(!pops_up(true, false, true));
        assert!(!pops_up(false, true, false));
    }
}

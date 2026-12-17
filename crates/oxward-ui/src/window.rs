//! The native window. It draws the latest snapshot and nothing else: the
//! app shell builds snapshots on another thread and hands them over through
//! a [`Feed`], which wakes the window. No network calls happen here.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use eframe::egui;

use crate::model::Snapshot;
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

/// Opens the window and returns once it is closed.
pub fn run(feed: Feed) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Oxward")
            .with_app_id("Oxward")
            // Narrow, to fit beside the League client.
            .with_inner_size([380.0, 640.0])
            .with_min_inner_size([320.0, 360.0])
            .with_icon(icon::window_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Oxward",
        options,
        Box::new(move |cc| {
            style::apply(&cc.egui_ctx);
            let _ = feed.0.window.set(cc.egui_ctx.clone());
            Ok(Box::new(App { feed }))
        }),
    )
}

struct App {
    feed: Feed,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let snapshot = self.feed.latest();
        let now = Instant::now();
        egui::Panel::bottom("status").show(ui, |ui| screens::status_bar(ui, &snapshot));
        egui::CentralPanel::default().show(ui, |ui| screens::main(ui, &snapshot, now));
        // Only a running clock needs a repaint without a new snapshot.
        if let Some(wait) = screens::next_tick(&snapshot, now) {
            ui.ctx().request_repaint_after(wait);
        }
    }
}

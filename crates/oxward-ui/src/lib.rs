//! What Oxward shows: the [`Snapshot`](model::Snapshot) of what is going on,
//! the wording shared by every view, the terminal view's text, and the
//! [`window`].
//!
//! This crate knows nothing about the League client or the Riot API, and
//! makes no network calls. The app shell turns their data into a snapshot,
//! leaving out the names of players the game hides, so nothing drawn from a
//! snapshot can show what the game hides.

mod chart;
pub mod format;
mod game;
mod icon;
pub mod model;
mod place;
mod player;
mod resize_watch;
mod review;
mod runes;
mod screens;
pub mod settings;
mod style;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
mod textures;
mod tray;
pub mod window;

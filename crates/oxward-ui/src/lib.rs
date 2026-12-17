//! What Oxward shows: the [`Snapshot`](model::Snapshot) of what is going on,
//! the wording shared by every view, and the terminal view's text.
//!
//! This crate knows nothing about the League client or the Riot API, and
//! makes no network calls. The app shell turns their data into a snapshot,
//! leaving out the names of players the game hides, so nothing drawn from a
//! snapshot can show what the game hides.

pub mod format;
pub mod model;
pub mod text;

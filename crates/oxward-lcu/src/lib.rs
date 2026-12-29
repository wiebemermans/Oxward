//! Talks to the League Client (the "LCU") and to a running game on this PC.
//!
//! The client exposes a local HTTPS REST API and a WebSocket event stream on
//! `127.0.0.1`. The port and password change every time the client starts and
//! are written to a `lockfile` in the League install folder.
//!
//! During a game, the game process itself serves a read-only "Live Client
//! Data API" on `127.0.0.1:2999`; see the [`live`] module.
//!
//! This crate only uses those local endpoints. It never touches game memory
//! or injects into the game process.

pub mod champ_select;
mod client;
pub mod connection;
mod error;
pub mod events;
pub mod gameflow;
pub mod items;
pub mod live;
pub mod lockfile;
pub mod perks;
pub mod region;
pub mod summoner;
mod tls;

pub use client::LcuClient;
pub use connection::ConnectionEvent;
pub use error::{Error, Result};
pub use events::{EventStream, LcuEvent};
pub use live::LiveClient;
pub use lockfile::Credentials;

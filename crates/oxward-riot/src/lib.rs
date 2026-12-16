//! Typed client for Riot's official web API (developer.riotgames.com).
//!
//! Only the endpoints Oxward shows data from are covered: account-v1,
//! league-v4, champion-mastery-v4 and match-v5. Models keep only the fields
//! Oxward uses and default everything else, because Riot adds and renames
//! fields without notice.
//!
//! The client talks either to Riot directly, with a key, or to a base URL that
//! mirrors Riot's paths (a proxy that holds the key, or a test server). Riot's
//! rules don't allow a key inside an app that is handed out, so a public
//! release goes through such a proxy.
//!
//! Only look up players the League client shows by name. Players it hides
//! stay hidden; never try to find out who they are.

pub mod account;
pub mod cache;
mod client;
mod error;
pub mod league;
pub mod mastery;
pub mod matches;
pub mod players;
mod rate_limit;
pub mod routing;

pub use client::{ApiKey, Host, RiotClient, Target, segment};
pub use error::{Error, Result};
pub use routing::{Platform, Region};

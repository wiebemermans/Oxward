//! What a ranked game gave or cost. Neither the client nor Riot's web API seems
//! to keep a history of that.
//!
//! The client has no event for it, so ask for it while the post-game screens are
//! open. All events there are stand in the client's own `/help`.

use serde::Deserialize;

use crate::{GameId, LcuClient, Result};

pub const LP_CHANGE_PATH: &str = "/lol-ranked/v1/current-lp-change-notification";

/// Your rank after a game. The client only has it while the post-game screens
/// are open.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LpChange {
    pub game_id: GameId,
    /// Such as `RANKED_FLEX_SR`.
    pub queue_type: String,
    /// Such as `GOLD`.
    pub tier: String,
    /// `I` to `IV`.
    pub division: String,
    pub league_points: i64,
    /// What the game gave, or cost when it is negative. Across a promotion it is
    /// more than the points you have after it, so never work out the old points
    /// from the two.
    pub league_points_delta: i64,
}

impl LpChange {
    /// `None` while the post-game screens aren't open, and after a game that
    /// wasn't ranked.
    pub async fn fetch(client: &LcuClient) -> Result<Option<Self>> {
        client.find(LP_CHANGE_PATH).await
    }
}

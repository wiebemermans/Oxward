//! The client's post-game screen, for where everyone played: the match history
//! has the lanes wrong.
//!
//! It is only there while that screen is open. The same reply holds names,
//! account codes, and a password and a token for the chat. None of that is
//! modelled.

use serde::Deserialize;

use crate::{GameId, LcuClient, Result};

pub const STATS_PATH: &str = "/lol-end-of-game/v1/eog-stats-block";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatsBlock {
    pub game_id: GameId,
    teams: Vec<Team>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Team {
    players: Vec<Player>,
}

/// A player on that screen. Who that is stays out of it, on purpose.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Player {
    /// 100 or 200.
    pub team_id: i64,
    pub champion_id: i64,
    /// The signed-in player.
    pub is_local_player: bool,
    /// `TOP`, `JUNGLE`, `MIDDLE`, `BOTTOM` or `UTILITY`, or something else or
    /// nothing in a mode without lanes.
    pub detected_team_position: String,
}

impl StatsBlock {
    /// `None` while the screen isn't open.
    pub async fn fetch(client: &LcuClient) -> Result<Option<Self>> {
        client.find(STATS_PATH).await
    }

    pub fn players(&self) -> impl Iterator<Item = &Player> {
        self.teams.iter().flat_map(|team| &team.players)
    }
}

//! match-v5: finished games.
//!
//! Served per [`Region`]. Only the fields Oxward uses are modelled; a full
//! match reply carries well over a hundred fields per player.

use std::fmt::Write as _;

use serde::Deserialize;

use crate::{Region, Result, RiotClient, segment};

/// A finished game.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Match {
    /// Who the game is.
    pub metadata: Metadata,
    /// What happened in it.
    pub info: Info,
}

/// Identifies a match.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Metadata {
    /// For example `EUW1_7012345678`.
    pub match_id: String,
}

/// The details of a match.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Info {
    /// The queue the game was played in, such as 420 for ranked solo/duo.
    pub queue_id: i64,
    /// When the game ended, in milliseconds since the Unix epoch.
    pub game_end_timestamp: i64,
    /// How long the game lasted, in seconds.
    pub game_duration: i64,
    /// The ten players.
    pub participants: Vec<Participant>,
}

/// One player's result in a match.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Participant {
    /// Who played.
    pub puuid: String,
    /// The champion played, as the numeric id the League client uses.
    pub champion_id: i64,
    /// Whether this player's team won.
    pub win: bool,
    /// Kills.
    pub kills: u32,
    /// Deaths.
    pub deaths: u32,
    /// Assists.
    pub assists: u32,
    /// True for a remake: the game ended early because someone left. Such a
    /// game says little about how the player plays.
    pub game_ended_in_early_surrender: bool,
}

impl Match {
    /// The participant with this PUUID, if they played in the match.
    pub fn participant(&self, puuid: &str) -> Option<&Participant> {
        self.info.participants.iter().find(|p| p.puuid == puuid)
    }
}

impl RiotClient {
    /// The player's latest match ids, newest first, as Riot returns them.
    /// `queue` limits them to one queue, such as 420 for ranked solo/duo.
    pub async fn match_ids(
        &self,
        region: Region,
        puuid: &str,
        count: u32,
        queue: Option<i64>,
    ) -> Result<Vec<String>> {
        let mut path = format!(
            "/lol/match/v5/matches/by-puuid/{}/ids?start=0&count={count}",
            segment(puuid)
        );
        if let Some(queue) = queue {
            let _ = write!(path, "&queue={queue}");
        }
        self.get(region, "match-v5.ids-by-puuid", &path).await
    }

    /// One finished match, with all its participants.
    pub async fn match_by_id(&self, region: Region, match_id: &str) -> Result<Match> {
        let path = format!("/lol/match/v5/matches/{}", segment(match_id));
        self.get(region, "match-v5.by-id", &path).await
    }
}

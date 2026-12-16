//! champion-mastery-v4: how much a player has played each champion.
//!
//! Served per [`Platform`].

use serde::Deserialize;

use crate::{Platform, Result, RiotClient, segment};

/// A player's mastery of one champion. Only the fields Oxward uses.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChampionMastery {
    /// The champion's numeric id, the same one the League client uses.
    pub champion_id: i64,
    /// Mastery level.
    pub champion_level: i32,
    /// Total mastery points on this champion.
    pub champion_points: i64,
}

impl RiotClient {
    /// Every champion the player has played, in one request.
    pub async fn champion_masteries(
        &self,
        platform: Platform,
        puuid: &str,
    ) -> Result<Vec<ChampionMastery>> {
        let path = format!(
            "/lol/champion-mastery/v4/champion-masteries/by-puuid/{}",
            segment(puuid)
        );
        self.get(platform, "champion-mastery-v4.by-puuid", &path)
            .await
    }
}

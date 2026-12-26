//! league-v4: a player's ranked standing.
//!
//! Served per [`Platform`].

use serde::Deserialize;

use crate::{Platform, Result, RiotClient, segment};

/// The `queue_type` of the solo/duo ladder.
pub const RANKED_SOLO: &str = "RANKED_SOLO_5x5";
/// The `queue_type` of the flex ladder.
pub const RANKED_FLEX: &str = "RANKED_FLEX_SR";

/// A player's standing in one ranked queue. Only the fields Oxward uses.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LeagueEntry {
    /// Which ladder: [`RANKED_SOLO`], [`RANKED_FLEX`] or another queue.
    pub queue_type: String,
    /// For example `PLATINUM`.
    pub tier: String,
    /// The division within the tier, for example `IV`.
    pub rank: String,
    /// League points within the division.
    pub league_points: i32,
    /// Ranked wins this season.
    pub wins: u32,
    /// Ranked losses this season.
    pub losses: u32,
}

/// The queue id of ranked flex.
pub const FLEX_QUEUE_ID: i64 = 440;

/// The entry to show while playing `queue_id`: that queue's rank, or else the
/// other one's, since any rank says more than none. Solo/duo goes first in a
/// queue without ranks. Other ladders (such as `CHERRY`) are ignored.
pub fn for_queue(entries: &[LeagueEntry], queue_id: Option<i64>) -> Option<&LeagueEntry> {
    let order = match queue_id {
        Some(FLEX_QUEUE_ID) => [RANKED_FLEX, RANKED_SOLO],
        _ => [RANKED_SOLO, RANKED_FLEX],
    };
    order
        .into_iter()
        .find_map(|queue| entries.iter().find(|entry| entry.queue_type == queue))
}

impl RiotClient {
    /// All ranked entries of a player. An unranked player gets an empty list.
    pub async fn league_entries(
        &self,
        platform: Platform,
        puuid: &str,
    ) -> Result<Vec<LeagueEntry>> {
        let path = format!("/lol/league/v4/entries/by-puuid/{}", segment(puuid));
        self.get(platform, "league-v4.entries-by-puuid", &path)
            .await
    }
}

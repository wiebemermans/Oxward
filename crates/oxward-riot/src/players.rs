//! What Oxward shows about one player, and the cached lookups behind it.
//!
//! A lookup starts from a Riot ID that the League client shows. The client's
//! own puuid is not accepted by the Riot API, so account-v1 turns the Riot ID
//! into the API's puuid first. Only call this for players the game shows by
//! name.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use tracing::debug;

use crate::cache::TtlCache;
use crate::league::{self, LeagueEntry};
use crate::mastery::ChampionMastery;
use crate::matches::Match;
use crate::{Error, Platform, Result, RiotClient};

/// How many of the newest games make up a player's form. These load first, and
/// for an enemy in a game nothing older does.
pub const FORM_GAMES: u32 = 5;

/// How many recent games an ally's results on a champion come from. match-v5
/// can't filter by champion, so every game costs a request. Five players
/// nobody looked up before take about 85 on the match host (account, match
/// ids, 15 matches each), which fits a development key's 100 per 2 minutes;
/// 20 games would not. The enemies of a game get [`FORM_GAMES`], because ten
/// players with 15 games each would take 170.
pub const RECENT_GAMES: u32 = 15;

const ACCOUNT_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const RANK_TTL: Duration = Duration::from_secs(10 * 60);
const MASTERY_TTL: Duration = Duration::from_secs(10 * 60);
const MATCH_IDS_TTL: Duration = Duration::from_secs(5 * 60);
/// A finished match never changes.
const MATCH_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Enough for a few champ selects in a row, small enough not to matter.
const PLAYERS_CAPACITY: usize = 100;
const MATCHES_CAPACITY: usize = 300;

/// A player's name as the game shows it: `game_name#tag_line`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RiotId {
    pub game_name: String,
    pub tag_line: String,
}

impl RiotId {
    pub fn new(game_name: impl Into<String>, tag_line: impl Into<String>) -> Self {
        Self {
            game_name: game_name.into(),
            tag_line: tag_line.into(),
        }
    }

    /// Riot IDs ignore case, so the cache does too.
    fn key(&self) -> String {
        self.to_string().to_lowercase()
    }
}

// `Debug` ends up in logs, so it hides the name; `Display` is for the screen.
impl fmt::Debug for RiotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RiotId(<hidden>)")
    }
}

impl fmt::Display for RiotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.game_name, self.tag_line)
    }
}

/// One finished game, from the player's point of view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameResult {
    pub champion_id: i64,
    pub win: bool,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
}

/// Average results on one champion.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChampionStats {
    pub games: u32,
    pub wins: u32,
    pub kills: f32,
    pub deaths: f32,
    pub assists: f32,
}

/// What Oxward knows about one player. Filled in stages: rank and mastery
/// first, recent games later.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerInfo {
    /// Solo/duo and flex entries (empty when unranked in both). `None`: the
    /// ranks didn't load, so say nothing rather than "unranked". See
    /// [`rank`](Self::rank).
    pub ranks: Option<Vec<LeagueEntry>>,
    /// Mastery per champion id. One request covers every champion, so a new
    /// hover needs no new request.
    pub masteries: HashMap<i64, ChampionMastery>,
    /// The last games in the queue asked for, newest first, without
    /// remakes: [`FORM_GAMES`] at first, [`RECENT_GAMES`] later. `None` until
    /// loaded.
    pub recent: Option<Vec<GameResult>>,
}

impl PlayerInfo {
    /// The rank to show while playing `queue` (see [`league::for_queue`]):
    /// `Some(None)` when unranked, `None` when the ranks didn't load.
    pub fn rank(&self, queue: Option<i64>) -> Option<Option<&LeagueEntry>> {
        self.ranks.as_deref().map(|e| league::for_queue(e, queue))
    }

    pub fn mastery(&self, champion_id: i64) -> Option<&ChampionMastery> {
        self.masteries.get(&champion_id)
    }

    /// Averages over the recent games on `champion_id`, if any.
    pub fn champion_stats(&self, champion_id: i64) -> Option<ChampionStats> {
        let games: Vec<&GameResult> = self
            .recent
            .as_deref()?
            .iter()
            .filter(|g| g.champion_id == champion_id)
            .collect();
        if games.is_empty() {
            return None;
        }
        let n = games.len() as f32;
        let average =
            |f: fn(&GameResult) -> u32| games.iter().map(|g| f(g) as f32).sum::<f32>() / n;
        Some(ChampionStats {
            games: u32::try_from(games.len()).unwrap_or(u32::MAX),
            wins: u32::try_from(games.iter().filter(|g| g.win).count()).unwrap_or(u32::MAX),
            kills: average(|g| g.kills),
            deaths: average(|g| g.deaths),
            assists: average(|g| g.assists),
        })
    }
}

/// Looks players up, with a cache per kind of data so that a requeue, a
/// premade (who share matches) or a new hover costs few or no requests.
#[derive(Debug)]
pub struct PlayerLookup {
    client: RiotClient,
    platform: Platform,
    /// Riot ID key → API puuid.
    puuids: TtlCache<String, String>,
    ranks: TtlCache<String, Vec<LeagueEntry>>,
    masteries: TtlCache<String, HashMap<i64, ChampionMastery>>,
    /// (puuid, queue) → match ids, newest first.
    match_ids: TtlCache<(String, Option<i64>), Vec<String>>,
    /// Match id → the match, trimmed to what Oxward reads.
    matches: TtlCache<String, Match>,
}

impl PlayerLookup {
    pub fn new(client: RiotClient, platform: Platform) -> Self {
        Self {
            client,
            platform,
            puuids: TtlCache::new(PLAYERS_CAPACITY),
            ranks: TtlCache::new(PLAYERS_CAPACITY),
            masteries: TtlCache::new(PLAYERS_CAPACITY),
            match_ids: TtlCache::new(PLAYERS_CAPACITY),
            matches: TtlCache::new(MATCHES_CAPACITY),
        }
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// Rank and mastery: the quick part, about three requests for a player
    /// not seen before.
    ///
    /// Fails if the player can't be found or the key is rejected. Any other
    /// failure of rank or mastery leaves that part empty.
    pub async fn basics(&mut self, id: &RiotId) -> Result<PlayerInfo> {
        let puuid = self.puuid(id).await?;
        let ranks = match self.ranks.get(&puuid) {
            Some(ranks) => Some(ranks.clone()),
            None => match self.client.league_entries(self.platform, &puuid).await {
                Ok(entries) => {
                    // Only the two Summoner's Rift ranks are shown.
                    let ranks: Vec<LeagueEntry> = entries
                        .into_iter()
                        .filter(|e| {
                            [league::RANKED_SOLO, league::RANKED_FLEX]
                                .contains(&e.queue_type.as_str())
                        })
                        .collect();
                    self.ranks.insert(puuid.clone(), ranks.clone(), RANK_TTL);
                    Some(ranks)
                }
                Err(e) if e.is_unauthorized() => return Err(e),
                Err(e) => {
                    debug!("no rank for a player: {e}");
                    None
                }
            },
        };
        let masteries = match self.masteries.get(&puuid) {
            Some(masteries) => masteries.clone(),
            None => match self.client.champion_masteries(self.platform, &puuid).await {
                Ok(list) => {
                    let map: HashMap<i64, ChampionMastery> =
                        list.into_iter().map(|m| (m.champion_id, m)).collect();
                    self.masteries
                        .insert(puuid.clone(), map.clone(), MASTERY_TTL);
                    map
                }
                Err(e) if e.is_unauthorized() => return Err(e),
                Err(e) => {
                    debug!("no mastery for a player: {e}");
                    HashMap::new()
                }
            },
        };
        Ok(PlayerInfo {
            ranks,
            masteries,
            recent: None,
        })
    }

    /// The last `count` games in `queue` (any queue for `None`), at most
    /// [`RECENT_GAMES`]: one request for the list plus one per match not
    /// cached yet.
    ///
    /// Of the older ones, up to [`RECENT_GAMES`], those that happen to be
    /// cached come along for free, also past one that isn't, so a gap in the
    /// cache doesn't hide what is behind it. With more than `count` new
    /// games, the result skips the older of those: it is then not an unbroken
    /// run of games until they are loaded too.
    pub async fn recent(
        &mut self,
        id: &RiotId,
        queue: Option<i64>,
        count: u32,
    ) -> Result<Vec<GameResult>> {
        let puuid = self.puuid(id).await?;
        let ids_key = (puuid.clone(), queue);
        let ids = match self.match_ids.get(&ids_key) {
            Some(ids) => ids.clone(),
            None => {
                let region = self.platform.match_region();
                let ids = self
                    .client
                    .match_ids(region, &puuid, RECENT_GAMES, queue)
                    .await?;
                self.match_ids.insert(ids_key, ids.clone(), MATCH_IDS_TTL);
                ids
            }
        };

        let mut games = Vec::with_capacity(ids.len());
        for (n, match_id) in (0u32..).zip(&ids) {
            if self.matches.get(match_id.as_str()).is_none() {
                if n >= count {
                    continue;
                }
                let region = self.platform.match_region();
                match self.client.match_by_id(region, match_id).await {
                    Ok(game) => self.matches.insert(match_id.clone(), game, MATCH_TTL),
                    Err(e) if e.is_unauthorized() => return Err(e),
                    Err(e) => {
                        debug!("skipping a match that didn't load: {e}");
                        continue;
                    }
                }
            }
            let Some(game) = self.matches.get(match_id.as_str()) else {
                continue;
            };
            // Remakes say nothing about form.
            let played = game.participant(&puuid);
            if let Some(p) = played.filter(|p| !p.game_ended_in_early_surrender) {
                games.push(GameResult {
                    champion_id: p.champion_id,
                    win: p.win,
                    kills: p.kills,
                    deaths: p.deaths,
                    assists: p.assists,
                });
            }
        }
        Ok(games)
    }

    async fn puuid(&mut self, id: &RiotId) -> Result<String> {
        let key = id.key();
        if let Some(puuid) = self.puuids.get(&key) {
            return Ok(puuid.clone());
        }
        let account = self
            .client
            .account_by_riot_id(self.platform.account_region(), &id.game_name, &id.tag_line)
            .await?;
        if account.puuid.is_empty() {
            return Err(Error::NotFound {
                endpoint: "account-v1.by-riot-id",
            });
        }
        self.puuids.insert(key, account.puuid.clone(), ACCOUNT_TTL);
        Ok(account.puuid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(champion_id: i64, win: bool, k: u32, d: u32, a: u32) -> GameResult {
        GameResult {
            champion_id,
            win,
            kills: k,
            deaths: d,
            assists: a,
        }
    }

    #[test]
    fn champion_stats_average_the_games_on_that_champion() {
        let info = PlayerInfo {
            recent: Some(vec![
                game(103, true, 6, 2, 8),
                game(222, false, 1, 9, 1),
                game(103, false, 7, 4, 9),
            ]),
            ..PlayerInfo::default()
        };
        let stats = info.champion_stats(103).unwrap();
        assert_eq!((stats.games, stats.wins), (2, 1));
        assert!((stats.kills - 6.5).abs() < 1e-6);
        assert!((stats.deaths - 3.0).abs() < 1e-6);
        assert!((stats.assists - 8.5).abs() < 1e-6);
        assert!(info.champion_stats(1).is_none());
        assert!(PlayerInfo::default().champion_stats(103).is_none());
    }

    #[test]
    fn riot_ids_ignore_case_in_the_cache() {
        assert_eq!(
            RiotId::new("Ferris", "EUW").key(),
            RiotId::new("fERRIS", "euw").key()
        );
        assert_eq!(RiotId::new("Ferris", "EUW").to_string(), "Ferris#EUW");
    }

    #[tokio::test]
    async fn debug_never_shows_who_was_looked_up() {
        let id = RiotId::new("Alice", "EUW1");
        assert_eq!(format!("{id:?}"), "RiotId(<hidden>)");

        let mut puuids = TtlCache::new(PLAYERS_CAPACITY);
        puuids.insert(id.key(), "p-alice".to_owned(), ACCOUNT_TTL);
        assert_eq!(
            format!("{puuids:?}"),
            "TtlCache { entries: 1, capacity: 100 }"
        );
    }
}

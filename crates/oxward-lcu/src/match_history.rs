//! Your finished games, from the client's match history.
//!
//! The replies hold the name and the account code of all ten players, also of
//! those who hid their name, and don't say who did. So nothing here models who
//! a player is: a [`Participant`] is a number, a team and a champion.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};

use crate::gameflow::is_clash;
use crate::{Error, GameId, LcuClient, Result};

const LIST_PATH: &str = "/lol-match-history/v1/products/lol/current-summoner/matches";
const GAMES_PATH: &str = "/lol-match-history/v1/games";
const TIMELINES_PATH: &str = "/lol-match-history/v1/game-timelines";

/// What the client calls a kill, a building that fell, and a dragon or another
/// big monster, in [`Event::kind`].
pub const CHAMPION_KILL: &str = "CHAMPION_KILL";
pub const BUILDING_KILL: &str = "BUILDING_KILL";
pub const MONSTER_KILL: &str = "ELITE_MONSTER_KILL";

/// The summoner spell that junglers take.
const SMITE: i64 = 11;

/// Your last 20 games, of all modes, with in each only your own row. The client
/// may keep answering with the same list after a new game, so look for the game
/// that just ended with [`game`].
pub async fn list(client: &LcuClient) -> Result<Vec<Game>> {
    let list: List = client.get(LIST_PATH).await?;
    Ok(list.games.games)
}

/// One game, with all its players.
pub async fn game(client: &LcuClient, id: GameId) -> Result<Game> {
    by_id(client, GAMES_PATH, id).await
}

/// What happened in a game, minute by minute.
pub async fn timeline(client: &LcuClient, id: GameId) -> Result<Timeline> {
    by_id(client, TIMELINES_PATH, id).await
}

/// The errors name the path without the id.
async fn by_id<T: for<'de> Deserialize<'de>>(
    client: &LcuClient,
    path: &str,
    id: GameId,
) -> Result<T> {
    let reply = client.get(&format!("{path}/{}", id.number())).await;
    reply.map_err(|e| match e {
        Error::Status { status, .. } => Error::Status {
            path: path.to_owned(),
            status,
        },
        Error::Http(e) => Error::Http(e.without_url()),
        other => other,
    })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct List {
    games: Games,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Games {
    games: Vec<Game>,
}

/// A finished game.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Game {
    pub game_id: GameId,
    /// When it started, in milliseconds since 1970.
    pub game_creation: i64,
    /// The same to read, in UTC: `2027-01-01T18:06:58.994Z`.
    pub game_creation_date: String,
    /// In seconds.
    pub game_duration: i64,
    /// Such as `16.24.846.9498`.
    pub game_version: String,
    /// Such as `CLASSIC` or `ARAM`.
    pub game_mode: String,
    game_type: String,
    pub queue_id: i64,
    pub map_id: i64,
    end_of_game_result: String,
    /// All ten, or only you in the [`list`].
    pub participants: Vec<Participant>,
}

impl Game {
    /// Whether the game was stopped early, as when somebody never showed up.
    /// Nobody won or lost it.
    pub fn is_remake(&self) -> bool {
        let stopped = |p: &Participant| p.stats.game_ended_in_early_surrender;
        self.end_of_game_result.starts_with("Abort") || self.participants.iter().any(stopped)
    }

    /// Whether the players set it up themselves, as in the practice tool.
    pub fn is_custom(&self) -> bool {
        let says_so = self.game_type == "CUSTOM_GAME" && !is_clash(self.queue_id);
        says_so || self.queue_id <= 0
    }

    /// The team of the player with this number. `None` for 0, which the client
    /// has where it wasn't a player.
    fn team_of(&self, participant: i64) -> Option<i64> {
        let mut players = self.participants.iter();
        let player = players.find(|p| p.participant_id == participant && participant > 0);
        player.map(|p| p.team_id)
    }
}

/// A player in one game. Who that is stays out of it, on purpose.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Participant {
    /// Their number, 1 to 10, in this game only.
    pub participant_id: i64,
    /// 100 or 200.
    pub team_id: i64,
    pub champion_id: i64,
    spell1_id: i64,
    spell2_id: i64,
    pub stats: Stats,
}

impl Participant {
    /// Whether they took the spell of a jungler.
    pub fn has_smite(&self) -> bool {
        self.spell1_id == SMITE || self.spell2_id == SMITE
    }
}

/// How a player did, at the end of the game.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stats {
    pub win: bool,
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub champ_level: i64,
    pub gold_earned: i64,
    /// Without the monsters of the jungle.
    pub total_minions_killed: i64,
    /// The monsters of the jungle.
    pub neutral_minions_killed: i64,
    pub vision_score: i64,
    pub perk_primary_style: i64,
    pub perk_sub_style: i64,
    perk0: i64,
    perk1: i64,
    perk2: i64,
    perk3: i64,
    perk4: i64,
    perk5: i64,
    game_ended_in_early_surrender: bool,
}

impl Stats {
    /// The runes, with the keystone first. The client leaves out the stat
    /// shards, and has 0 for a rune that isn't there, as in some modes.
    pub fn runes(&self) -> [i64; 6] {
        [
            self.perk0, self.perk1, self.perk2, self.perk3, self.perk4, self.perk5,
        ]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Timeline {
    /// One for the start, one for every minute and one for the end.
    pub frames: Vec<Frame>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Frame {
    /// In milliseconds since the start of the game.
    pub timestamp: i64,
    /// What every player has at that moment.
    #[serde(rename = "participantFrames", deserialize_with = "values")]
    pub players: Vec<PlayerFrame>,
    /// What happened since the frame before.
    pub events: Vec<Event>,
}

/// The client has them by number: `{"1": {...}, "2": {...}}`.
fn values<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<PlayerFrame>, D::Error> {
    let by_number = BTreeMap::<String, PlayerFrame>::deserialize(deserializer)?;
    Ok(by_number.into_values().collect())
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerFrame {
    pub participant_id: i64,
    /// All gold so far, also what is spent.
    pub total_gold: i64,
    pub xp: i64,
    pub level: i64,
    pub minions_killed: i64,
    pub jungle_minions_killed: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Event {
    /// [`CHAMPION_KILL`], [`BUILDING_KILL`] or [`MONSTER_KILL`].
    #[serde(rename = "type")]
    pub kind: String,
    /// In milliseconds since the start of the game.
    pub timestamp: i64,
    /// 0 when it wasn't a player, such as for a tower that minions took.
    pub killer_id: i64,
    pub victim_id: i64,
    pub assisting_participant_ids: Vec<i64>,
    /// Only of a building: the team that lost it.
    team_id: i64,
    /// `TOWER_BUILDING` or `INHIBITOR_BUILDING`.
    pub building_type: String,
    /// `DRAGON`, `BARON_NASHOR`, `RIFTHERALD`, `HORDE` (a voidgrub), ...
    pub monster_type: String,
    /// Which dragon: `FIRE_DRAGON`, `ELDER_DRAGON`, ...
    pub monster_sub_type: String,
}

impl Event {
    /// The team that it was good for: that killed the player or the monster, or
    /// took the building. `None` when nobody did, as for a player who died to a
    /// tower.
    pub fn scored_by(&self, game: &Game) -> Option<i64> {
        if self.kind == BUILDING_KILL {
            return match self.team_id {
                100 => Some(200),
                200 => Some(100),
                _ => None,
            };
        }
        // Now and then a monster has no killer, but does have who helped.
        let helped = self.assisting_participant_ids.first();
        let team = |participant: &i64| game.team_of(*participant);
        team(&self.killer_id).or_else(|| helped.and_then(team))
    }
}

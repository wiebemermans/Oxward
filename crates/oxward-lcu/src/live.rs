//! The game's own "Live Client Data API".
//!
//! While a game runs, the game process serves HTTPS on `127.0.0.1:2999`, with
//! no password. It is a different server from the League Client's: it only
//! exists during a game, and during the loading screen it refuses connections
//! or answers 404.
//!
//! Only the fields Oxward uses are modelled; everything else is ignored, and
//! missing fields fall back to defaults, because Riot adds and renames fields
//! without notice. Respawn timers, ward score, runes and summoner spells are
//! left out on purpose: Riot's policy forbids cooldown tracking, and Oxward
//! shows nothing the player couldn't see.
//!
//! A streamer mode setting hides other players' names, and the game then puts
//! champion names where names belong. Oxward treats those players as hidden
//! and never tries to work out who they are.

use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::client::{check_status, parse};
use crate::{Result, tls};

pub const PLAYER_LIST_PATH: &str = "/liveclientdata/playerlist";
pub const ACTIVE_PLAYER_NAME_PATH: &str = "/liveclientdata/activeplayername";

/// Where the game listens. The port is fixed.
const BASE_URL: &str = "https://127.0.0.1:2999";

/// The server is on this PC and gets polled, so give up quickly.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

/// What `rawChampionName` puts in front of the champion key.
const RAW_CHAMPION_PREFIX: &str = "game_character_displayname_";

/// HTTP client for the game's local API.
///
/// The game's certificate comes from the same Riot root as the League
/// Client's, so this uses the same pinned connector. Which host names that
/// certificate lists is undocumented and has not been checked against a
/// running game yet. If `127.0.0.1` isn't one of them, every request fails
/// with [`Error::is_certificate_problem`](crate::Error::is_certificate_problem).
#[derive(Clone, Debug)]
pub struct LiveClient {
    http: reqwest::Client,
    base_url: String,
}

impl LiveClient {
    pub fn new() -> Result<Self> {
        Self::with_base_url(BASE_URL)
    }

    /// A client for another address, so tests can run a fake server.
    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self> {
        let http = reqwest::Client::builder()
            // Trust only Riot's pinned root; see the `tls` module.
            .tls_backend_preconfigured(tls::connector()?)
            .no_proxy()
            // The game has no reason to send us anywhere else.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        Ok(Self {
            http,
            base_url: base_url.into(),
        })
    }

    /// `GET`s a path such as [`PLAYER_LIST_PATH`]. Non-2xx replies, redirects
    /// included, become [`Error::Status`](crate::Error::Status).
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let url = format!("{}{}", self.base_url, path);
        let response = self.http.get(url).send().await?;
        parse(check_status(response, path)?).await
    }

    /// Everyone in the game. An empty reply reads as no players.
    pub async fn player_list(&self) -> Result<Vec<Player>> {
        let players: Option<Vec<Player>> = self.get(PLAYER_LIST_PATH).await?;
        Ok(players.unwrap_or_default())
    }

    /// The name of the player at this PC.
    pub async fn active_player_name(&self) -> Result<String> {
        self.get(ACTIVE_PLAYER_NAME_PATH).await
    }
}

/// One player in the game.
///
/// The reply also has `riotId` and `summonerName`. They are not modelled: one
/// source for a name means one place to hide it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Player {
    pub riot_id_game_name: String,
    pub riot_id_tag_line: String,
    /// In the game's language, such as `Wukong`.
    pub champion_name: String,
    /// Carries the language-independent key; see [`Player::champion_key`].
    pub raw_champion_name: String,
    /// `ORDER` or `CHAOS`.
    pub team: String,
    /// `TOP`, `JUNGLE`, `MIDDLE`, `BOTTOM`, `UTILITY` or empty.
    pub position: String,
    pub level: i64,
    pub is_dead: bool,
    pub is_bot: bool,
    pub scores: Scores,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Scores {
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub creep_score: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    /// Capital `ID` in the reply, unlike the camel case elsewhere.
    #[serde(rename = "itemID")]
    pub item_id: i64,
    pub display_name: String,
    pub slot: i64,
    pub count: i64,
}

impl Player {
    /// Whether the game shows this player's name: a person with a full Riot
    /// ID whose name isn't the champion they play.
    ///
    /// The last rule catches streamer mode. It also hides a real player who is
    /// named after their champion; that is the safe side to err on. The exact
    /// shape of a streamer-mode reply still has to be confirmed with a
    /// recording.
    pub fn name_visible(&self) -> bool {
        let name = self.riot_id_game_name.trim().to_lowercase();
        let is_champion = |champion: &str| champion.trim().to_lowercase() == name;
        !self.is_bot
            && !name.is_empty()
            && !self.riot_id_tag_line.trim().is_empty()
            && !is_champion(&self.champion_name)
            && !self.champion_key().is_some_and(is_champion)
    }

    /// Whether Oxward may look this player up on the Riot API: only when the
    /// game shows their full Riot ID. The one gate for lookups.
    pub fn lookup_allowed(&self) -> bool {
        self.name_visible()
    }

    /// `name#tag`, only when the game shows it.
    pub fn riot_id(&self) -> Option<String> {
        self.name_visible()
            .then(|| format!("{}#{}", self.riot_id_game_name, self.riot_id_tag_line))
    }

    /// The champion's key, such as `MonkeyKing`, whatever the game's language.
    /// `None` if the reply doesn't have the expected shape.
    pub fn champion_key(&self) -> Option<&str> {
        // Strip the prefix rather than split at the last `_`: some keys, such
        // as `Jade_Annie`, contain one.
        self.raw_champion_name
            .strip_prefix(RAW_CHAMPION_PREFIX)
            .filter(|key| !key.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(name: &str, tag: &str) -> Player {
        Player {
            riot_id_game_name: name.into(),
            riot_id_tag_line: tag.into(),
            champion_name: "Wukong".into(),
            raw_champion_name: "game_character_displayname_MonkeyKing".into(),
            ..Player::default()
        }
    }

    fn assert_hidden(player: &Player) {
        assert!(!player.name_visible(), "{player:?}");
        assert!(!player.lookup_allowed(), "{player:?}");
        assert_eq!(player.riot_id(), None, "{player:?}");
    }

    #[test]
    fn a_full_riot_id_is_visible() {
        let player = player("Player1", "TAG1");
        assert!(player.name_visible());
        assert!(player.lookup_allowed());
        assert_eq!(player.riot_id().as_deref(), Some("Player1#TAG1"));
    }

    #[test]
    fn a_missing_name_or_tag_hides_the_player() {
        assert_hidden(&player("", "TAG1"));
        assert_hidden(&player("  ", "TAG1"));
        assert_hidden(&player("Player1", ""));
        assert_hidden(&player("Player1", "  "));
        assert_hidden(&Player::default());
    }

    #[test]
    fn a_champion_name_as_game_name_hides_the_player() {
        assert_hidden(&player("Wukong", "TAG1"));
        assert_hidden(&player(" wUKONG ", "TAG1"));
        // The key, which differs from the shown name for this champion.
        assert_hidden(&player("MonkeyKing", "TAG1"));
        assert_hidden(&player("monkeyking", "TAG1"));
    }

    #[test]
    fn a_bot_is_hidden_even_with_a_name() {
        let bot = Player {
            is_bot: true,
            ..player("Player1", "TAG1")
        };
        assert_hidden(&bot);
    }

    #[test]
    fn unknown_fields_are_ignored_and_missing_ones_default() {
        let player: Player = serde_json::from_str(
            r#"{"championName": "Annie", "somethingNew": {"a": 1},
                "respawnTimer": 12.5, "riotId": "Player1#TAG1",
                "summonerName": "Player1#TAG1",
                "scores": {"kills": 2, "wardScore": 3.5},
                "items": [{"itemID": 1001, "price": 300}]}"#,
        )
        .unwrap();
        assert_eq!(player.champion_name, "Annie");
        assert_eq!(player.scores.kills, 2);
        assert_eq!(player.scores.deaths, 0);
        assert_eq!(player.items[0].item_id, 1001);
        assert_eq!(player.items[0].count, 0);
        assert_eq!(player.level, 0);
        // `riotId` and `summonerName` are not a source for names.
        assert_hidden(&player);
    }

    #[test]
    fn champion_key_needs_the_prefix_and_something_after_it() {
        let key = |raw: &str| {
            let player = Player {
                raw_champion_name: raw.into(),
                ..Player::default()
            };
            player.champion_key().map(str::to_owned)
        };
        assert_eq!(
            key("game_character_displayname_MonkeyKing").as_deref(),
            Some("MonkeyKing")
        );
        assert_eq!(
            key("game_character_displayname_Jade_Annie").as_deref(),
            Some("Jade_Annie")
        );
        assert_eq!(key("game_character_displayname_"), None);
        assert_eq!(key("MonkeyKing"), None);
        assert_eq!(key(""), None);
    }
}

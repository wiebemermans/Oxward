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
//! The "Hide other players' names" setting puts champion names on the screen,
//! but the reply still carries the real Riot IDs. Only `summonerName` says what
//! the game shows. Oxward treats those players as hidden, so a name leaves this
//! module only through [`Player::shown_id`].

use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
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
/// Client's and lists `127.0.0.1` too (checked with a running game), so this
/// uses the same pinned connector. Should that change, every request fails with
/// [`Error::is_certificate_problem`](crate::Error::is_certificate_problem).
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

    /// The name of the player at this PC: their full Riot ID, or only their
    /// champion's name while other players' names are hidden.
    pub async fn active_player_name(&self) -> Result<String> {
        self.get(ACTIVE_PLAYER_NAME_PATH).await
    }
}

/// One player in the game.
///
/// The name fields are private because they can hold a name the game hides;
/// [`Player::shown_id`] is the way to read one. The reply also has `riotId`,
/// which is not modelled: it says nothing the other fields don't.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Player {
    /// The real name, even when the game hides it.
    riot_id_game_name: String,
    riot_id_tag_line: String,
    /// What the game shows: the full Riot ID, or the champion's name for a
    /// hidden player.
    summoner_name: String,
    /// In the game's language, such as `Wukong`.
    pub champion_name: String,
    /// Carries the language-independent key; see [`Player::champion_key`].
    pub raw_champion_name: String,
    /// `ORDER` or `CHAOS`.
    pub team: String,
    /// `TOP`, `JUNGLE`, `MIDDLE`, `BOTTOM`, `UTILITY`, or `NONE` as in ARAM.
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

// Keep names out of logs, above all those the game hides.
impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Player")
            .field("name_visible", &self.name_visible())
            .field("champion_name", &self.champion_name)
            .field("team", &self.team)
            .field("position", &self.position)
            .field("level", &self.level)
            .field("is_dead", &self.is_dead)
            .field("is_bot", &self.is_bot)
            .field("scores", &self.scores)
            .field("items", &self.items)
            .finish_non_exhaustive()
    }
}

impl Player {
    /// Whether the game shows this player's name: a person whose
    /// `summonerName` is exactly their full Riot ID.
    ///
    /// This asks for proof that the name is shown, instead of looking for signs
    /// that it is hidden, so an unknown shape hides the player. With hidden
    /// names it is `false` for the player at this PC too, although the game
    /// does show them their own name.
    pub fn name_visible(&self) -> bool {
        !self.is_bot
            && !self.riot_id_game_name.trim().is_empty()
            && !self.riot_id_tag_line.trim().is_empty()
            && self.summoner_name == self.full_riot_id()
    }

    /// Whether Oxward may look this player up on the Riot API: only when the
    /// game shows their full Riot ID. The one gate for lookups.
    pub fn lookup_allowed(&self) -> bool {
        self.name_visible()
    }

    /// The name and the tag, only when the game shows them. The one way out for
    /// a name.
    pub fn shown_id(&self) -> Option<(&str, &str)> {
        self.name_visible()
            .then_some((&self.riot_id_game_name, &self.riot_id_tag_line))
    }

    /// `name#tag`, only when the game shows it.
    pub fn riot_id(&self) -> Option<String> {
        self.shown_id().map(|(name, tag)| format!("{name}#{tag}"))
    }

    /// A number that keeps rows apart that look alike, to sort them the same
    /// way every time: a hash of the Riot ID, also of a hidden one. For
    /// sorting only, never to show, log or compare with anything else.
    pub fn sort_key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        (&self.riot_id_game_name, &self.riot_id_tag_line).hash(&mut hasher);
        hasher.finish()
    }

    /// Whether this is the player signed in to the client, whose Riot ID these
    /// are. It also finds them while names are hidden, when their row looks like
    /// everyone else's.
    ///
    /// Only ever ask this about the signed-in player's own ID. For any other,
    /// the answer would tell who a hidden player is.
    pub fn is_account(&self, game_name: &str, tag_line: &str) -> bool {
        let same = |a: &str, b: &str| !a.is_empty() && a.to_lowercase() == b.to_lowercase();
        !self.is_bot
            && same(&self.riot_id_game_name, game_name)
            && same(&self.riot_id_tag_line, tag_line)
    }

    /// `name#tag`, even for a hidden player, so never hand it out unchecked.
    fn full_riot_id(&self) -> String {
        format!("{}#{}", self.riot_id_game_name, self.riot_id_tag_line)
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

    /// A player whose name the game shows, on Wukong.
    fn player(name: &str, tag: &str) -> Player {
        Player {
            riot_id_game_name: name.into(),
            riot_id_tag_line: tag.into(),
            summoner_name: format!("{name}#{tag}"),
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
    fn a_real_riot_id_the_game_does_not_show_stays_hidden() {
        // The champion's name is what "Hide other players' names" gives. The
        // others are shapes no recording has, so they count as hidden.
        for shown in [
            "Wukong",
            "MonkeyKing",
            "",
            "Player1",
            "Player1#",
            "Player1#TAG2",
            "player1#tag1",
            "Player2#TAG1",
        ] {
            assert_hidden(&Player {
                summoner_name: shown.into(),
                ..player("Player1", "TAG1")
            });
        }
    }

    #[test]
    fn the_sort_key_tells_hidden_players_apart() {
        let hidden = |name: &str, tag: &str| {
            Player {
                summoner_name: "Wukong".into(),
                ..player(name, tag)
            }
            .sort_key()
        };
        assert_eq!(hidden("Player1", "TAG1"), hidden("Player1", "TAG1"));
        assert_ne!(hidden("Player1", "TAG1"), hidden("Player2", "TAG1"));
        assert_ne!(hidden("Player1", "TAG1"), hidden("Player1", "TAG2"));
    }

    #[test]
    fn a_player_named_after_their_champion_follows_the_same_rule() {
        let shown = player("Wukong", "TAG1");
        assert_eq!(shown.riot_id().as_deref(), Some("Wukong#TAG1"));
        assert_hidden(&Player {
            summoner_name: "Wukong".into(),
            ..shown
        });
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
        // `riotId` and `summonerName` alone are no source for a name.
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

    #[test]
    fn debug_never_shows_a_name() {
        let shown = player("Alice", "EUW1");
        let hidden = Player {
            summoner_name: "Wukong".into(),
            ..shown.clone()
        };
        for player in [shown, hidden] {
            let text = format!("{player:?}");
            assert!(!text.contains("Alice") && !text.contains("EUW1"));
            assert!(text.contains("Wukong"));
        }
    }

    #[test]
    fn finds_the_signed_in_player_even_with_hidden_names() {
        let hidden = Player {
            summoner_name: "Wukong".into(),
            ..player("Alice", "EUW1")
        };
        assert_eq!(hidden.shown_id(), None);
        assert!(hidden.is_account("Alice", "EUW1"));
        // Riot IDs ignore case.
        assert!(hidden.is_account("ALICE", "euw1"));
        assert!(!hidden.is_account("Alice", "NA1"));
        assert!(!hidden.is_account("Bob", "EUW1"));
        // Unknown on either side is nobody.
        assert!(!hidden.is_account("", ""));
        assert!(!Player::default().is_account("", ""));
        let shown = player("Alice", "EUW1");
        assert_eq!(shown.shown_id(), Some(("Alice", "EUW1")));
    }
}

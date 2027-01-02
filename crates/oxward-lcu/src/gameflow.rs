//! What is being played: the client's gameflow session.
//!
//! Its reply also lists both teams with the PUUIDs and summoner ids of all ten
//! players, even those whose names the game hides. They are left out of the
//! model on purpose: using them would be working out who a hidden player is.

use serde::Deserialize;

use crate::GameId;

pub const SESSION_PATH: &str = "/lol-gameflow/v1/session";

/// Clash, on Summoner's Rift and on the Howling Abyss.
const CLASH: [i64; 2] = [700, 720];

/// Whether this is a queue of Clash. The client calls those games custom, but
/// the players didn't set them up.
pub(crate) fn is_clash(queue: i64) -> bool {
    CLASH.contains(&queue)
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    game_data: GameData,
    map: Map,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GameData {
    game_id: GameId,
    is_custom_game: bool,
    queue: Queue,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Queue {
    id: i64,
    game_mode: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Map {
    id: i64,
    game_mode: String,
}

impl Session {
    /// The game going on. Already there near the end of champ select, and still
    /// there on the post-game screens and sometimes after it, back in the lobby.
    pub fn game_id(&self) -> Option<GameId> {
        Some(self.game_data.game_id).filter(|id| id.is_game())
    }

    /// Whether the players set the game up themselves, as in the practice tool.
    pub fn is_custom(&self) -> bool {
        self.game_data.is_custom_game && !is_clash(self.game_data.queue.id)
    }

    /// The queue, such as 420 (ranked solo/duo) or 450 (ARAM). `None` when the
    /// client doesn't say, as in a lobby without a queue (-1).
    pub fn queue(&self) -> Option<i64> {
        let id = self.game_data.queue.id;
        (id > 0).then_some(id)
    }

    /// The mode, such as `CLASSIC` or `ARAM`; empty when the client doesn't
    /// say. The queue's, or the map's for a game without a queue.
    pub fn mode(&self) -> &str {
        match self.game_data.queue.game_mode.as_str() {
            "" => &self.map.game_mode,
            mode => mode,
        }
    }

    /// The map, such as 11 (Summoner's Rift) or 12 (Howling Abyss). `None`
    /// when the client doesn't say.
    pub fn map(&self) -> Option<i64> {
        (self.map.id > 0).then_some(self.map.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(json: &str) -> Session {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn reads_the_queue_the_mode_and_the_map() {
        let aram = session(
            r#"{"phase": "InProgress", "map": {"gameMode": "KIWI", "id": 12},
                "gameData": {"queue": {"id": 2400, "gameMode": "KIWI", "type": "KIWI"}}}"#,
        );
        assert_eq!((aram.queue(), aram.mode()), (Some(2400), "KIWI"));
        assert_eq!(aram.map(), Some(12));

        let no_queue = session(
            r#"{"map": {"gameMode": "CLASSIC"}, "gameData": {"queue": {"id": -1, "gameMode": ""}}}"#,
        );
        assert_eq!((no_queue.queue(), no_queue.mode()), (None, "CLASSIC"));

        let empty = session("{}");
        assert_eq!((empty.queue(), empty.mode()), (None, ""));
        assert_eq!(empty.map(), None);
        // A lobby without a game mode yet.
        assert_eq!(session(r#"{"map": {"id": 0}}"#).map(), None);
    }

    #[test]
    fn knows_the_game_and_whether_the_players_made_it() {
        let drafted = session(r#"{"gameData": {"gameId": 7000000001, "queue": {"id": 400}}}"#);
        assert_eq!(drafted.game_id(), Some(GameId::new(7_000_000_001)));
        assert!(!drafted.is_custom());
        // The id leads to all ten players.
        assert!(!format!("{drafted:?}").contains("7000000001"));

        // A custom game on the Rift is in the same mode as a drafted one.
        let custom = session(
            r#"{"map": {"gameMode": "CLASSIC"}, "gameData": {"gameId": 0, "isCustomGame": true}}"#,
        );
        assert!(custom.is_custom());
        let clash = session(r#"{"gameData": {"isCustomGame": true, "queue": {"id": 720}}}"#);
        assert!(!clash.is_custom());
        assert_eq!(custom.game_id(), None);
        assert_eq!(session("{}").game_id(), None);
    }

    #[test]
    fn who_is_playing_is_not_read() {
        let session = session(
            r#"{"gameData": {"queue": {"id": 420},
                "teamOne": [{"puuid": "p-alice", "summonerId": 42, "summonerName": "Alice"}],
                "playerChampionSelections": [{"puuid": "p-alice", "championId": 103}]}}"#,
        );
        let text = format!("{session:?}");
        assert!(!text.contains("alice") && !text.contains("Alice"), "{text}");
    }
}

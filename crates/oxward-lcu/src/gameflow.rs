//! What is being played: the client's gameflow session.
//!
//! Its reply also lists both teams with the PUUIDs and summoner ids of all ten
//! players, even those whose names the game hides. They are left out of the
//! model on purpose: using them would be working out who a hidden player is.

use serde::Deserialize;

pub const SESSION_PATH: &str = "/lol-gameflow/v1/session";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    game_data: GameData,
    map: Map,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct GameData {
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

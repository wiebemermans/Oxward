//! Who is signed in to the client.

use std::fmt;

use serde::Deserialize;

use crate::{LcuClient, Result};

const CURRENT_SUMMONER_PATH: &str = "/lol-summoner/v1/current-summoner";

/// The signed-in account: its Riot ID and its account code.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CurrentSummoner {
    pub game_name: String,
    pub tag_line: String,
    pub puuid: String,
}

// Every field says who it is: keep them out of logs.
impl fmt::Debug for CurrentSummoner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CurrentSummoner(<hidden>)")
    }
}

impl CurrentSummoner {
    /// Asks the client. It answers 404 until someone is signed in.
    pub async fn fetch(client: &LcuClient) -> Result<Self> {
        client.get(CURRENT_SUMMONER_PATH).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_riot_id_and_never_prints_it() {
        let me: CurrentSummoner = serde_json::from_str(
            r#"{"gameName": "Alice", "tagLine": "EUW1", "puuid": "p-alice", "summonerLevel": 30}"#,
        )
        .unwrap();
        assert_eq!((&*me.game_name, &*me.tag_line), ("Alice", "EUW1"));
        assert_eq!(me.puuid, "p-alice");
        assert_eq!(format!("{me:?}"), "CurrentSummoner(<hidden>)");
    }
}

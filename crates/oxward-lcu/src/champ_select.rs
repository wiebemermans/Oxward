//! Champ select data as the client reports it.
//!
//! Only the fields Oxward uses are modelled; everything else is ignored, and
//! missing fields fall back to defaults, because Riot adds and renames fields
//! without notice.
//!
//! Players the game hides (for example the enemy team, or allies with
//! anonymous champ select) arrive without a name. Oxward shows them as hidden
//! and never tries to work out who they are: Riot's policy forbids that.

use std::collections::HashMap;

use serde::Deserialize;

use crate::{LcuClient, Result};

pub const SESSION_PATH: &str = "/lol-champ-select/v1/session";
pub const CHAMPION_SUMMARY_PATH: &str = "/lol-game-data/assets/v1/champion-summary.json";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    pub local_player_cell_id: i64,
    /// The queue being played, such as 420 (ranked solo/duo) or 450 (ARAM).
    /// 0 when the client doesn't say.
    pub queue_id: i64,
    pub my_team: Vec<Player>,
    pub their_team: Vec<Player>,
    pub timer: Timer,
    pub bans: Bans,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Player {
    pub cell_id: i64,
    pub champion_id: i64,
    pub champion_pick_intent: i64,
    pub assigned_position: String,
    pub game_name: String,
    pub tag_line: String,
    pub puuid: String,
    /// `VISIBLE` or `HIDDEN`: whether the game shows this player's name.
    pub name_visibility_type: String,
}

impl Player {
    /// The locked champion, or the hovered one if nothing is locked yet.
    pub fn shown_champion(&self) -> (i64, bool) {
        if self.champion_id > 0 {
            (self.champion_id, true)
        } else {
            (self.champion_pick_intent, false)
        }
    }

    /// Whether the game shows this player's name. Anything but `VISIBLE`,
    /// including a missing or unknown visibility, counts as hidden, even if
    /// a name came along.
    pub fn name_visible(&self) -> bool {
        self.name_visibility_type == "VISIBLE" && !self.game_name.is_empty()
    }

    /// Whether Oxward may look this player up on the Riot API: only when the
    /// game shows their full Riot ID.
    pub fn lookup_allowed(&self) -> bool {
        self.name_visible() && !self.tag_line.is_empty()
    }

    /// `name#tag` (or just `name`), only when the game shows it.
    pub fn riot_id(&self) -> Option<String> {
        self.name_visible().then(|| {
            if self.tag_line.is_empty() {
                self.game_name.clone()
            } else {
                format!("{}#{}", self.game_name, self.tag_line)
            }
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Timer {
    /// `PLANNING`, `BAN_PICK`, `FINALIZATION`, `GAME_STARTING`, ...
    pub phase: String,
    pub adjusted_time_left_in_phase: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Bans {
    pub my_team_bans: Vec<i64>,
    pub their_team_bans: Vec<i64>,
}

/// Champion id → name, read from the client's own game data, so it always
/// matches the installed patch and needs no internet request.
#[derive(Clone, Debug, Default)]
pub struct Champions(HashMap<i64, String>);

#[derive(Deserialize)]
struct ChampionSummary {
    id: i64,
    name: String,
}

impl Champions {
    pub async fn fetch(client: &LcuClient) -> Result<Self> {
        let list: Vec<ChampionSummary> = client.get(CHAMPION_SUMMARY_PATH).await?;
        Ok(Self::from_pairs(list.into_iter().map(|c| (c.id, c.name))))
    }

    pub fn from_pairs(pairs: impl IntoIterator<Item = (i64, String)>) -> Self {
        Self(pairs.into_iter().filter(|(id, _)| *id > 0).collect())
    }

    pub fn name(&self, id: i64) -> Option<&str> {
        self.0.get(&id).map(String::as_str)
    }

    /// Every known champion as `(id, name)`, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (i64, &str)> {
        self.0.iter().map(|(id, name)| (*id, name.as_str()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Session {
        serde_json::from_str(
            r#"{
              "localPlayerCellId": 1,
              "timer": {"phase": "BAN_PICK", "adjustedTimeLeftInPhase": 23500},
              "bans": {"myTeamBans": [222], "theirTeamBans": []},
              "myTeam": [
                {"cellId": 0, "championId": 0, "championPickIntent": 103, "assignedPosition": "middle", "gameName": "", "tagLine": ""},
                {"cellId": 1, "championId": 222, "championPickIntent": 0, "assignedPosition": "bottom", "gameName": "Ferris", "tagLine": "EUW", "nameVisibilityType": "VISIBLE", "someNewField": true}
              ],
              "theirTeam": [
                {"cellId": 5, "championId": 0, "assignedPosition": ""}
              ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn tolerates_unknown_and_missing_fields() {
        let s = sample();
        assert_eq!(s.my_team.len(), 2);
        assert_eq!(s.their_team[0].champion_pick_intent, 0);
        let empty: Session = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, Session::default());
    }

    #[test]
    fn only_visible_named_players_may_be_looked_up() {
        let player = |name: &str, visibility: &str| Player {
            game_name: name.into(),
            name_visibility_type: visibility.into(),
            ..Player::default()
        };
        let mut ferris = player("Ferris", "VISIBLE");
        assert!(ferris.name_visible() && !ferris.lookup_allowed(), "no tag");
        ferris.tag_line = "EUW".into();
        assert!(ferris.lookup_allowed());
        assert_eq!(ferris.riot_id().as_deref(), Some("Ferris#EUW"));
        for (name, visibility) in [("Ferris", "HIDDEN"), ("Ferris", ""), ("", "VISIBLE")] {
            let mut p = player(name, visibility);
            p.tag_line = "EUW".into();
            assert!(
                !p.lookup_allowed() && p.riot_id().is_none(),
                "{name:?} {visibility:?}"
            );
        }
        assert!(!sample().my_team[0].lookup_allowed());
    }

    #[test]
    fn champion_names_skip_invalid_ids() {
        let champs = Champions::from_pairs([
            (-1, "None".into()),
            (103, "Ahri".into()),
            (222, "Jinx".into()),
        ]);
        assert_eq!(champs.len(), 2);
        assert_eq!(champs.name(103), Some("Ahri"));
        assert_eq!(champs.name(-1), None);
    }

    #[test]
    fn iterates_over_every_champion() {
        let champs = Champions::from_pairs([(222, "Jinx".into()), (103, "Ahri".into())]);
        let mut pairs: Vec<(i64, &str)> = champs.iter().collect();
        pairs.sort_unstable();
        assert_eq!(pairs, [(103, "Ahri"), (222, "Jinx")]);
        assert_eq!(Champions::default().iter().count(), 0);
    }
}

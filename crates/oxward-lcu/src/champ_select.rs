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
use std::fmt::Write as _;

use serde::Deserialize;

use crate::{LcuClient, Result};

pub const SESSION_PATH: &str = "/lol-champ-select/v1/session";
pub const CHAMPION_SUMMARY_PATH: &str = "/lol-game-data/assets/v1/champion-summary.json";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    pub local_player_cell_id: i64,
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

    pub fn riot_id(&self) -> Option<String> {
        (!self.game_name.is_empty()).then(|| {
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

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Session {
    /// A plain-text overview, used by the terminal version of Oxward.
    pub fn render(&self, champions: &Champions) -> String {
        let mut out = String::new();
        let seconds = self.timer.adjusted_time_left_in_phase.max(0) / 1000;
        let _ = writeln!(out, "Champ select  [{}  {seconds}s left]", self.timer.phase);

        let champ = |id: i64| match id {
            id if id <= 0 => "-".to_owned(),
            id => champions
                .name(id)
                .map_or_else(|| format!("#{id}"), str::to_owned),
        };
        let bans = |ids: &[i64]| {
            let names: Vec<_> = ids
                .iter()
                .filter(|id| **id > 0)
                .map(|id| champ(*id))
                .collect();
            if names.is_empty() {
                "-".to_owned()
            } else {
                names.join(", ")
            }
        };

        let _ = writeln!(out, "  Your team (bans: {})", bans(&self.bans.my_team_bans));
        for p in &self.my_team {
            let (id, locked) = p.shown_champion();
            let you = if p.cell_id == self.local_player_cell_id {
                " (you)"
            } else {
                ""
            };
            let state = if id <= 0 {
                ""
            } else if locked {
                "  locked"
            } else {
                "  hovering"
            };
            let _ = writeln!(
                out,
                "    {:<8} {:<14} {}{you}{state}",
                position(&p.assigned_position),
                champ(id),
                p.riot_id().unwrap_or_else(|| "(hidden)".to_owned()),
            );
        }

        let _ = writeln!(
            out,
            "  Enemy team (bans: {})",
            bans(&self.bans.their_team_bans)
        );
        for p in &self.their_team {
            let _ = writeln!(
                out,
                "    {:<8} {}",
                position(&p.assigned_position),
                champ(p.champion_id)
            );
        }
        out
    }
}

fn position(raw: &str) -> &str {
    match raw {
        "top" => "Top",
        "jungle" => "Jungle",
        "middle" => "Mid",
        "bottom" => "Bot",
        "utility" => "Support",
        "" => "?",
        other => other,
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
                {"cellId": 1, "championId": 222, "championPickIntent": 0, "assignedPosition": "bottom", "gameName": "Ferris", "tagLine": "EUW", "someNewField": true}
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
    fn renders_overview() {
        let champs = Champions::from_pairs([
            (-1, "None".into()),
            (103, "Ahri".into()),
            (222, "Jinx".into()),
        ]);
        let text = sample().render(&champs);
        assert!(text.contains("BAN_PICK  23s left"), "{text}");
        assert!(text.contains("bans: Jinx"), "{text}");
        assert!(
            text.contains("Ahri") && text.contains("(hidden)") && text.contains("hovering"),
            "{text}"
        );
        assert!(text.contains("Ferris#EUW (you)  locked"), "{text}");
        assert_eq!(champs.len(), 2);
    }
}

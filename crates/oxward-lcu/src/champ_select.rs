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
use std::fmt;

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
    /// Often empty while there are bans; see [`Session::shown_bans`].
    pub bans: Bans,
    /// Every pick and ban, in groups that happen at the same time.
    pub actions: Vec<Vec<Action>>,
}

impl Session {
    /// The bans the game shows, without empty ones.
    ///
    /// In a draft the client leaves `bans` empty from start to finish, and
    /// only `actions` holds them. So a team without any in `bans` gets its
    /// completed ban actions. A ban that isn't completed is only a hover, and
    /// the enemies' have no champion until the client reveals them.
    pub fn shown_bans(&self) -> Bans {
        let team = |listed: &[i64], ally: bool| {
            let listed: Vec<i64> = listed.iter().copied().filter(|id| *id > 0).collect();
            if !listed.is_empty() {
                return listed;
            }
            self.actions
                .iter()
                .flatten()
                .filter(|a| a.kind == "ban" && a.completed && a.is_ally_action == ally)
                .map(|a| a.champion_id)
                .filter(|id| *id > 0)
                .collect()
        };
        Bans {
            my_team_bans: team(&self.bans.my_team_bans, true),
            their_team_bans: team(&self.bans.their_team_bans, false),
        }
    }
}

/// One pick or ban, done or still to do.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Action {
    /// `ban`, `pick`, `ten_bans_reveal`, ...
    #[serde(rename = "type")]
    pub kind: String,
    /// 0 while nothing is chosen.
    pub champion_id: i64,
    pub completed: bool,
    pub is_ally_action: bool,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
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

// Keep names and PUUIDs out of logs, above all those the game hides.
impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Player")
            .field("cell_id", &self.cell_id)
            .field("champion_id", &self.champion_id)
            .field("champion_pick_intent", &self.champion_pick_intent)
            .field("assigned_position", &self.assigned_position)
            .field("name_visibility_type", &self.name_visibility_type)
            .finish_non_exhaustive()
    }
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

/// One entry of the client's `champion-summary.json`. Only the fields Oxward
/// uses are kept, and `alias` may be missing in files saved by older versions.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ChampionSummary {
    pub id: i64,
    pub name: String,
    /// The internal name the game's API uses, such as `MonkeyKing`.
    #[serde(default)]
    pub alias: String,
}

#[derive(Clone, Debug, Default)]
struct ChampionEntry {
    name: String,
    alias: String,
}

/// Champion id → name and alias, read from the client's own game data, so it
/// always matches the installed patch and needs no internet request. The game's
/// API names champions by alias (in any letter case), so there is also an
/// alias → id lookup.
#[derive(Clone, Debug, Default)]
pub struct Champions {
    entries: HashMap<i64, ChampionEntry>,
    /// Lower-cased alias → id. If two champions share an alias, the lowest id wins.
    ids_by_alias: HashMap<String, i64>,
}

impl Champions {
    pub async fn fetch(client: &LcuClient) -> Result<Self> {
        let list: Vec<ChampionSummary> = client.get(CHAMPION_SUMMARY_PATH).await?;
        Ok(Self::from_summaries(list))
    }

    /// Builds the lookups from the client's entries. Ids of 0 or below are
    /// placeholders such as `-1` for "none", so they are skipped.
    pub fn from_summaries(summaries: impl IntoIterator<Item = ChampionSummary>) -> Self {
        let entries: HashMap<i64, ChampionEntry> = summaries
            .into_iter()
            .filter(|c| c.id > 0)
            .map(|c| {
                (
                    c.id,
                    ChampionEntry {
                        name: c.name,
                        alias: c.alias,
                    },
                )
            })
            .collect();
        // Built from the final map, not the input, so the result doesn't depend
        // on the order of the input and a repeated id can't leave a stale alias.
        let mut ids_by_alias: HashMap<String, i64> = HashMap::new();
        for (id, entry) in &entries {
            if !entry.alias.is_empty() {
                ids_by_alias
                    .entry(entry.alias.to_lowercase())
                    .and_modify(|best| *best = (*best).min(*id))
                    .or_insert(*id);
            }
        }
        Self {
            entries,
            ids_by_alias,
        }
    }

    /// Builds the lookups from `(id, name)` pairs, without aliases.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (i64, String)>) -> Self {
        Self::from_summaries(pairs.into_iter().map(|(id, name)| ChampionSummary {
            id,
            name,
            alias: String::new(),
        }))
    }

    pub fn name(&self, id: i64) -> Option<&str> {
        self.entries.get(&id).map(|e| e.name.as_str())
    }

    /// The internal name (`MonkeyKing`), or `None` when unknown or not saved.
    pub fn alias(&self, id: i64) -> Option<&str> {
        self.entries
            .get(&id)
            .map(|e| e.alias.as_str())
            .filter(|alias| !alias.is_empty())
    }

    /// The champion id for an alias, ignoring letter case.
    pub fn id_by_alias(&self, alias: &str) -> Option<i64> {
        if alias.is_empty() {
            return None;
        }
        self.ids_by_alias.get(&alias.to_lowercase()).copied()
    }

    /// Every known champion as `(id, name)`, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (i64, &str)> {
        self.entries
            .iter()
            .map(|(id, entry)| (*id, entry.name.as_str()))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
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
    fn bans_come_from_the_actions_when_the_lists_are_empty() {
        // As in a recorded draft: the lists stay empty throughout.
        let session = |enemies: &str| -> Session {
            serde_json::from_str(&format!(
                r#"{{"bans": {{"myTeamBans": [], "theirTeamBans": [], "numBans": 0}},
                "actions": [[
                    {{"type": "ban", "championId": 104, "completed": true, "isAllyAction": true}},
                    {{"type": "ban", "championId": 25, "completed": false, "isAllyAction": true}},
                    {{"type": "ban", "championId": 0, "completed": true, "isAllyAction": true}},
                    {enemies}
                ], [
                    {{"type": "ten_bans_reveal", "championId": 0, "completed": true}}
                ], [
                    {{"type": "pick", "championId": 56, "completed": true, "isAllyAction": true}},
                    {{"type": "pick", "championId": 80, "completed": true, "isAllyAction": false}}
                ]]}}"#
            ))
            .unwrap()
        };
        let hidden =
            r#"{"type": "ban", "championId": 0, "completed": false, "isAllyAction": false}"#;
        let bans = session(hidden).shown_bans();
        // Not the hover, not the skipped ban, not the picks.
        assert_eq!(bans.my_team_bans, [104]);
        assert!(bans.their_team_bans.is_empty());

        // Both teams can ban the same champion.
        let revealed =
            r#"{"type": "ban", "championId": 104, "completed": true, "isAllyAction": false}"#;
        let bans = session(revealed).shown_bans();
        assert_eq!(bans.my_team_bans, [104]);
        assert_eq!(bans.their_team_bans, [104]);
    }

    #[test]
    fn listed_bans_win_over_the_actions() {
        let session: Session = serde_json::from_str(
            r#"{"bans": {"myTeamBans": [222, 0, -1]},
                "actions": [[{"type": "ban", "championId": 222, "completed": true, "isAllyAction": true}]]}"#,
        )
        .unwrap();
        assert_eq!(session.shown_bans().my_team_bans, [222]);
        assert_eq!(Session::default().shown_bans(), Bans::default());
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

    fn summary(id: i64, name: &str, alias: &str) -> ChampionSummary {
        ChampionSummary {
            id,
            name: name.into(),
            alias: alias.into(),
        }
    }

    #[test]
    fn finds_champions_by_alias_in_any_letter_case() {
        let champs = Champions::from_summaries([
            summary(62, "Wukong", "MonkeyKing"),
            summary(9, "Fiddlesticks", "FiddleSticks"),
            summary(999, "Jade Annie", "Jade_Annie"),
        ]);
        assert_eq!(champs.id_by_alias("MonkeyKing"), Some(62));
        assert_eq!(champs.id_by_alias("monkeyking"), Some(62));
        assert_eq!(champs.id_by_alias("Fiddlesticks"), Some(9));
        assert_eq!(champs.id_by_alias("FiddleSticks"), Some(9));
        assert_eq!(champs.id_by_alias("Jade_Annie"), Some(999));
        assert_eq!(champs.alias(62), Some("MonkeyKing"));
        assert_eq!(champs.name(62), Some("Wukong"));
    }

    #[test]
    fn unknown_and_empty_aliases_are_not_found() {
        let champs = Champions::from_summaries([
            summary(62, "Wukong", "MonkeyKing"),
            summary(-1, "None", "None"),
            summary(7, "Nameless", ""),
        ]);
        assert_eq!(champs.id_by_alias("Nobody"), None);
        assert_eq!(champs.id_by_alias(""), None);
        // Skipped with its id, so its alias is not found either.
        assert_eq!(champs.id_by_alias("None"), None);
        assert_eq!(champs.alias(-1), None);
        // No alias saved for this one.
        assert_eq!(champs.alias(7), None);
        assert_eq!(champs.name(7), Some("Nameless"));
        assert_eq!(champs.len(), 2);
    }

    #[test]
    fn shared_alias_resolves_to_the_lowest_id_in_either_order() {
        let a = summary(30, "Alpha", "Shared");
        let b = summary(5, "Beta", "shared");
        for input in [vec![a.clone(), b.clone()], vec![b, a]] {
            let champs = Champions::from_summaries(input);
            assert_eq!(champs.id_by_alias("SHARED"), Some(5));
            assert_eq!(champs.id_by_alias("shared"), Some(5));
        }
    }

    #[test]
    fn pairs_have_no_aliases() {
        let champs = Champions::from_pairs([(103, "Ahri".into())]);
        assert_eq!(champs.alias(103), None);
        assert_eq!(champs.id_by_alias("Ahri"), None);
    }

    #[test]
    fn champion_summary_reads_with_or_without_an_alias() {
        let old: ChampionSummary = serde_json::from_str(r#"{"id": 1, "name": "Annie"}"#).unwrap();
        assert_eq!(old, summary(1, "Annie", ""));
        // Fields Oxward doesn't use are ignored.
        let new: ChampionSummary = serde_json::from_str(
            r#"{"id": 62, "name": "Wukong", "alias": "MonkeyKing", "roles": ["fighter"], "squarePortraitPath": "/x.png"}"#,
        )
        .unwrap();
        assert_eq!(new, summary(62, "Wukong", "MonkeyKing"));
    }

    #[test]
    fn debug_never_shows_who_a_player_is() {
        let session = Session {
            my_team: vec![Player {
                game_name: "Alice".into(),
                tag_line: "EUW1".into(),
                puuid: "p-alice".into(),
                name_visibility_type: "VISIBLE".into(),
                ..Player::default()
            }],
            ..Session::default()
        };
        let text = format!("{session:?}");
        for secret in ["Alice", "EUW1", "p-alice"] {
            assert!(!text.contains(secret), "{secret}");
        }
        assert!(text.contains("VISIBLE"));
    }
}

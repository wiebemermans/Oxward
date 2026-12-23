//! The terminal view: logs the phase and prints champ select or the game,
//! each only when its text changed.

use oxward_ui::model::Snapshot;
use oxward_ui::text;

use crate::phase_log::PhaseLog;

#[derive(Default)]
pub struct Terminal {
    phases: PhaseLog,
    /// The text on screen: champ select or the game. Only one is on at a
    /// time, so one text is enough.
    shown: String,
}

impl Terminal {
    pub fn show(&mut self, snapshot: &Snapshot) {
        if let Some(text) = self.changes(snapshot) {
            println!("\n{text}");
        }
    }

    /// Logs a new phase, and returns the text of champ select or the game
    /// when it changed. Nothing is returned while neither is on, and the next
    /// one prints again.
    fn changes(&mut self, snapshot: &Snapshot) -> Option<String> {
        self.phases.log(snapshot);

        let text = if let Some(select) = &snapshot.champ_select {
            text::champ_select(select)
        } else if let Some(game) = &snapshot.game {
            text::game(game)
        } else {
            self.shown.clear();
            return None;
        };
        if text == self.shown {
            return None;
        }
        self.shown.clone_from(&text);
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use oxward_ui::model::{
        ChampSelect, Client, Game, GamePlayer, Phase, Position, Side, Team, Timer,
    };

    use super::*;

    fn champ_select(seconds: u64) -> Snapshot {
        Snapshot {
            client: Client::Connected(Some(Phase::ChampSelect)),
            champ_select: Some(ChampSelect {
                queue: None,
                timer: Timer {
                    phase: "BAN_PICK".into(),
                    left: Duration::from_secs(seconds),
                    at: Instant::now(),
                },
                my_bans: vec![],
                their_bans: vec![],
                allies: vec![],
                enemies: vec![],
            }),
            ..Snapshot::default()
        }
    }

    #[test]
    fn prints_champ_select_only_when_it_changed() {
        let mut terminal = Terminal::default();
        assert!(terminal.changes(&champ_select(30)).is_some());
        // The same text again, for example after a Riot update for nobody.
        assert!(terminal.changes(&champ_select(30)).is_none());
        assert!(terminal.changes(&champ_select(29)).is_some());
        // Champ select ended; the next one prints even if it looks the same.
        assert!(terminal.changes(&Snapshot::default()).is_none());
        assert!(terminal.changes(&champ_select(29)).is_some());
    }

    fn game(name: Option<&str>, level: u32) -> Snapshot {
        let player = GamePlayer {
            position: Position::Top,
            riot_id: name.map(Into::into),
            level,
            ..GamePlayer::default()
        };
        Snapshot {
            game: Some(Game {
                queue: Some(420),
                teams: [
                    Team {
                        side: Side::Blue,
                        players: vec![player],
                    },
                    Team {
                        side: Side::Red,
                        players: vec![],
                    },
                ],
            }),
            ..Snapshot::default()
        }
    }

    #[test]
    fn prints_the_game_only_when_its_text_changed() {
        let mut terminal = Terminal::default();
        assert!(terminal.changes(&game(None, 1)).is_some());
        // A level is not shown in the game, so the text stays the same.
        assert!(terminal.changes(&game(None, 2)).is_none());
        // A name appears: the text changes.
        assert!(terminal.changes(&game(Some("Alice#EUW1"), 2)).is_some());
        // The game is gone for a moment; when it is back, it prints again.
        assert!(terminal.changes(&Snapshot::default()).is_none());
        assert!(terminal.changes(&game(Some("Alice#EUW1"), 2)).is_some());
    }
}

//! The terminal view: logs the phase and prints champ select, each only
//! when it changed.

use oxward_ui::model::{Client, Phase, Snapshot};
use oxward_ui::{format, text};
use tracing::info;

#[derive(Default)]
pub struct Terminal {
    phase: Option<Phase>,
    champ_select: String,
}

impl Terminal {
    pub fn show(&mut self, snapshot: &Snapshot) {
        if let Some(text) = self.changes(snapshot) {
            println!("\n{text}");
        }
    }

    /// Logs a new phase, and returns the champ select text when it changed.
    fn changes(&mut self, snapshot: &Snapshot) -> Option<String> {
        let phase = match &snapshot.client {
            Client::Connected(phase) => phase.clone(),
            Client::Waiting => None,
        };
        if phase != self.phase {
            if let Some(phase) = &phase {
                info!("Phase: {}", format::phase(phase));
            }
            self.phase = phase;
        }

        let Some(select) = &snapshot.champ_select else {
            self.champ_select.clear();
            return None;
        };
        let text = text::champ_select(select);
        if text == self.champ_select {
            return None;
        }
        self.champ_select.clone_from(&text);
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use oxward_ui::model::{ChampSelect, Timer};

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
}

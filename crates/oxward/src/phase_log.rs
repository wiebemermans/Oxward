//! Logs the client's phase when it changes, so a release build's log file
//! shows the session. Shared by the window and the terminal.

use oxward_ui::format;
use oxward_ui::model::{Client, Phase, Snapshot};
use tracing::info;

#[derive(Default)]
pub struct PhaseLog {
    phase: Option<Phase>,
}

impl PhaseLog {
    /// Logs `Phase: ...` when the snapshot's phase differs from the last one.
    pub fn log(&mut self, snapshot: &Snapshot) {
        if let Some(phase) = self.changed(snapshot) {
            info!("Phase: {}", format::phase(&phase));
        }
    }

    /// The new phase, when it changed to one the client reported. No phase
    /// (no client, or not reported yet) is a change that logs nothing.
    fn changed(&mut self, snapshot: &Snapshot) -> Option<Phase> {
        let phase = match &snapshot.client {
            Client::Connected(phase) => phase.clone(),
            Client::Waiting => None,
        };
        if phase == self.phase {
            return None;
        }
        self.phase.clone_from(&phase);
        phase
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(client: Client) -> Snapshot {
        Snapshot {
            client,
            ..Snapshot::default()
        }
    }

    #[test]
    fn reports_each_change_of_phase_once() {
        let mut log = PhaseLog::default();
        let lobby = snapshot(Client::Connected(Some(Phase::Lobby)));
        assert_eq!(log.changed(&lobby), Some(Phase::Lobby));
        assert_eq!(log.changed(&lobby), None);
        let select = snapshot(Client::Connected(Some(Phase::ChampSelect)));
        assert_eq!(log.changed(&select), Some(Phase::ChampSelect));
    }

    #[test]
    fn says_nothing_without_a_phase_and_again_after_it_comes_back() {
        let mut log = PhaseLog::default();
        let lobby = snapshot(Client::Connected(Some(Phase::Lobby)));
        assert_eq!(log.changed(&snapshot(Client::Waiting)), None);
        assert_eq!(log.changed(&snapshot(Client::Connected(None))), None);
        assert_eq!(log.changed(&lobby), Some(Phase::Lobby));
        // The client closed and came back to the same phase.
        assert_eq!(log.changed(&snapshot(Client::Waiting)), None);
        assert_eq!(log.changed(&lobby), Some(Phase::Lobby));
    }
}

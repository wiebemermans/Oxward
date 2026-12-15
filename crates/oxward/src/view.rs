//! What the terminal shows. Only prints when something actually changed.

use oxward_lcu::LcuEvent;
use oxward_lcu::champ_select::{self, Champions, Session};
use tracing::{debug, info};

pub const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";

pub struct View {
    champions: Champions,
    last_phase: String,
    last_champ_select: String,
}

impl View {
    pub fn new(champions: Champions) -> Self {
        Self {
            champions,
            last_phase: String::new(),
            last_champ_select: String::new(),
        }
    }

    /// Swaps the champion names, for example after a patch.
    pub fn set_champions(&mut self, champions: Champions) {
        self.champions = champions;
    }

    /// Forgets what was printed, so the next client starts with a fresh view.
    pub fn reset(&mut self) {
        self.last_phase.clear();
        self.last_champ_select.clear();
    }

    pub fn handle(&mut self, event: &LcuEvent) {
        match event.uri.as_str() {
            GAMEFLOW_PHASE_PATH => {
                if let Some(phase) = event.data.as_str() {
                    self.phase(phase);
                }
            }
            champ_select::SESSION_PATH if event.is_delete() => {
                self.last_champ_select.clear();
            }
            champ_select::SESSION_PATH => match serde_json::from_value(event.data.clone()) {
                Ok(session) => self.champ_select(&session),
                Err(e) => debug!("could not read champ select update: {e}"),
            },
            _ => {}
        }
    }

    pub fn phase(&mut self, phase: &str) {
        if phase != self.last_phase {
            info!("Phase: {}", describe_phase(phase));
            self.last_phase = phase.to_owned();
        }
    }

    pub fn champ_select(&mut self, session: &Session) {
        let text = session.render(&self.champions);
        if text != self.last_champ_select {
            println!("\n{text}");
            self.last_champ_select = text;
        }
    }
}

fn describe_phase(phase: &str) -> &str {
    match phase {
        "None" => "in the client",
        "Lobby" => "in a lobby",
        "Matchmaking" => "in queue",
        "ReadyCheck" => "match found",
        "ChampSelect" => "champ select",
        "GameStart" | "InProgress" => "in game",
        "Reconnect" => "waiting to reconnect",
        "WaitingForStats" | "PreEndOfGame" | "EndOfGame" => "post game",
        other => other,
    }
}

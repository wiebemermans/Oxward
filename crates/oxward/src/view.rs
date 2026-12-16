//! What the terminal shows. Only prints when something actually changed.

use std::collections::HashMap;
use std::fmt::Write as _;

use oxward_lcu::LcuEvent;
use oxward_lcu::champ_select::{self, Champions, Player, Session};
use oxward_riot::league::{LeagueEntry, RANKED_FLEX};
use oxward_riot::players::{PlayerInfo, RiotId};
use tracing::{debug, info};

use crate::riot::Wanted;

pub const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";

pub struct View {
    champions: Champions,
    last_phase: String,
    last_champ_select: String,
    /// The champ select being shown, kept to redraw when player info arrives.
    session: Option<Session>,
    /// Riot API data for the allies of this champ select.
    players: HashMap<RiotId, PlayerInfo>,
    /// Whether Riot API lookups run, so allies show "loading".
    riot_enabled: bool,
}

impl View {
    pub fn new(champions: Champions) -> Self {
        Self {
            champions,
            last_phase: String::new(),
            last_champ_select: String::new(),
            session: None,
            players: HashMap::new(),
            riot_enabled: false,
        }
    }

    /// Swaps the champion names, for example after a patch.
    pub fn set_champions(&mut self, champions: Champions) {
        self.champions = champions;
    }

    pub fn set_riot_enabled(&mut self, enabled: bool) {
        self.riot_enabled = enabled;
        self.redraw();
    }

    /// Forgets what was printed, so the next client starts with a fresh view.
    pub fn reset(&mut self) {
        self.last_phase.clear();
        self.end_champ_select();
    }

    pub fn handle(&mut self, event: &LcuEvent) {
        match event.uri.as_str() {
            GAMEFLOW_PHASE_PATH => {
                if let Some(phase) = event.data.as_str() {
                    self.phase(phase);
                }
            }
            champ_select::SESSION_PATH if event.is_delete() => self.end_champ_select(),
            champ_select::SESSION_PATH => match serde_json::from_value(event.data.clone()) {
                Ok(session) => self.champ_select(session),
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

    pub fn champ_select(&mut self, session: Session) {
        self.session = Some(session);
        self.redraw();
    }

    /// Riot API data for one ally arrived.
    pub fn player_info(&mut self, id: RiotId, info: PlayerInfo) {
        let in_session = self
            .session
            .as_ref()
            .is_some_and(|s| Wanted::from_session(s).players.contains(&id));
        if in_session {
            self.players.insert(id, info);
            self.redraw();
        }
    }

    /// The allies to look up: those the game shows by name.
    pub fn wanted(&self) -> Wanted {
        self.session
            .as_ref()
            .map(Wanted::from_session)
            .unwrap_or_default()
    }

    fn end_champ_select(&mut self) {
        self.session = None;
        self.players.clear();
        self.last_champ_select.clear();
    }

    fn redraw(&mut self) {
        let Some(session) = &self.session else { return };
        let text = session.render_with(&self.champions, |p| {
            ally_line(p, self.riot_enabled, &self.players, &self.champions)
        });
        if text != self.last_champ_select {
            println!("\n{text}");
            self.last_champ_select = text;
        }
    }
}

/// The Riot API line under an ally, such as
/// `Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 2 games 6.5/3.0/8.0`.
/// Parts without data are left out.
fn ally_line(
    player: &Player,
    riot_enabled: bool,
    players: &HashMap<RiotId, PlayerInfo>,
    champions: &Champions,
) -> Option<String> {
    if !riot_enabled || !player.lookup_allowed() {
        return None;
    }
    let id = RiotId::new(&player.game_name, &player.tag_line);
    let Some(info) = players.get(&id) else {
        return Some("loading...".to_owned());
    };

    let mut parts = vec![describe_rank(info.rank.as_ref())];
    let (champion_id, _) = player.shown_champion();
    let champion = (champion_id > 0).then(|| {
        champions
            .name(champion_id)
            .map_or_else(|| format!("#{champion_id}"), str::to_owned)
    });
    if let (Some(name), Some(mastery)) = (&champion, info.mastery(champion_id)) {
        parts.push(format!(
            "{name} M{} {}",
            mastery.champion_level,
            short_number(mastery.champion_points)
        ));
    }
    if let Some(recent) = info.recent.as_deref().filter(|r| !r.is_empty()) {
        parts.push(
            recent
                .iter()
                .map(|g| if g.win { 'W' } else { 'L' })
                .collect(),
        );
    }
    if let (Some(name), Some(stats)) = (&champion, info.champion_stats(champion_id)) {
        let games = if stats.games == 1 { "game" } else { "games" };
        parts.push(format!(
            "{name} {} {games} {:.1}/{:.1}/{:.1}",
            stats.games, stats.kills, stats.deaths, stats.assists
        ));
    }
    Some(parts.join(" · "))
}

/// `Gold II 45 LP`, `Master 120 LP`, `Silver I 0 LP (flex)` or `Unranked`.
fn describe_rank(rank: Option<&LeagueEntry>) -> String {
    let Some(rank) = rank else {
        return "Unranked".to_owned();
    };
    let mut out = title_case(&rank.tier);
    // Apex tiers have no divisions.
    if !matches!(rank.tier.as_str(), "MASTER" | "GRANDMASTER" | "CHALLENGER")
        && !rank.rank.is_empty()
    {
        let _ = write!(out, " {}", rank.rank);
    }
    let _ = write!(out, " {} LP", rank.league_points);
    if rank.queue_type == RANKED_FLEX {
        out.push_str(" (flex)");
    }
    out
}

fn title_case(word: &str) -> String {
    let lower = word.to_lowercase();
    let mut chars = lower.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `850`, `312k`, `1.2M`.
fn short_number(n: i64) -> String {
    match n {
        n if n < 1_000 => n.to_string(),
        n if n < 1_000_000 => format!("{}k", n / 1_000),
        n => format!("{:.1}M", n as f64 / 1_000_000.0),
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

#[cfg(test)]
mod tests {
    use oxward_riot::league::RANKED_SOLO;
    use oxward_riot::mastery::ChampionMastery;
    use oxward_riot::players::GameResult;

    use super::*;

    fn entry(queue: &str, tier: &str, division: &str, lp: i32) -> LeagueEntry {
        LeagueEntry {
            queue_type: queue.into(),
            tier: tier.into(),
            rank: division.into(),
            league_points: lp,
            ..LeagueEntry::default()
        }
    }

    fn ally(champion_id: i64) -> Player {
        Player {
            champion_id,
            game_name: "Player1".into(),
            tag_line: "TAG1".into(),
            name_visibility_type: "VISIBLE".into(),
            ..Player::default()
        }
    }

    fn game(champion_id: i64, win: bool) -> GameResult {
        GameResult {
            champion_id,
            win,
            kills: 6,
            deaths: 3,
            assists: 8,
        }
    }

    #[test]
    fn describes_ranks() {
        assert_eq!(describe_rank(None), "Unranked");
        assert_eq!(
            describe_rank(Some(&entry(RANKED_SOLO, "GOLD", "II", 45))),
            "Gold II 45 LP"
        );
        assert_eq!(
            describe_rank(Some(&entry(RANKED_SOLO, "MASTER", "I", 120))),
            "Master 120 LP"
        );
        assert_eq!(
            describe_rank(Some(&entry(RANKED_FLEX, "SILVER", "I", 0))),
            "Silver I 0 LP (flex)"
        );
    }

    #[test]
    fn shortens_numbers() {
        assert_eq!(short_number(850), "850");
        assert_eq!(short_number(312_456), "312k");
        assert_eq!(short_number(1_234_567), "1.2M");
    }

    #[test]
    fn builds_the_ally_line() {
        let champions = Champions::from_pairs([(103, "Ahri".to_owned())]);
        let id = RiotId::new("Player1", "TAG1");
        let mut players = HashMap::new();

        assert_eq!(
            ally_line(&ally(103), true, &players, &champions).as_deref(),
            Some("loading...")
        );
        assert_eq!(ally_line(&ally(103), false, &players, &champions), None);

        let info = PlayerInfo {
            rank: Some(entry(RANKED_SOLO, "GOLD", "II", 45)),
            masteries: HashMap::from([(
                103,
                ChampionMastery {
                    champion_id: 103,
                    champion_level: 7,
                    champion_points: 312_000,
                },
            )]),
            recent: Some(vec![
                game(103, true),
                game(1, true),
                game(103, false),
                game(1, true),
                game(1, false),
            ]),
        };
        players.insert(id, info);
        assert_eq!(
            ally_line(&ally(103), true, &players, &champions).as_deref(),
            Some("Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 2 games 6.0/3.0/8.0")
        );
        // Nothing hovered: only rank and form.
        assert_eq!(
            ally_line(&ally(0), true, &players, &champions).as_deref(),
            Some("Gold II 45 LP · WWLWL")
        );
    }

    #[test]
    fn hidden_allies_get_no_line() {
        let mut player = ally(103);
        player.name_visibility_type = "HIDDEN".into();
        assert_eq!(
            ally_line(&player, true, &HashMap::new(), &Champions::default()),
            None
        );
    }
}

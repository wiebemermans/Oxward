//! What the window shows for each state: waiting for the client, the
//! client's phase, or champ select in one narrow column.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};

use crate::format;
use crate::model::{
    Ally, ChampSelect, Client, Enemy, Lookup, Phase, PlayerStats, Position, Rank, RiotStatus,
    Snapshot, Source,
};
use crate::style;

/// Width of the position column, which the lines under an ally line up
/// with. Left out when no ally has a position.
const POSITION_WIDTH: f32 = 34.0;

pub fn main(ui: &mut Ui, snapshot: &Snapshot, now: Instant) {
    if snapshot.demo {
        ui.label(
            RichText::new("Demo data: made-up ranks on a recording")
                .color(style::DEMO)
                .small(),
        );
        ui.add_space(4.0);
    }
    match (&snapshot.client, &snapshot.champ_select) {
        (_, Some(select)) => champ_select(ui, select, now),
        (Client::Waiting, None) => message(
            ui,
            "Waiting for League of Legends",
            "Oxward connects as soon as the client is running.",
        ),
        (Client::Connected(phase), None) => {
            let (title, detail) = phase_message(phase.as_ref());
            message(ui, title, detail);
        }
    }
}

/// When the window must redraw without a new snapshot: when the champ
/// select clock shows its next second.
pub fn next_tick(snapshot: &Snapshot, now: Instant) -> Option<Duration> {
    let left = snapshot.champ_select.as_ref()?.timer.left_at(now);
    if left.is_zero() {
        return None;
    }
    // The clock shows whole seconds, rounded down.
    let to_next_second = Duration::from_nanos(u64::from(left.subsec_nanos()));
    Some(if to_next_second.is_zero() {
        Duration::from_secs(1)
    } else {
        to_next_second
    })
}

fn phase_message(phase: Option<&Phase>) -> (&str, &str) {
    const UNTIL_CHAMP_SELECT: &str = "Champ select shows here once a game is found.";
    match phase {
        None => ("Connected", ""),
        Some(Phase::Idle) => ("In the client", UNTIL_CHAMP_SELECT),
        Some(Phase::Lobby) => ("In a lobby", UNTIL_CHAMP_SELECT),
        Some(Phase::Matchmaking) => ("In queue", UNTIL_CHAMP_SELECT),
        Some(Phase::ReadyCheck) => ("Match found", ""),
        Some(Phase::ChampSelect) => ("Champ select", ""),
        Some(Phase::InGame) => ("In game", "Oxward stays out of the way during the game."),
        Some(Phase::Reconnect) => ("Reconnecting to the game", ""),
        Some(Phase::PostGame) => ("Post game", ""),
        Some(Phase::Other(name)) => (name.as_str(), ""),
    }
}

/// A title with a line under it, a third of the way down.
fn message(ui: &mut Ui, title: &str, detail: &str) {
    ui.add_space(ui.available_height() / 3.0);
    ui.vertical_centered(|ui| {
        ui.heading(title);
        if !detail.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(detail).weak());
        }
    });
}

fn champ_select(ui: &mut Ui, select: &ChampSelect, now: Instant) {
    ui.horizontal(|ui| {
        let title = select
            .queue
            .and_then(format::queue)
            .unwrap_or("Champ select");
        ui.label(RichText::new(title).strong().size(16.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let seconds = select.timer.left_at(now).as_secs();
            ui.label(RichText::new(format!("{seconds}s")).strong().size(16.0));
            ui.label(RichText::new(format::timer_step(&select.timer.phase)).weak());
        });
    });
    if !select.my_bans.is_empty() || !select.their_bans.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Bans").weak());
            ui.label(names(select.my_bans.iter().map(|c| c.name.as_str())));
            ui.label(RichText::new("|").weak());
            ui.label(names(select.their_bans.iter().map(|c| c.name.as_str())));
        });
    }
    ui.separator();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let width = if select.allies.iter().all(|a| a.position == Position::None) {
                0.0
            } else {
                POSITION_WIDTH
            };
            for ally in &select.allies {
                ally_block(ui, ally, width);
                ui.add_space(8.0);
            }
            ui.separator();
            enemies(ui, &select.enemies);
        });
}

fn ally_block(ui: &mut Ui, ally: &Ally, position_width: f32) {
    ui.horizontal_top(|ui| {
        if position_width > 0.0 {
            ui.allocate_ui_with_layout(
                egui::vec2(position_width, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_width(position_width);
                    ui.label(RichText::new(position(&ally.position)).weak().small());
                },
            );
        }
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                match &ally.champion {
                    Some(champion) => {
                        let text = RichText::new(&champion.name).strong().size(15.0);
                        ui.label(if ally.locked { text } else { text.weak() });
                    }
                    None => {
                        ui.label(RichText::new("-").weak().size(15.0));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ally.champion.is_some() && !ally.locked {
                        ui.label(RichText::new("hovering").weak().small());
                    }
                });
            });
            ui.horizontal(|ui| {
                match &ally.riot_id {
                    Some(name) => ui.add(egui::Label::new(name.as_str()).truncate()),
                    None => ui.label(RichText::new("(hidden)").weak()),
                };
                if ally.me {
                    ui.label(RichText::new("you").color(style::ACCENT).small());
                }
            });
            lookup(ui, ally);
        });
    });
}

fn lookup(ui: &mut Ui, ally: &Ally) {
    let stats = match &ally.lookup {
        Lookup::Off => return,
        Lookup::Loading => return weak_line(ui, "loading…"),
        Lookup::Failed => return weak_line(ui, "no data"),
        Lookup::Done(stats) => stats,
    };
    let shown_any = rank_and_mastery(ui, stats) | form_and_games(ui, ally, stats);
    if !shown_any {
        weak_line(ui, "no data");
    }
}

/// `Gold II 45 LP · M7 312k`; false when neither is known.
fn rank_and_mastery(ui: &mut Ui, stats: &PlayerStats) -> bool {
    if stats.rank.is_none() && stats.mastery.is_none() {
        return false;
    }
    ui.horizontal_wrapped(|ui| {
        match &stats.rank {
            Some(rank @ Rank::Ranked { tier, .. }) => {
                ui.label(RichText::new(format::rank(rank)).color(style::tier(tier)));
            }
            Some(Rank::Unranked) => {
                ui.label(RichText::new("Unranked").weak());
            }
            None => {}
        }
        if let Some(mastery) = &stats.mastery {
            if stats.rank.is_some() {
                dot(ui);
            }
            ui.label(format!(
                "M{} {}",
                mastery.level,
                format::short_number(mastery.points)
            ))
            .on_hover_text("Mastery level and points on this champion");
        }
    });
    true
}

/// `W W L W L · 2 games 6.0/3.0/8.0`; false when no games are known.
fn form_and_games(ui: &mut Ui, ally: &Ally, stats: &PlayerStats) -> bool {
    let recent = stats.recent.as_deref().unwrap_or_default();
    if recent.is_empty() {
        return false;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for &win in recent {
            let (letter, color) = if win {
                ("W", style::WIN)
            } else {
                ("L", style::LOSS)
            };
            ui.label(RichText::new(letter).color(color).strong());
        }
        if let (Some(champion), Some(games)) = (&ally.champion, &stats.on_champion) {
            ui.spacing_mut().item_spacing.x = 6.0;
            dot(ui);
            let plural = if games.games == 1 { "game" } else { "games" };
            ui.label(format!("{} {plural} {}", games.games, format::kda(games)))
                .on_hover_text(format!(
                    "Average kills / deaths / assists on {} in these games",
                    champion.name
                ));
        }
    })
    .response
    .on_hover_text("Their last games in this queue, newest first");
    true
}

fn enemies(ui: &mut Ui, enemies: &[Enemy]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Enemies").weak());
        ui.label(names(
            enemies
                .iter()
                .map(|e| e.champion.as_ref().map_or("-", |c| c.name.as_str())),
        ));
    });
}

pub fn status_bar(ui: &mut Ui, snapshot: &Snapshot) {
    ui.horizontal(|ui| {
        let (color, text) = match &snapshot.client {
            Client::Waiting => (style::OFFLINE, "No client"),
            Client::Connected(_) => (style::CONNECTED, "Client"),
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, color);
        ui.label(RichText::new(text).small());
        ui.separator();
        let (text, hint) = riot_status(&snapshot.riot, snapshot.demo);
        let label = ui.label(RichText::new(text).small());
        if !hint.is_empty() {
            label.on_hover_text(hint);
        }
        if let Source::Replay { name, finished } = &snapshot.source {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let state = if *finished { "finished" } else { "replay" };
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{name} ({state})"))
                            .small()
                            .color(style::DEMO),
                    )
                    .truncate(),
                );
            });
        }
    });
}

fn riot_status(status: &RiotStatus, demo: bool) -> (String, &'static str) {
    if demo {
        return ("Demo data".to_owned(), "Made up; no Riot API calls.");
    }
    match status {
        RiotStatus::NoKey => (
            "Ranks off: no API key".to_owned(),
            "Put a Riot API key in RIOT_API_KEY in .env (see .env.example).",
        ),
        RiotStatus::Rejected => (
            "API key rejected".to_owned(),
            "Development keys expire after 24 hours. Put a new key in .env and restart Oxward.",
        ),
        RiotStatus::Starting => ("Riot API starting".to_owned(), ""),
        RiotStatus::UnknownServer => (
            "Unknown server".to_owned(),
            "Set OXWARD_PLATFORM in .env, for example euw1.",
        ),
        RiotStatus::On(server) => (format!("Riot API · {}", server.to_uppercase()), ""),
    }
}

/// `TOP`, `JGL`, ... or nothing when no position is assigned.
fn position(position: &Position) -> String {
    match position {
        Position::None => String::new(),
        Position::Top => "TOP".to_owned(),
        Position::Jungle => "JGL".to_owned(),
        Position::Middle => "MID".to_owned(),
        Position::Bottom => "BOT".to_owned(),
        Position::Support => "SUP".to_owned(),
        Position::Other(name) => name.chars().take(3).collect::<String>().to_uppercase(),
    }
}

/// `Jinx, Yasuo`, or `-` for none.
fn names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    if names.is_empty() {
        "-".to_owned()
    } else {
        names.join(", ")
    }
}

fn weak_line(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).weak());
}

fn dot(ui: &mut Ui) {
    ui.label(RichText::new("·").color(Color32::GRAY));
}

#[cfg(test)]
mod tests {
    use crate::model::{ChampSelect, Timer};

    use super::*;

    fn with_clock(left: Duration, at: Instant) -> Snapshot {
        Snapshot {
            champ_select: Some(ChampSelect {
                queue: None,
                timer: Timer {
                    phase: "BAN_PICK".into(),
                    left,
                    at,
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
    fn redraws_when_the_clock_shows_its_next_second() {
        let at = Instant::now();
        let snapshot = with_clock(Duration::from_millis(23_400), at);
        assert_eq!(next_tick(&snapshot, at), Some(Duration::from_millis(400)));
        assert_eq!(
            next_tick(&snapshot, at + Duration::from_millis(400)),
            Some(Duration::from_secs(1))
        );
        // A stopped clock, or no champ select, needs no redraws.
        assert_eq!(next_tick(&snapshot, at + Duration::from_secs(60)), None);
        assert_eq!(next_tick(&Snapshot::default(), at), None);
    }

    #[test]
    fn names_the_riot_status() {
        assert_eq!(
            riot_status(&RiotStatus::On("euw1".into()), false).0,
            "Riot API · EUW1"
        );
        assert_eq!(
            riot_status(&RiotStatus::On("demo".into()), true).0,
            "Demo data"
        );
        assert!(!riot_status(&RiotStatus::Rejected, false).1.is_empty());
    }
}

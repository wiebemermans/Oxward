//! What the window shows for each state: waiting for the client, the
//! client's phase, champ select in one narrow column, or the running game (see
//! [`game`]).

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};

use crate::format;
use crate::game;
use crate::model::{
    Ally, ChampSelect, Champion, Client, Command, Enemy, Lookup, Phase, PlayerStats, Position,
    RiotStatus, RuneFailure, RuneLine, RuneStatus, Snapshot, Source,
};
use crate::player::{self, champion_icon, dot, weak_line};
use crate::settings::{Settings, Theme};
use crate::style;
use crate::textures::Pictures;

/// Width of the position column, which the lines under an ally line up
/// with. Left out when no ally has a position.
const POSITION_WIDTH: f32 = 34.0;

/// Side of an ally's champion icon, in points. The icon sits in a column of
/// its own beside the ally's lines, so those line up whether or not it is
/// there, and it makes no ally taller: it is shorter than the first two
/// lines.
const ALLY_ICON: f32 = 24.0;

/// Side of the icons in the bans and enemies lines.
const LINE_ICON: f32 = 18.0;

/// Hover note on the settings that need the tray icon.
const NO_TRAY: &str = "Needs the tray icon, which could not be added this time.";

/// Returns what the user clicked, if it is something for the app shell.
pub fn main(
    ui: &mut Ui,
    snapshot: &Snapshot,
    pictures: &mut Pictures,
    now: Instant,
) -> Option<Command> {
    if snapshot.demo {
        ui.label(
            RichText::new("Demo data: ranks, icons and prices are made up")
                .color(style::colors(ui).demo)
                .small(),
        );
        ui.add_space(4.0);
    }
    match (&snapshot.client, &snapshot.champ_select, &snapshot.game) {
        (_, Some(select), _) => {
            return champ_select(ui, select, snapshot.runes.as_ref(), pictures, now);
        }
        (_, None, Some(game)) => game::show(ui, game, pictures),
        (Client::Waiting, None, None) => message(
            ui,
            "Waiting for League of Legends",
            "Oxward connects as soon as the client is running.",
        ),
        (Client::Connected(phase), None, None) => {
            let (title, detail) = phase_message(phase.as_ref());
            message(ui, title, detail);
        }
    }
    None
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
        Some(Phase::InGame) => (
            "In game",
            "Both teams show here once the game has loaded (not in TFT, Arena or Swarm).",
        ),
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

fn champ_select(
    ui: &mut Ui,
    select: &ChampSelect,
    runes: Option<&RuneLine>,
    pictures: &mut Pictures,
    now: Instant,
) -> Option<Command> {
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
        bans(ui, select, pictures);
    }
    // Above the list, so it never scrolls out of view.
    let command = runes.and_then(|runes| rune_line(ui, runes));
    ui.separator();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let width = if select.allies.iter().all(|a| a.position == Position::None) {
                0.0
            } else {
                POSITION_WIDTH
            };
            // Like the position column: only there when some ally has an icon.
            let icon_column = select.allies.iter().any(|a| {
                a.champion
                    .as_ref()
                    .is_some_and(|c| pictures.has(c.picture()))
            });
            for ally in &select.allies {
                ally_block(ui, ally, width, icon_column, select.queue, pictures);
                ui.add_space(8.0);
            }
            ui.separator();
            enemies(ui, &select.enemies, pictures);
        });
    command
}

/// `Runes for Ahri`, with the buttons for them on the right, and a line under
/// it when something went wrong.
fn rune_line(ui: &mut Ui, runes: &RuneLine) -> Option<Command> {
    let colors = style::colors(ui);
    let RuneLine {
        champion,
        saved,
        status,
    } = runes;
    let name = &champion.name;
    let mut command = None;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(*status != RuneStatus::Busy, |ui| {
                // Named differently once there is a page to lose.
                let (save, hint) = if *saved {
                    (
                        "Replace saved",
                        format!(
                            "Save the page selected in the client for {name}, \
                             in place of the one saved before"
                        ),
                    )
                } else {
                    (
                        "Save current",
                        format!("Save the page selected in the client for {name}"),
                    )
                };
                if ui.button(save).on_hover_text(hint).clicked() {
                    command = Some(Command::SaveRunes(champion.id));
                }
                if *saved
                    && ui
                        .button("Import")
                        .on_hover_text(
                            "Put the saved page into the client and select it. It takes the \
                             place of Oxward's earlier page; your own pages stay as they are.",
                        )
                        .clicked()
                {
                    command = Some(Command::ImportRunes(champion.id));
                }
            });
            let text = match status {
                RuneStatus::Saved => RichText::new(format!("Saved for {name}")).color(colors.win),
                RuneStatus::Imported => {
                    RichText::new(format!("Imported for {name}")).color(colors.win)
                }
                RuneStatus::Idle | RuneStatus::Busy | RuneStatus::Failed(_) => {
                    RichText::new(format!("Runes for {name}")).weak()
                }
            };
            // What is left of the line, for a long name in a narrow window.
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(text).truncate());
            });
        });
    });
    if let RuneStatus::Failed(why) = status {
        ui.label(RichText::new(rune_failure(*why)).color(colors.loss).small());
    }
    command
}

fn rune_failure(why: RuneFailure) -> &'static str {
    match why {
        RuneFailure::NotRead => "Not saved: the client didn't say which page is selected.",
        RuneFailure::Unfinished => "Not saved: the selected page isn't finished.",
        RuneFailure::NotSaved => {
            "Not saved: runes.toml can't be read or written. See Oxward's log."
        }
        RuneFailure::NoRoom => "Not imported: no room for one more page. Delete one in the client.",
        RuneFailure::NotImported => {
            "Not imported: the client refused the page or didn't answer. Try again."
        }
    }
}

/// `Bans`, then each team's bans as icons, or as names while any icon is
/// missing.
fn bans(ui: &mut Ui, select: &ChampSelect, pictures: &mut Pictures) {
    let all: Vec<_> = select
        .my_bans
        .iter()
        .chain(&select.their_bans)
        .map(Some)
        .collect();
    let as_icons = show_as_icons(pictures, &all);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Bans").weak());
        if as_icons {
            icon_row(ui, pictures, &select.my_bans);
            ui.label(RichText::new("|").weak());
            icon_row(ui, pictures, &select.their_bans);
        } else {
            ui.label(names(select.my_bans.iter().map(|c| c.name.as_str())));
            ui.label(RichText::new("|").weak());
            ui.label(names(select.their_bans.iter().map(|c| c.name.as_str())));
        }
    });
}

/// Icons for these champions, or `-` for none.
fn icon_row(ui: &mut Ui, pictures: &mut Pictures, champions: &[Champion]) {
    if champions.is_empty() {
        ui.label(RichText::new("-").weak());
    }
    for champion in champions {
        champion_icon(ui, pictures, champion, LINE_ICON, Color32::WHITE);
    }
}

/// Whether a line of champions is drawn as icons: only when it has a
/// champion, and every champion has an icon. One without keeps the whole line
/// as names, so a line never mixes the two. `None` is a slot with no
/// champion yet.
fn show_as_icons(pictures: &Pictures, slots: &[Option<&Champion>]) -> bool {
    slots.iter().any(Option::is_some) && slots.iter().flatten().all(|c| pictures.has(c.picture()))
}

fn ally_block(
    ui: &mut Ui,
    ally: &Ally,
    position_width: f32,
    icon_column: bool,
    queue: Option<i64>,
    pictures: &mut Pictures,
) {
    ui.horizontal_top(|ui| {
        if position_width > 0.0 {
            ui.allocate_ui_with_layout(
                egui::vec2(position_width, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_width(position_width);
                    ui.label(
                        RichText::new(player::position(&ally.position))
                            .weak()
                            .small(),
                    );
                },
            );
        }
        if icon_column {
            ally_icon(ui, ally, pictures);
        }
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                match &ally.champion {
                    Some(champion) => {
                        // Never both: `strong` wins over `weak`.
                        let name = RichText::new(&champion.name).size(15.0);
                        ui.label(if ally.locked {
                            name.strong()
                        } else {
                            name.weak()
                        });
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
                    ui.label(RichText::new("you").color(style::colors(ui).accent).small());
                }
            });
            lookup(ui, ally, queue);
        });
    });
}

/// The ally's champion icon, dimmed while it is only hovered. An empty space
/// of the same size when there is no icon, to keep the lines aligned.
fn ally_icon(ui: &mut Ui, ally: &Ally, pictures: &mut Pictures) {
    let tint = if ally.locked {
        Color32::WHITE
    } else {
        Color32::WHITE.gamma_multiply(0.5)
    };
    let drawn = ally
        .champion
        .as_ref()
        .is_some_and(|champion| champion_icon(ui, pictures, champion, ALLY_ICON, tint));
    if !drawn {
        ui.allocate_space(egui::vec2(ALLY_ICON, ALLY_ICON));
    }
}

fn lookup(ui: &mut Ui, ally: &Ally, queue: Option<i64>) {
    let stats = match &ally.lookup {
        Lookup::Off => return,
        Lookup::Loading => return weak_line(ui, "loading…"),
        Lookup::Failed => return weak_line(ui, "no data"),
        Lookup::Done(stats) => stats,
    };
    let shown_any = rank_and_mastery(ui, stats) | form_and_games(ui, ally, stats, queue);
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
        if let Some(rank) = &stats.rank {
            let text = player::rank(ui, rank);
            ui.label(text);
        }
        if let Some(mastery) = &stats.mastery {
            if stats.rank.is_some() {
                dot(ui);
            }
            ui.label(player::mastery(mastery))
                .on_hover_text("Mastery level and points on this champion");
        }
    });
    true
}

/// `W W L W L · 9 games 56% · 6.0/3.0/8.0`; false when no games are known.
fn form_and_games(ui: &mut Ui, ally: &Ally, stats: &PlayerStats, queue: Option<i64>) -> bool {
    let recent = stats.recent.as_deref().unwrap_or_default();
    if recent.is_empty() {
        return false;
    }
    let in_queue = player::in_queue(queue);
    let colors = style::colors(ui);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for &win in recent {
            let (letter, color) = player::letter(win, colors);
            ui.label(RichText::new(letter).color(color).strong());
        }
        if let (Some(champion), Some(games)) = (&ally.champion, &stats.on_champion) {
            ui.spacing_mut().item_spacing.x = 6.0;
            dot(ui);
            let sample = player::sample(&champion.name, games, queue);
            ui.label(format::record(games))
                .on_hover_text(format!("Wins {sample}"));
            dot(ui);
            ui.label(format::kda(games))
                .on_hover_text(format!("Average kills / deaths / assists {sample}"));
        }
    })
    .response
    .on_hover_text(format!("Their last games{in_queue}, newest first"));
    true
}

fn enemies(ui: &mut Ui, enemies: &[Enemy], pictures: &mut Pictures) {
    let slots: Vec<_> = enemies.iter().map(|e| e.champion.as_ref()).collect();
    let as_icons = show_as_icons(pictures, &slots);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Enemies").weak());
        if as_icons {
            for slot in &slots {
                match slot {
                    Some(champion) => {
                        champion_icon(ui, pictures, champion, LINE_ICON, Color32::WHITE);
                    }
                    None => {
                        player::empty_frame(ui, LINE_ICON);
                    }
                }
            }
        } else {
            ui.label(names(
                slots.iter().map(|c| c.map_or("-", |c| c.name.as_str())),
            ));
        }
    });
}

/// What the user clicked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clicks {
    /// Something for the app shell.
    pub command: Option<Command>,
    pub settings: bool,
}

pub fn status_bar(ui: &mut Ui, snapshot: &Snapshot, settings_open: bool) -> Clicks {
    let mut clicks = Clicks::default();
    ui.horizontal(|ui| {
        // Tight, so the buttons fit beside the status in the narrowest window.
        ui.spacing_mut().item_spacing.x = 4.0;
        let colors = style::colors(ui);
        let (color, text) = match &snapshot.client {
            Client::Waiting => (colors.offline, "No client"),
            Client::Connected(_) => (colors.win, "Client"),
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
        if offers_key_reload(snapshot) {
            let button = egui::Button::new(RichText::new("Reload key").small()).small();
            let hint = "Read RIOT_API_KEY and OXWARD_PLATFORM from .env again";
            if ui.add(button).on_hover_text(hint).clicked() {
                clicks.command = Some(Command::ReloadKey);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Text, not a gear: the gear comes from the system emoji font, in
            // its own colours, and fades on the light theme.
            let button = egui::Button::new(RichText::new("Settings").small())
                .small()
                .selected(settings_open);
            clicks.settings = ui.add(button).clicked();
            if let Source::Replay { name, finished } = &snapshot.source {
                let state = if *finished { "finished" } else { "replay" };
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{name} ({state})"))
                            .small()
                            .color(colors.demo),
                    )
                    .truncate(),
                );
            }
        });
    });
    clicks
}

/// The key (and server) can be reloaded when the lookups are off for a reason
/// the user can fix in `.env`, on the live client. A recording plays without
/// the Riot API, so reloading would do nothing there.
fn offers_key_reload(snapshot: &Snapshot) -> bool {
    matches!(
        snapshot.riot,
        RiotStatus::NoKey | RiotStatus::Rejected | RiotStatus::UnknownServer
    ) && !snapshot.demo
        && snapshot.source == Source::Live
}

fn riot_status(status: &RiotStatus, demo: bool) -> (String, &'static str) {
    if demo {
        return ("Demo data".to_owned(), "Made up; no Riot API calls.");
    }
    match status {
        RiotStatus::NoKey => (
            "Ranks off: no API key".to_owned(),
            "Put a Riot API key in RIOT_API_KEY in .env (see .env.example), \
             then press Reload key.",
        ),
        RiotStatus::Rejected => (
            "API key rejected".to_owned(),
            "Development keys expire after 24 hours. Put a new key in .env, \
             then press Reload key.",
        ),
        RiotStatus::Starting => ("Riot API starting".to_owned(), ""),
        RiotStatus::UnknownServer => (
            "Unknown server".to_owned(),
            "Set OXWARD_PLATFORM in .env, for example euw1, then press Reload key.",
        ),
        RiotStatus::On(server) => (format!("Riot API · {}", server.to_uppercase()), ""),
    }
}

/// The settings screen. Changes are made in `settings` as they are clicked;
/// true when "Done" was pressed. The settings that need the tray icon are
/// off limits when there is none.
pub fn settings(ui: &mut Ui, settings: &mut Settings, tray: bool) -> bool {
    ui.heading("Settings");
    ui.add_space(8.0);
    ui.checkbox(&mut settings.always_on_top, "Always on top");
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Theme");
        ui.radio_value(&mut settings.theme, Theme::Dark, "Dark");
        ui.radio_value(&mut settings.theme, Theme::Light, "Light");
        ui.radio_value(&mut settings.theme, Theme::System, "System");
    });
    ui.add_space(4.0);
    ui.add_enabled(
        tray,
        egui::Checkbox::new(&mut settings.start_minimized, "Start minimized to the tray"),
    )
    .on_disabled_hover_text(NO_TRAY);
    ui.add_enabled(
        tray,
        egui::Checkbox::new(
            &mut settings.show_on_champ_select,
            "Show the window when champ select starts",
        ),
    )
    .on_disabled_hover_text(NO_TRAY);
    ui.add_space(12.0);
    ui.button("Done").clicked()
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use crate::model::{ChampSelect, ChampionStats, Icon, Mastery, Picture, Rank, Timer};
    use crate::testing;
    use crate::textures::Textures;
    use crate::window;

    use super::*;

    fn champion(id: i64) -> Champion {
        Champion {
            id,
            name: format!("Champion {id}"),
        }
    }

    /// Icons for these champions.
    fn icons(ids: &[i64]) -> HashMap<Picture, Icon> {
        ids.iter()
            .map(|id| (Picture::Champion(*id), icon()))
            .collect()
    }

    fn icon() -> Icon {
        Icon {
            size: 2,
            rgba: Arc::from(vec![255; 16]),
        }
    }

    #[test]
    fn a_line_is_drawn_as_icons_only_when_every_champion_has_one() {
        let icons = icons(&[1, 2]);
        let mut textures = Textures::default();
        let pictures = Pictures::new(&mut textures, &icons);
        let (a, b, without) = (champion(1), champion(2), champion(3));

        assert!(show_as_icons(&pictures, &[Some(&a), Some(&b)]));
        // A slot with no champion yet doesn't count against it.
        assert!(show_as_icons(&pictures, &[Some(&a), None, Some(&b)]));
        // One champion without an icon, or no champion at all: names.
        assert!(!show_as_icons(&pictures, &[Some(&a), Some(&without)]));
        assert!(!show_as_icons(&pictures, &[None, None]));
        assert!(!show_as_icons(&pictures, &[]));
    }

    /// Draws champ select for real, but without a window: egui can run a
    /// frame on its own.
    #[test]
    fn draws_champ_select_with_and_without_icons() {
        let ally = |champion: Option<Champion>, locked| Ally {
            champion,
            locked,
            ..Ally::default()
        };
        let at = Instant::now();
        let select = ChampSelect {
            queue: Some(420),
            timer: Timer {
                phase: "BAN_PICK".into(),
                left: Duration::from_secs(20),
                at,
            },
            my_bans: vec![champion(1)],
            their_bans: vec![champion(2), champion(3)],
            allies: vec![
                ally(Some(champion(1)), true),
                ally(Some(champion(2)), false),
                ally(None, false),
            ],
            enemies: vec![
                Enemy {
                    champion: Some(champion(2)),
                    ..Enemy::default()
                },
                Enemy::default(),
            ],
        };
        let ctx = egui::Context::default();
        let mut textures = Textures::default();
        let frame = |icons: &HashMap<Picture, Icon>, textures: &mut Textures| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(380.0, 640.0),
                )),
                ..egui::RawInput::default()
            };
            let mut pictures = Pictures::new(textures, icons);
            ctx.run_ui(input, |ui| {
                champ_select(ui, &select, None, &mut pictures, at);
            })
            .drop_without_applying_deltas();
        };

        // No icons yet: names, and nothing uploaded.
        frame(&HashMap::new(), &mut textures);
        assert_eq!(textures.uploaded(), 0);
        // Icons for some champions: those are uploaded, once, however often
        // they are drawn. Champion 3 has none, so its line stays names.
        let icons = icons(&[1, 2]);
        frame(&icons, &mut textures);
        frame(&icons, &mut textures);
        assert_eq!(textures.uploaded(), 2);
    }

    #[test]
    fn a_champion_that_is_only_hovered_is_dimmed() {
        let mut snapshot = with_clock(Duration::from_secs(20), Instant::now());
        let select = snapshot.champ_select.as_mut().unwrap();
        select.allies = [(1, true), (2, false)]
            .map(|(id, locked)| Ally {
                champion: Some(champion(id)),
                locked,
                ..Ally::default()
            })
            .to_vec();
        let drawn = testing::draw(&snapshot, [380.0, 640.0], 1.0);
        let color = |text: &str| {
            let found = drawn.texts.iter().find(|t| t.text == text);
            found.unwrap_or_else(|| panic!("{text}")).color
        };
        assert_eq!(color("Champion 2"), color("hovering"));
        assert_ne!(color("Champion 1"), color("Champion 2"));
    }

    /// Every text champ select draws for one ally.
    fn texts(ally: Ally) -> Vec<String> {
        fn collect(shape: &egui::Shape, found: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => found.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, found)),
                _ => {}
            }
        }
        let at = Instant::now();
        let select = ChampSelect {
            queue: Some(420),
            timer: Timer {
                phase: "BAN_PICK".into(),
                left: Duration::from_secs(20),
                at,
            },
            my_bans: vec![],
            their_bans: vec![],
            allies: vec![ally],
            enemies: vec![],
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(380.0, 640.0),
            )),
            ..egui::RawInput::default()
        };
        let mut textures = Textures::default();
        let icons = HashMap::new();
        let mut pictures = Pictures::new(&mut textures, &icons);
        let mut output = egui::Context::default().run_ui(input, |ui| {
            champ_select(ui, &select, None, &mut pictures, at);
        });
        let mut found = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut found);
        }
        output.textures_delta.clear();
        found
    }

    #[test]
    fn an_allys_lines_show_what_is_known_and_nothing_else() {
        let known = PlayerStats {
            rank: None,
            mastery: Some(Mastery {
                level: 7,
                points: 312_000,
            }),
            recent: Some(vec![true, false]),
            on_champion: Some(ChampionStats {
                games: 9,
                wins: 5,
                kills: 6.0,
                deaths: 3.0,
                assists: 8.0,
                out_of: 15,
            }),
        };
        let ally = Ally {
            champion: Some(champion(1)),
            riot_id: Some("Alice#EUW1".into()),
            lookup: Lookup::Done(known.clone()),
            ..Ally::default()
        };
        let shown = texts(ally.clone());
        let has = |text: &str| shown.iter().any(|t| t == text);
        for text in [
            "Alice#EUW1",
            "M7 312k",
            "W",
            "L",
            "9 games 56%",
            "6.0/3.0/8.0",
        ] {
            assert!(has(text), "{text} in {shown:?}");
        }
        // A rank that didn't load is left out, not shown as unranked.
        assert!(!has("Unranked"), "{shown:?}");
        assert!(!has("(hidden)"), "{shown:?}");

        let unranked = Lookup::Done(PlayerStats {
            rank: Some(Rank::Unranked),
            ..known
        });
        let shown = texts(Ally {
            lookup: unranked,
            ..ally
        });
        assert!(shown.iter().any(|t| t == "Unranked"), "{shown:?}");

        // A hidden player: no name, and no lines under it.
        let shown = texts(Ally {
            champion: Some(champion(1)),
            ..Ally::default()
        });
        assert!(shown.iter().any(|t| t == "(hidden)"), "{shown:?}");
        assert!(!shown.iter().any(|t| t == "no data"), "{shown:?}");
    }

    /// The texts on screen while the pointer is on the text `over`.
    fn hovered(queue: Option<i64>, ally: Ally, over: &str) -> Vec<String> {
        fn find(shape: &egui::Shape, texts: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Text(text) => {
                    // Where the glyphs are: a wrapped label's galley starts
                    // at the start of its line.
                    let middle = text.visual_bounding_rect().center();
                    texts.push((text.galley.text().to_owned(), middle));
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| find(s, texts)),
                _ => {}
            }
        }
        let at = Instant::now();
        let select = ChampSelect {
            queue,
            timer: Timer {
                phase: "BAN_PICK".into(),
                left: Duration::from_secs(20),
                at,
            },
            my_bans: vec![],
            their_bans: vec![],
            allies: vec![ally],
            enemies: vec![],
        };
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let mut textures = Textures::default();
        let icons = HashMap::new();
        let mut pointer = None;
        let mut texts = Vec::new();
        // The first frames lay everything out, the rest show the tooltip.
        for frame in 0..6 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(380.0, 640.0),
                )),
                time: Some(f64::from(frame)),
                events: pointer.into_iter().map(egui::Event::PointerMoved).collect(),
                ..egui::RawInput::default()
            };
            let mut pictures = Pictures::new(&mut textures, &icons);
            let mut output = ctx.run_ui(input, |ui| {
                champ_select(ui, &select, None, &mut pictures, at);
            });
            texts.clear();
            for clipped in &output.shapes {
                find(&clipped.shape, &mut texts);
            }
            output.textures_delta.clear();
            if frame == 1 {
                let found = texts.iter().find(|(text, _)| text == over);
                pointer = Some(found.expect("the text to point at").1);
            }
        }
        texts.into_iter().map(|(text, _)| text).collect()
    }

    #[test]
    fn hover_texts_name_the_queue_only_when_it_is_known() {
        let ally = Ally {
            champion: Some(champion(1)),
            riot_id: Some("Alice#EUW1".into()),
            lookup: Lookup::Done(PlayerStats {
                rank: None,
                mastery: None,
                recent: Some(vec![true]),
                on_champion: Some(ChampionStats {
                    games: 9,
                    wins: 5,
                    kills: 6.0,
                    deaths: 3.0,
                    assists: 8.0,
                    out_of: 15,
                }),
            }),
            ..Ally::default()
        };
        let sample = "on Champion 1, in their last 15 games";
        for (queue, suffix) in [(Some(420), " in this queue"), (None, "")] {
            for (over, tooltip) in [
                ("9 games 56%", format!("Wins {sample}{suffix}")),
                (
                    "6.0/3.0/8.0",
                    format!("Average kills / deaths / assists {sample}{suffix}"),
                ),
                ("W", format!("Their last games{suffix}, newest first")),
            ] {
                let shown = hovered(queue, ally.clone(), over);
                assert!(shown.contains(&tooltip), "{tooltip:?} in {shown:?}");
            }
        }
    }

    fn with_runes(name: &str, saved: bool, status: RuneStatus) -> Snapshot {
        Snapshot {
            runes: Some(RuneLine {
                champion: Champion {
                    id: 103,
                    name: name.to_owned(),
                },
                saved,
                status,
            }),
            ..with_clock(Duration::from_secs(20), Instant::now())
        }
    }

    /// What clicking on the text `on` asks the app shell to do.
    fn click(snapshot: &Snapshot, on: &str) -> Option<Command> {
        let size = [380.0, 640.0];
        let place = testing::draw(snapshot, size, 1.0)
            .texts
            .into_iter()
            .find(|t| t.text == on)
            .unwrap_or_else(|| panic!("{on}"))
            .place;
        let pos = egui::pos2(
            f32::midpoint(place.left, place.right),
            f32::midpoint(place.top, place.bottom),
        );
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let ctx = egui::Context::default();
        style::apply(&ctx, Theme::Dark);
        let mut textures = Textures::default();
        let mut asked = None;
        // The first frames lay everything out.
        for events in [
            vec![],
            vec![],
            vec![egui::Event::PointerMoved(pos)],
            vec![press(true)],
            vec![press(false)],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                events,
                ..egui::RawInput::default()
            };
            ctx.run_ui(input, |ui| {
                let no_settings = None::<fn(&mut Ui)>;
                let clicks =
                    window::contents(ui, snapshot, &mut textures, Instant::now(), no_settings);
                asked = asked.or(clicks.command);
            })
            .drop_without_applying_deltas();
        }
        asked
    }

    #[test]
    fn the_rune_buttons_ask_for_the_champion_they_name() {
        let first = with_runes("Ahri", false, RuneStatus::Idle);
        assert_eq!(click(&first, "Save current"), Some(Command::SaveRunes(103)));
        assert_eq!(click(&first, "Runes for Ahri"), None);

        let saved = with_runes("Ahri", true, RuneStatus::Idle);
        assert_eq!(click(&saved, "Import"), Some(Command::ImportRunes(103)));
        assert_eq!(
            click(&saved, "Replace saved"),
            Some(Command::SaveRunes(103))
        );

        // One at a time.
        let busy = with_runes("Ahri", true, RuneStatus::Busy);
        assert_eq!(click(&busy, "Import"), None);
        assert_eq!(click(&busy, "Replace saved"), None);
    }

    #[test]
    fn the_rune_line_says_how_the_click_ended() {
        let shown = |saved, status| -> Vec<String> {
            let snapshot = with_runes("Ahri", saved, status);
            let drawn = testing::draw(&snapshot, [560.0, 720.0], 1.0);
            drawn.texts.into_iter().map(|t| t.text).collect()
        };
        let has = |texts: &[String], text: &str| texts.iter().any(|t| t == text);

        let idle = shown(false, RuneStatus::Idle);
        assert!(
            has(&idle, "Runes for Ahri") && !has(&idle, "Import"),
            "{idle:?}"
        );
        assert!(has(&shown(true, RuneStatus::Saved), "Saved for Ahri"));
        assert!(has(&shown(true, RuneStatus::Imported), "Imported for Ahri"));
        let failed = shown(true, RuneStatus::Failed(RuneFailure::NoRoom));
        assert!(
            has(&failed, rune_failure(RuneFailure::NoRoom)),
            "{failed:?}"
        );
        assert!(has(&failed, "Import"), "to try again: {failed:?}");
    }

    #[test]
    fn without_runes_to_act_on_there_are_no_buttons() {
        let snapshot = with_clock(Duration::from_secs(20), Instant::now());
        let drawn = testing::draw(&snapshot, [380.0, 640.0], 1.0);
        for text in ["Save current", "Import", "Replace saved"] {
            assert!(!drawn.texts.iter().any(|t| t.text == text), "{text}");
        }
    }

    #[test]
    fn the_rune_line_fits_whatever_the_width_and_the_name() {
        // The names with the texts beside the buttons, and then the failures,
        // whose own line has no name in it.
        let mut cases = Vec::new();
        for name in ["Vi", "Nunu & Willump", "A champion with a very long name"] {
            cases.push((name, RuneStatus::Idle));
            cases.push((name, RuneStatus::Imported));
        }
        cases.push(("Ahri", RuneStatus::Saved));
        for why in [
            RuneFailure::NotRead,
            RuneFailure::Unfinished,
            RuneFailure::NotSaved,
            RuneFailure::NoRoom,
            RuneFailure::NotImported,
        ] {
            cases.push(("Ahri", RuneStatus::Failed(why)));
        }
        for (name, status) in cases {
            // The narrowest window and the default one.
            for width in [320.0, 560.0] {
                let drawn = testing::draw(&with_runes(name, true, status), [width, 640.0], 1.0);
                let wrong = drawn.misplaced();
                assert!(wrong.is_empty(), "{name}, {width}, {status:?}: {wrong:?}");
                // Cutting the name off is fine, the buttons never.
                for button in ["Import", "Replace saved"] {
                    assert!(drawn.texts.iter().any(|t| t.text == button), "{button}");
                }
            }
        }
    }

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

    #[test]
    fn offers_to_reload_only_what_a_reload_can_fix() {
        let live = |riot| Snapshot {
            riot,
            ..Snapshot::default()
        };
        assert!(offers_key_reload(&live(RiotStatus::NoKey)));
        assert!(offers_key_reload(&live(RiotStatus::Rejected)));
        assert!(offers_key_reload(&live(RiotStatus::UnknownServer)));
        assert!(!offers_key_reload(&live(RiotStatus::Starting)));
        assert!(!offers_key_reload(&live(RiotStatus::On("euw1".into()))));

        // Nothing to reload when the data is made up or comes from a file.
        let demo = Snapshot {
            demo: true,
            ..live(RiotStatus::NoKey)
        };
        assert!(!offers_key_reload(&demo));
        let replay = Snapshot {
            source: Source::Replay {
                name: "a.jsonl".into(),
                finished: false,
            },
            ..live(RiotStatus::NoKey)
        };
        assert!(!offers_key_reload(&replay));
    }
}

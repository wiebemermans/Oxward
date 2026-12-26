//! The running game: both teams in one column, meant to be read at a glance on
//! a second screen.
//!
//! Every height here is known, so things are placed at fixed positions in a
//! block allocated for them. egui's own rows are at least 20 points high, too
//! much for ten players in one window.

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Color32, FontId, Label, Layout, Rect, Response, RichText, Ui, UiBuilder, Vec2,
    WidgetText,
};

use crate::format;
use crate::model::{Game, GamePlayer, Item, ItemLead, Lookup, PlayerStats, Side, Team};
use crate::player;
use crate::style;
use crate::textures::Pictures;

/// From this width the items fit beside the numbers; below it they get a row
/// of their own.
const WIDE: f32 = 420.0;

/// The number columns, each as wide as the longest text it usually holds.
const KDA_WIDTH: f32 = 62.0;
const CS_WIDTH: f32 = 34.0;
const VALUE_WIDTH: f32 = 45.0;
/// Between two number columns.
const COLUMN_GAP: f32 = 8.0;
/// Between the item value and the items.
const ITEMS_GAP: f32 = 10.0;

/// The position and level column.
const SIDE_WIDTH: f32 = 30.0;
const ICON_LEFT: f32 = 36.0;
const ICON: f32 = 32.0;
/// Where a player's text starts: clear of the icon.
const TEXT_LEFT: f32 = 76.0;

/// The three lines of a player: names and numbers, Riot ID and rank, and what
/// they did with this champion and lately.
const LINE_1: f32 = 19.0;
const LINE_2: f32 = 17.0;
const LINE_3: f32 = 16.0;
const TEAM_LINE: f32 = 22.0;
/// Extra room between two players.
const PLAYER_GAP: f32 = 2.0;
/// Room kept after a Riot ID for `you`.
const YOU_WIDTH: f32 = 24.0;

const ITEM: f32 = 22.0;
const ITEM_GAP: f32 = 2.0;
/// The trinket stands a little apart from the other items.
const TRINKET_GAP: f32 = 4.0;
const TRINKET_SLOT: u32 = 6;
/// The slots of the inventory, next to the trinket's.
const SLOTS: usize = 6;
/// Two rows of items.
const ITEMS_HEIGHT: f32 = 2.0 * ITEM + ITEM_GAP;
/// Three columns of items and the trinket's.
const ITEMS_WIDTH: f32 = 4.0 * ITEM + 3.0 * ITEM_GAP + TRINKET_GAP;

const VALUE_HOVER: &str = "What their items cost in the shop, not their gold. \
                           For an enemy: the items your team last saw. 9.4k+ means at least 9.4k: \
                           the game leaves out a bot laner's boots after their role quest.";
const CS_HOVER: &str = "The game rounds this down to tens. 20+ means at least 20: \
                        for other junglers the game leaves out most of their camps.";
const LEAD_HOVER: &str = "How much more this team's items cost than the other team's. \
                          Without a colour, a bot laner's missing boots could turn it around.";

/// Where the columns are, in points from the left edge of the panel. The
/// numbers are given by their right edges, which they line up on.
#[derive(Clone, Copy)]
struct Columns {
    width: f32,
    wide: bool,
    kda: f32,
    cs: f32,
    value: f32,
}

impl Columns {
    fn new(width: f32) -> Self {
        let wide = width >= WIDE;
        let value = if wide {
            width - ITEMS_WIDTH - ITEMS_GAP
        } else {
            width
        };
        let cs = value - VALUE_WIDTH - COLUMN_GAP;
        let kda = cs - CS_WIDTH - COLUMN_GAP;
        Self {
            width,
            wide,
            kda,
            cs,
            value,
        }
    }
}

/// A block of known height that things are placed in, in points from its top
/// left corner.
#[derive(Clone, Copy)]
struct Block(Rect);

impl Block {
    fn allocate(ui: &mut Ui, width: f32, height: f32) -> Self {
        let size = egui::vec2(width, height);
        Self(ui.allocate_exact_size(size, egui::Sense::hover()).0)
    }

    fn rect(self, left: f32, right: f32, top: f32, height: f32) -> Rect {
        let min = self.0.min + egui::vec2(left, top);
        Rect::from_min_size(min, egui::vec2((right - left).max(0.0), height))
    }
}

/// A child `Ui` that fills `rect`, without moving the parent's cursor.
fn child(ui: &mut Ui, rect: Rect, align: Align) -> Ui {
    let layout = if align == Align::Max {
        Layout::right_to_left(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    ui.new_child(UiBuilder::new().max_rect(rect).layout(layout))
}

/// Text on the left of `rect`, cut off with `…` when it doesn't fit.
fn text(ui: &mut Ui, rect: Rect, text: impl Into<WidgetText>) -> Response {
    child(ui, rect, Align::Min).add(Label::new(text).truncate())
}

/// For the numbers: brighter than plain text, to be readable from a distance,
/// but not as bright as the names of the champions.
fn number_color(ui: &Ui) -> Color32 {
    ui.visuals().widgets.inactive.text_color()
}

/// A number, or another short text, against the right edge of `rect`. Never
/// cut off: a long one reaches into the gap beside its column.
fn number(ui: &mut Ui, rect: Rect, text: impl Into<WidgetText>) -> Response {
    child(ui, rect, Align::Max).add(Label::new(text).extend())
}

pub fn show(ui: &mut Ui, game: &Game, pictures: &mut Pictures) {
    header(ui, game.queue);
    ui.separator();
    let knows_me = game.teams.iter().flat_map(|t| &t.players).any(|p| p.me);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let columns = Columns::new(ui.available_width());
            let mut drawn_a_team = false;
            for (index, team) in game.teams.iter().enumerate() {
                if team.players.is_empty() {
                    continue;
                }
                if std::mem::replace(&mut drawn_a_team, true) {
                    ui.separator();
                }
                let name = match (knows_me, index, team.side) {
                    (true, 0, _) => "Your team",
                    (true, _, _) => "Enemy team",
                    (false, _, Side::Blue) => "Blue team",
                    (false, _, Side::Red) => "Red team",
                };
                let lead = game.item_lead().filter(|_| index == 0);
                team_line(ui, columns, name, team, lead, knows_me);
                for player in &team.players {
                    player_block(ui, columns, player, game.queue, pictures);
                    ui.add_space(PLAYER_GAP);
                }
            }
        });
}

/// The queue, and the names of the number columns.
fn header(ui: &mut Ui, queue: Option<i64>) {
    let columns = Columns::new(ui.available_width());
    let block = Block::allocate(ui, columns.width, LINE_1);
    let title = queue.and_then(format::queue).unwrap_or("Game");
    text(
        ui,
        block.rect(0.0, columns.kda - KDA_WIDTH, 0.0, LINE_1),
        RichText::new(title).strong().size(16.0),
    );
    let label = |ui: &mut Ui, right: f32, width: f32, name: &str| {
        let rect = block.rect(right - width, right, 0.0, LINE_1);
        number(ui, rect, RichText::new(name).weak().size(11.0))
    };
    label(ui, columns.kda, KDA_WIDTH, "K/D/A");
    label(ui, columns.cs, CS_WIDTH, "CS").on_hover_text(CS_HOVER);
    label(ui, columns.value, VALUE_WIDTH, "Items").on_hover_text(VALUE_HOVER);
}

/// A team's name and totals; `lead` is how far ahead it is in item value,
/// coloured only when one of the teams is the player's (`knows_me`) and the
/// lead is certain: red or green at a glance must not be the wrong one.
fn team_line(
    ui: &mut Ui,
    columns: Columns,
    name: &str,
    team: &Team,
    lead: Option<ItemLead>,
    knows_me: bool,
) {
    let block = Block::allocate(ui, columns.width, TEAM_LINE);
    let column = |right: f32, width: f32| block.rect(right - width, right, 0.0, TEAM_LINE);
    let name = text(
        ui,
        column(columns.kda - KDA_WIDTH, columns.kda - KDA_WIDTH),
        RichText::new(name).strong().size(15.0),
    );
    let score = RichText::new(format::score(team.score()));
    let score = score.size(14.0).color(number_color(ui));
    number(ui, column(columns.kda, KDA_WIDTH), score);
    let value = item_value(ui, team.item_value(), team.item_value_missing()).size(14.0);
    number(ui, column(columns.value, VALUE_WIDTH), value);

    let Some(lead) = lead else { return };
    let left = if columns.wide {
        columns.width - ITEMS_WIDTH
    } else {
        name.rect.right() - block.0.left() + COLUMN_GAP
    };
    let mut value = RichText::new(format::gold_lead(lead.value)).size(14.0);
    if knows_me && lead.certain {
        let colors = style::colors(ui);
        value = value.color(if lead.value > 0 {
            colors.win
        } else {
            colors.loss
        });
    }
    text(ui, block.rect(left, columns.width, 0.0, TEAM_LINE), value).on_hover_text(LEAD_HOVER);
}

/// `missing` is how much the value may be too low at most.
fn item_value(ui: &Ui, value: Option<u32>, missing: u32) -> RichText {
    let Some(value) = value else {
        return RichText::new("–").weak();
    };
    let is_minimum = missing > 0;
    let text = RichText::new(format::item_value(value, is_minimum));
    if is_minimum {
        text.weak()
    } else {
        text.color(number_color(ui))
    }
}

fn player_block(
    ui: &mut Ui,
    columns: Columns,
    player: &GamePlayer,
    queue: Option<i64>,
    pictures: &mut Pictures,
) {
    // Without a name there is nothing to look up, so nothing from a lookup is
    // shown, whatever the snapshot holds.
    let lookup = match player.riot_id {
        Some(_) => &player.lookup,
        None => &Lookup::Off,
    };
    // Kept while loading, so rows don't jump when the data arrives.
    let mut lines = LINE_1 + LINE_2;
    if *lookup != Lookup::Off {
        lines += LINE_3;
    }
    let height = if columns.wide {
        lines.max(ITEMS_HEIGHT)
    } else {
        lines + ITEM_GAP + ITEM
    };
    // The background goes behind everything, so its place is taken first.
    let background = ui.painter().add(egui::Shape::Noop);
    let block = Block::allocate(ui, columns.width, height);
    if player.me {
        let visuals = ui.visuals();
        let rect = block.0.expand2(egui::vec2(2.0, 1.0));
        let shape = egui::Shape::rect_filled(rect, 4.0, visuals.faint_bg_color);
        ui.painter().set(background, shape);
    }

    side_column(ui, block, player);
    champion(ui, block, player, pictures);
    numbers(ui, columns, block, player);
    name_line(ui, columns, block, player, lookup);
    if let Lookup::Done(stats) = lookup {
        history(ui, columns, block, player, stats, queue);
    }
    let (left, top) = if columns.wide {
        (columns.width - ITEMS_WIDTH, 0.0)
    } else {
        (TEXT_LEFT, lines + ITEM_GAP)
    };
    let origin = block.0.min + egui::vec2(left, top);
    items(ui, origin, columns.wide, &player.items, pictures);
}

/// The position with the level under it; only the level where there are no
/// positions.
fn side_column(ui: &mut Ui, block: Block, player: &GamePlayer) {
    let position = player::position(&player.position);
    let mut top = 0.0;
    if !position.is_empty() {
        let rect = block.rect(0.0, SIDE_WIDTH, top, LINE_1);
        text(ui, rect, RichText::new(position).weak().size(11.0));
        top = LINE_1;
    }
    let rect = block.rect(0.0, SIDE_WIDTH, top, LINE_2);
    text(ui, rect, RichText::new(player.level.to_string()).size(14.0));
}

/// The champion's icon, at half strength for a dead player.
fn champion(ui: &mut Ui, block: Block, player: &GamePlayer, pictures: &mut Pictures) {
    let mut ui = child(
        ui,
        block.rect(ICON_LEFT, ICON_LEFT + ICON, 2.0, ICON),
        Align::Min,
    );
    let tint = if player.dead {
        Color32::WHITE.gamma_multiply(0.5)
    } else {
        Color32::WHITE
    };
    let drawn = player
        .champion
        .as_ref()
        .is_some_and(|c| player::champion_icon(&mut ui, pictures, c, ICON, tint));
    if !drawn {
        player::empty_frame(&mut ui, ICON);
    }
}

/// The first line: champion name, K/D/A, CS and item value.
fn numbers(ui: &mut Ui, columns: Columns, block: Block, player: &GamePlayer) {
    let name = player.champion.as_ref().map_or("-", |c| c.name.as_str());
    // Never both: `strong` wins over `weak`.
    let name = RichText::new(name).size(16.0);
    let name = if player.dead {
        name.weak()
    } else {
        name.strong()
    };
    let right = columns.kda - KDA_WIDTH - 4.0;
    text(ui, block.rect(TEXT_LEFT, right, 0.0, LINE_1), name);

    let column = |right: f32, width: f32| block.rect(right - width, right, 0.0, LINE_1);
    let score = RichText::new(format::score(player.score())).size(15.0);
    let score = score.color(number_color(ui));
    number(ui, column(columns.kda, KDA_WIDTH), score);
    let creeps = format::creep_score(player.creep_score, player.creep_score_is_minimum);
    let creeps = RichText::new(creeps).size(15.0);
    let creeps = if player.creep_score_is_minimum {
        creeps.weak()
    } else {
        creeps.color(number_color(ui))
    };
    number(ui, column(columns.cs, CS_WIDTH), creeps);
    let value = item_value(ui, player.item_value, player.item_value_missing).size(15.0);
    number(ui, column(columns.value, VALUE_WIDTH), value);
}

/// The second line: who it is, and their rank or why there is none.
fn name_line(ui: &mut Ui, columns: Columns, block: Block, player: &GamePlayer, lookup: &Lookup) {
    let rank = match lookup {
        Lookup::Off => None,
        Lookup::Loading => Some(RichText::new("loading…").weak()),
        Lookup::Done(stats) if !is_empty(stats) => {
            stats.rank.as_ref().map(|rank| player::rank(ui, rank))
        }
        Lookup::Failed | Lookup::Done(_) => Some(RichText::new("no data").weak()),
    };
    let mut right = columns.value;
    if let Some(rank) = rank {
        let rect = block.rect(TEXT_LEFT, right, LINE_1, LINE_2);
        let rank = number(ui, rect, rank.size(13.0));
        right = rank.rect.left() - block.0.left() - COLUMN_GAP;
    }
    if player.me {
        right -= YOU_WIDTH;
    }
    let name = match &player.riot_id {
        Some(name) => RichText::new(name),
        None if player.bot => RichText::new("(bot)").weak(),
        None => RichText::new("(hidden)").weak(),
    };
    let rect = block.rect(TEXT_LEFT, right, LINE_1, LINE_2);
    let name = text(ui, rect, name.size(14.0));
    if player.me {
        let left = name.rect.right() - block.0.left() + 4.0;
        let you = RichText::new("you").color(style::colors(ui).accent).small();
        text(ui, block.rect(left, left + YOU_WIDTH, LINE_1, LINE_2), you);
    }
}

/// A lookup that came back with nothing to show.
fn is_empty(stats: &PlayerStats) -> bool {
    stats.rank.is_none()
        && stats.mastery.is_none()
        && stats.recent.as_ref().is_none_or(Vec::is_empty)
        && stats.on_champion.is_none()
}

/// The third line, such as `M7 312k · WWLWL · 9 games 56%`, leaving out what
/// isn't known.
fn history(
    ui: &mut Ui,
    columns: Columns,
    block: Block,
    player: &GamePlayer,
    stats: &PlayerStats,
    queue: Option<i64>,
) {
    let colors = style::colors(ui);
    let (plain, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let mut line = LayoutJob::default();
    let mut hover = Vec::new();
    let add = |line: &mut LayoutJob, part: &str, color: Color32| {
        line.append(
            part,
            0.0,
            TextFormat::simple(FontId::proportional(13.0), color),
        );
    };
    let separate = |line: &mut LayoutJob| {
        if !line.is_empty() {
            add(line, " · ", weak);
        }
    };

    if let Some(mastery) = &stats.mastery {
        add(&mut line, &player::mastery(mastery), plain);
        hover.push("M: mastery level and points on this champion".to_owned());
    }
    let recent = stats.recent.as_deref().unwrap_or_default();
    if !recent.is_empty() {
        separate(&mut line);
        for &win in recent {
            let (letter, color) = player::letter(win, colors);
            add(&mut line, letter, color);
        }
        let in_queue = player::in_queue(queue);
        hover.push(format!("W/L: their last games{in_queue}, newest first"));
    }
    if let Some(games) = &stats.on_champion {
        separate(&mut line);
        add(&mut line, &format::record(games), plain);
        let champion = player
            .champion
            .as_ref()
            .map_or("this champion", |c| c.name.as_str());
        let sample = player::sample(champion, games, queue);
        hover.push(format!("Record: wins {sample}"));
        hover.push(format!(
            "Average kills / deaths / assists: {}",
            format::kda(games)
        ));
    }
    if line.is_empty() {
        return;
    }
    let rect = block.rect(TEXT_LEFT, columns.value, LINE_1 + LINE_2, LINE_3);
    text(ui, rect, line).on_hover_text(hover.join("\n"));
}

/// The items from `origin`, in the order given: two rows of three with the
/// trinket's column beside them, or one row in a narrow window. A seventh, which
/// the game doesn't report yet (a bot laner's boots after their role quest), has
/// a place above the trinket; there is no room for more.
fn items(ui: &mut Ui, origin: egui::Pos2, wide: bool, items: &[Item], pictures: &mut Pictures) {
    let at = |column: usize, row: usize, extra: f32| -> Vec2 {
        let step = ITEM + ITEM_GAP;
        egui::vec2(column as f32 * step + extra, row as f32 * step)
    };
    let mut draw = |offset: Vec2, item: &Item| {
        let rect = Rect::from_min_size(origin + offset, Vec2::splat(ITEM));
        item_icon(&mut child(ui, rect, Align::Min), item, pictures);
    };
    let (trinkets, others): (Vec<&Item>, Vec<&Item>) =
        items.iter().partition(|item| item.slot == TRINKET_SLOT);
    for (n, item) in others.iter().take(SLOTS + 1).enumerate() {
        let offset = match n {
            _ if !wide => at(n, 0, 0.0),
            SLOTS => at(3, 0, TRINKET_GAP),
            _ => at(n % 3, n / 3, 0.0),
        };
        draw(offset, item);
    }
    if let Some(trinket) = trinkets.first() {
        let offset = if wide {
            at(3, 1, TRINKET_GAP)
        } else {
            at(others.len().clamp(SLOTS, SLOTS + 1), 0, TRINKET_GAP)
        };
        draw(offset, trinket);
    }
}

fn item_icon(ui: &mut Ui, item: &Item, pictures: &mut Pictures) {
    let response = match pictures.image(ui.ctx(), item.picture(), ITEM) {
        Some(image) => ui.add(image.corner_radius(3.0)),
        None => player::empty_frame(ui, ITEM),
    };
    if item.count > 1 {
        response.on_hover_text(format!("{} ×{}", item.name, item.count));
    } else {
        response.on_hover_text(&item.name);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::model::{
        self, ChampSelect, Champion, ChampionStats, Client, Mastery, Phase, Picture, Position,
        Rank, RankedQueue, Snapshot, Timer,
    };
    use crate::settings::Theme;
    use crate::testing::{Drawn, Icon, Text, draw};

    use super::*;

    const SCALES: [f32; 2] = [1.0, 2.0];
    /// The window's default size.
    const DEFAULT: [f32; 2] = [480.0, 720.0];
    /// Tall enough to draw everything, however narrow.
    const TALL: f32 = 2000.0;

    const POSITIONS: [Position; 5] = [
        Position::Top,
        Position::Jungle,
        Position::Middle,
        Position::Bottom,
        Position::Support,
    ];

    fn ranked(tier: &str, division: &str, lp: i32, instead: Option<RankedQueue>) -> Rank {
        Rank::Ranked {
            tier: tier.into(),
            division: division.into(),
            lp,
            instead,
        }
    }

    fn stats() -> PlayerStats {
        PlayerStats {
            rank: Some(ranked("GOLD", "II", 45, None)),
            mastery: Some(Mastery {
                level: 7,
                points: 312_000,
            }),
            recent: Some(vec![true, true, false, true, false]),
            on_champion: Some(ChampionStats {
                games: 9,
                wins: 5,
                kills: 6.0,
                deaths: 3.0,
                assists: 8.0,
                out_of: 15,
            }),
        }
    }

    /// Player `n` (0 to 9), with numbers of their own.
    fn player(n: u32) -> GamePlayer {
        GamePlayer {
            position: POSITIONS[n as usize % 5].clone(),
            champion: Some(Champion {
                id: i64::from(n) + 1,
                name: format!("Champion {n}"),
            }),
            riot_id: Some(format!("Player{n}#EUW")),
            lookup: Lookup::Done(stats()),
            level: 11 + n,
            kills: n,
            deaths: 2,
            assists: 3,
            creep_score: 100 + 10 * n,
            item_value: Some(5_000 + 100 * n),
            items: (0..=6)
                .map(|slot| Item {
                    id: i64::from(1000 + slot),
                    name: format!("Item {slot}"),
                    slot,
                    count: 1,
                })
                .collect(),
            ..GamePlayer::default()
        }
    }

    /// Ten players, the first of them the signed-in one.
    fn game() -> Game {
        let mut teams = [(Side::Blue, 0), (Side::Red, 5)].map(|(side, first)| Team {
            side,
            players: (first..first + 5).map(player).collect(),
        });
        teams[0].players[0].me = true;
        Game {
            queue: Some(420),
            teams,
        }
    }

    /// The longest texts a game is likely to have.
    fn long_game() -> Game {
        let mut game = game();
        let players = game.teams.iter_mut().flat_map(|t| &mut t.players);
        for (n, player) in players.enumerate() {
            let name = if n % 2 == 0 {
                "Nunu & Willump"
            } else {
                "Aurelion Sol"
            };
            player.champion = Some(Champion {
                id: n as i64 + 1,
                name: name.into(),
            });
            player.riot_id = Some("Wwwwwwwwwwwwwwww#EUW12".into());
            player.level = 18;
            (player.kills, player.deaths, player.assists) = (24, 18, 32);
            player.creep_score = 340;
            player.item_value = Some(18_500);
            if player.position == Position::Bottom {
                player.item_value_missing = 1_250;
            }
            let mut stats = stats();
            stats.rank = Some(if n % 2 == 0 {
                ranked("GRANDMASTER", "I", 1234, None)
            } else {
                ranked("EMERALD", "III", 99, Some(RankedQueue::Solo))
            });
            stats.mastery = Some(Mastery {
                level: 10,
                points: 1_200_000,
            });
            stats.on_champion = stats.on_champion.map(|games| ChampionStats {
                games: 15,
                wins: 15,
                ..games
            });
            player.lookup = Lookup::Done(stats);
        }
        game
    }

    fn snapshot(game: Game) -> Snapshot {
        Snapshot {
            client: Client::Connected(Some(Phase::InGame)),
            game: Some(game),
            ..Snapshot::default()
        }
    }

    /// The game with an icon for every champion and item in it.
    fn with_icons(game: Game) -> Snapshot {
        let players = game.teams.iter().flat_map(|t| &t.players);
        let pictures = players.flat_map(|player| {
            let champion = player.champion.as_ref().map(Champion::picture);
            champion
                .into_iter()
                .chain(player.items.iter().map(Item::picture))
        });
        let icon = model::Icon {
            size: 2,
            rgba: Arc::from(vec![255; 16]),
        };
        let icons: HashMap<Picture, model::Icon> =
            pictures.map(|picture| (picture, icon.clone())).collect();
        Snapshot {
            icons: Arc::new(icons),
            ..snapshot(game)
        }
    }

    fn all<'a>(drawn: &'a Drawn, text: &str) -> Vec<&'a Text> {
        drawn.texts.iter().filter(|t| t.text == text).collect()
    }

    fn one<'a>(drawn: &'a Drawn, text: &str) -> &'a Text {
        let found = all(drawn, text);
        assert_eq!(found.len(), 1, "{text:?} in {:#?}", drawn.texts);
        found[0]
    }

    fn shows(drawn: &Drawn, part: &str) -> bool {
        drawn.texts.iter().any(|t| t.text.contains(part))
    }

    struct Theming {
        number: [u8; 4],
        weak: [u8; 4],
        win: [u8; 4],
        loss: [u8; 4],
    }

    /// The colours of the theme the tests draw in.
    fn theming() -> Theming {
        let ctx = egui::Context::default();
        style::apply(&ctx, Theme::Dark);
        let mut theming = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let colors = style::colors(ui);
            theming = Some(Theming {
                number: number_color(ui).to_array(),
                weak: ui.visuals().weak_text_color().to_array(),
                win: colors.win.to_array(),
                loss: colors.loss.to_array(),
            });
        })
        .drop_without_applying_deltas();
        theming.unwrap()
    }

    #[test]
    fn ten_full_players_fit_the_default_window() {
        for scale in SCALES {
            for demo in [false, true] {
                let snapshot = Snapshot {
                    demo,
                    ..snapshot(long_game())
                };
                let drawn = draw(&snapshot, DEFAULT, scale);
                for text in &drawn.texts {
                    assert!(text.place.inside, "{text:?} at {scale}, demo {demo}");
                    assert!(text.place.bottom <= DEFAULT[1], "{text:?}");
                }
                // Nobody is scrolled out of view.
                assert_eq!(all(&drawn, "24/18/32").len(), 10);
                assert_eq!(all(&drawn, "340").len(), 10);
                assert_eq!(all(&drawn, "18.5k").len(), 8);
                assert_eq!(all(&drawn, "18.5k+").len(), 2, "the bot laners");
                let third = "M10 1.2M · WWLWL · 15 games 100%";
                assert_eq!(all(&drawn, third).len(), 10, "{:#?}", drawn.texts);
                assert_eq!(all(&drawn, "Grandmaster 1234 LP").len(), 5);
                assert_eq!(all(&drawn, "Emerald III 99 LP (solo)").len(), 5);
                assert_eq!(all(&drawn, "Nunu & Willump").len(), 5);
                assert_eq!(all(&drawn, "Aurelion Sol").len(), 5);
                // The last player ends above the status bar.
                let last = all(&drawn, third).pop().unwrap().place;
                assert!(last.bottom < one(&drawn, "Settings").place.top, "{last:?}");
            }
        }
    }

    #[test]
    fn nothing_overlaps_or_leaves_the_window_at_any_width() {
        let mut behind = long_game();
        behind.teams.swap(0, 1);
        behind.teams[0].players[0].item_value = Some(100);
        for game in [game(), long_game(), behind] {
            for width in [480.0, 380.0, 320.0] {
                for scale in SCALES {
                    let drawn = draw(&with_icons(game.clone()), [width, TALL], scale);
                    // Ten champions with seven items each.
                    assert_eq!(drawn.icons.len(), 80);
                    assert_eq!(drawn.misplaced(), [""; 0], "{width}, scale {scale}");
                }
            }
        }
    }

    #[test]
    fn the_numbers_line_up_on_their_right_edges() {
        for width in [480.0, 320.0] {
            for scale in SCALES {
                let drawn = draw(&snapshot(game()), [width, TALL], scale);
                let columns: [Vec<String>; 3] = [
                    (0..10).map(|n| format!("{n}/2/3")).collect(),
                    (0..10).map(|n| (100 + 10 * n).to_string()).collect(),
                    (0..10).map(|n| format!("5.{n}k")).collect(),
                ];
                for column in columns {
                    let right = |text: &String| one(&drawn, text).place.right;
                    let edges: Vec<f32> = column.iter().map(right).collect();
                    let spread = edges
                        .iter()
                        .fold(0.0_f32, |s, e| s.max((e - edges[0]).abs()));
                    assert!(spread <= 1.0, "{column:?}: {edges:?} at {width}");
                }
            }
        }
    }

    #[test]
    fn a_hidden_player_and_a_bot_show_nothing_about_who_they_are() {
        let theming = theming();
        for (bot, shown) in [(false, "(hidden)"), (true, "(bot)")] {
            let mut game = game();
            game.teams[1].players.truncate(1);
            // Even with data in the snapshot, without a name none of it shows.
            let player = &mut game.teams[1].players[0];
            (player.riot_id, player.bot) = (None, bot);
            game.teams[0].players.clear();
            let drawn = draw(&snapshot(game), DEFAULT, 1.0);
            assert_eq!(one(&drawn, shown).color, theming.weak);
            for part in ["#EUW", "Gold", "M7", "games", "loading", "no data"] {
                assert!(!shows(&drawn, part), "{part} for {shown}");
            }
        }
    }

    #[test]
    fn every_lookup_state_says_what_it_has() {
        let theming = theming();
        let alone = |lookup: Lookup| {
            let mut game = game();
            game.teams[0].players.truncate(1);
            game.teams[1].players.clear();
            game.teams[0].players[0].lookup = lookup;
            draw(&snapshot(game), DEFAULT, 1.0)
        };
        for (lookup, shown) in [
            (Lookup::Loading, "loading…"),
            (Lookup::Failed, "no data"),
            (Lookup::Done(PlayerStats::default()), "no data"),
        ] {
            let drawn = alone(lookup);
            assert_eq!(one(&drawn, shown).color, theming.weak);
            assert!(!shows(&drawn, "Gold") && !shows(&drawn, "games"));
        }

        let off = alone(Lookup::Off);
        one(&off, "Player0#EUW");
        for part in ["loading", "no data", "Gold", "M7"] {
            assert!(!shows(&off, part), "{part}");
        }

        let unranked = alone(Lookup::Done(PlayerStats {
            rank: Some(Rank::Unranked),
            ..stats()
        }));
        assert_eq!(one(&unranked, "Unranked").color, theming.weak);

        // Ranks that didn't load are left out, not called unranked.
        let no_rank = alone(Lookup::Done(PlayerStats {
            rank: None,
            ..stats()
        }));
        assert!(!shows(&no_rank, "Unranked") && !shows(&no_rank, "no data"));
        one(&no_rank, "M7 312k · WWLWL · 9 games 56%");

        // Only what is known.
        let mastery_only = alone(Lookup::Done(PlayerStats {
            mastery: stats().mastery,
            ..PlayerStats::default()
        }));
        one(&mastery_only, "M7 312k");
        assert!(!shows(&mastery_only, "no data"));
    }

    #[test]
    fn a_minimum_creep_score_is_weak() {
        let mut game = game();
        let jungler = &mut game.teams[1].players[1];
        (jungler.creep_score, jungler.creep_score_is_minimum) = (20, true);
        let drawn = draw(&snapshot(game), DEFAULT, 1.0);
        let theming = theming();
        assert_eq!(one(&drawn, "20+").color, theming.weak);
        assert_eq!(one(&drawn, "100").color, theming.number);
        assert_eq!(one(&drawn, "5.6k").color, theming.number);
    }

    #[test]
    fn a_minimum_item_value_is_weak() {
        let theming = theming();
        // A bot laner of either team, worth 5.3k and 5.8k.
        for (team, value, total) in [(0, "5.3k+", "26.0k+"), (1, "5.8k+", "28.5k+")] {
            let mut game = game();
            game.teams[team].players[3].item_value_missing = 1_250;
            let drawn = draw(&snapshot(game), DEFAULT, 1.0);
            assert_eq!(one(&drawn, value).color, theming.weak);
            assert_eq!(one(&drawn, total).color, theming.weak);
            assert_eq!(one(&drawn, "5.0k").color, theming.number);
        }
    }

    #[test]
    fn the_item_lead_has_no_colour_while_missing_items_could_turn_it_around() {
        let theming = theming();
        // Your team is 2.5k behind, and may have this much more.
        for (missing, certain) in [(1_250, true), (2_499, true), (2_500, false)] {
            let mut game = game();
            game.teams[0].players[3].item_value_missing = missing;
            let drawn = draw(&snapshot(game), DEFAULT, 1.0);
            let lead = one(&drawn, "-2.5k").color;
            assert_eq!(lead == theming.loss, certain, "{missing}");
            assert_ne!(lead, theming.win);
        }
    }

    #[test]
    fn the_item_lead_is_coloured_for_your_team_only() {
        let theming = theming();
        // The first team's items cost 26.0k, the second's 28.5k.
        let behind = draw(&snapshot(game()), DEFAULT, 1.0);
        assert_eq!(one(&behind, "-2.5k").color, theming.loss);
        one(&behind, "Your team");
        one(&behind, "Enemy team");

        let mut ahead = game();
        ahead.teams[0].players[0].item_value = Some(10_600);
        let ahead = draw(&snapshot(ahead), DEFAULT, 1.0);
        assert_eq!(one(&ahead, "+3.1k").color, theming.win);

        let mut unknown = game();
        unknown.teams[1].players[0].item_value = None;
        let unknown = draw(&snapshot(unknown), DEFAULT, 1.0);
        assert!(!shows(&unknown, "-2.5k") && !shows(&unknown, "+"));
        // The player's and their team's.
        let dashes = all(&unknown, "–");
        assert_eq!(dashes.len(), 2);
        assert!(dashes.iter().all(|t| t.color == theming.weak));

        let mut watched = game();
        watched.teams[0].players[0].me = false;
        let watched = draw(&snapshot(watched), DEFAULT, 1.0);
        let lead = one(&watched, "-2.5k").color;
        assert!(lead != theming.win && lead != theming.loss);
        one(&watched, "Blue team");
        one(&watched, "Red team");
        assert!(!shows(&watched, "Your") && !shows(&watched, "you"));
    }

    #[test]
    fn a_dead_player_is_dimmed() {
        let mut game = game();
        game.teams[0].players[1].dead = true;
        let drawn = draw(&with_icons(game), DEFAULT, 1.0);
        let weak = theming().weak;
        assert_eq!(one(&drawn, "Champion 1").color, weak);
        assert_ne!(one(&drawn, "Champion 2").color, weak);
        let dimmed: Vec<&Icon> = drawn.icons.iter().filter(|i| i.tint[3] < 255).collect();
        assert_eq!(dimmed.len(), 1, "only the champion, not the items");
        let (icon, name) = (dimmed[0].place, one(&drawn, "Champion 1").place);
        assert!(icon.top < name.bottom && name.top < icon.bottom);
    }

    #[test]
    fn items_fill_their_places_without_gaps() {
        // Where the items of a single player with these slots are, from the
        // first one, in columns and rows.
        let places = |slots: &[u32], width: f32| -> Vec<(f32, f32)> {
            let mut game = game();
            game.teams[0].players.truncate(1);
            game.teams[1].players.clear();
            let items = &mut game.teams[0].players[0].items;
            *items = slots
                .iter()
                .map(|&slot| Item {
                    id: i64::from(1000 + slot),
                    slot,
                    ..Item::default()
                })
                .collect();
            let icons = draw(&with_icons(game), [width, TALL], 1.0).icons;
            // The first icon is the champion's.
            let first = icons[1].place;
            let step = ITEM + ITEM_GAP;
            let places = icons[1..].iter().map(|icon| icon.place);
            places
                .map(|at| ((at.left - first.left) / step, (at.top - first.top) / step))
                .collect()
        };
        // The trinket's column stands 4 points further away.
        let apart = |column: f32| column + TRINKET_GAP / (ITEM + ITEM_GAP);

        // Something was sold from slot 1.
        let (wide, narrow) = (480.0, 320.0);
        assert_eq!(
            places(&[0, 2, 3, 6], wide),
            [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (apart(3.0), 1.0)]
        );
        assert_eq!(
            places(&[0, 2, 3, 6], narrow),
            [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (apart(6.0), 0.0)]
        );
        // A seventh item gets the place above the trinket, an eighth none.
        let full = places(&[0, 1, 2, 3, 4, 5, 7, 8, 6], wide);
        assert_eq!(full.len(), 8);
        assert_eq!(full[3], (0.0, 1.0));
        assert_eq!(full[6], (apart(3.0), 0.0));
        assert_eq!(full[7], (apart(3.0), 1.0));
        let full = places(&[0, 1, 2, 3, 4, 5, 7, 8, 6], narrow);
        assert_eq!(full[6..], [(6.0, 0.0), (apart(7.0), 0.0)]);
    }

    #[test]
    fn a_team_without_players_is_left_out() {
        let mut game = game();
        game.teams[1].players.clear();
        let drawn = draw(&snapshot(game), DEFAULT, 1.0);
        one(&drawn, "Your team");
        assert!(!shows(&drawn, "Enemy team"));
        assert!(!shows(&drawn, "+") && !shows(&drawn, "-"));
    }

    #[test]
    fn without_positions_the_level_stands_at_the_top() {
        let mut game = game();
        for player in game.teams.iter_mut().flat_map(|t| &mut t.players) {
            player.position = Position::None;
        }
        let drawn = draw(&snapshot(game), DEFAULT, 1.0);
        assert!(!shows(&drawn, "TOP"));
        let (level, name) = (one(&drawn, "11"), one(&drawn, "Champion 0"));
        assert!(
            level.place.top < name.place.bottom,
            "{level:?} and {name:?}"
        );
    }

    #[test]
    fn each_picture_is_on_the_atlas_once() {
        for scale in SCALES {
            // Ten champions, and seven items that all of them carry.
            let with = with_icons(game());
            assert_eq!(with.icons.len(), 17);
            assert_eq!(draw(&with, DEFAULT, scale).uploads, 17);
            let without = draw(&snapshot(game()), DEFAULT, scale);
            assert_eq!((without.uploads, without.icons.len()), (0, 0));
        }
    }

    #[test]
    fn champ_select_goes_before_the_game() {
        let mut snapshot = snapshot(game());
        snapshot.champ_select = Some(ChampSelect {
            queue: Some(420),
            timer: Timer {
                phase: "BAN_PICK".into(),
                left: Duration::from_secs(20),
                at: Instant::now(),
            },
            my_bans: vec![],
            their_bans: vec![],
            allies: vec![],
            enemies: vec![],
        });
        let drawn = draw(&snapshot, DEFAULT, 1.0);
        one(&drawn, "Ban & pick");
        assert!(!shows(&drawn, "Your team"));
    }

    #[test]
    fn says_so_while_the_game_has_no_list_of_players_yet() {
        let snapshot = Snapshot {
            client: Client::Connected(Some(Phase::InGame)),
            ..Snapshot::default()
        };
        let drawn = draw(&snapshot, DEFAULT, 1.0);
        one(&drawn, "In game");
        assert!(shows(&drawn, "Both teams show here"), "{:#?}", drawn.texts);
    }
}

//! What champ select and the running game show about a player in the same way:
//! position, champion icon, rank, mastery and recent results.

use eframe::egui::{self, Color32, Rect, RichText, StrokeKind, Ui};

use crate::format;
use crate::model::{Champion, ChampionStats, Mastery, Position, Rank};
use crate::style::{self, Colors};
use crate::textures::Pictures;

/// `TOP`, `JGL`, ... or nothing when no position is assigned.
pub fn position(position: &Position) -> String {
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

/// A champion's icon, `size` points square, with the name as hover text.
/// False, and nothing drawn, when there is no icon.
pub fn champion_icon(
    ui: &mut Ui,
    pictures: &mut Pictures,
    champion: &Champion,
    size: f32,
    tint: Color32,
) -> bool {
    let Some(image) = pictures.image(ui.ctx(), champion.picture(), size) else {
        return false;
    };
    ui.add(image.corner_radius(3.0).tint(tint))
        .on_hover_text(&champion.name);
    true
}

/// An empty frame the size of an icon, where there is no picture to show.
pub fn empty_frame(ui: &mut Ui, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    frame(ui, rect);
    response
}

fn frame(ui: &Ui, rect: Rect) {
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter()
        .rect_stroke(rect.shrink(0.5), 3.0, stroke, StrokeKind::Inside);
}

/// The rank in its tier's colour; weak for `Unranked`.
pub fn rank(ui: &Ui, rank: &Rank) -> RichText {
    let text = RichText::new(format::rank(rank));
    match rank {
        Rank::Ranked { tier, .. } => text.color(style::tier(ui, tier)),
        Rank::Unranked => text.weak(),
    }
}

/// `M7 312k`: mastery beside a champion that is named already.
pub fn mastery(mastery: &Mastery) -> String {
    format!(
        "M{} {}",
        mastery.level,
        format::short_number(mastery.points)
    )
}

/// `W` or `L`, in the colour of a win or a loss.
pub fn letter(win: bool, colors: &Colors) -> (&'static str, Color32) {
    if win {
        ("W", colors.win)
    } else {
        ("L", colors.loss)
    }
}

/// Which games the recent ones are, after "their last games" in a hover text.
/// Without a queue they are of any queue.
pub fn in_queue(queue: Option<i64>) -> &'static str {
    if queue.is_some() {
        " in this queue"
    } else {
        ""
    }
}

/// Which games a record on a champion counts, for its hover text.
pub fn sample(champion: &str, games: &ChampionStats, queue: Option<i64>) -> String {
    format!(
        "on {champion}, in their last {} games{}",
        games.out_of,
        in_queue(queue)
    )
}

pub fn weak_line(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).weak());
}

pub fn dot(ui: &mut Ui) {
    ui.label(RichText::new("·").weak());
}

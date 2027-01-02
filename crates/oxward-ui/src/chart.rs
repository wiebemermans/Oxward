//! The gold lead of your team over a game, with the fights and objectives on it.
//!
//! Yours is above and theirs is below, for the lead and for the marks, so red
//! against green is never the only difference between the two.
//!
//! What happened in the minute under the mouse stands in lines under the chart,
//! which are always there. A tooltip would cover the chart, and makes egui draw
//! again and again while it fades in.

use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, FontId, Label, Mesh, Painter, Pos2, Rect, RichText, Shape, Stroke, Ui,
};

use crate::format;
use crate::model::{Chart, Frame, Mark, Marked, Objective, Turn};
use crate::place::{Block, child, number_color};
use crate::style;

/// Left of the plot: the gold, and whose marks a row has.
const LEFT: f32 = 40.0;
/// Right of it: the lead at the end.
const RIGHT: f32 = 44.0;
/// Three rows of marks for each team: fights, monsters and buildings.
const ROW: f32 = 12.0;
const ROWS: f32 = 3.0 * ROW;
/// Under everything: the minutes.
const AXIS: f32 = 14.0;
/// The lowest and the highest the plot gets.
const PLOT: [f32; 2] = [120.0, 280.0];

/// A window at least this wide has room for the lines under the chart without
/// wrapping them.
const WIDE: f32 = 420.0;

const SMALL: f32 = 11.0;
/// How much room a letter takes.
const LETTER: f32 = 9.0;
/// Two texts on one axis stay this far apart.
const APART: f32 = 6.0;

/// The height of everything but the plot, in a window this wide.
fn rest(width: f32) -> f32 {
    2.0 * ROWS + AXIS + details_height(width)
}

/// The lines under the chart always take the same room, or what is under them
/// would jump with the mouse.
fn details_height(width: f32) -> f32 {
    if width < WIDE { 62.0 } else { 34.0 }
}

/// Draws the chart in about this `height`, with the turning point marked on it.
pub fn show(ui: &mut Ui, chart: &Chart, turn: Option<&Turn>, height: f32) {
    let width = ui.available_width();
    let plot = (height - rest(width)).clamp(PLOT[0], PLOT[1]);
    let size = egui::vec2(width, plot + 2.0 * ROWS + AXIS);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let scale = Scale::new(rect, plot, &chart.frames);
    let hovered = response.hover_pos().map(|mouse| scale.frame_at(mouse.x));

    let painter = ui.painter_at(rect);
    if let Some(turn) = turn {
        let from = scale.x(minutes(turn.from));
        let to = turn
            .to
            .map_or(scale.plot.right(), |to| scale.x(minutes(to)));
        let band = Rect::from_x_y_ranges(from..=to, scale.plot.y_range());
        let color = style::colors(ui).accent.gamma_multiply(0.18);
        painter.rect_filled(band, 0.0, color);
    }
    lead(ui, &painter, &scale, chart, hovered);
    axes(ui, &painter, &scale, &chart.frames);
    for ours in [true, false] {
        marks(ui, &painter, &scale, &chart.marks, ours);
    }

    let text = match hovered.and_then(|place| chart.frames.get(place.checked_sub(1)?..=place)) {
        Some([before, after]) => RichText::new(happened(before, after)).size(13.0),
        _ => RichText::new(legend(&chart.marks)).size(SMALL).weak(),
    };
    let block = Block::allocate(ui, width, details_height(width));
    child(ui, block.0, egui::Align::Min).add(Label::new(text).wrap());
}

fn minutes(minutes: u32) -> Duration {
    Duration::from_secs(u64::from(minutes) * 60)
}

/// Where a moment and a lead are on screen.
struct Scale {
    plot: Rect,
    /// The start and the end of each minute, from left to right.
    frames: Vec<f32>,
    /// How long the game took, in seconds.
    length: f32,
    /// The highest and the lowest lead there is room for.
    top: i64,
    bottom: i64,
}

impl Scale {
    fn new(rect: Rect, height: f32, frames: &[Frame]) -> Self {
        let min = rect.min + egui::vec2(LEFT, ROWS);
        let width = (rect.width() - LEFT - RIGHT).max(1.0);
        let leads = || frames.iter().map(|frame| frame.lead);
        let last = frames.last().map_or(Duration::ZERO, |frame| frame.at);
        let mut scale = Self {
            plot: Rect::from_min_size(min, egui::vec2(width, height)),
            frames: Vec::new(),
            length: last.as_secs_f32().max(1.0),
            top: round_up(leads().max().unwrap_or(0)),
            bottom: -round_up(-leads().min().unwrap_or(0)),
        };
        scale.frames = frames.iter().map(|frame| scale.x(frame.at)).collect();
        scale
    }

    fn x(&self, at: Duration) -> f32 {
        let part = (at.as_secs_f32() / self.length).min(1.0);
        self.plot.left() + part * self.plot.width()
    }

    fn y(&self, lead: i64) -> f32 {
        let part = (self.top - lead) as f32 / (self.top - self.bottom) as f32;
        self.plot.top() + part * self.plot.height()
    }

    /// The frame at the end of the minute that is at `x`.
    fn frame_at(&self, x: f32) -> usize {
        let ends = self.frames.iter().skip(1);
        let before = ends.take_while(|end| **end < x).count();
        (before + 1).min(self.frames.len().saturating_sub(1))
    }
}

/// Room for a lead of this size on one side, as a round number. Never less than
/// 1,000 gold, or a small lead would look like a big one.
fn round_up(lead: i64) -> i64 {
    let step = match lead {
        ..=5_000 => 1_000,
        5_001..=15_000 => 2_500,
        _ => 5_000,
    };
    ((lead + step - 1).div_euclid(step) * step).max(1_000)
}

/// The lead as a line, filled up to where nobody is ahead.
fn lead(ui: &Ui, painter: &Painter, scale: &Scale, chart: &Chart, hovered: Option<usize>) {
    let hairline = ui.visuals().widgets.noninteractive.bg_stroke;
    let mut zero = scale.y(0);
    hairline.round_center_to_pixel(ui.pixels_per_point(), &mut zero);
    // The lead moves along with it, or a game that starts even would start with
    // a sliver of the wrong colour.
    let moved = zero - scale.y(0);
    let points: Vec<Pos2> = chart
        .frames
        .iter()
        .zip(&scale.frames)
        .map(|(frame, x)| egui::pos2(*x, scale.y(frame.lead) + moved))
        .collect();

    if let Some(place) = hovered.filter(|place| *place > 0) {
        let minute = scale.frames[place - 1]..=scale.frames[place];
        // With the marks above and below it, which the text is about as well.
        let height = scale.plot.y_range().expand(ROWS);
        let color = ui.visuals().text_color().gamma_multiply(0.1);
        painter.rect_filled(Rect::from_x_y_ranges(minute, height), 0.0, color);
    }
    let colors = style::colors(ui);
    let fill = |color: Color32| color.gamma_multiply(0.35);
    let area = area(&points, zero, fill(colors.win), fill(colors.loss));
    painter.add(Shape::mesh(area));
    painter.hline(scale.plot.x_range(), zero, hairline);
    let ink = number_color(ui);
    if let Some(point) = hovered.and_then(|place| points.get(place)) {
        painter.circle_filled(*point, 3.5, ink);
    }
    painter.add(Shape::line(points, Stroke::new(1.5, ink)));
}

/// What is between the line and `zero`: in one colour above it and in another
/// below, cut exactly where the line crosses it. A mesh, because egui softens
/// the edges of other shapes, which would leave a seam at every minute.
fn area(line: &[Pos2], zero: f32, above: Color32, below: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    let mut piece = |a: Pos2, b: Pos2| {
        let color = if a.y + b.y < 2.0 * zero { above } else { below };
        let first = mesh.vertices.len() as u32;
        for corner in [a, b, egui::pos2(b.x, zero), egui::pos2(a.x, zero)] {
            mesh.colored_vertex(corner, color);
        }
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first, first + 2, first + 3);
    };
    for (a, b) in line.iter().zip(line.iter().skip(1)) {
        if (a.y - zero) * (b.y - zero) < 0.0 {
            let crossing = a.lerp(*b, (zero - a.y) / (b.y - a.y));
            piece(*a, crossing);
            piece(crossing, *b);
        } else {
            piece(*a, *b);
        }
    }
    mesh
}

/// The gold on the left, the lead at the end on the right, and the minutes.
fn axes(ui: &Ui, painter: &Painter, scale: &Scale, frames: &[Frame]) {
    let font = FontId::proportional(SMALL);
    let weak = ui.visuals().weak_text_color();
    let plot = scale.plot;
    let zero = scale.y(0);
    let left = plot.left() - 4.0;
    painter.text(
        egui::pos2(left, zero),
        Align2::RIGHT_CENTER,
        "0",
        font.clone(),
        weak,
    );
    for (lead, y, anchor) in [
        (scale.top, plot.top(), Align2::RIGHT_TOP),
        (scale.bottom, plot.bottom(), Align2::RIGHT_BOTTOM),
    ] {
        // Not over the zero, when one side is small.
        if (y - zero).abs() > 2.0 * SMALL {
            // `+15k`: these are round numbers.
            let text = format::gold_lead(lead).replace(".0k", "k");
            painter.text(egui::pos2(left, y), anchor, text, font.clone(), weak);
        }
    }
    let Some(last) = frames.last() else { return };
    let text = format::gold_lead(last.lead);
    let y = scale
        .y(last.lead)
        .clamp(plot.top() + SMALL / 2.0, plot.bottom() - SMALL / 2.0);
    let at = egui::pos2(plot.right() + 4.0, y);
    painter.text(
        at,
        Align2::LEFT_CENTER,
        text,
        font.clone(),
        number_color(ui),
    );

    let bottom = plot.bottom() + ROWS + AXIS;
    let end = format!("{} min", last.at.as_secs() / 60);
    let at = egui::pos2(plot.right(), bottom);
    let end = painter.text(at, Align2::CENTER_BOTTOM, end, font.clone(), weak);
    let step = if plot.width() < WIDE - LEFT - RIGHT {
        10
    } else {
        5
    };
    for minute in (0..).step_by(step) {
        let x = scale.x(minutes(minute));
        let text = painter.layout_no_wrap(minute.to_string(), font.clone(), weak);
        if minutes(minute) >= last.at || x + text.size().x / 2.0 + APART > end.left() {
            break;
        }
        painter.text(
            egui::pos2(x, bottom),
            Align2::CENTER_BOTTOM,
            minute,
            font.clone(),
            weak,
        );
    }
}

/// The marks of one team, in the three rows above or below the plot.
fn marks(ui: &Ui, painter: &Painter, scale: &Scale, marks: &[Mark], ours: bool) {
    let colors = style::colors(ui);
    let plot = scale.plot;
    let (top, whose, color) = if ours {
        (plot.top() - ROWS, "yours", colors.win)
    } else {
        (plot.bottom(), "theirs", colors.loss)
    };
    let middle = |row: usize| top + ROW * (row as f32 + 0.5);
    let font = FontId::proportional(SMALL);
    let weak = ui.visuals().weak_text_color();
    let at = egui::pos2(plot.left() - 4.0, middle(0));
    painter.text(at, Align2::RIGHT_CENTER, whose, font.clone(), weak);
    for row in 0..3 {
        let in_row = |mark: &&Mark| mark.ours == ours && row_of(mark.what) == row;
        let marks: Vec<&Mark> = marks.iter().filter(in_row).collect();
        for (x, mark) in that_fit(&marks, |at| scale.x(at)) {
            let at = egui::pos2(x, middle(row));
            match mark.what {
                Marked::Fight(kills) => {
                    painter.circle_filled(at, radius(kills), color);
                }
                Marked::Took(objective) => {
                    let letter = letter(objective);
                    painter.text(
                        at,
                        Align2::CENTER_CENTER,
                        letter,
                        font.clone(),
                        number_color(ui),
                    );
                }
            }
        }
    }
}

/// Most fights are about a monster, and would hide behind its letter in the same
/// row. Late in a game many buildings fall at once.
fn row_of(what: Marked) -> usize {
    match what {
        Marked::Fight(_) => 0,
        Marked::Took(Objective::Tower | Objective::Inhibitor) => 2,
        Marked::Took(_) => 1,
    }
}

/// Bigger for a bigger fight.
fn radius(kills: u32) -> f32 {
    (1.0 + 0.5 * kills as f32).clamp(2.5, 4.0)
}

/// The marks of a row that fit next to each other, and where. Of two that don't,
/// the more important one stays: the lines under the chart name them all.
fn that_fit<'a>(marks: &[&'a Mark], x: impl Fn(Duration) -> f32) -> Vec<(f32, &'a Mark)> {
    // The most important first. A row never has both kinds.
    let importance = |mark: &&&Mark| match mark.what {
        Marked::Took(objective) => objective as u32,
        Marked::Fight(kills) => u32::MAX - kills,
    };
    let half = |mark: &Mark| match mark.what {
        Marked::Took(_) => LETTER / 2.0,
        Marked::Fight(kills) => radius(kills) + 0.5,
    };
    let mut sorted: Vec<&&Mark> = marks.iter().collect();
    sorted.sort_by_key(importance);
    let mut placed: Vec<(f32, &Mark)> = Vec::new();
    for mark in sorted {
        let at = x(mark.at);
        let free = |(other, by): &(f32, &Mark)| (at - other).abs() >= half(mark) + half(by);
        if placed.iter().all(free) {
            placed.push((at, *mark));
        }
    }
    placed
}

fn letter(objective: Objective) -> &'static str {
    match objective {
        Objective::Baron => "B",
        Objective::Elder => "E",
        Objective::Inhibitor => "I",
        Objective::Dragon => "D",
        Objective::Herald => "H",
        Objective::Tower => "T",
        Objective::Grub => "G",
        Objective::Monster => "M",
    }
}

/// What the letters mean that are on the chart.
fn legend(marks: &[Mark]) -> String {
    let mut took: Vec<Objective> = marks
        .iter()
        .filter_map(|mark| match mark.what {
            Marked::Took(objective) => Some(objective),
            Marked::Fight(_) => None,
        })
        .collect();
    took.sort_unstable();
    took.dedup();
    let letters: Vec<String> = took
        .iter()
        // With a space that doesn't break: a letter stays with its name.
        .map(|&took| format!("{}\u{a0}{}", letter(took), format::objective(took)))
        .collect();
    let mut lines = letters.join(" · ");
    if !lines.is_empty() {
        lines.push('\n');
    }
    if took.len() < marks.len() && marks.iter().any(|m| matches!(m.what, Marked::Fight(_))) {
        lines.push_str("Dots are fights with three or more kills. ");
    }
    lines + "Point at a minute to see what happened."
}

/// `13 to 14 min · +1.8k · kills 4-1`, and on a line of its own who took what.
fn happened(before: &Frame, after: &Frame) -> String {
    let minute = |frame: &Frame| frame.at.as_secs_f32() / 60.0;
    let (from, to) = (minute(before).round(), minute(after));
    // The last one ends with the game, which is hardly ever a whole minute.
    let to = if to - from < 0.9 {
        format::length(after.at)
    } else {
        to.round().to_string()
    };
    let [ours, theirs] = after.since.kills;
    let lead = format::gold_lead(after.lead);
    let mut text = format!("{from} to {to} min · {lead} · kills {ours}-{theirs}");
    let sides = [
        ("yours", &after.since.ours),
        ("theirs", &after.since.theirs),
    ];
    let took: Vec<String> = sides
        .iter()
        .filter(|(_, took)| !took.is_empty())
        .map(|(whose, took)| format!("{whose}: {}", format::objectives(took)))
        .collect();
    if !took.is_empty() {
        text = format!("{text}\n{}", took.join(" · "));
    }
    text
}

#[cfg(test)]
mod tests {
    use crate::model::{Champion, Client, Moment, Phase, Review, Snapshot, Tally, TurningPoint};
    use crate::settings::Theme;
    use crate::testing::{Drawn, draw, draw_with_mouse};

    use super::*;

    const DEFAULT: [f32; 2] = [560.0, 720.0];

    fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn took(at: u64, ours: bool, objective: Objective) -> Mark {
        Mark {
            at: seconds(at),
            ours,
            what: Marked::Took(objective),
        }
    }

    fn fight(at: u64, ours: bool, kills: u32) -> Mark {
        Mark {
            at: seconds(at),
            ours,
            what: Marked::Fight(kills),
        }
    }

    /// Frames a minute apart with this lead, in hundreds.
    fn frames(lead: &[i64]) -> Vec<Frame> {
        (0..)
            .zip(lead)
            .map(|(minute, lead)| Frame {
                at: minutes(minute),
                lead: lead * 100,
                since: Tally::default(),
            })
            .collect()
    }

    /// Behind until minute 4, and then ahead.
    const LEAD: [i64; 11] = [0, -5, -12, -8, 6, 15, 22, 30, 41, 44, 47];

    fn snapshot(chart: Chart) -> Snapshot {
        let champion = Champion {
            id: 57,
            name: "Maokai".into(),
        };
        Snapshot {
            client: Client::Connected(Some(Phase::Lobby)),
            review: Some(Review {
                games_ago: 0,
                has_older: false,
                has_newer: false,
                champion,
                won: true,
                length: seconds(600),
                queue: None,
                score: [1, 3, 9],
                rank: None,
                turning_point: None,
                opponent: None,
                moments: vec![Moment::default()],
                chart: Some(chart),
            }),
            ..Snapshot::default()
        }
    }

    fn texts(drawn: &Drawn) -> Vec<&str> {
        drawn.texts.iter().map(|t| t.text.as_str()).collect()
    }

    /// Those that [`draw`] uses.
    fn colors() -> &'static style::Colors {
        let ctx = egui::Context::default();
        style::apply(&ctx, Theme::Dark);
        let mut colors = None;
        let input = egui::RawInput::default();
        let output = ctx.run_ui(input, |ui| colors = Some(style::colors(ui)));
        output.drop_without_applying_deltas();
        colors.unwrap()
    }

    /// The marks on the chart, without the dot of the status bar.
    fn dots(drawn: &Drawn) -> Vec<&crate::testing::Dot> {
        let on_chart = |dot: &&crate::testing::Dot| dot.place.top < DEFAULT[1] - 40.0;
        drawn.dots.iter().filter(on_chart).collect()
    }

    #[test]
    fn the_scale_has_round_numbers_and_room_for_both_sides() {
        for (lead, expected) in [
            (-400, 1_000),
            (0, 1_000),
            (1_000, 1_000),
            (1_001, 2_000),
            (4_999, 5_000),
            (5_001, 7_500),
            (10_933, 12_500),
            (15_000, 15_000),
            (15_001, 20_000),
        ] {
            assert_eq!(round_up(lead), expected, "{lead}");
        }
    }

    #[test]
    fn the_area_is_cut_where_the_line_crosses_zero() {
        let (above, below) = (Color32::GREEN, Color32::RED);
        let line = [(0.0, 50.0), (10.0, 70.0), (20.0, 30.0), (30.0, 50.0)];
        let line = line.map(|(x, y)| egui::pos2(x, y));
        // On screen a smaller y is higher.
        let mesh = area(&line, 50.0, above, below);
        assert!(mesh.is_valid());
        let side = |color| {
            let corners = mesh.vertices.iter().filter(|v| v.color == color);
            let corners: Vec<Pos2> = corners.map(|v| v.pos).collect();
            Rect::from_points(&corners)
        };
        let rect = |x: [f32; 2], y: [f32; 2]| Rect::from_x_y_ranges(x[0]..=x[1], y[0]..=y[1]);
        assert_eq!(side(below), rect([0.0, 15.0], [50.0, 70.0]));
        assert_eq!(side(above), rect([15.0, 30.0], [30.0, 50.0]));
        // Two pieces for the minute with the crossing, and one for the others.
        assert_eq!(mesh.triangles().count(), 2 * 4);
        for short in [&line[..0], &line[..1]] {
            assert!(area(short, 50.0, above, below).is_empty());
        }
    }

    #[test]
    fn of_two_marks_that_do_not_fit_the_more_important_stays() {
        let fitting = |marks: &[Mark]| -> Vec<Marked> {
            let marks: Vec<&Mark> = marks.iter().collect();
            // A point for every second.
            let placed = that_fit(&marks, |at| at.as_secs_f32());
            placed.iter().map(|(_, mark)| mark.what).collect()
        };
        use Objective::{Baron, Dragon, Grub, Inhibitor, Tower};
        let close = [took(100, true, Dragon), took(106, true, Baron)];
        assert_eq!(fitting(&close), [Marked::Took(Baron)]);
        let apart = [took(100, true, Dragon), took(109, true, Grub)];
        assert_eq!(fitting(&apart).len(), 2);
        let fights = [fight(100, true, 3), fight(103, true, 5)];
        assert_eq!(fitting(&fights), [Marked::Fight(5)]);
        let buildings = [took(100, true, Tower), took(101, true, Inhibitor)];
        assert_eq!(fitting(&buildings), [Marked::Took(Inhibitor)]);
    }

    #[test]
    fn a_fight_does_not_hide_behind_what_it_was_about() {
        use Objective::{Baron, Grub, Tower};
        let marks = vec![
            fight(300, true, 5),
            took(300, true, Baron),
            took(300, true, Tower),
            fight(480, false, 3),
            took(480, false, Grub),
        ];
        let frames = frames(&LEAD);
        let snapshot = snapshot(Chart { frames, marks });
        for width in [320.0, 560.0] {
            let drawn = draw(&snapshot, [width, 720.0], 1.0);
            assert_eq!(drawn.misplaced(), [""; 0], "{width}");
            assert_eq!(dots(&drawn).len(), 2, "{width}");
            for letter in ["B", "T", "G"] {
                assert!(texts(&drawn).contains(&letter), "{letter}, {width}");
            }
        }
    }

    #[test]
    fn the_lead_and_the_marks_are_on_the_right_side() {
        let chart = Chart {
            frames: frames(&LEAD),
            marks: vec![
                fight(120, false, 3),
                fight(300, true, 6),
                took(60, false, Objective::Dragon),
                took(200, false, Objective::Tower),
                took(360, true, Objective::Baron),
                took(420, true, Objective::Inhibitor),
            ],
        };
        let drawn = draw(&snapshot(chart), DEFAULT, 1.0);
        assert_eq!(drawn.misplaced(), [""; 0]);
        let [line] = &drawn.lines[..] else {
            panic!("{:?}", drawn.lines);
        };
        assert!(line.inside);
        let place = |text: &str| {
            let found: Vec<_> = drawn.texts.iter().filter(|t| t.text == text).collect();
            assert_eq!(found.len(), 1, "{text} in {:?}", texts(&drawn));
            found[0].place
        };
        for ours in ["yours", "B", "I"] {
            assert!(place(ours).bottom <= line.top + 1.0, "{ours}");
        }
        for theirs in ["theirs", "D", "T"] {
            assert!(place(theirs).top >= line.bottom - 1.0, "{theirs}");
        }
        let [ours, theirs] = dots(&drawn)[..] else {
            panic!("{:?}", drawn.dots);
        };
        assert!(ours.place.bottom <= line.top && theirs.place.top >= line.bottom);
        assert!(ours.place.right - ours.place.left > theirs.place.right - theirs.place.left);
        assert_eq!(ours.color, colors().win.to_array());
        assert_eq!(theirs.color, colors().loss.to_array());
        // The scale, and the lead at the end.
        for text in ["+5k", "-2k", "+4.7k", "10 min"] {
            place(text);
        }
        let zeros = texts(&drawn).iter().filter(|text| **text == "0").count();
        assert_eq!(zeros, 2, "nobody ahead, and the first minute");
    }

    #[test]
    fn the_lead_is_filled_and_the_turning_point_has_a_band() {
        let mut snapshot = snapshot(Chart {
            frames: frames(&LEAD),
            marks: Vec::new(),
        });
        let turn = Turn {
            from: 3,
            to: Some(6),
            lead: [-800, 2_200],
            during: Tally::default(),
        };
        snapshot.review.as_mut().unwrap().turning_point = Some(TurningPoint::Found(turn));
        let drawn = draw(&snapshot, DEFAULT, 1.0);
        let line = drawn.lines[0];
        let filled = |color: Color32, strength: f32| {
            let color = color.gamma_multiply(strength).to_array();
            let found: Vec<_> = drawn.fills.iter().filter(|f| f.color == color).collect();
            assert_eq!(found.len(), 1, "{:?}", drawn.fills);
            found[0].place
        };
        // The line itself is a bit wider than where it runs.
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1.5, "{a} and {b}");
        let minute = (line.right - line.left) / 10.0;
        let band = filled(colors().accent, 0.18);
        near(band.left, line.left + 3.0 * minute);
        near(band.right, line.left + 6.0 * minute);
        assert!(band.top < line.top && band.bottom > line.bottom);
        // Green above zero and red below it: it crosses in the fourth minute.
        let (ahead, behind) = (filled(colors().win, 0.35), filled(colors().loss, 0.35));
        near(ahead.top, line.top);
        near(ahead.bottom, behind.top);
        near(behind.bottom, line.bottom);
        near(ahead.left, behind.right);
        near(ahead.left, line.left + (3.0 + 8.0 / 14.0) * minute);
    }

    #[test]
    fn says_what_is_on_the_chart() {
        let chart = |marks: &[Mark]| legend(marks);
        let point = "Point at a minute to see what happened.";
        assert_eq!(chart(&[]), point);
        let dots = "Dots are fights with three or more kills.";
        assert_eq!(chart(&[fight(1, true, 3)]), format!("{dots} {point}"));
        let marks = [
            took(1, true, Objective::Tower),
            took(2, false, Objective::Baron),
            took(3, false, Objective::Tower),
        ];
        let letters = "B\u{a0}Baron · T\u{a0}tower";
        assert_eq!(chart(&marks), format!("{letters}\n{point}"));
        let marks = [marks[0], fight(1, true, 3)];
        assert_eq!(chart(&marks), format!("T\u{a0}tower\n{dots} {point}"));
    }

    #[test]
    fn says_what_happened_in_the_minute_under_the_mouse() {
        let mut frames = frames(&LEAD);
        frames[5].since = Tally {
            kills: [4, 1],
            ours: vec![(Objective::Dragon, 1)],
            theirs: vec![(Objective::Tower, 2)],
        };
        // The game ended 20 seconds into the last minute.
        frames[10].at = seconds(9 * 60 + 20);
        let chart = Chart {
            frames,
            marks: Vec::new(),
        };
        let snapshot = snapshot(chart);
        let line = draw(&snapshot, DEFAULT, 1.0).lines[0];
        let shown = |x: f32, y: f32| {
            let drawn = draw_with_mouse(&snapshot, DEFAULT, 1.0, Some([x, y]));
            assert_eq!(drawn.misplaced(), [""; 0]);
            let found = texts(&drawn).into_iter().find(|t| t.contains("kills"));
            found.map(str::to_owned)
        };
        let middle = f32::midpoint(line.top, line.bottom);
        let minute = (line.right - line.left) / (9.0 + 20.0 / 60.0);
        let at = |minutes: f32| shown(line.left + minutes * minute, middle).unwrap();
        // The line break is no letter.
        assert_eq!(
            at(4.5),
            "4 to 5 min · +1.5k · kills 4-1yours: dragon · theirs: 2 towers"
        );
        assert_eq!(at(0.1), "0 to 1 min · -500 · kills 0-0");
        assert_eq!(at(9.2), "9 to 9:20 min · +4.7k · kills 0-0");
        // Also beside the line, and on the marks above and below it.
        assert!(
            shown(line.left - 20.0, middle)
                .unwrap()
                .starts_with("0 to 1")
        );
        assert!(
            shown(line.right + 20.0, middle)
                .unwrap()
                .starts_with("9 to")
        );
        // Somewhere else there is the legend.
        assert_eq!(shown(line.left, DEFAULT[1] - 60.0), None);
    }

    #[test]
    fn nothing_moves_with_the_mouse() {
        let chart = Chart {
            frames: frames(&LEAD),
            marks: vec![fight(120, false, 3), took(300, true, Objective::Dragon)],
        };
        for width in [320.0, 560.0] {
            let snapshot = snapshot(chart.clone());
            let size = [width, 720.0];
            let still = draw(&snapshot, size, 1.0);
            let line = still.lines[0];
            let mouse = [f32::midpoint(line.left, line.right), line.top + 5.0];
            let pointed = draw_with_mouse(&snapshot, size, 1.0, Some(mouse));
            let place = |drawn: &Drawn, text: &str| {
                let text = drawn.texts.iter().find(|t| t.text == text);
                text.expect("a text under the chart").place
            };
            assert_ne!(texts(&still), texts(&pointed));
            assert_eq!(place(&still, "Gold"), place(&pointed, "Gold"), "{width}");
            assert_eq!(pointed.misplaced(), [""; 0], "{width}");
        }
    }

    #[test]
    fn a_busy_minute_fits_under_the_chart() {
        use Objective::{Baron, Elder, Inhibitor, Tower};
        let mut frames = frames(&LEAD);
        for frame in &mut frames {
            frame.since = Tally {
                kills: [10, 12],
                ours: vec![(Baron, 1), (Inhibitor, 2), (Tower, 4)],
                theirs: vec![(Elder, 1), (Inhibitor, 1), (Tower, 3)],
            };
        }
        let marks = Vec::new();
        let snapshot = snapshot(Chart { frames, marks });
        for width in (320..=900).step_by(20) {
            let size = [width as f32, 720.0];
            let line = draw(&snapshot, size, 1.0).lines[0];
            let mouse = [line.right - 5.0, line.top];
            let drawn = draw_with_mouse(&snapshot, size, 1.0, Some(mouse));
            assert_eq!(drawn.misplaced(), [""; 0], "{width}");
            let shown = texts(&drawn).into_iter().find(|t| t.contains("kills"));
            assert!(shown.unwrap().ends_with("3 towers"), "{width}: {shown:?}");
        }
    }

    #[test]
    fn a_very_short_game_is_no_problem() {
        for lead in [&[0][..], &[0, 3], &[0, 0, 0]] {
            for width in [320.0, 560.0] {
                let chart = Chart {
                    frames: frames(lead),
                    marks: vec![fight(0, true, 3)],
                };
                let snapshot = snapshot(chart);
                for mouse in [None, Some([width / 2.0, 250.0])] {
                    let drawn = draw_with_mouse(&snapshot, [width, 720.0], 1.0, mouse);
                    assert_eq!(drawn.misplaced(), [""; 0], "{lead:?}, {width}");
                }
            }
        }
        // And one that turned.
        let mut snapshot = snapshot(Chart {
            frames: frames(&[0, 10, 20, 40]),
            marks: Vec::new(),
        });
        let turn = Turn {
            from: 0,
            to: None,
            lead: [0, 4_000],
            during: Tally::default(),
        };
        snapshot.review.as_mut().unwrap().turning_point = Some(TurningPoint::Found(turn));
        assert_eq!(draw(&snapshot, DEFAULT, 1.0).misplaced(), [""; 0]);
    }
}

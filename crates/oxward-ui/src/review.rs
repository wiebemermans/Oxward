//! The look back at a game that is over: when it turned, the gold lead (see
//! [`chart`]), and you next to your lane opponent.

use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Color32, FontSelection, RichText, Ui};

use crate::chart;
use crate::format;
use crate::model::{Command, Missing, Moment, Numbers, Review, Tally, Turn, TurningPoint};
use crate::place::{Block, number, number_color, text};
use crate::player;
use crate::style;
use crate::textures::Pictures;

const ICON: f32 = 32.0;
/// Where the text of the header starts: clear of the icon.
const TEXT_LEFT: f32 = 40.0;
const LINE_1: f32 = 22.0;
const LINE_2: f32 = 20.0;
/// Between two texts on one line.
const GAP: f32 = 10.0;

/// The names of the rows in the table.
const LABEL_WIDTH: f32 = 40.0;
/// The widest that a column of the table gets: further apart the numbers are
/// harder to follow.
const COLUMN_WIDTH: f32 = 170.0;
/// Room for the difference with your opponent, after your own number.
const DIFFERENCE_WIDTH: f32 = 46.0;
const ROW: f32 = 20.0;
const HEAD: f32 = 16.0;

/// On the buttons to other games. Not the triangles that other programs have:
/// Windows draws those as blue emoji.
const OLDER: &str = "←";
const NEWER: &str = "→";

/// What is above and below the chart in a game with everything, so that the
/// chart can have the rest of the window.
const BESIDE_THE_CHART: f32 = 190.0;

/// Returns what the user clicked.
pub fn show(
    ui: &mut Ui,
    review: &Review,
    missing: Option<Missing>,
    pictures: &mut Pictures,
) -> Option<Command> {
    let command = which_game(ui, review, missing);
    header(ui, review, pictures);
    ui.separator();
    let room = ui.available_height() - BESIDE_THE_CHART;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(turning_point) = &review.turning_point {
                turned(ui, turning_point);
                ui.separator();
            }
            if let Some(chart) = &review.chart {
                let turn = match &review.turning_point {
                    Some(TurningPoint::Found(turn)) => Some(turn),
                    _ => None,
                };
                chart::show(ui, chart, turn, room);
                ui.separator();
            } else {
                player::weak_line(ui, "No minute-by-minute data for this game.");
                ui.add_space(4.0);
            }
            comparison(ui, review);
        });
    command
}

/// Which of your games this is, with buttons to the others. Nothing when there
/// are no others.
fn which_game(ui: &mut Ui, review: &Review, missing: Option<Missing>) -> Option<Command> {
    let missing = missing.map(|missing| format::missing(missing, true));
    if !review.has_older && !review.has_newer {
        if let Some(text) = missing {
            note(ui, text);
        }
        return None;
    }
    let text = match missing {
        // Further back it isn't "the one before" any more.
        Some(text) if !review.has_newer => text.to_owned(),
        _ => format::games_ago(review.games_ago),
    };
    ui.horizontal(|ui| {
        let mut button = |arrow: &str, hint: &str, enabled: bool| {
            let button = ui.add_enabled(enabled, egui::Button::new(arrow).small());
            button.on_hover_text(hint).clicked()
        };
        // Before the text, so that they stay in their places.
        let older = button(OLDER, "The game before this one", review.has_older);
        let newer = button(NEWER, "The game after this one", review.has_newer);
        ui.add(egui::Label::new(RichText::new(text).weak().small()).wrap());
        if older {
            Some(Command::OlderGame)
        } else {
            newer.then_some(Command::NewerGame)
        }
    })
    .inner
}

/// Something about the game that just ended, above what is on screen instead.
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).weak().small());
    ui.add_space(2.0);
}

/// Your champion and how the game went, with your rank on the right.
fn header(ui: &mut Ui, review: &Review, pictures: &mut Pictures) {
    let width = ui.available_width();
    let block = Block::allocate(ui, width, LINE_1 + LINE_2);
    let top = (LINE_1 + LINE_2 - ICON) / 2.0;
    let place = block.rect(0.0, ICON, top, ICON);
    let mut icon = crate::place::child(ui, place, Align::Min);
    if !player::champion_icon(&mut icon, pictures, &review.champion, ICON, Color32::WHITE) {
        player::empty_frame(&mut icon, ICON);
    }

    let colors = style::colors(ui);
    // What is left for the two lines beside the rank.
    let mut rights = [width, width];
    if let Some((rank, change)) = &review.rank {
        let rank = player::rank(ui, rank).size(15.0);
        let color = if *change < 0 { colors.loss } else { colors.win };
        let change = RichText::new(format::lp_change(*change))
            .size(13.0)
            .color(color);
        let lines = [(rank, 0.0, LINE_1), (change, LINE_1, LINE_2)];
        for ((shown, top, height), right) in lines.into_iter().zip(&mut rights) {
            let place = block.rect(TEXT_LEFT, width, top, height);
            let shown = number(ui, place, shown);
            *right = shown.rect.left() - block.0.left() - GAP;
        }
    }
    let name = RichText::new(&review.champion.name).strong().size(16.0);
    text(ui, block.rect(TEXT_LEFT, rights[0], 0.0, LINE_1), name);

    let (result, color) = if review.won {
        ("Won", colors.win)
    } else {
        ("Lost", colors.loss)
    };
    let mut rest = format!(
        " · {} · {}",
        format::length(review.length),
        format::score(review.score)
    );
    if let Some(queue) = review.queue.and_then(format::queue) {
        rest = format!("{rest} · {queue}");
    }
    let line = [
        RichText::new(result).size(13.0).color(color),
        RichText::new(rest).size(13.0),
    ];
    let line = one_text(ui, line);
    text(ui, block.rect(TEXT_LEFT, rights[1], LINE_1, LINE_2), line);
}

/// Parts in colours of their own as one text, which is cut off or wraps as one.
fn one_text(ui: &Ui, parts: impl IntoIterator<Item = RichText>) -> LayoutJob {
    let mut job = LayoutJob::default();
    for part in parts {
        part.append_to(&mut job, ui.style(), FontSelection::Default, Align::Center);
    }
    job
}

/// When the game turned, and what happened then.
fn turned(ui: &mut Ui, turning_point: &TurningPoint) {
    let title = |ui: &mut Ui, text: String| {
        ui.label(RichText::new(text).strong().size(15.0));
    };
    match turning_point {
        TurningPoint::Found(turn) => {
            title(ui, format!("Turning point: {}", when(turn)));
            ui.label(format::lead_change(turn.lead));
            ui.label(happened(turn));
        }
        TurningPoint::NotClear { ours, theirs } => {
            title(ui, "No clear turning point".to_owned());
            let (ours, theirs) = (format::lead(*ours), format::lead(*theirs));
            ui.label(format!("Biggest lead: yours {ours}, theirs {theirs}."));
        }
    }
}

/// `12 to 15 min`, `27 min to the end`.
fn when(turn: &Turn) -> String {
    match turn.to {
        Some(to) => format!("{} to {to} min", turn.from),
        None => format!("{} min to the end", turn.from),
    }
}

/// `Kills 5-1. Yours: dragon, tower. Theirs: 2 grubs.`
fn happened(turn: &Turn) -> String {
    let Tally {
        kills: [ours, theirs],
        ours: yours,
        theirs: others,
    } = &turn.during;
    let mut text = format!("Kills {ours}-{theirs}.");
    for (whose, taken) in [("Yours", yours), ("Theirs", others)] {
        if !taken.is_empty() {
            text = format!("{text} {whose}: {}.", format::objectives(taken));
        }
    }
    text
}

/// You next to your lane opponent, or on your own when Oxward doesn't know who
/// that was.
fn comparison(ui: &mut Ui, review: &Review) {
    let title = match &review.opponent {
        Some(opponent) => format!("You and {}", opponent.name),
        None => "You".to_owned(),
    };
    ui.label(RichText::new(title).strong().size(15.0));

    let width = ui.available_width();
    let columns = review.moments.len().max(1) as f32;
    let column = ((width - LABEL_WIDTH) / columns).min(COLUMN_WIDTH);
    // The right edge of each column, which its numbers line up on.
    let right = |place: usize| LABEL_WIDTH + column * (place + 1) as f32;

    let head = Block::allocate(ui, width, HEAD);
    for (place, moment) in review.moments.iter().enumerate() {
        let name = match moment.minute {
            Some(minute) => format!("{minute} min"),
            None => "End".to_owned(),
        };
        let at = head.rect(right(place) - column, right(place), 0.0, HEAD);
        number(ui, at, RichText::new(name).weak().size(11.0));
    }

    let has_xp = |moment: &Moment| moment.you.is_some_and(|you| you.xp.is_some());
    let rows: [Row; 3] = [
        ("Gold", |n| Some(n.gold), big),
        ("XP", |n| n.xp, big),
        ("CS", |n| Some(n.creep_score), |n| n.to_string()),
    ];
    for (name, value, shown) in rows {
        if name == "XP" && !review.moments.iter().any(has_xp) {
            continue;
        }
        let row = Block::allocate(ui, width, ROW);
        let label = RichText::new(name).weak().size(13.0);
        text(ui, row.rect(0.0, LABEL_WIDTH, 0.0, ROW), label);
        for (place, moment) in review.moments.iter().enumerate() {
            let (left, right) = (right(place) - column, right(place));
            let you = moment.you.as_ref().and_then(value);
            let them = moment.them.as_ref().and_then(value);
            let own = match you {
                Some(you) => RichText::new(shown(you)).color(number_color(ui)),
                None => RichText::new("–").weak(),
            };
            // Without an opponent there is no difference to leave room for.
            let edge = if review.opponent.is_some() {
                right - DIFFERENCE_WIDTH
            } else {
                right
            };
            number(ui, row.rect(left, edge, 0.0, ROW), own.size(14.0));
            if let (Some(you), Some(them)) = (you, them) {
                let difference = i64::from(you) - i64::from(them);
                let text = difference_text(ui, difference, shown);
                number(ui, row.rect(edge, right, 0.0, ROW), text);
            }
        }
    }
}

/// The name of a row, where its number comes from, and how it is shown.
type Row = (&'static str, fn(&Numbers) -> Option<u32>, fn(u32) -> String);

fn big(number: u32) -> String {
    format::gold(number.into())
}

/// How far you were ahead: always with a sign, so the colour isn't the only
/// thing that says it.
fn difference_text(ui: &Ui, difference: i64, shown: fn(u32) -> String) -> RichText {
    let size = shown(u32::try_from(difference.unsigned_abs()).unwrap_or(u32::MAX));
    let colors = style::colors(ui);
    let text = |text: String| RichText::new(text).size(13.0);
    match difference {
        0 => text(size).weak(),
        1.. => text(format!("+{size}")).color(colors.win),
        ..0 => text(format!("-{size}")).color(colors.loss),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    use crate::model::{
        self, Champion, Chart, Client, Frame, Game, GamePlayer, Mark, Marked, Objective, Phase,
        Rank, Side, Snapshot, Team,
    };
    use crate::testing::{Drawn, click, draw};

    use super::*;

    const SCALES: [f32; 2] = [1.0, 2.0];
    /// The window's default size, and the smallest it can get.
    const DEFAULT: [f32; 2] = [560.0, 720.0];
    const SMALLEST: [f32; 2] = [320.0, 360.0];

    fn champion(id: i64, name: &str) -> Champion {
        Champion {
            id,
            name: name.into(),
        }
    }

    fn numbers(gold: u32, xp: u32, creep_score: u32) -> Option<Numbers> {
        Some(Numbers {
            gold,
            xp: Some(xp),
            creep_score,
        })
    }

    /// The lead of a real game, in hundreds.
    const LEAD: [i64; 25] = [
        0, 0, 1, -3, 2, -6, -11, -10, -9, -12, -13, -7, -13, 4, 18, 19, 24, 28, 39, 57, 64, 60, 74,
        109, 109,
    ];

    /// A chart of this many minutes and a few seconds, with this lead spread
    /// over it, and something going on in every minute.
    fn chart(length: u32, lead: &[i64]) -> Chart {
        let all = [
            Objective::Dragon,
            Objective::Tower,
            Objective::Grub,
            Objective::Inhibitor,
            Objective::Baron,
            Objective::Herald,
            Objective::Elder,
        ];
        let at = |minute: u32| Duration::from_secs(u64::from(minute) * 60);
        let took = |minute: u32| all[minute as usize % all.len()];
        let mark = |minute: u32, ours, what| Mark {
            at: at(minute) + Duration::from_secs(30),
            ours,
            what,
        };
        let big = lead.iter().any(|lead| *lead > 1_000);
        let mut frames: Vec<Frame> = (0..=length + 1)
            .map(|minute| Frame {
                at: at(minute),
                lead: lead[minute as usize % lead.len()] * if big { 1 } else { 100 },
                since: Tally {
                    kills: [4, 1],
                    ours: vec![(took(minute), 1)],
                    theirs: vec![(took(minute + 1), 2)],
                },
            })
            .collect();
        frames.last_mut().unwrap().at = at(length) + Duration::from_secs(15);
        let marks = (1..length).flat_map(|minute| {
            [
                mark(minute, true, Marked::Took(took(minute))),
                mark(minute, false, Marked::Took(took(minute + 1))),
                mark(minute, minute % 2 == 0, Marked::Fight(3 + minute % 4)),
            ]
        });
        Chart {
            frames,
            marks: marks.collect(),
        }
    }

    /// A ranked game that turned at minute 12.
    fn review() -> Review {
        let moment = |minute, you, them| Moment { minute, you, them };
        Review {
            games_ago: 0,
            has_older: false,
            has_newer: false,
            champion: champion(57, "Maokai"),
            won: true,
            length: Duration::from_secs(23 * 60 + 15),
            queue: Some(440),
            score: [1, 3, 9],
            rank: Some((
                Rank::Ranked {
                    tier: "GOLD".into(),
                    division: "II".into(),
                    lp: 84,
                    instead: None,
                },
                21,
            )),
            turning_point: Some(TurningPoint::Found(Turn {
                from: 12,
                to: Some(15),
                lead: [-1_289, 1_879],
                during: Tally {
                    kills: [5, 1],
                    ours: vec![(Objective::Dragon, 1), (Objective::Tower, 1)],
                    theirs: vec![],
                },
            })),
            opponent: Some(champion(28, "Evelynn")),
            moments: vec![
                moment(
                    Some(10),
                    numbers(3_400, 4_100, 61),
                    numbers(3_710, 4_720, 73),
                ),
                moment(
                    Some(15),
                    numbers(5_600, 7_200, 98),
                    numbers(5_150, 7_070, 98),
                ),
                moment(
                    None,
                    numbers(9_800, 11_600, 168),
                    numbers(9_333, 10_700, 159),
                ),
            ],
            chart: Some(chart(23, &LEAD)),
        }
    }

    /// The longest texts a game is likely to have.
    fn long_review() -> Review {
        let many = |count| {
            vec![
                (Objective::Baron, 1),
                (Objective::Elder, 1),
                (Objective::Inhibitor, count),
                (Objective::Dragon, 1),
                (Objective::Tower, count + 3),
            ]
        };
        let big = numbers(28_400, 31_900, 412);
        let small = numbers(12_100, 14_200, 103);
        let moment = |minute, you, them| Moment { minute, you, them };
        Review {
            games_ago: 1_234,
            has_older: true,
            has_newer: true,
            champion: champion(20, "Nunu & Willump"),
            won: false,
            length: Duration::from_secs(62 * 60 + 9),
            queue: Some(420),
            score: [24, 18, 32],
            rank: Some((
                Rank::Ranked {
                    tier: "GRANDMASTER".into(),
                    division: "I".into(),
                    lp: 1_234,
                    instead: None,
                },
                -28,
            )),
            turning_point: Some(TurningPoint::Found(Turn {
                from: 59,
                to: None,
                lead: [14_200, -12_900],
                during: Tally {
                    kills: [12, 18],
                    ours: many(2),
                    theirs: many(3),
                },
            })),
            opponent: Some(champion(136, "Aurelion Sol")),
            moments: vec![
                moment(Some(10), big, small),
                moment(Some(15), small, big),
                moment(None, big, small),
            ],
            chart: Some(chart(62, &[0, 14_200, -12_900])),
        }
    }

    fn snapshot(review: Review) -> Snapshot {
        Snapshot {
            client: Client::Connected(Some(Phase::Lobby)),
            review: Some(review),
            ..Snapshot::default()
        }
    }

    fn texts(drawn: &Drawn) -> Vec<&str> {
        drawn.texts.iter().map(|t| t.text.as_str()).collect()
    }

    /// The texts in the default window.
    fn shown(snapshot: &Snapshot) -> Vec<String> {
        let drawn = draw(snapshot, DEFAULT, 1.0);
        assert_eq!(drawn.misplaced(), [""; 0]);
        texts(&drawn).into_iter().map(str::to_owned).collect()
    }

    #[track_caller]
    fn assert_shows(snapshot: &Snapshot, parts: &[&str]) {
        let shown = shown(snapshot);
        for part in parts {
            assert!(
                shown.iter().any(|text| text == part),
                "{part:?} in {shown:#?}"
            );
        }
    }

    #[test]
    fn everything_fits_the_default_window() {
        for review in [review(), long_review()] {
            for (scale, has_newer) in [(1.0, false), (1.0, true), (2.0, false), (2.0, true)] {
                let mut snapshot = snapshot(Review {
                    has_newer,
                    ..review.clone()
                });
                snapshot.missing = Some(Missing::Waiting);
                let drawn = draw(&snapshot, DEFAULT, scale);
                assert_eq!(drawn.misplaced(), [""; 0], "scale {scale}");
                assert!(texts(&drawn).contains(&"CS"), "without scrolling");
            }
        }
    }

    #[test]
    fn nothing_overlaps_or_leaves_the_window_at_any_width() {
        for review in [review(), long_review()] {
            for scale in SCALES {
                for width in (320..=1000).step_by(40) {
                    let size = [width as f32, 2_000.0];
                    // The last one has the longest text beside the arrows.
                    for (has_newer, missing) in [(true, None), (false, Some(Missing::NotGiven))] {
                        let mut snapshot = snapshot(Review {
                            has_newer,
                            ..review.clone()
                        });
                        snapshot.missing = missing;
                        let drawn = draw(&snapshot, size, scale);
                        assert_eq!(drawn.misplaced(), [""; 0], "{width} at {scale}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_header_stays_in_the_smallest_window() {
        let drawn = draw(&snapshot(long_review()), SMALLEST, 1.0);
        let texts = texts(&drawn);
        assert!(texts.contains(&"Grandmaster 1234 LP"), "{texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("Nunu")), "{texts:?}");
        assert!(texts.contains(&"Turning point: 59 min to the end"));
    }

    #[test]
    fn shows_how_the_game_went() {
        assert_shows(
            &snapshot(review()),
            &[
                "Maokai",
                "Won · 23:15 · 1/3/9 · Ranked Flex",
                "Gold II 84 LP",
                "+21 LP",
                "Turning point: 12 to 15 min",
                "From 1.3k gold behind to 1.9k ahead.",
                "Kills 5-1. Yours: dragon, tower.",
                "You and Evelynn",
            ],
        );
        let lost = Review {
            won: false,
            queue: Some(99_999),
            rank: None,
            ..review()
        };
        let shown = shown(&snapshot(lost));
        assert!(
            shown.contains(&"Lost · 23:15 · 1/3/9".to_owned()),
            "{shown:?}"
        );
        assert!(!shown.iter().any(|text| text.contains("LP")), "{shown:?}");
    }

    #[test]
    fn says_what_both_teams_took() {
        let shown = shown(&snapshot(long_review()));
        let expected = "Kills 12-18. Yours: Baron, elder dragon, 2 inhibitors, dragon, \
                        5 towers. Theirs: Baron, elder dragon, 3 inhibitors, dragon, 6 towers.";
        // It wraps, which takes the spaces out at the ends of the lines.
        let squeezed = |text: &str| text.replace(' ', "");
        assert!(
            shown
                .iter()
                .any(|text| squeezed(text) == squeezed(expected)),
            "{shown:#?}"
        );
    }

    #[test]
    fn says_so_when_no_moment_stands_out() {
        let steady = Review {
            turning_point: Some(TurningPoint::NotClear {
                ours: 10_100,
                theirs: 320,
            }),
            ..review()
        };
        let parts = [
            "No clear turning point",
            "Biggest lead: yours 10.1k, theirs 300.",
        ];
        assert_shows(&snapshot(steady), &parts);
        // On another map there is nothing to say about it.
        let aram = Review {
            turning_point: None,
            ..review()
        };
        let shown = shown(&snapshot(aram));
        assert!(
            !shown.iter().any(|text| text.contains("urning")),
            "{shown:?}"
        );
    }

    #[test]
    fn compares_you_with_your_lane_opponent() {
        let drawn = draw(&snapshot(review()), DEFAULT, 1.0);
        let row = |name: &str| -> Vec<&str> {
            let label = drawn.texts.iter().find(|t| t.text == name).unwrap();
            let middle = f32::midpoint(label.place.top, label.place.bottom);
            let mut row: Vec<_> = drawn
                .texts
                .iter()
                .filter(|t| t.place.top < middle && middle < t.place.bottom)
                .collect();
            row.sort_by(|a, b| a.place.left.total_cmp(&b.place.left));
            row.iter().map(|t| t.text.as_str()).collect()
        };
        assert_eq!(row("10 min"), ["10 min", "15 min", "End"]);
        assert_eq!(
            row("Gold"),
            ["Gold", "3.4k", "-310", "5.6k", "+450", "9.8k", "+467"]
        );
        assert_eq!(
            row("XP"),
            ["XP", "4.1k", "-620", "7.2k", "+130", "11.6k", "+900"]
        );
        assert_eq!(row("CS"), ["CS", "61", "-12", "98", "0", "168", "+9"]);
    }

    #[test]
    fn the_numbers_line_up_on_their_right_edges() {
        for width in [320.0, 560.0, 900.0] {
            let drawn = draw(&snapshot(long_review()), [width, 2_000.0], 1.0);
            let right = |text: &str| {
                let found: Vec<_> = drawn.texts.iter().filter(|t| t.text == text).collect();
                found.iter().map(|t| t.place.right).collect::<Vec<_>>()
            };
            let near = |a: f32, b: f32| (a - b).abs() < 1.5;
            let (gold, creeps) = (right("+16.3k"), right("+309"));
            assert_eq!((gold.len(), creeps.len()), (2, 2), "{width}");
            assert!(
                near(gold[0], creeps[0]) && near(gold[1], creeps[1]),
                "{width}"
            );
            assert!(near(gold[0], right("10 min")[0]), "{width}");
            assert!(near(gold[1], right("End")[0]), "{width}");
        }
    }

    #[test]
    fn without_an_opponent_you_are_on_your_own() {
        let mut alone = review();
        alone.opponent = None;
        for moment in &mut alone.moments {
            moment.them = None;
        }
        // Over before the fifteenth minute.
        alone.moments[1].you = None;
        // It has numbers with a sign as well.
        alone.chart = None;
        let shown = shown(&snapshot(alone));
        assert!(shown.contains(&"You".to_owned()));
        let dashes = shown.iter().filter(|text| *text == "–").count();
        assert_eq!(dashes, 3, "{shown:?}");
        assert!(
            !shown
                .iter()
                .any(|t| t.starts_with('+') && !t.contains("LP"))
        );
    }

    #[test]
    fn without_a_timeline_there_is_only_the_end() {
        let bare = Review {
            turning_point: None,
            opponent: None,
            moments: vec![Moment {
                minute: None,
                you: Some(Numbers {
                    gold: 9_750,
                    xp: None,
                    creep_score: 168,
                }),
                them: None,
            }],
            chart: None,
            ..review()
        };
        let snapshot = snapshot(bare);
        assert_shows(
            &snapshot,
            &[
                "No minute-by-minute data for this game.",
                "End",
                "9.8k",
                "168",
            ],
        );
        assert!(!shown(&snapshot).contains(&"XP".to_owned()));
    }

    #[test]
    fn says_where_the_game_that_just_ended_is() {
        let mut before = snapshot(review());
        before.missing = Some(Missing::Waiting);
        assert_shows(
            &before,
            &[
                "Your last game is still on its way. This is the one before.",
                "Maokai",
            ],
        );

        // With only the scoreboard, and with nothing at all.
        let player = GamePlayer {
            champion: Some(champion(57, "Maokai")),
            ..GamePlayer::default()
        };
        let team = |side, players| Team { side, players };
        let game = Game {
            queue: Some(440),
            teams: [team(Side::Blue, vec![player]), team(Side::Red, vec![])],
        };
        for (game, also) in [(Some(game), "Blue team"), (None, "Post game")] {
            let mut snapshot = Snapshot {
                client: Client::Connected(Some(Phase::PostGame)),
                game,
                ..Snapshot::default()
            };
            snapshot.missing = Some(Missing::Waiting);
            assert_shows(&snapshot, &["Fetching this game from the client", also]);
            snapshot.missing = Some(Missing::NotGiven);
            assert_shows(&snapshot, &["The client didn't give this game", also]);
        }
    }

    #[test]
    fn the_arrows_go_to_other_games() {
        let game = |games_ago, has_older, has_newer| {
            snapshot(Review {
                games_ago,
                has_older,
                has_newer,
                ..review()
            })
        };
        let (older, newer) = (Some(Command::OlderGame), Some(Command::NewerGame));
        for (snapshot, text, expected) in [
            (game(0, true, false), "Your last game", [older, None]),
            (game(1, true, true), "1 game ago", [older, newer]),
            (game(12, false, true), "12 games ago", [None, newer]),
        ] {
            assert_shows(&snapshot, &[text]);
            let clicked = [OLDER, NEWER].map(|arrow| click(&snapshot, DEFAULT, arrow));
            assert_eq!(clicked, expected, "{text}");
        }
        // The only game there is: nowhere to go.
        let shown = shown(&game(0, false, false));
        for text in [OLDER, NEWER, "Your last game"] {
            assert!(!shown.contains(&text.to_owned()), "{text} in {shown:?}");
        }
    }

    #[test]
    fn says_which_game_it_is_while_the_last_one_is_on_its_way() {
        let text = |games_ago, has_newer| {
            let mut snapshot = snapshot(Review {
                games_ago,
                has_older: true,
                has_newer,
                ..review()
            });
            snapshot.missing = Some(Missing::Waiting);
            let shown = shown(&snapshot);
            let arrow = shown.iter().position(|text| text == NEWER).unwrap();
            shown[arrow + 1].clone()
        };
        let waiting = "Your last game is still on its way. This is the one before.";
        assert_eq!(text(1, false), waiting);
        assert_eq!(text(2, true), "2 games ago");
    }

    #[test]
    fn shows_the_icon_of_your_champion() {
        let mut snapshot = snapshot(review());
        assert!(draw(&snapshot, DEFAULT, 1.0).icons.is_empty());
        let icon = model::Icon {
            size: 2,
            rgba: Arc::from(vec![255; 16]),
        };
        snapshot.icons = Arc::new(HashMap::from([(champion(57, "").picture(), icon)]));
        let drawn = draw(&snapshot, DEFAULT, 1.0);
        assert_eq!(drawn.icons.len(), 1);
        assert_eq!(drawn.misplaced(), [""; 0]);
    }
}

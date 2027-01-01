//! When a game turned. The whole rule is one function, so that a better one,
//! such as a small model, can take its place (docs/backlog.md).

/// How long a turning point is, in frames of the timeline: minutes.
const LENGTH: usize = 3;

/// The lead at which more gold starts to count for less. With it, `tanh` says
/// how sure a win is, from -1 to 1: 3,000 gold ahead is some 73 %, 6,000 some
/// 88 %. Numbers from 11,911 games say about the same from minute 15 to 20 on.
const SCALE: f64 = 6_000.0;

/// A smaller swing than this isn't called a turning point. When nobody is
/// ahead it is some 2,200 gold.
const LEAST: f64 = 0.35;

/// The biggest swing in gold that was never won back, as the places in `lead`
/// where it starts and ends. `lead` is your team's, per minute and with the end
/// of the game last. `None` when no swing stands out.
///
/// It says when a game turned, not why or through whom.
pub fn turning_point(lead: &[i64], won: bool) -> Option<(usize, usize)> {
    // As the winner sees it.
    let side = if won { 1.0 } else { -1.0 };
    let chance: Vec<f64> = lead
        .iter()
        .map(|&lead| (side * lead as f64 / SCALE).tanh())
        .collect();
    let mut best: Option<(f64, usize)> = None;
    for (start, before) in chance.iter().enumerate() {
        let Some(after) = chance.get(start + LENGTH..).filter(|rest| !rest.is_empty()) else {
            break;
        };
        let swing = after[0] - before;
        let for_good = after.iter().all(|later| later > before);
        if for_good && swing >= LEAST && best.is_none_or(|(most, _)| swing > most) {
            best = Some((swing, start));
        }
    }
    best.map(|(_, start)| (start, start + LENGTH))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten real games: who won, when the rule says it turned, and the gold lead
    /// of one of the teams per minute, in hundreds. The player was shown 12-15,
    /// 19-22, 20-23 and 26-29, and agreed with them.
    const GAMES: &str = "\
won  5-8   | 0 5 5 2 6 5 13 26 31 36 36 40 52 59 65 76 78 92 103 119 97 98 116
won  12-15 | 0 0 1 -3 2 -6 -11 -10 -9 -12 -13 -7 -13 4 18 19 24 28 39 57 64 60 74 109 109
won  none  | 0 0 -1 -3 15 13 15 19 24 28 32 35 26 41 29 29 52 61 39 55 57 61 59 64 78 91 101
lost none  | 0 0 1 -5 -11 -12 -12 -18 -9 -22 -22 -29 -28 -30 -33 -42 -28 -45 -42 -58 -67 -51 -62 -60 -28 -35 -42 -45 -66
won  15-18 | 0 0 -2 -2 7 4 6 25 17 23 10 15 12 14 12 10 18 26 40 46 48 40 54 78 94 95 100 110 111 118
won  11-14 | 0 0 0 -9 -6 -9 -3 1 6 10 10 6 21 34 33 36 52 61 72 77 83 80 66 73 85 75 72 65 84 94 83
won  19-22 | 0 0 -6 -5 -2 0 0 4 3 15 29 14 30 32 22 21 40 21 12 15 45 48 66 61 59 58 63 72 67 82 63 68
lost 26-29 | 0 6 -2 -7 -1 -3 2 9 7 8 9 12 9 7 7 1 4 8 -5 7 11 37 49 45 56 71 64 45 24 7 30 25 24 -6
won  20-23 | 0 -4 -5 -1 -3 10 10 8 2 -4 -1 5 -2 -5 -5 8 6 14 5 9 11 31 47 53 41 25 29 28 38 50 43 73 64 83 97
won  21-24 | 0 -4 -3 -7 -8 -9 -18 -16 -17 -13 -5 -12 6 14 -2 9 -4 18 23 23 37 16 45 66 77 61 71 75 53 63 50 50 58 50 73 78";

    /// The lead in gold, from hundreds.
    fn lead(hundreds: &[i64]) -> Vec<i64> {
        hundreds.iter().map(|lead| lead * 100).collect()
    }

    #[test]
    fn finds_the_moments_in_ten_real_games() {
        for game in GAMES.lines() {
            let (about, numbers) = game.split_once('|').unwrap();
            let mut about = about.split_whitespace();
            let won = about.next() == Some("won");
            let expected = about.next().unwrap();
            let hundreds: Vec<i64> = numbers
                .split_whitespace()
                .map(|number| number.parse().unwrap())
                .collect();
            let found = turning_point(&lead(&hundreds), won);
            let found = found.map_or("none".to_owned(), |(from, to)| format!("{from}-{to}"));
            assert_eq!(found, expected, "{game}");

            // The other team sees the same moment.
            let theirs: Vec<i64> = hundreds.iter().map(|lead| -lead * 100).collect();
            assert_eq!(
                turning_point(&theirs, !won),
                turning_point(&lead(&hundreds), won)
            );
        }
    }

    #[test]
    fn a_swing_that_was_won_back_does_not_count() {
        // Up by 4k at minute 4, all lost at 8, and won for good at the end.
        let game = lead(&[0, 0, 0, 20, 40, 40, 20, 0, -5, 0, 10, 30, 50]);
        assert_eq!(turning_point(&game, true), Some((9, 12)));
        // Back at exactly where it started is won back.
        assert_eq!(turning_point(&lead(&[0, 10, 20, 40, 0]), true), None);
        // The winner was behind in gold to the last.
        assert_eq!(turning_point(&lead(&[0, -10, -30, -50, -60]), true), None);
    }

    #[test]
    fn needs_a_swing_that_stands_out() {
        // 2,200 gold in three minutes, when nobody was ahead.
        assert_eq!(turning_point(&lead(&[0, 7, 14, 21]), true), None);
        assert_eq!(turning_point(&lead(&[0, 7, 14, 23]), true), Some((0, 3)));
        // The same gold on top of a big lead says little.
        assert_eq!(turning_point(&lead(&[60, 67, 74, 83]), true), None);
        // An even and steady climb.
        assert_eq!(
            turning_point(&lead(&[0, 6, 12, 18, 24, 30, 36, 42, 48]), true),
            None
        );
    }

    #[test]
    fn a_short_game_has_none() {
        for frames in 0..=LENGTH {
            let game = [0, 9_000, 9_000, 9_000];
            assert_eq!(turning_point(&game[..frames], true), None, "{frames}");
        }
    }
}

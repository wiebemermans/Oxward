//! What the look back shows, from a game that Oxward kept.

use std::time::Duration;

use oxward_ui::model::{Champion, Moment, Numbers, Objective, Rank, Review, Turn, TurningPoint};

use crate::played::{Happened, Has, Played, RankAfter, What};
use crate::turning_point::turning_point;

/// The only map the turning point was tried on.
const SUMMONERS_RIFT: i64 = 11;

/// When to compare you with your lane opponent, besides the end: what sites and
/// players mostly do.
const MINUTES: [u32; 2] = [10, 15];

/// `champion` finds the champion with this id.
pub fn review(played: &Played, champion: impl Fn(i64) -> Option<Champion>) -> Option<Review> {
    let moments = if played.minutes.is_empty() {
        vec![totals(played)]
    } else {
        moments(played)
    };
    Some(Review {
        champion: champion(played.champion)?,
        won: played.won,
        length: Duration::from_secs(played.seconds.into()),
        queue: (played.queue > 0).then_some(played.queue),
        score: [played.kills, played.deaths, played.assists],
        rank: played.rank.as_ref().filter(|r| has_rank(r)).map(|after| {
            let rank = Rank::Ranked {
                tier: after.tier.clone(),
                division: after.division.clone(),
                lp: i32::try_from(after.lp).unwrap_or(0),
                instead: None,
            };
            (rank, after.change)
        }),
        turning_point: turn(played),
        // Without a timeline there is nothing to compare you with.
        opponent: played
            .opponent
            .filter(|_| !played.minutes.is_empty())
            .and_then(champion),
        moments,
        per_minute: !played.minutes.is_empty(),
    })
}

/// False as long as you are playing your first ranked games of a season.
fn has_rank(after: &RankAfter) -> bool {
    !after.tier.is_empty() && !after.tier.eq_ignore_ascii_case("NONE")
}

/// `None` on a map where the rule wasn't tried, and without a timeline.
fn turn(played: &Played) -> Option<TurningPoint> {
    if played.map != SUMMONERS_RIFT || played.minutes.is_empty() {
        return None;
    }
    let lead: Vec<i64> = played.minutes.iter().map(|minute| minute.lead).collect();
    let Some((from, to)) = turning_point(&lead, played.won) else {
        return Some(TurningPoint::NotClear {
            ours: lead.iter().copied().max().unwrap_or(0).max(0),
            theirs: -lead.iter().copied().min().unwrap_or(0).min(0),
        });
    };
    let (start, end) = (played.minutes[from].at, played.minutes[to].at);
    let during = |event: &&Happened| event.at > start && event.at <= end;
    let events: Vec<&Happened> = played.events.iter().filter(during).collect();
    let kills = |ours| {
        let kills = events
            .iter()
            .filter(|e| e.what == What::Kill && e.ours == ours);
        u32::try_from(kills.count()).unwrap_or(0)
    };
    Some(TurningPoint::Found(Turn {
        from: whole_minutes(start),
        to: (to + 1 < lead.len()).then(|| whole_minutes(end)),
        lead: [lead[from], lead[to]],
        kills: [kills(true), kills(false)],
        ours: taken(&events, true),
        theirs: taken(&events, false),
    }))
}

/// What a team took, the most important first, and how many.
fn taken(events: &[&Happened], ours: bool) -> Vec<(Objective, u32)> {
    let mut taken: Vec<(Objective, u32)> = Vec::new();
    for event in events.iter().filter(|event| event.ours == ours) {
        let Some(objective) = objective(event.what) else {
            continue;
        };
        match taken.iter_mut().find(|(known, _)| *known == objective) {
            Some((_, count)) => *count += 1,
            None => taken.push((objective, 1)),
        }
    }
    taken.sort_unstable();
    taken
}

/// `None` for a kill.
fn objective(what: What) -> Option<Objective> {
    Some(match what {
        What::Kill => return None,
        What::Tower => Objective::Tower,
        What::Inhibitor => Objective::Inhibitor,
        What::Dragon => Objective::Dragon,
        What::Elder => Objective::Elder,
        What::Baron => Objective::Baron,
        What::Herald => Objective::Herald,
        What::Grub => Objective::Grub,
        What::Monster => Objective::Monster,
    })
}

/// You and your lane opponent at a few minutes and at the end.
fn moments(played: &Played) -> Vec<Moment> {
    let numbers = |has: &Has| Numbers {
        gold: has.gold,
        xp: Some(has.xp),
        creep_score: has.minions + has.monsters,
    };
    let at = |minute: Option<u32>, place: usize| {
        let then = played.minutes.get(place);
        Moment {
            minute,
            you: then.map(|then| numbers(&then.you)),
            them: then.and_then(|then| then.them.as_ref()).map(numbers),
        }
    };
    let last = played.minutes.len() - 1;
    let mut moments: Vec<Moment> = MINUTES
        .iter()
        .map(|&minute| {
            // The last frame is the end of the game, and not a whole minute.
            let place = minute as usize;
            at(Some(minute), if place < last { place } else { usize::MAX })
        })
        .collect();
    moments.push(at(None, last));
    moments
}

/// The end of a game that the client has no timeline of.
fn totals(played: &Played) -> Moment {
    Moment {
        minute: None,
        you: Some(Numbers {
            gold: played.gold,
            xp: None,
            creep_score: played.cs,
        }),
        them: None,
    }
}

/// The frames are a fraction of a second late: 720 seconds is minute 12.
fn whole_minutes(seconds: u32) -> u32 {
    (seconds + 30) / 60
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::played::{Minute, Part};

    fn champion(id: i64) -> Option<Champion> {
        (id > 0).then(|| Champion {
            id,
            name: format!("Champion {id}"),
        })
    }

    fn has(gold: u32) -> Has {
        Has {
            gold,
            xp: 2 * gold,
            level: 1,
            minions: gold / 100,
            monsters: 7,
        }
    }

    /// A game with this lead per minute, in hundreds, that ended half a minute
    /// after the last whole one.
    fn played(won: bool, lead: &[i64]) -> Played {
        let last = lead.len() - 1;
        let minute = |place: usize| Minute {
            at: place as u32 * 60 - if place == last { 30 } else { 0 },
            lead: lead[place] * 100,
            you: has(500 + 100 * place as u32),
            them: Some(has(400 + 110 * place as u32)),
        };
        Played {
            seconds: last as u32 * 60 - 30,
            queue: 440,
            map: 11,
            won,
            champion: 57,
            opponent: Some(28),
            kills: 1,
            deaths: 3,
            assists: 9,
            gold: 9_750,
            cs: 168,
            minutes: (0..=last).map(minute).collect(),
            ..Played::default()
        }
    }

    /// It turned between minute 3 and 6, and ended in the ninth.
    const TURNED: [i64; 10] = [0, 0, -5, -10, 5, 15, 25, 30, 40, 50];

    fn event(at: u32, what: What, ours: bool) -> Happened {
        Happened {
            at,
            what,
            ours,
            you: Some(Part::Helped),
        }
    }

    #[test]
    fn says_when_a_game_turned_and_what_happened_then() {
        let mut played = played(true, &TURNED);
        played.events = vec![
            // At the very start of it is still before it.
            event(180, What::Kill, false),
            event(181, What::Kill, true),
            event(200, What::Tower, true),
            event(210, What::Grub, false),
            event(215, What::Grub, false),
            event(250, What::Baron, true),
            event(260, What::Tower, true),
            event(300, What::Kill, true),
            event(310, What::Kill, false),
            // And at the very end is in it.
            event(360, What::Kill, true),
            event(361, What::Elder, true),
        ];
        let review = review(&played, champion).unwrap();
        let expected = Turn {
            from: 3,
            to: Some(6),
            lead: [-1_000, 2_500],
            kills: [3, 1],
            ours: vec![(Objective::Baron, 1), (Objective::Tower, 2)],
            theirs: vec![(Objective::Grub, 2)],
        };
        assert_eq!(review.turning_point, Some(TurningPoint::Found(expected)));
    }

    #[test]
    fn a_turning_point_can_last_until_the_end() {
        let played = played(false, &[0, 5, 10, 20, 30, 40, 20, 0, -20]);
        let Some(TurningPoint::Found(turn)) = review(&played, champion).unwrap().turning_point
        else {
            panic!("none");
        };
        assert_eq!((turn.from, turn.to, turn.lead), (5, None, [4_000, -2_000]));
    }

    #[test]
    fn says_so_when_nothing_stands_out() {
        let steady = played(true, &[0, -3, 2, 7, 12, 17, 22, 27, 32]);
        let not_clear = TurningPoint::NotClear {
            ours: 3_200,
            theirs: 300,
        };
        let shown = |played: &Played| review(played, champion).unwrap().turning_point;
        assert_eq!(shown(&steady), Some(not_clear));
        let never_behind = played(true, &[0, 1, 2, 3, 4]);
        let not_clear = TurningPoint::NotClear {
            ours: 400,
            theirs: 0,
        };
        assert_eq!(shown(&never_behind), Some(not_clear));

        // Where the rule wasn't tried, and where there is nothing to go by.
        let aram = Played {
            map: 12,
            ..played(true, &TURNED)
        };
        assert_eq!(shown(&aram), None);
        let bare = Played {
            minutes: Vec::new(),
            ..played(true, &TURNED)
        };
        assert_eq!(shown(&bare), None);
    }

    #[test]
    fn compares_you_at_ten_and_fifteen_minutes_and_at_the_end() {
        let moments = |frames: usize| -> Vec<(Option<u32>, Option<u32>, Option<u32>)> {
            let played = played(true, &vec![0; frames]);
            let review = review(&played, champion).unwrap();
            let gold = |numbers: Option<Numbers>| numbers.map(|n| n.gold);
            let moments = review.moments.iter();
            moments
                .map(|m| (m.minute, gold(m.you), gold(m.them)))
                .collect()
        };
        assert_eq!(
            moments(21),
            [
                (Some(10), Some(1_500), Some(1_500)),
                (Some(15), Some(2_000), Some(2_050)),
                (None, Some(2_500), Some(2_600)),
            ]
        );
        // Over before the fifteenth minute: the last frame is the end and no
        // whole minute.
        for frames in [15, 16] {
            let moments = moments(frames);
            assert_eq!(moments[0].1, Some(1_500), "{frames}");
            assert_eq!(moments[1], (Some(15), None, None), "{frames}");
            assert!(moments[2].1.is_some(), "{frames}");
        }
        let played = played(true, &[0; 21]);
        let moment = review(&played, champion).unwrap().moments[0];
        let you = moment.you.unwrap();
        assert_eq!((you.xp, you.creep_score), (Some(3_000), 15 + 7));
    }

    #[test]
    fn a_game_without_a_timeline_has_only_its_end() {
        let bare = Played {
            minutes: Vec::new(),
            ..played(true, &TURNED)
        };
        let review = review(&bare, champion).unwrap();
        assert!(!review.per_minute);
        // Oxward knows who it was, but has no numbers to put next to yours.
        assert_eq!((bare.opponent, review.opponent), (Some(28), None));
        let end = Moment {
            minute: None,
            you: Some(Numbers {
                gold: 9_750,
                xp: None,
                creep_score: 168,
            }),
            them: None,
        };
        assert_eq!(review.moments, [end]);
    }

    #[test]
    fn says_how_the_game_went() {
        let ranked = Played {
            rank: Some(RankAfter {
                queue: "RANKED_FLEX_SR".into(),
                tier: "GOLD".into(),
                division: "II".into(),
                lp: 84,
                change: -18,
            }),
            ..played(false, &TURNED)
        };
        let shown = review(&ranked, champion).unwrap();
        assert!(!shown.won && shown.per_minute);
        assert_eq!(shown.champion.name, "Champion 57");
        assert_eq!(shown.opponent.unwrap().name, "Champion 28");
        assert_eq!(shown.length, Duration::from_secs(510));
        assert_eq!((shown.queue, shown.score), (Some(440), [1, 3, 9]));
        let (rank, change) = shown.rank.unwrap();
        assert_eq!(oxward_ui::format::rank(&rank), "Gold II 84 LP");
        assert_eq!(change, -18);
        for tier in ["", "NONE"] {
            let mut first_games = ranked.clone();
            first_games.rank.as_mut().unwrap().tier = tier.into();
            assert_eq!(review(&first_games, champion).unwrap().rank, None);
        }
        // A line from the file without a champion is nothing to show.
        assert_eq!(review(&Played::default(), champion), None);
    }
}

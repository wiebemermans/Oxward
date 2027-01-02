//! Shows what the League client's match history says about your own games.
//!
//! ```text
//! cargo run -p oxward-lcu --example match_history
//! cargo run -p oxward-lcu --example match_history -- 1
//! ```
//!
//! Without a number it lists your latest games, newest first. With one it shows
//! that game minute by minute: the gold and XP of both teams, the kills (yours
//! first), and the buildings and big monsters that went down, with a `+` if your
//! team did it. It only reads, and runes go by their number. It says nothing
//! about who the other players are.

use std::process::ExitCode;

use oxward_lcu::champ_select::Champions;
use oxward_lcu::match_history::{
    self, BUILDING_KILL, CHAMPION_KILL, Frame, Game, MONSTER_KILL, Participant,
};
use oxward_lcu::{Credentials, Error, LcuClient};

const USAGE: &str = "usage: match_history [number]
  without a number: your latest games, newest first
  with one:         that game minute by minute, 1 for the latest";

/// `None` for a usage error, `Some(None)` for the list.
fn parse(mut args: impl Iterator<Item = String>) -> Option<Option<usize>> {
    let Some(first) = args.next() else {
        return Some(None);
    };
    let number = first.parse().ok().filter(|n| *n > 0)?;
    args.next().is_none().then_some(Some(number))
}

/// A team's total at some moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Total {
    gold: i64,
    xp: i64,
}

/// What your team has together, and the others.
fn totals(frame: &Frame, game: &Game, team: i64) -> (Total, Total) {
    let mut totals = (Total::default(), Total::default());
    for player in &frame.players {
        let mine = game
            .participants
            .iter()
            .any(|p| p.participant_id == player.participant_id && p.team_id == team);
        let total = if mine { &mut totals.0 } else { &mut totals.1 };
        total.gold += player.total_gold;
        total.xp += player.xp;
    }
    totals
}

/// `2-1  +dragon -tower_building`
fn happened(frame: &Frame, game: &Game, team: i64) -> String {
    let (mut mine, mut theirs) = (0, 0);
    let mut rest = String::new();
    for event in &frame.events {
        let by = event.scored_by(game);
        let what = match event.kind.as_str() {
            CHAMPION_KILL => {
                mine += u32::from(by == Some(team));
                theirs += u32::from(by.is_some_and(|by| by != team));
                continue;
            }
            BUILDING_KILL => &event.building_type,
            MONSTER_KILL => &event.monster_type,
            _ => continue,
        };
        rest.push_str(match by {
            Some(by) if by == team => " +",
            Some(_) => " -",
            None => " ?",
        });
        rest.push_str(&what.to_lowercase());
    }
    format!("{mine}-{theirs} {rest}").trim_end().to_owned()
}

/// `2027-01-01 18:06, queue 440 CLASSIC, 23 min, Maokai, won, 1/3/9`, in UTC.
/// After that `custom` or `remake`, if it is one: Oxward doesn't save those.
fn line(game: &Game, me: &Participant, champions: &Champions) -> String {
    let stats = &me.stats;
    let started = game.game_creation_date.get(..16).unwrap_or("no date");
    let champion = match champions.name(me.champion_id) {
        Some(name) => name.to_owned(),
        None => format!("champion {}", me.champion_id),
    };
    let mut line = format!(
        "{}, queue {} {}, {} min, {champion}, {}, {}/{}/{}",
        started.replace('T', " "),
        game.queue_id,
        game.game_mode,
        game.game_duration / 60,
        if stats.win { "won" } else { "lost" },
        stats.kills,
        stats.deaths,
        stats.assists
    );
    for (is_one, what) in [
        (game.is_custom(), ", custom"),
        (game.is_remake(), ", remake"),
    ] {
        if is_one {
            line.push_str(what);
        }
    }
    line
}

async fn show(client: &LcuClient, game: &Game, me: &Participant) -> Result<(), Error> {
    let whole = match_history::game(client, game.game_id).await?;
    let timeline = match_history::timeline(client, game.game_id).await?;
    println!("your runes: {:?}", me.stats.runes());
    println!(" min  your gold   theirs     lead    your XP   theirs     lead  kills");
    for frame in &timeline.frames {
        let (mine, theirs) = totals(frame, &whole, me.team_id);
        println!(
            "{:>4}  {:>9}  {:>7}  {:>+7}  {:>9}  {:>7}  {:>+7}  {}",
            frame.timestamp / 60_000,
            mine.gold,
            theirs.gold,
            mine.gold - theirs.gold,
            mine.xp,
            theirs.xp,
            mine.xp - theirs.xp,
            happened(frame, &whole, me.team_id),
        );
    }
    Ok(())
}

async fn run(number: Option<usize>) -> Result<ExitCode, Error> {
    let client = LcuClient::new(Credentials::discover()?)?;
    let list = match_history::list(&client).await?;
    // Without the names there are still the numbers.
    let champions = Champions::fetch(&client).await.unwrap_or_default();
    let games = (1..).zip(&list);
    let mut shown = false;
    for (n, game) in games.filter(|(n, _)| number.is_none_or(|number| number == *n)) {
        let Some(me) = game.participants.first() else {
            continue;
        };
        println!("{n:>2}: {}", line(game, me, &champions));
        if number.is_some() {
            show(&client, game, me).await?;
        }
        shown = true;
    }
    if shown {
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("error: no such game in the client's match history");
    Ok(ExitCode::FAILURE)
}

#[tokio::main]
async fn main() -> ExitCode {
    let Some(number) = parse(std::env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(number).await {
        Ok(code) => code,
        // No lockfile, or one that a crashed client left behind. A certificate
        // problem is something else and keeps its own message.
        Err(e @ (Error::NotRunning(_) | Error::Http(_))) if !e.is_certificate_problem() => {
            eprintln!("error: cannot reach the League client; start it, log in and try again");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use oxward_lcu::match_history::Timeline;

    use super::*;

    const GAME: &str = include_str!("../tests/fixtures/finished_game/game.json");
    const TIMELINE: &str = include_str!("../tests/fixtures/finished_game/timeline.json");

    #[test]
    fn takes_the_number_of_one_game_or_nothing() {
        let parsed = |args: &[&str]| parse(args.iter().map(|a| (*a).to_owned()));
        assert_eq!(parsed(&[]), Some(None));
        assert_eq!(parsed(&["3"]), Some(Some(3)));
        for wrong in [&["0"][..], &["-1"], &["last"], &["1", "2"]] {
            assert_eq!(parsed(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn a_line_says_how_a_game_went() {
        let shown = |reply: &str, champions: &Champions| {
            let game: Game = serde_json::from_str(reply).unwrap();
            line(&game, &game.participants[1], champions)
        };
        let names = Champions::from_pairs([(57, "Maokai".to_owned())]);
        let expected = "2023-11-14 22:13, queue 440 CLASSIC, 3 min, Maokai, won, 1/3/9";
        assert_eq!(shown(GAME, &names), expected);
        let custom = GAME.replace("MATCHED_GAME", "CUSTOM_GAME");
        assert_eq!(shown(&custom, &names), format!("{expected}, custom"));
        assert!(shown(GAME, &Champions::default()).contains(" champion 57, "));
    }

    #[test]
    fn a_minute_says_what_both_teams_have_and_did() {
        let game: Game = serde_json::from_str(GAME).unwrap();
        let timeline: Timeline = serde_json::from_str(TIMELINE).unwrap();
        let shown = |minute: usize| {
            let frame = &timeline.frames[minute];
            let (mine, theirs) = totals(frame, &game, 100);
            (mine.gold - theirs.gold, happened(frame, &game, 100))
        };
        // The players' numbers, 1 to 10, are part of their gold.
        assert_eq!(shown(0), (-25, "0-0".to_owned()));
        assert_eq!(shown(1), (75, "1-0".to_owned()));
        assert_eq!(shown(2), (175, "0-0  -dragon +horde".to_owned()));
        let buildings = "0-0  +tower_building -inhibitor_building";
        assert_eq!(shown(3), (275, buildings.to_owned()));
        // The same kill, as the other team sees it.
        assert_eq!(happened(&timeline.frames[1], &game, 200), "0-1");
    }
}

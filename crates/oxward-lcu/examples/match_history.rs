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
//! team did it. It only reads, and champions and runes go by their number. It
//! says nothing about who the other players are.

use std::collections::HashMap;
use std::process::ExitCode;

use oxward_lcu::{Credentials, Error, LcuClient};
use serde::Deserialize;

const LIST_PATH: &str = "/lol-match-history/v1/products/lol/current-summoner/matches";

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

// The replies also hold the name and account code of all ten players. Those stay
// out of these types: the list has a row for you alone, which says which of the
// ten you are.

#[derive(Default, Deserialize)]
#[serde(default)]
struct List {
    games: Games,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Games {
    games: Vec<Game>,
}

/// In the list `participants` is only you, on its own it is all ten.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Game {
    game_id: i64,
    game_creation_date: String,
    /// In seconds.
    game_duration: i64,
    queue_id: i64,
    participants: Vec<Participant>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Participant {
    participant_id: i64,
    team_id: i64,
    champion_id: i64,
    stats: Stats,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stats {
    win: bool,
    kills: i64,
    deaths: i64,
    assists: i64,
    perk0: i64,
    perk1: i64,
    perk2: i64,
    perk3: i64,
    perk4: i64,
    perk5: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Timeline {
    frames: Vec<Frame>,
}

/// One per minute, and one for the end of the game.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Frame {
    /// In milliseconds since the start of the game.
    timestamp: i64,
    participant_frames: HashMap<String, PlayerFrame>,
    /// What happened in the minute before.
    events: Vec<Event>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PlayerFrame {
    participant_id: i64,
    total_gold: i64,
    xp: i64,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    /// 0 when it wasn't a player, such as for a tower that minions took.
    killer_id: i64,
    /// Of a building: the team that lost it.
    team_id: i64,
    building_type: String,
    monster_type: String,
}

/// A team's total at some moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Total {
    gold: i64,
    xp: i64,
}

/// Your team: its id, and which of the ten players are in it.
struct Team {
    id: i64,
    players: Vec<i64>,
}

impl Frame {
    /// What your team has together, and the others.
    fn totals(&self, team: &Team) -> (Total, Total) {
        let mut totals = (Total::default(), Total::default());
        for player in self.participant_frames.values() {
            let total = if team.players.contains(&player.participant_id) {
                &mut totals.0
            } else {
                &mut totals.1
            };
            total.gold += player.total_gold;
            total.xp += player.xp;
        }
        totals
    }

    /// `2-1  +dragon -tower_building`
    fn happened(&self, team: &Team) -> String {
        let (mut mine, mut theirs) = (0, 0);
        let mut rest = String::new();
        for event in &self.events {
            let by_us = team.players.contains(&event.killer_id);
            let (by_us, what) = match event.kind.as_str() {
                "CHAMPION_KILL" => {
                    mine += u32::from(by_us);
                    theirs += u32::from(!by_us && event.killer_id != 0);
                    continue;
                }
                "BUILDING_KILL" => (event.team_id != team.id, &event.building_type),
                "ELITE_MONSTER_KILL" => (by_us, &event.monster_type),
                _ => continue,
            };
            rest.push_str(if by_us { " +" } else { " -" });
            rest.push_str(&what.to_lowercase());
        }
        format!("{mine}-{theirs} {rest}").trim_end().to_owned()
    }
}

/// `2027-01-01, queue 440, 23 min, champion 57, won, 1/3/9`
fn line(game: &Game, me: &Participant) -> String {
    let date = game.game_creation_date.get(..10).unwrap_or("no date");
    let stats = &me.stats;
    format!(
        "{date}, queue {}, {} min, champion {}, {}, {}/{}/{}",
        game.queue_id,
        game.game_duration / 60,
        me.champion_id,
        if stats.win { "won" } else { "lost" },
        stats.kills,
        stats.deaths,
        stats.assists
    )
}

async fn show(client: &LcuClient, game: &Game, me: &Participant) -> Result<(), Error> {
    let id = game.game_id;
    let whole: Game = client
        .get(&format!("/lol-match-history/v1/games/{id}"))
        .await?;
    let timeline: Timeline = client
        .get(&format!("/lol-match-history/v1/game-timelines/{id}"))
        .await?;

    let s = &me.stats;
    let runes = [s.perk0, s.perk1, s.perk2, s.perk3, s.perk4, s.perk5];
    println!("your runes: {runes:?}");
    let all = whole.participants.iter();
    let team = Team {
        id: me.team_id,
        players: all
            .filter(|p| p.team_id == me.team_id)
            .map(|p| p.participant_id)
            .collect(),
    };
    println!(" min  your gold   theirs     lead    your XP   theirs     lead  kills");
    for frame in &timeline.frames {
        let (mine, theirs) = frame.totals(&team);
        println!(
            "{:>4}  {:>9}  {:>7}  {:>+7}  {:>9}  {:>7}  {:>+7}  {}",
            frame.timestamp / 60_000,
            mine.gold,
            theirs.gold,
            mine.gold - theirs.gold,
            mine.xp,
            theirs.xp,
            mine.xp - theirs.xp,
            frame.happened(&team),
        );
    }
    Ok(())
}

async fn run(number: Option<usize>) -> Result<ExitCode, Error> {
    let client = LcuClient::new(Credentials::discover()?)?;
    let list: List = client.get(LIST_PATH).await?;
    let games = (1..).zip(&list.games.games);
    let mut shown = false;
    for (n, game) in games.filter(|(n, _)| number.is_none_or(|number| number == *n)) {
        let Some(me) = game.participants.first() else {
            continue;
        };
        println!("{n:>2}: {}", line(game, me));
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
    use serde_json::json;

    use super::*;

    fn team() -> Team {
        Team {
            id: 100,
            players: vec![1, 2],
        }
    }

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
        let list: List = serde_json::from_value(json!({"games": {"games": [{
            "gameId": 1,
            "gameCreationDate": "2027-01-02T18:06:58.994Z",
            "gameDuration": 1395,
            "queueId": 440,
            "participantIdentities": [{"participantId": 2, "player": {"gameName": "Alice"}}],
            "participants": [{
                "participantId": 2, "teamId": 100, "championId": 57,
                "stats": {"win": true, "kills": 1, "deaths": 3, "assists": 9},
            }],
        }]}}))
        .unwrap();
        let game = &list.games.games[0];
        assert_eq!(
            line(game, &game.participants[0]),
            "2027-01-02, queue 440, 23 min, champion 57, won, 1/3/9"
        );
    }

    #[test]
    fn a_frame_adds_up_both_teams() {
        let player =
            |id: i64, gold: i64, xp: i64| json!({"participantId": id, "totalGold": gold, "xp": xp});
        let frame: Frame = serde_json::from_value(json!({
            "timestamp": 60015,
            "participantFrames": {
                "1": player(1, 500, 10), "2": player(2, 700, 20),
                "6": player(6, 600, 30), "7": player(7, 650, 40),
            },
        }))
        .unwrap();
        let (mine, theirs) = frame.totals(&team());
        assert_eq!(mine, Total { gold: 1200, xp: 30 });
        assert_eq!(theirs, Total { gold: 1250, xp: 70 });
    }

    #[test]
    fn a_frame_says_which_team_did_what() {
        let frame: Frame = serde_json::from_value(json!({"events": [
            {"type": "CHAMPION_KILL", "killerId": 1, "victimId": 6},
            {"type": "CHAMPION_KILL", "killerId": 7, "victimId": 2},
            {"type": "CHAMPION_KILL", "killerId": 2, "victimId": 7},
            // A tower got this one.
            {"type": "CHAMPION_KILL", "killerId": 0, "victimId": 1},
            {"type": "ELITE_MONSTER_KILL", "killerId": 6, "monsterType": "DRAGON"},
            // Minions took the others' tower.
            {"type": "BUILDING_KILL", "killerId": 0, "teamId": 200, "buildingType": "TOWER_BUILDING"},
            {"type": "ITEM_PURCHASED", "participantId": 1},
        ]}))
        .unwrap();
        assert_eq!(frame.happened(&team()), "2-1  -dragon +tower_building");
        assert_eq!(Frame::default().happened(&team()), "0-0");
    }
}

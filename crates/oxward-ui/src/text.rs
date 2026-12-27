//! The terminal view's text.

use std::fmt::Write as _;

use crate::format;
use crate::model::{Ally, ChampSelect, Champion, Game, Lookup, Side};

/// A plain-text overview of champ select, with a Riot API line under each
/// ally that has one.
pub fn champ_select(select: &ChampSelect) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Champ select  [{}  {}s left]",
        select.timer.phase,
        select.timer.left.as_secs()
    );

    let _ = writeln!(out, "  Your team (bans: {})", bans(&select.my_bans));
    for ally in &select.allies {
        let you = if ally.me { " (you)" } else { "" };
        let state = match (&ally.champion, ally.locked) {
            (None, _) => "",
            (Some(_), true) => "  locked",
            (Some(_), false) => "  hovering",
        };
        let _ = writeln!(
            out,
            "    {:<8} {:<14} {}{you}{state}",
            format::position(&ally.position),
            champion(ally.champion.as_ref()),
            ally.riot_id.as_deref().unwrap_or("(hidden)"),
        );
        if let Some(line) = ally_line(ally) {
            // Lines up with the champion column.
            let _ = writeln!(out, "             {line}");
        }
    }

    let _ = writeln!(out, "  Enemy team (bans: {})", bans(&select.their_bans));
    for enemy in &select.enemies {
        let _ = writeln!(
            out,
            "    {:<8} {}",
            format::position(&enemy.position),
            champion(enemy.champion.as_ref())
        );
    }
    out
}

/// The Riot API line under an ally, such as
/// `Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 9 games 56% 6.5/3.0/8.0`.
/// Parts without data are left out; `None` when the ally gets no line.
pub fn ally_line(ally: &Ally) -> Option<String> {
    stats_line(ally.champion.as_ref(), &ally.lookup)
}

/// The Riot API line for a player who is in champ select or in a game.
fn stats_line(champion: Option<&Champion>, lookup: &Lookup) -> Option<String> {
    let stats = match lookup {
        Lookup::Off => return None,
        Lookup::Loading => return Some("loading...".to_owned()),
        Lookup::Failed => return Some("no data".to_owned()),
        Lookup::Done(stats) => stats,
    };
    let champion = champion.map(|c| c.name.as_str());

    let mut parts = Vec::new();
    if let Some(rank) = &stats.rank {
        parts.push(format::rank(rank));
    }
    if let (Some(name), Some(mastery)) = (champion, &stats.mastery) {
        parts.push(format::mastery(name, mastery));
    }
    if let Some(recent) = stats.recent.as_deref().filter(|r| !r.is_empty()) {
        parts.push(format::form(recent));
    }
    if let (Some(name), Some(on_champion)) = (champion, &stats.on_champion) {
        parts.push(format::champion_stats(name, on_champion));
    }
    if parts.is_empty() {
        return Some("no data".to_owned());
    }
    Some(parts.join(" · "))
}

/// A running game: both teams, with the signed-in player's team first.
///
/// Levels, scores, deaths and items are left out: they change every few
/// seconds, and the terminal prints the whole text again on every change.
pub fn game(game: &Game) -> String {
    let mine = game
        .teams
        .iter()
        .any(|team| team.players.iter().any(|p| p.me));
    let mut out = String::from("Game\n");
    for (index, team) in game.teams.iter().enumerate() {
        // Without a `me` we don't know which team is ours, so name them by colour.
        let heading = match (mine, index, team.side) {
            (true, 0, side) => format!("Your team ({})", side_name(side)),
            (true, _, side) => format!("Enemy team ({})", side_name(side)),
            (false, _, Side::Blue) => "Blue team".to_owned(),
            (false, _, Side::Red) => "Red team".to_owned(),
        };
        let _ = writeln!(out, "  {heading}");
        for player in &team.players {
            let name = if player.bot {
                "(bot)"
            } else {
                player.riot_id.as_deref().unwrap_or("(hidden)")
            };
            let you = if player.me { " (you)" } else { "" };
            let _ = writeln!(
                out,
                "    {:<8} {:<14} {name}{you}",
                format::position(&player.position),
                champion(player.champion.as_ref()),
            );
            if let Some(line) = stats_line(player.champion.as_ref(), &player.lookup) {
                let _ = writeln!(out, "             {line}");
            }
        }
    }
    out
}

fn side_name(side: Side) -> &'static str {
    match side {
        Side::Blue => "blue",
        Side::Red => "red",
    }
}

fn champion(champion: Option<&Champion>) -> &str {
    champion.map_or("-", |c| c.name.as_str())
}

fn bans(champions: &[Champion]) -> String {
    if champions.is_empty() {
        "-".to_owned()
    } else {
        let names: Vec<&str> = champions.iter().map(|c| c.name.as_str()).collect();
        names.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::model::{
        ChampionStats, Enemy, GamePlayer, Item, Mastery, PlayerStats, Position, Rank, Team, Timer,
    };

    fn champ(id: i64, name: &str) -> Champion {
        Champion {
            id,
            name: name.into(),
        }
    }

    fn sample() -> ChampSelect {
        ChampSelect {
            queue: None,
            timer: Timer {
                phase: "BAN_PICK".into(),
                left: Duration::from_millis(23_500),
                at: Instant::now(),
            },
            my_bans: vec![champ(222, "Jinx")],
            their_bans: vec![],
            allies: vec![
                Ally {
                    position: Position::Middle,
                    champion: Some(champ(103, "Ahri")),
                    ..Ally::default()
                },
                Ally {
                    position: Position::Bottom,
                    champion: Some(champ(222, "Jinx")),
                    locked: true,
                    me: true,
                    riot_id: Some("Ferris#EUW".into()),
                    lookup: Lookup::Loading,
                },
            ],
            enemies: vec![Enemy::default()],
        }
    }

    #[test]
    fn renders_the_overview() {
        assert_eq!(
            champ_select(&sample()),
            "Champ select  [BAN_PICK  23s left]\n\
             \x20 Your team (bans: Jinx)\n\
             \x20   Mid      Ahri           (hidden)  hovering\n\
             \x20   Bot      Jinx           Ferris#EUW (you)  locked\n\
             \x20            loading...\n\
             \x20 Enemy team (bans: -)\n\
             \x20   ?        -\n"
        );
    }

    #[test]
    fn hidden_and_looked_up_players_render_differently() {
        let text = champ_select(&sample());
        assert!(text.contains("(hidden)"), "{text}");
        assert_eq!(text.matches("loading...").count(), 1, "{text}");
    }

    fn stats() -> PlayerStats {
        PlayerStats {
            rank: Some(Rank::Ranked {
                tier: "GOLD".into(),
                division: "II".into(),
                lp: 45,
                instead: None,
            }),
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

    fn ally(champion: Option<Champion>, lookup: Lookup) -> Ally {
        Ally {
            champion,
            riot_id: Some("Player1#TAG1".into()),
            lookup,
            ..Ally::default()
        }
    }

    #[test]
    fn builds_the_ally_line() {
        let ahri = Some(champ(103, "Ahri"));
        assert_eq!(ally_line(&ally(ahri.clone(), Lookup::Off)), None);
        assert_eq!(
            ally_line(&ally(ahri.clone(), Lookup::Loading)).as_deref(),
            Some("loading...")
        );
        assert_eq!(
            ally_line(&ally(ahri.clone(), Lookup::Failed)).as_deref(),
            Some("no data")
        );
        assert_eq!(
            ally_line(&ally(ahri, Lookup::Done(stats()))).as_deref(),
            Some("Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 9 games 56% 6.0/3.0/8.0")
        );
        // Nothing hovered: only rank and form.
        assert_eq!(
            ally_line(&ally(None, Lookup::Done(stats()))).as_deref(),
            Some("Gold II 45 LP · WWLWL")
        );
    }

    #[test]
    fn leaves_out_what_did_not_load() {
        let no_rank = PlayerStats {
            rank: None,
            ..stats()
        };
        assert_eq!(
            ally_line(&ally(None, Lookup::Done(no_rank))).as_deref(),
            Some("WWLWL")
        );
        let unranked = PlayerStats {
            rank: Some(Rank::Unranked),
            ..stats()
        };
        assert_eq!(
            ally_line(&ally(None, Lookup::Done(unranked))).as_deref(),
            Some("Unranked · WWLWL")
        );
        // No games yet either: say so instead of an empty line.
        let empty = PlayerStats {
            recent: Some(vec![]),
            ..PlayerStats::default()
        };
        assert_eq!(
            ally_line(&ally(None, Lookup::Done(empty))).as_deref(),
            Some("no data")
        );
    }

    /// A small game: the signed-in player, a hidden player and a bot.
    fn sample_game() -> Game {
        Game {
            queue: Some(420),
            teams: [
                Team {
                    side: Side::Blue,
                    players: vec![
                        GamePlayer {
                            position: Position::Top,
                            champion: Some(champ(103, "Ahri")),
                            me: true,
                            riot_id: Some("Player1#TAG1".into()),
                            lookup: Lookup::Done(stats()),
                            ..GamePlayer::default()
                        },
                        GamePlayer {
                            position: Position::Jungle,
                            champion: Some(champ(64, "Lee Sin")),
                            ..GamePlayer::default()
                        },
                    ],
                },
                Team {
                    side: Side::Red,
                    players: vec![GamePlayer {
                        champion: Some(champ(1, "Annie")),
                        bot: true,
                        ..GamePlayer::default()
                    }],
                },
            ],
        }
    }

    #[test]
    fn renders_the_game() {
        assert_eq!(
            game(&sample_game()),
            "Game\n\
             \x20 Your team (blue)\n\
             \x20   Top      Ahri           Player1#TAG1 (you)\n\
             \x20            Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 9 games 56% 6.0/3.0/8.0\n\
             \x20   Jungle   Lee Sin        (hidden)\n\
             \x20 Enemy team (red)\n\
             \x20   ?        Annie          (bot)\n"
        );
    }

    #[test]
    fn names_the_teams_by_colour_without_a_signed_in_player() {
        let mut anonymous = sample_game();
        anonymous.teams[0].players[0].me = false;
        assert_eq!(
            game(&anonymous),
            "Game\n\
             \x20 Blue team\n\
             \x20   Top      Ahri           Player1#TAG1\n\
             \x20            Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 9 games 56% 6.0/3.0/8.0\n\
             \x20   Jungle   Lee Sin        (hidden)\n\
             \x20 Red team\n\
             \x20   ?        Annie          (bot)\n"
        );
    }

    #[test]
    fn leaves_out_the_numbers_that_change_during_a_game() {
        let before = game(&sample_game());
        let mut changed = sample_game();
        let player = &mut changed.teams[0].players[0];
        player.level = 12;
        player.kills = 5;
        player.deaths = 2;
        player.assists = 9;
        player.creep_score = 180;
        player.creep_score_is_minimum = true;
        player.item_value = Some(3_500);
        player.dead = true;
        player.items = vec![Item {
            id: 3089,
            name: "Rabadon's Deathcap".into(),
            slot: 0,
            count: 1,
        }];
        assert_eq!(game(&changed), before);
    }
}

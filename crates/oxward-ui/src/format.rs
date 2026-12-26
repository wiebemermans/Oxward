//! Wording shared by the window and the terminal view.

use std::fmt::Write as _;

use crate::model::{ChampionStats, Mastery, Phase, Position, Rank, RankedQueue};

/// `in a lobby`, `in queue`, `champ select`, ... for "Phase: ...".
pub fn phase(phase: &Phase) -> &str {
    match phase {
        Phase::Idle => "in the client",
        Phase::Lobby => "in a lobby",
        Phase::Matchmaking => "in queue",
        Phase::ReadyCheck => "match found",
        Phase::ChampSelect => "champ select",
        Phase::InGame => "in game",
        Phase::Reconnect => "waiting to reconnect",
        Phase::PostGame => "post game",
        Phase::Other(name) => name,
    }
}

/// `Top`, `Mid`, `Support`, or `?` when none is assigned.
pub fn position(position: &Position) -> &str {
    match position {
        Position::None => "?",
        Position::Top => "Top",
        Position::Jungle => "Jungle",
        Position::Middle => "Mid",
        Position::Bottom => "Bot",
        Position::Support => "Support",
        Position::Other(name) => name,
    }
}

/// `Gold II 45 LP`, `Master 120 LP`, `Silver I 0 LP (flex)` for the rank of
/// another queue, or `Unranked`.
pub fn rank(rank: &Rank) -> String {
    let Rank::Ranked {
        tier,
        division,
        lp,
        instead,
    } = rank
    else {
        return "Unranked".to_owned();
    };
    let mut out = tier_name(tier);
    // Apex tiers have no divisions.
    if !is_apex(tier) && !division.is_empty() {
        let _ = write!(out, " {division}");
    }
    let _ = write!(out, " {lp} LP");
    out.push_str(match instead {
        None => "",
        Some(RankedQueue::Solo) => " (solo)",
        Some(RankedQueue::Flex) => " (flex)",
    });
    out
}

/// `Gold` for Riot's `GOLD`.
pub fn tier_name(tier: &str) -> String {
    let lower = tier.to_lowercase();
    let mut chars = lower.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn is_apex(tier: &str) -> bool {
    matches!(tier, "MASTER" | "GRANDMASTER" | "CHALLENGER")
}

/// `Ahri M7 312k`.
pub fn mastery(champion: &str, mastery: &Mastery) -> String {
    format!(
        "{champion} M{} {}",
        mastery.level,
        short_number(mastery.points)
    )
}

/// `WWLWL`, newest first.
pub fn form(recent: &[bool]) -> String {
    recent
        .iter()
        .map(|&win| if win { 'W' } else { 'L' })
        .collect()
}

/// Below this many games a win rate says more about luck than about the
/// player, so the wins and losses are shown instead.
const MIN_GAMES_FOR_RATE: u32 = 5;

/// `Ahri 9 games 56% 6.5/3.0/8.0`.
pub fn champion_stats(champion: &str, stats: &ChampionStats) -> String {
    format!("{champion} {} {}", record(stats), kda(stats))
}

/// `9 games 56%`, or `2W 1L` for a few games.
pub fn record(stats: &ChampionStats) -> String {
    let ChampionStats { games, wins, .. } = *stats;
    if games < MIN_GAMES_FOR_RATE {
        return format!("{wins}W {}L", games.saturating_sub(wins));
    }
    let rate = f64::from(wins) / f64::from(games) * 100.0;
    format!("{games} games {rate:.0}%")
}

/// `6.5/3.0/8.0`.
pub fn kda(stats: &ChampionStats) -> String {
    format!(
        "{:.1}/{:.1}/{:.1}",
        stats.kills, stats.deaths, stats.assists
    )
}

/// `850`, `312k`, `1.2M`.
pub fn short_number(n: i64) -> String {
    match n {
        n if n < 1_000 => n.to_string(),
        n if n < 1_000_000 => format!("{}k", n / 1_000),
        n => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// `5/2/3`: kills, deaths and assists in the game being played.
pub fn score([kills, deaths, assists]: [u32; 3]) -> String {
    format!("{kills}/{deaths}/{assists}")
}

/// `150`, or `20+` when the player has at least that much.
pub fn creep_score(creeps: u32, is_minimum: bool) -> String {
    let plus = if is_minimum { "+" } else { "" };
    format!("{creeps}{plus}")
}

/// `850`, `9.4k`, `41.2k`. One decimal more than [`short_number`], because a
/// few hundred gold is an item.
pub fn gold(amount: u64) -> String {
    if amount < 1_000 {
        return amount.to_string();
    }
    format!("{:.1}k", amount as f64 / 1_000.0)
}

/// `9.4k`, or `9.4k+` when the items cost at least that much.
pub fn item_value(value: u32, is_minimum: bool) -> String {
    let plus = if is_minimum { "+" } else { "" };
    format!("{}{plus}", gold(u64::from(value)))
}

/// `+3.1k`, `-850`, or `0` when nobody is ahead.
pub fn gold_lead(lead: i64) -> String {
    let sign = match lead {
        0 => "",
        1.. => "+",
        ..0 => "-",
    };
    format!("{sign}{}", gold(lead.unsigned_abs()))
}

/// `Ranked Flex`, `ARAM`, ... for the queues Oxward knows; `None` for the
/// rest, which then go without a name.
pub fn queue(id: i64) -> Option<&'static str> {
    Some(match id {
        400 => "Normal Draft",
        420 => "Ranked Solo/Duo",
        430 => "Normal Blind",
        440 => "Ranked Flex",
        450 => "ARAM",
        480 => "Swiftplay",
        490 => "Quickplay",
        700 => "Clash",
        1700 => "Arena",
        1900 => "URF",
        // Both seen in recordings.
        2400 => "ARAM Mayhem",
        3140 => "Practice Tool",
        _ => return None,
    })
}

/// `Ban & pick` for the client's `BAN_PICK`; unknown steps keep the
/// client's name.
pub fn timer_step(step: &str) -> &str {
    match step {
        "PLANNING" => "Planning",
        "BAN_PICK" => "Ban & pick",
        "FINALIZATION" => "Finalizing",
        "GAME_STARTING" => "Game starting",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranked(tier: &str, division: &str, lp: i32, instead: Option<RankedQueue>) -> Rank {
        Rank::Ranked {
            tier: tier.into(),
            division: division.into(),
            lp,
            instead,
        }
    }

    #[test]
    fn describes_ranks() {
        assert_eq!(rank(&Rank::Unranked), "Unranked");
        assert_eq!(rank(&ranked("GOLD", "II", 45, None)), "Gold II 45 LP");
        assert_eq!(rank(&ranked("MASTER", "I", 120, None)), "Master 120 LP");
        let silver = |instead| rank(&ranked("SILVER", "I", 0, Some(instead)));
        assert_eq!(silver(RankedQueue::Flex), "Silver I 0 LP (flex)");
        assert_eq!(silver(RankedQueue::Solo), "Silver I 0 LP (solo)");
        assert_eq!(rank(&ranked("EMERALD", "", 3, None)), "Emerald 3 LP");
    }

    #[test]
    fn shortens_numbers() {
        assert_eq!(short_number(850), "850");
        assert_eq!(short_number(312_456), "312k");
        assert_eq!(short_number(1_234_567), "1.2M");
    }

    #[test]
    fn describes_a_player_in_a_game() {
        assert_eq!(score([5, 2, 13]), "5/2/13");
        assert_eq!(creep_score(150, false), "150");
        assert_eq!(creep_score(20, true), "20+");
        assert_eq!(creep_score(0, true), "0+");
    }

    #[test]
    fn describes_gold_to_the_nearest_hundred() {
        assert_eq!(gold(0), "0");
        assert_eq!(gold(999), "999");
        assert_eq!(gold(1_000), "1.0k");
        assert_eq!(gold(9_449), "9.4k");
        assert_eq!(gold(41_160), "41.2k");
        assert_eq!(item_value(9_400, false), "9.4k");
        assert_eq!(item_value(9_400, true), "9.4k+");
        assert_eq!(item_value(450, true), "450+");
        assert_eq!(gold_lead(3_100), "+3.1k");
        assert_eq!(gold_lead(-850), "-850");
        assert_eq!(gold_lead(-12_345), "-12.3k");
        assert_eq!(gold_lead(0), "0");
    }

    #[test]
    fn describes_games_on_a_champion() {
        let stats = ChampionStats {
            games: 1,
            wins: 1,
            kills: 6.0,
            deaths: 3.0,
            assists: 8.0,
            out_of: 15,
        };
        assert_eq!(champion_stats("Ahri", &stats), "Ahri 1W 0L 6.0/3.0/8.0");
        // A percentage only from five games up.
        for (games, wins, expected) in [
            (2, 0, "0W 2L"),
            (4, 3, "3W 1L"),
            (5, 0, "5 games 0%"),
            (9, 5, "9 games 56%"),
            (15, 15, "15 games 100%"),
        ] {
            let stats = ChampionStats {
                games,
                wins,
                ..stats
            };
            assert_eq!(record(&stats), expected);
        }
        assert_eq!(form(&[true, true, false]), "WWL");
        let m = Mastery {
            level: 7,
            points: 312_000,
        };
        assert_eq!(mastery("Ahri", &m), "Ahri M7 312k");
    }

    #[test]
    fn names_queues_and_steps() {
        assert_eq!(queue(440), Some("Ranked Flex"));
        assert_eq!(queue(123_456), None);
        assert_eq!(timer_step("BAN_PICK"), "Ban & pick");
        assert_eq!(timer_step("SOMETHING_NEW"), "SOMETHING_NEW");
    }

    #[test]
    fn unknown_phases_and_positions_keep_the_client_name() {
        assert_eq!(phase(&Phase::Other("Banana".into())), "Banana");
        assert_eq!(position(&Position::Other("fill".into())), "fill");
        assert_eq!(position(&Position::None), "?");
    }
}

//! Made-up data, so the views can be worked on without a real champ select,
//! an API key or League: what the Riot API says about players, and the icons
//! and item prices the client would give. Only a replay
//! (`--replay <file> --demo`) may use it: made-up ranks must never sit next
//! to real players' names.
//!
//! The player data is a pure function of the Riot ID (and the champion), and
//! icons and prices are pure functions of the picture, so a replay looks the
//! same every time. The player data is generated to cover every look a view
//! has to style: unranked players, flex-only ranks, apex tiers, champions
//! never played, few and many games on the shown champion, and lookups that
//! fail.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use oxward_riot::league::{LeagueEntry, RANKED_FLEX, RANKED_SOLO};
use oxward_riot::mastery::ChampionMastery;
use oxward_riot::players::{FORM_GAMES, GameResult, PlayerInfo, RECENT_GAMES, RiotId};
use oxward_ui::model::{Icon, Picture};

use crate::icons::{CHAMPION_ICON_SIZE, ITEM_ICON_SIZE, Shop};
use crate::state::State;

const TIERS: [&str; 10] = [
    "IRON",
    "BRONZE",
    "SILVER",
    "GOLD",
    "PLATINUM",
    "EMERALD",
    "DIAMOND",
    "MASTER",
    "GRANDMASTER",
    "CHALLENGER",
];
const DIVISIONS: [&str; 4] = ["IV", "III", "II", "I"];
/// Lowest mastery points at levels 1 to 10. A level spans up to twice its
/// lowest value, so the top reaches 1.5M and the bottom stays under 1k.
const LEVEL_POINTS: [u32; 10] = [
    600, 2_000, 6_000, 14_000, 30_000, 60_000, 120_000, 230_000, 420_000, 750_000,
];
/// Champions for games that aren't on the shown one.
const OTHER_CHAMPIONS: [i64; 8] = [1, 22, 51, 64, 86, 157, 222, 266];
/// The trinkets and Poro-Snax, which cost nothing.
const FREE_ITEMS: [i64; 4] = [2052, 3340, 3363, 3364];
/// The boots a game on Summoner's Rift can have. Not made up, because a bot
/// laner's item value looks different without them.
const BOOTS: [i64; 19] = [
    1001, 2422, 3005, 3006, 3008, 3009, 3010, 3013, 3020, 3047, 3111, 3158, 3168, 3170, 3171, 3172,
    3173, 3174, 3175,
];
/// How wide the light edge of a made-up icon is, in pixels.
const ICON_EDGE: u32 = 2;

// Each kind of data draws from its own random stream, so changing one
// doesn't reshuffle the others.
const FAILS: u64 = 1;
const RANKS: u64 = 2;
const MASTERY: u64 = 3;
const RECENT: u64 = 4;
const CHAMPION_ICON: u64 = 5;
const ITEM_ICON: u64 = 6;
const PRICE: u64 = 7;

/// Feeds a [`State`] made-up player data in stages, like the real lookups
/// that run behind it, and made-up icons and item prices.
#[derive(Default)]
pub struct Demo {
    /// How many times each player on screen, in champ select or a game, has
    /// been seen so far.
    seen: HashMap<RiotId, u32>,
    /// The pictures that have their icon.
    drawn: HashSet<Picture>,
    /// Every price so far, and the boots; the state takes them all at once.
    shop: Shop,
}

impl Demo {
    /// Call after every event. A player first seen now shows `loading...`;
    /// the next call gives rank and mastery, the one after that also their
    /// form, and the one after that an ally's older games. One player in six
    /// fails instead. Only the players the game shows by name are filled in. Icons
    /// and item prices for what is on screen are there at once.
    pub fn apply(&mut self, state: &mut State) {
        self.pictures(state);
        let players = state.wanted_champions();
        let allies = state.wanted().allies;
        // Someone who left the screen starts from the beginning again.
        self.seen
            .retain(|id, _| players.iter().any(|(player, _)| player == id));
        let mut shown: Vec<i64> = players.iter().map(|(_, champion)| *champion).collect();
        shown.retain(|&champion| champion > 0);
        shown.sort_unstable();
        shown.dedup();

        for (n, (id, champion)) in players.into_iter().enumerate() {
            let seen = self.seen.entry(id.clone()).or_insert(0);
            let stage = *seen;
            *seen += 1;
            match stage {
                0 => {}
                _ if fails(&id) => state.player_unavailable(id),
                _ => {
                    let games = match stage {
                        1 => None,
                        3.. if n < allies => Some(RECENT_GAMES),
                        _ => Some(FORM_GAMES),
                    };
                    let info = info(&id, &shown, champion, games);
                    state.player_info(id, info);
                }
            }
        }
    }

    /// Gives every picture on screen its icon, and every item its price.
    fn pictures(&mut self, state: &mut State) {
        let priced = self.shop.prices.len();
        for picture in state.wanted_icons() {
            if !self.drawn.insert(picture) {
                continue;
            }
            state.icon(picture, icon(picture));
            if let Picture::Item(id) = picture {
                self.shop.prices.insert(id, price(id));
            }
        }
        if self.shop.prices.len() > priced {
            self.shop.boots = HashSet::from(BOOTS);
            state.set_shop(self.shop.clone());
        }
    }
}

/// A made-up icon, the size of the real one: one colour, darker below the
/// diagonal, with a light edge. So a screenshot shows whether icons are sharp
/// and whether neighbours bleed into each other.
fn icon(picture: Picture) -> Icon {
    let (mut rng, size) = match picture {
        Picture::Champion(id) => (
            Rng::new(fnv1a(&id.to_le_bytes()), CHAMPION_ICON),
            CHAMPION_ICON_SIZE,
        ),
        Picture::Item(id) => (
            Rng::new(fnv1a(&id.to_le_bytes()), ITEM_ICON),
            ITEM_ICON_SIZE,
        ),
    };
    // Not too dark or too light, so the other two shades stand out from it.
    let base: [u8; 3] = std::array::from_fn(|_| 60 + rng.below(141) as u8);
    let darker = base.map(|c| c / 2);
    let lighter = base.map(|c| c + (255 - c) / 2);
    let far = size - ICON_EDGE;
    let rgba: Vec<u8> = (0..size)
        .flat_map(|y| (0..size).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let edge = x < ICON_EDGE || y < ICON_EDGE || x >= far || y >= far;
            let [r, g, b] = if edge {
                lighter
            } else if y > x {
                darker
            } else {
                base
            };
            [r, g, b, 255]
        })
        .collect();
    Icon {
        size,
        rgba: Arc::from(rgba),
    }
}

/// A made-up price: 300 to 3,300 in steps of 50, or 0 for what is free.
fn price(item: i64) -> u32 {
    if FREE_ITEMS.contains(&item) {
        return 0;
    }
    300 + 50 * Rng::new(fnv1a(&item.to_le_bytes()), PRICE).below(61)
}

/// What the lookup would return for `id`: mastery on every champion in
/// `shown`, and the last `games` games, if any, with some on `champion` (0
/// for none).
fn info(id: &RiotId, shown: &[i64], champion: i64, games: Option<u32>) -> PlayerInfo {
    PlayerInfo {
        ranks: Some(ranks(id)),
        masteries: shown
            .iter()
            .filter_map(|&shown| mastery(id, shown))
            .map(|m| (m.champion_id, m))
            .collect(),
        recent: games.map(|count| {
            let mut games = recent_games(id, champion);
            games.truncate(count as usize);
            games
        }),
    }
}

fn fails(id: &RiotId) -> bool {
    Rng::new(seed(id), FAILS).below(6) == 0
}

fn ranks(id: &RiotId) -> Vec<LeagueEntry> {
    let mut rng = Rng::new(seed(id), RANKS);
    match rng.below(20) {
        0..=2 => vec![],
        3..=5 => vec![entry(&mut rng, RANKED_FLEX)],
        6..=9 => vec![entry(&mut rng, RANKED_SOLO), entry(&mut rng, RANKED_FLEX)],
        _ => vec![entry(&mut rng, RANKED_SOLO)],
    }
}

fn entry(rng: &mut Rng, queue: &str) -> LeagueEntry {
    let tier = rng.pick(&TIERS);
    // Apex tiers have one division, `I`, and more points than a division.
    let (division, league_points) = if matches!(tier, "MASTER" | "GRANDMASTER" | "CHALLENGER") {
        ("I", rng.below(900))
    } else {
        (rng.pick(&DIVISIONS), rng.below(100))
    };
    let games = 20 + rng.below(280);
    let wins = games * (44 + rng.below(12)) / 100;
    LeagueEntry {
        queue_type: queue.to_owned(),
        tier: tier.to_owned(),
        rank: division.to_owned(),
        league_points: i32::try_from(league_points).unwrap_or(0),
        wins,
        losses: games - wins,
    }
}

/// `None` for a champion the player never played, one in eight.
fn mastery(id: &RiotId, champion: i64) -> Option<ChampionMastery> {
    let salt = MASTERY | (u64::try_from(champion).unwrap_or(0) << 8);
    let mut rng = Rng::new(seed(id), salt);
    if rng.below(8) == 0 {
        return None;
    }
    let level = rng.below(10);
    let lowest = LEVEL_POINTS[level as usize];
    Some(ChampionMastery {
        champion_id: champion,
        champion_level: i32::try_from(level + 1).unwrap_or(1),
        champion_points: i64::from(lowest + rng.below(lowest)),
    })
}

/// The last [`RECENT_GAMES`] games, newest first: one to nine on `champion`
/// (if there is one), the rest on others. Only the champions change with
/// `champion`; each game's result stays as it was, like a real history.
fn recent_games(id: &RiotId, champion: i64) -> Vec<GameResult> {
    let total = RECENT_GAMES;
    let mut picks = Rng::new(seed(id), RECENT);
    let on_champion = if champion > 0 { 1 + picks.below(9) } else { 0 };
    let first = picks.below(total);
    // A step without a factor in common with 15 visits every game once, so
    // nine games really are nine.
    let step = picks.pick(&[1, 2, 4, 7]);
    let on_shown: Vec<u32> = (0..on_champion)
        .map(|n| (first + n * step) % total)
        .collect();
    (0..total)
        .map(|game| {
            let mut rng = Rng::new(seed(id), RECENT | ((u64::from(game) + 1) << 8));
            let other = rng.below(OTHER_CHAMPIONS.len() as u32) as usize;
            let champion_id = if on_shown.contains(&game) {
                champion
            } else if OTHER_CHAMPIONS[other] == champion {
                // The next one along when it is the shown champion itself.
                OTHER_CHAMPIONS[(other + 1) % OTHER_CHAMPIONS.len()]
            } else {
                OTHER_CHAMPIONS[other]
            };
            GameResult {
                champion_id,
                win: rng.below(2) == 0,
                kills: rng.below(15),
                deaths: rng.below(12),
                assists: rng.below(20),
            }
        })
        .collect()
}

/// The same hash on every Rust version, unlike `DefaultHasher`. Riot IDs
/// ignore case, so this does too.
fn seed(id: &RiotId) -> u64 {
    fnv1a(id.to_string().to_lowercase().as_bytes())
}

/// FNV-1a, 64 bit.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// SplitMix64: a tiny generator, plenty for fake data.
struct Rng(u64);

impl Rng {
    /// A stream for one kind of data about the player with this seed.
    fn new(seed: u64, stream: u64) -> Self {
        Self(seed ^ stream.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number from 0 up to, not including, `n`.
    fn below(&mut self, n: u32) -> u32 {
        // The remainder is below `n`, so it fits.
        (self.next() % u64::from(n)) as u32
    }

    /// One of `items`, which must not be empty.
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u32) as usize]
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use oxward_lcu::champ_select::{ChampionSummary, Champions, Session};
    use oxward_lcu::{LcuEvent, gameflow, live};
    use oxward_ui::model::{Ally, Lookup, RiotStatus};
    use oxward_ui::text;
    use serde_json::json;

    use super::*;

    fn id(n: usize) -> RiotId {
        RiotId::new(format!("Player{n}"), "TAG1")
    }

    fn state_with(session: &str) -> State {
        let mut state = State::new(Champions::from_pairs([
            (103, "Ahri".to_owned()),
            (64, "Lee Sin".to_owned()),
            (157, "Yasuo".to_owned()),
        ]));
        state.connected();
        state.set_riot(RiotStatus::On("demo".into()));
        state.champ_select(serde_json::from_str::<Session>(session).unwrap());
        state
    }

    /// One visible ally, `Player<n>#TAG1`, hovering `champion`.
    fn session_of(n: usize, champion: i64) -> String {
        format!(
            r#"{{"localPlayerCellId": 0, "queueId": 420, "myTeam": [
                {{"cellId": 0, "gameName": "Player{n}", "tagLine": "TAG1",
                  "nameVisibilityType": "VISIBLE", "championPickIntent": {champion}}}]}}"#
        )
    }

    fn allies(state: &State) -> Vec<Ally> {
        state.snapshot().champ_select.unwrap().allies
    }

    /// The first `Player<n>` for which `wanted(n)` holds.
    fn find(wanted: impl Fn(usize) -> bool) -> usize {
        (0..500).find(|&n| wanted(n)).expect("such a player exists")
    }

    #[test]
    fn the_hash_is_fnv1a() {
        // Published test vectors: the data must not change between versions.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn the_same_id_gets_the_same_data() {
        for n in 0..20 {
            let a = info(&id(n), &[103, 64], 103, Some(RECENT_GAMES));
            assert_eq!(a, info(&id(n), &[103, 64], 103, Some(RECENT_GAMES)));
        }
        // Case doesn't matter, as in the game.
        let shouted = RiotId::new("PLAYER7", "tag1");
        assert_eq!(
            info(&id(7), &[103], 103, Some(RECENT_GAMES)),
            info(&shouted, &[103], 103, Some(RECENT_GAMES))
        );
        assert_eq!(fails(&id(7)), fails(&shouted));
    }

    #[test]
    fn different_ids_get_different_data() {
        let infos: Vec<PlayerInfo> = (0..10)
            .map(|n| info(&id(n), &[103], 103, Some(RECENT_GAMES)))
            .collect();
        assert!(infos.iter().any(|other| *other != infos[0]));
    }

    #[test]
    fn the_data_covers_every_look() {
        let players = 400;
        let infos: Vec<PlayerInfo> = (0..players)
            .map(|n| info(&id(n), &[103], 103, Some(RECENT_GAMES)))
            .collect();
        let entries_of = |p: &PlayerInfo| p.ranks.clone().unwrap();
        let has = |p: &PlayerInfo, queue: &str| entries_of(p).iter().any(|e| e.queue_type == queue);

        assert!(infos.iter().any(|p| entries_of(p).is_empty()), "unranked");
        assert!(
            infos
                .iter()
                .any(|p| has(p, RANKED_FLEX) && !has(p, RANKED_SOLO)),
            "flex only"
        );
        assert!(
            infos
                .iter()
                .any(|p| has(p, RANKED_FLEX) && has(p, RANKED_SOLO)),
            "both"
        );
        assert!(
            infos
                .iter()
                .any(|p| has(p, RANKED_SOLO) && !has(p, RANKED_FLEX))
        );
        let tiers: HashSet<String> = infos.iter().flat_map(entries_of).map(|e| e.tier).collect();
        assert_eq!(tiers.len(), TIERS.len(), "every tier shows up");
        assert!(
            infos
                .iter()
                .flat_map(entries_of)
                .all(|e| TIERS.contains(&e.tier.as_str())
                    && DIVISIONS.contains(&e.rank.as_str())
                    && e.league_points >= 0),
        );

        let masteries: Vec<&ChampionMastery> =
            infos.iter().filter_map(|p| p.mastery(103)).collect();
        assert!(masteries.len() < infos.len(), "some never played Ahri");
        assert!(masteries.iter().any(|m| m.champion_points < 1_000));
        assert!(masteries.iter().any(|m| m.champion_points >= 1_000_000));
        assert!(
            masteries
                .iter()
                .all(|m| (1..=10).contains(&m.champion_level)
                    && (1..=1_500_000).contains(&m.champion_points))
        );

        let failing = (0..players).filter(|&n| fails(&id(n))).count();
        assert!(
            (players / 10..players / 4).contains(&failing),
            "about one in six fails, not {failing} of {players}"
        );
    }

    #[test]
    fn recent_games_have_some_on_the_shown_champion() {
        let mut counts = HashSet::new();
        for n in 0..200 {
            let games = recent_games(&id(n), 103);
            assert_eq!(games.len(), 15);
            counts.insert(games.iter().filter(|g| g.champion_id == 103).count());
        }
        // Both too few for a win rate and enough for one.
        assert_eq!(counts, (1..=9).collect());
        // A new hover changes the champions, not how the games went.
        let results = |champion| {
            recent_games(&id(3), champion)
                .iter()
                .map(|g| (g.win, g.kills, g.deaths, g.assists))
                .collect::<Vec<_>>()
        };
        assert_eq!(results(103), results(64));
        assert_eq!(results(103), results(0));
        let wins = |n: usize| {
            let games = recent_games(&id(n), 103);
            games.iter().take(5).filter(|g| g.win).count()
        };
        assert!((0..100).any(|n| wins(n) == 0 || wins(n) == 5), "streaks");
        assert!((0..100).any(|n| (1..5).contains(&wins(n))), "mixed");
    }

    #[test]
    fn a_picture_always_gets_the_same_icon_and_price() {
        for id in [1, 103, 1001, 3006] {
            for picture in [Picture::Champion(id), Picture::Item(id)] {
                assert_eq!(icon(picture), icon(picture));
            }
            assert_eq!(price(id), price(id));
            // The two kinds share ids, but not looks.
            let champion = icon(Picture::Champion(id));
            let item = icon(Picture::Item(id));
            assert_ne!(champion.rgba[..4], item.rgba[..4]);
        }
    }

    #[test]
    fn an_icon_has_a_light_edge_and_a_darker_half() {
        let icon = icon(Picture::Item(1001));
        assert_eq!(icon.size, ITEM_ICON_SIZE);
        let side = icon.size as usize;
        assert_eq!(icon.rgba.len(), side * side * 4);
        let pixel = |x: usize, y: usize| &icon.rgba[(y * side + x) * 4..][..4];
        let (edge, above, below) = (pixel(0, 0), pixel(10, 5), pixel(5, 10));
        assert!((0..3).all(|c| edge[c] > above[c] && above[c] > below[c]));
        assert_eq!(pixel(1, 20), edge);
        assert_eq!(pixel(side - 2, 20), edge);
        assert_ne!(pixel(2, 20), edge);
        assert!(icon.rgba.chunks(4).all(|p| p[3] == 255));
    }

    #[test]
    fn made_up_prices_look_like_shop_prices() {
        let prices: HashSet<u32> = (4000..5000).map(price).collect();
        assert!(
            prices
                .iter()
                .all(|p| (300..=3300).contains(p) && p % 50 == 0)
        );
        assert!(prices.contains(&300) && prices.contains(&3300));
        assert!(FREE_ITEMS.iter().all(|&item| price(item) == 0));
    }

    #[test]
    fn allies_arrive_in_stages() {
        let n = find(|n| !fails(&id(n)));
        let mut state = state_with(&session_of(n, 103));
        let mut demo = Demo::default();

        demo.apply(&mut state);
        assert_eq!(allies(&state)[0].lookup, Lookup::Loading);

        demo.apply(&mut state);
        let Lookup::Done(stats) = &allies(&state)[0].lookup else {
            panic!("rank and mastery after the second event");
        };
        assert!(stats.rank.is_some());
        assert_eq!(stats.recent, None);
        assert_eq!(stats.on_champion, None);

        demo.apply(&mut state);
        let Lookup::Done(stats) = &allies(&state)[0].lookup else {
            panic!("done");
        };
        assert_eq!(stats.recent.as_ref().map(Vec::len), Some(5));

        // The older games add to the champion, not to the form.
        demo.apply(&mut state);
        let Lookup::Done(stats) = &allies(&state)[0].lookup else {
            panic!("done");
        };
        assert_eq!(stats.recent.as_ref().map(Vec::len), Some(5));
        let on_champion = stats.on_champion.expect("games on the shown champion");
        assert_eq!(on_champion.out_of, 15);
        // Once complete, it stays that way.
        let complete = allies(&state);
        demo.apply(&mut state);
        assert_eq!(allies(&state), complete);
    }

    /// Like the real lookups: 15 games for your team, 5 for the enemies.
    #[test]
    fn enemies_get_no_older_games() {
        let plays_ahri = |n: usize| {
            let info = info(&id(n), &[103], 103, Some(FORM_GAMES));
            !fails(&id(n)) && info.champion_stats(103).is_some()
        };
        let me = find(plays_ahri);
        let enemy = find(|n| n > me && plays_ahri(n));
        let row = |n: usize, team: &str| {
            let name = format!("Player{n}");
            json!({
                "riotId": format!("{name}#TAG1"), "riotIdGameName": name, "riotIdTagLine": "TAG1",
                "summonerName": format!("{name}#TAG1"), "team": team,
                "rawChampionName": "game_character_displayname_Ahri",
            })
        };
        let event = |uri: &str, data| LcuEvent {
            uri: uri.into(),
            event_type: "Update".into(),
            data,
        };

        let mut state = State::new(Champions::from_summaries([ChampionSummary {
            id: 103,
            name: "Ahri".into(),
            alias: "Ahri".into(),
        }]));
        state.connected();
        state.set_riot(RiotStatus::On("demo".into()));
        state.set_me(id(me));
        let flow = json!({"gameData": {"queue": {"id": 420, "gameMode": "CLASSIC"}}});
        state.handle(&event(gameflow::SESSION_PATH, flow));
        state.set_phase("InProgress");
        let rows = json!([row(enemy, "ORDER"), row(me, "CHAOS")]);
        state.handle(&event(live::PLAYER_LIST_PATH, rows));

        let mut demo = Demo::default();
        for _ in 0..5 {
            demo.apply(&mut state);
        }
        let sample = state.snapshot().game.unwrap().teams.map(|team| {
            let Lookup::Done(stats) = &team.players[0].lookup else {
                panic!("done");
            };
            assert_eq!(stats.recent.as_ref().map(Vec::len), Some(5));
            stats.on_champion.expect("games on Ahri").out_of
        });
        assert_eq!(sample, [15, 5]);
    }

    #[test]
    fn some_allies_end_up_with_no_data() {
        let n = find(|n| fails(&id(n)));
        let mut state = state_with(&session_of(n, 103));
        let mut demo = Demo::default();
        for _ in 0..4 {
            demo.apply(&mut state);
        }
        assert_eq!(allies(&state)[0].lookup, Lookup::Failed);
        assert_eq!(
            text::ally_line(&allies(&state)[0]).as_deref(),
            Some("no data")
        );
    }

    #[test]
    fn a_new_hover_gets_mastery_too() {
        let n = find(|n| !fails(&id(n)) && mastery(&id(n), 157).is_some());
        let mut state = state_with(&session_of(n, 0));
        let mut demo = Demo::default();
        for _ in 0..3 {
            demo.apply(&mut state);
        }
        let line = text::ally_line(&allies(&state)[0]).unwrap();
        assert!(!line.contains("Yasuo"), "{line}");

        state.champ_select(serde_json::from_str(&session_of(n, 157)).unwrap());
        demo.apply(&mut state);
        let line = text::ally_line(&allies(&state)[0]).unwrap();
        assert!(line.contains("Yasuo M"), "{line}");
    }

    #[test]
    fn a_new_champ_select_starts_over() {
        let n = find(|n| !fails(&id(n)));
        let mut state = state_with(&session_of(n, 103));
        let mut demo = Demo::default();
        for _ in 0..3 {
            demo.apply(&mut state);
        }
        assert!(matches!(allies(&state)[0].lookup, Lookup::Done(_)));

        // The session is deleted, a new one starts.
        state.disconnected();
        state.connected();
        demo.apply(&mut state);
        state.champ_select(serde_json::from_str(&session_of(n, 103)).unwrap());
        demo.apply(&mut state);
        assert_eq!(allies(&state)[0].lookup, Lookup::Loading);
    }

    #[test]
    fn hidden_players_never_get_data() {
        // Hidden players may come with a name; they still get nothing.
        let session = r#"{"localPlayerCellId": 0, "myTeam": [
            {"cellId": 0, "gameName": "Seen", "tagLine": "ONE", "nameVisibilityType": "VISIBLE", "championPickIntent": 103},
            {"cellId": 1, "gameName": "Sneaky", "tagLine": "TWO", "nameVisibilityType": "HIDDEN", "championPickIntent": 64},
            {"cellId": 2, "gameName": "", "tagLine": "", "nameVisibilityType": "HIDDEN", "championId": 157},
            {"cellId": 3, "gameName": "NoTag", "tagLine": "", "nameVisibilityType": "VISIBLE", "championPickIntent": 64}
        ]}"#;
        let mut state = state_with(session);
        let mut demo = Demo::default();
        for _ in 0..5 {
            demo.apply(&mut state);
            let allies = allies(&state);
            for hidden in &allies[1..=2] {
                assert_eq!(hidden.riot_id, None);
                assert_eq!(hidden.lookup, Lookup::Off);
            }
            // A name without a tag line can't be looked up either.
            assert_eq!(allies[3].lookup, Lookup::Off);
        }
        // The visible one did get data.
        assert!(!matches!(allies(&state)[0].lookup, Lookup::Off));
        // And nobody else was asked for.
        assert_eq!(state.wanted().players, [RiotId::new("Seen", "ONE")]);
        assert_eq!(demo.seen.len(), 1);
    }
}

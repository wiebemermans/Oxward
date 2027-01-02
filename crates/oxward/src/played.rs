//! One game you played, the way Oxward keeps it. It is one type whatever the
//! source, so that Riot's web API can take the client's place later.
//!
//! Nobody in it has a name. The others are their champion, and of those only
//! your lane opponent has numbers. The id of the game isn't in it either: with
//! that and an API key, anyone who gets hold of the file could look up all ten
//! players. When it started says just as well which game it is.

use std::fmt;

use oxward_lcu::end_of_game::StatsBlock;
use oxward_lcu::match_history::{
    BUILDING_KILL, CHAMPION_KILL, Event, Frame, Game, MONSTER_KILL, Participant, Stats, Timeline,
};
use oxward_lcu::ranked::LpChange;
use serde::{Deserialize, Serialize};

use crate::hash::fnv1a;
use crate::state::looks_back_at;

const JUNGLE: &str = "JUNGLE";
const LANES: [&str; 5] = ["TOP", JUNGLE, "MIDDLE", "BOTTOM", "UTILITY"];

/// Which account on this PC played a game: a code made from the account code of
/// Riot, so that the games of two accounts don't mix. It is no protection: who
/// knows the account code can make the same one.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Account(String);

impl Account {
    /// `None` without an account code.
    pub fn of(puuid: &str) -> Option<Self> {
        (!puuid.is_empty()).then(|| Self(format!("{:016x}", fnv1a(puuid.as_bytes()))))
    }
}

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Account(<hidden>)")
    }
}

/// Fields that are missing in the file take their default, and unknown ones are
/// ignored, so older and newer versions of Oxward can read each other's games.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Played {
    pub account: Account,
    /// In milliseconds since 1970. With the account this says which game it is.
    pub start: i64,
    /// How long it took.
    pub seconds: u32,
    /// Such as `16.24`.
    pub patch: String,
    pub queue: i64,
    pub map: i64,
    /// Such as `CLASSIC` or `ARAM`.
    pub mode: String,
    pub won: bool,
    /// Yours.
    pub champion: i64,
    /// Where you played: `TOP`, `JUNGLE`, `MIDDLE`, `BOTTOM` or `UTILITY`. Empty
    /// when Oxward doesn't know.
    pub role: String,
    /// The champions of your team, yours too.
    pub team: Vec<i64>,
    pub enemies: Vec<i64>,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    /// Minions and monsters.
    pub cs: u32,
    pub vision: u32,
    pub gold: u32,
    pub level: u32,
    /// `None` in a mode without runes.
    pub runes: Option<Runes>,
    /// Only after a ranked game that Oxward saw end.
    pub rank: Option<RankAfter>,
    /// The champion of your lane opponent, if Oxward knows who that was.
    pub opponent: Option<i64>,
    /// One for the start, one for every minute and one for the end. Empty when
    /// the client has no timeline of the game.
    pub minutes: Vec<Minute>,
    pub events: Vec<Happened>,
}

/// The runes you played. The client doesn't say which stat shards.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Runes {
    pub primary: i64,
    pub sub: i64,
    /// The keystone first.
    pub runes: Vec<i64>,
}

/// Your rank after the game.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RankAfter {
    /// Such as `RANKED_FLEX_SR`.
    pub queue: String,
    pub tier: String,
    pub division: String,
    pub lp: i64,
    /// What the game gave, or cost when it is negative.
    pub change: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Minute {
    /// In seconds since the start of the game.
    pub at: u32,
    /// How much more gold your team has had than the other one.
    pub lead: i64,
    pub you: Has,
    /// Your lane opponent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub them: Option<Has>,
}

/// What a player has had up to some moment. Five plain numbers in the file, in
/// this order; a later version can add more after them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<u32>", into = "Vec<u32>")]
pub struct Has {
    pub gold: u32,
    pub xp: u32,
    pub level: u32,
    pub minions: u32,
    pub monsters: u32,
}

impl From<Vec<u32>> for Has {
    fn from(numbers: Vec<u32>) -> Self {
        let number = |place: usize| numbers.get(place).copied().unwrap_or(0);
        Self {
            gold: number(0),
            xp: number(1),
            level: number(2),
            minions: number(3),
            monsters: number(4),
        }
    }
}

impl From<Has> for Vec<u32> {
    fn from(has: Has) -> Self {
        vec![has.gold, has.xp, has.level, has.minions, has.monsters]
    }
}

/// A kill, or an objective that was taken.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Happened {
    /// In seconds since the start of the game.
    pub at: u32,
    pub what: What,
    /// Whether it was your team.
    pub ours: bool,
    /// What you had to do with it, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub you: Option<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Kill,
    Tower,
    Inhibitor,
    Dragon,
    Elder,
    Baron,
    Herald,
    Grub,
    /// A big monster that this version doesn't know.
    #[serde(other)]
    Monster,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// You had the last hit.
    Did,
    Helped,
    Died,
    /// Something that this version doesn't know.
    #[serde(other)]
    Other,
}

/// Whether to keep this game: a mode that Oxward follows, that the players
/// didn't set up themselves, and played to the end. The one rule for both a game
/// that just ended and one from the client's list.
pub fn counts(game: &Game) -> bool {
    !game.is_custom() && !game.is_remake() && looks_back_at(&game.game_mode)
}

/// Your row: the one player of that team with that champion. `None` when there
/// are more, as in One for All, or none.
pub fn find_you(game: &Game, team: i64, champion: i64) -> Option<&Participant> {
    let players = game.participants.iter();
    only(players.filter(|p| p.team_id == team && p.champion_id == champion && champion > 0))
}

impl Played {
    /// `you` is your row in `game`. The client only has `lanes` and `lp` while
    /// its post-game screens are open.
    pub fn new(
        account: Account,
        game: &Game,
        timeline: Option<&Timeline>,
        you: &Participant,
        lanes: Option<&StatsBlock>,
        lp: Option<&LpChange>,
    ) -> Self {
        let (role, opponent) = lane(game, you, lanes);
        let champions = |mine: bool| {
            let players = game.participants.iter();
            let team = players.filter(|p| (p.team_id == you.team_id) == mine);
            team.map(|p| p.champion_id).collect()
        };
        let frames = timeline.map_or(&[][..], |timeline| &timeline.frames);
        let stats = &you.stats;
        Self {
            account,
            start: game.game_creation,
            seconds: count(game.game_duration),
            patch: patch(&game.game_version),
            queue: game.queue_id,
            map: game.map_id,
            mode: game.game_mode.clone(),
            won: stats.win,
            champion: you.champion_id,
            role,
            team: champions(true),
            enemies: champions(false),
            kills: count(stats.kills),
            deaths: count(stats.deaths),
            assists: count(stats.assists),
            cs: count(stats.total_minions_killed + stats.neutral_minions_killed),
            vision: count(stats.vision_score),
            gold: count(stats.gold_earned),
            level: count(stats.champ_level),
            runes: runes(stats),
            rank: lp.map(|lp| RankAfter {
                queue: lp.queue_type.clone(),
                tier: lp.tier.clone(),
                division: lp.division.clone(),
                lp: lp.league_points,
                change: lp.league_points_delta,
            }),
            opponent: opponent.map(|p| p.champion_id),
            minutes: frames
                .iter()
                .filter(|frame| !frame.players.is_empty())
                .map(|frame| minute(frame, game, you, opponent))
                .collect(),
            events: frames
                .iter()
                .flat_map(|frame| &frame.events)
                .filter_map(|event| happened(event, game, you))
                .collect(),
        }
    }
}

/// Where you played and against whom. The post-game screen knows everyone's
/// lane. Without it, the spells give away who the junglers were.
fn lane<'a>(
    game: &'a Game,
    you: &Participant,
    lanes: Option<&StatsBlock>,
) -> (String, Option<&'a Participant>) {
    let enemies = game
        .participants
        .iter()
        .filter(|p| p.team_id != you.team_id);
    let Some(lanes) = lanes else {
        if !you.has_smite() {
            return (String::new(), None);
        }
        return (JUNGLE.to_owned(), only(enemies.filter(|p| p.has_smite())));
    };
    let role = lanes
        .players()
        .find(|p| p.is_local_player)
        .map(|p| p.detected_team_position.as_str())
        .filter(|role| LANES.contains(role));
    let Some(role) = role else {
        return (String::new(), None);
    };
    let others = lanes.players().filter(|p| p.team_id != you.team_id);
    let opposite = only(others.filter(|p| p.detected_team_position == role));
    let opponent = opposite.and_then(|o| only(enemies.filter(|p| p.champion_id == o.champion_id)));
    (role.to_owned(), opponent)
}

fn minute(frame: &Frame, game: &Game, you: &Participant, them: Option<&Participant>) -> Minute {
    let mut lead = 0;
    for player in &frame.players {
        let mut players = game.participants.iter();
        match players.find(|p| p.participant_id == player.participant_id) {
            Some(p) if p.team_id == you.team_id => lead += player.total_gold,
            Some(_) => lead -= player.total_gold,
            None => {}
        }
    }
    let has = |who: &Participant| {
        let mut players = frame.players.iter();
        let player = players.find(|p| p.participant_id == who.participant_id)?;
        Some(Has {
            gold: count(player.total_gold),
            xp: count(player.xp),
            level: count(player.level),
            minions: count(player.minions_killed),
            monsters: count(player.jungle_minions_killed),
        })
    };
    Minute {
        at: seconds(frame.timestamp),
        lead,
        you: has(you).unwrap_or_default(),
        them: them.and_then(has),
    }
}

/// `None` for what isn't worth keeping, and for what neither team did.
fn happened(event: &Event, game: &Game, you: &Participant) -> Option<Happened> {
    let what = match event.kind.as_str() {
        CHAMPION_KILL => What::Kill,
        BUILDING_KILL if event.building_type == "INHIBITOR_BUILDING" => What::Inhibitor,
        BUILDING_KILL => What::Tower,
        MONSTER_KILL => match event.monster_type.as_str() {
            "DRAGON" if event.monster_sub_type == "ELDER_DRAGON" => What::Elder,
            "DRAGON" => What::Dragon,
            "BARON_NASHOR" => What::Baron,
            "RIFTHERALD" => What::Herald,
            "HORDE" => What::Grub,
            _ => What::Monster,
        },
        _ => return None,
    };
    let me = you.participant_id;
    let part = if event.killer_id == me {
        Some(Part::Did)
    } else if event.assisting_participant_ids.contains(&me) {
        Some(Part::Helped)
    } else {
        (event.victim_id == me).then_some(Part::Died)
    };
    Some(Happened {
        at: seconds(event.timestamp),
        what,
        ours: event.scored_by(game)? == you.team_id,
        you: part,
    })
}

fn runes(stats: &Stats) -> Option<Runes> {
    let runes = stats.runes();
    (stats.perk_primary_style > 0 && runes[0] > 0).then(|| Runes {
        primary: stats.perk_primary_style,
        sub: stats.perk_sub_style,
        runes: runes.to_vec(),
    })
}

/// `16.24` for `16.24.846.9498`.
fn patch(version: &str) -> String {
    let parts: Vec<&str> = version.split('.').take(2).collect();
    parts.join(".")
}

/// The one item there is; `None` when there are more.
fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn seconds(milliseconds: i64) -> u32 {
    count(milliseconds / 1_000)
}

/// None of these numbers is ever negative; if one is, it is no number to keep.
fn count(number: i64) -> u32 {
    u32::try_from(number).unwrap_or(0)
}

/// The client's replies about one finished game, for the tests. You are the
/// second player, a jungler on the blue team.
#[cfg(test)]
pub(crate) mod samples {
    use serde_json::Value;

    use super::*;

    pub const GAME: &str = include_str!("../../oxward-lcu/tests/fixtures/finished_game/game.json");
    pub const TIMELINE: &str =
        include_str!("../../oxward-lcu/tests/fixtures/finished_game/timeline.json");
    pub const LANES: &str =
        include_str!("../../oxward-lcu/tests/fixtures/finished_game/end_of_game.json");
    pub const LP: &str =
        include_str!("../../oxward-lcu/tests/fixtures/finished_game/lp_change.json");

    pub fn account() -> Account {
        Account::of("puuid-2").unwrap()
    }

    pub fn game() -> Game {
        serde_json::from_str(GAME).unwrap()
    }

    pub fn timeline() -> Timeline {
        serde_json::from_str(TIMELINE).unwrap()
    }

    pub fn lanes() -> StatsBlock {
        serde_json::from_str(LANES).unwrap()
    }

    pub fn lp() -> LpChange {
        serde_json::from_str(LP).unwrap()
    }

    /// The reply with other values at these places, such as `/queueId`.
    pub fn with(reply: &str, changes: &[(&str, Value)]) -> Value {
        let mut reply: Value = serde_json::from_str(reply).unwrap();
        for (place, value) in changes {
            *reply.pointer_mut(place).expect(place) = value.clone();
        }
        reply
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::samples::{account, game, lanes, lp, timeline, with};
    use super::*;

    fn read(reply: Value) -> Game {
        serde_json::from_value(reply).unwrap()
    }

    /// Everything known, as after a ranked game that Oxward saw end.
    fn played() -> Played {
        let game = game();
        let you = find_you(&game, 100, 57).unwrap();
        let (timeline, lanes, lp) = (timeline(), lanes(), lp());
        Played::new(
            account(),
            &game,
            Some(&timeline),
            you,
            Some(&lanes),
            Some(&lp),
        )
    }

    #[test]
    fn keeps_what_there_is_to_know_about_a_game() {
        let played = played();
        let minutes = &played.minutes;
        assert_eq!(
            minutes.iter().map(|m| m.at).collect::<Vec<_>>(),
            [0, 60, 120, 180, 195]
        );
        let leads: Vec<i64> = minutes.iter().map(|m| m.lead).collect();
        assert_eq!(leads, [-25, 75, 175, 275, 275]);
        let has = |gold, xp| Has {
            gold,
            xp,
            level: 3,
            minions: 0,
            monsters: 16,
        };
        assert_eq!(minutes[2].you, has(1_302, 700));
        assert_eq!(minutes[2].them, Some(has(1_267, 680)));

        let event = |at, what, ours, you| Happened {
            at,
            what,
            ours,
            you,
        };
        assert_eq!(
            played.events,
            [
                event(45, What::Kill, true, Some(Part::Did)),
                event(70, What::Dragon, false, None),
                event(95, What::Grub, true, Some(Part::Helped)),
                // Not who died to a tower: that was no kill of either team.
                event(130, What::Tower, true, None),
                event(140, What::Inhibitor, false, None),
            ]
        );

        let rest = Played {
            minutes: Vec::new(),
            events: Vec::new(),
            ..played
        };
        let expected = Played {
            account: account(),
            start: 1_700_000_000_000,
            seconds: 195,
            patch: "16.24".into(),
            queue: 440,
            map: 11,
            mode: "CLASSIC".into(),
            won: true,
            champion: 57,
            role: "JUNGLE".into(),
            team: vec![23, 57, 103, 51, 111],
            enemies: vec![8, 28, 711, 27, 114],
            kills: 1,
            deaths: 3,
            assists: 9,
            cs: 168,
            vision: 29,
            gold: 9_750,
            level: 14,
            runes: Some(Runes {
                primary: 8300,
                sub: 8100,
                runes: vec![8369, 8304, 8313, 8347, 8126, 8106],
            }),
            rank: Some(RankAfter {
                queue: "RANKED_FLEX_SR".into(),
                tier: "GOLD".into(),
                division: "II".into(),
                lp: 84,
                change: 21,
            }),
            opponent: Some(28),
            minutes: Vec::new(),
            events: Vec::new(),
        };
        assert_eq!(rest, expected);
    }

    #[test]
    fn a_lead_is_that_of_your_team() {
        let game = game();
        let timeline = timeline();
        let lead = |team, champion| {
            let you = find_you(&game, team, champion).unwrap();
            let played = Played::new(account(), &game, Some(&timeline), you, None, None);
            (played.won, played.minutes[2].lead, played.team[0])
        };
        assert_eq!(lead(100, 57), (true, 175, 23));
        assert_eq!(lead(200, 28), (false, -175, 8));
    }

    /// As for a game from the client's list.
    #[test]
    fn without_the_post_game_screen_only_junglers_have_an_opponent() {
        let of = |game: &Game, champion| {
            let you = find_you(game, 100, champion).unwrap();
            let played = Played::new(account(), game, Some(&timeline()), you, None, None);
            assert_eq!(played.rank, None);
            let numbers = played.minutes.iter().all(|m| m.them.is_some());
            (played.role, played.opponent, numbers)
        };
        assert_eq!(of(&game(), 57), ("JUNGLE".into(), Some(28), true));
        assert_eq!(of(&game(), 103), (String::new(), None, false));
        // Two enemies with Smite: no telling who was the jungler.
        let two = read(with(
            samples::GAME,
            &[("/participants/5/spell1Id", json!(11))],
        ));
        assert_eq!(of(&two, 57), ("JUNGLE".into(), None, false));
    }

    #[test]
    fn an_unclear_lane_has_no_opponent() {
        let game = game();
        let you = find_you(&game, 100, 57).unwrap();
        let with_lanes = |changes: &[(&str, Value)]| {
            let lanes = serde_json::from_value(with(samples::LANES, changes)).unwrap();
            let played = Played::new(account(), &game, None, you, Some(&lanes), None);
            (played.role, played.opponent)
        };
        let yours = "/teams/0/players/1/detectedTeamPosition";
        assert_eq!(with_lanes(&[]), ("JUNGLE".into(), Some(28)));
        assert_eq!(
            with_lanes(&[(yours, json!("TOP"))]),
            ("TOP".into(), Some(8))
        );
        // ARAM, and whatever a new mode may say.
        for none in ["", "NONE", "Invalid"] {
            assert_eq!(with_lanes(&[(yours, json!(none))]), (String::new(), None));
        }
        let two = ("/teams/1/players/0/detectedTeamPosition", json!("JUNGLE"));
        assert_eq!(with_lanes(&[two]), ("JUNGLE".into(), None));
    }

    #[test]
    fn finds_your_row_only_when_one_fits() {
        let game = game();
        let number = |team, champion| find_you(&game, team, champion).map(|p| p.participant_id);
        assert_eq!(number(100, 57), Some(2));
        assert_eq!(number(200, 28), Some(7));
        assert_eq!(number(200, 57), None);
        // The champion isn't known.
        assert_eq!(number(100, 0), None);
        // One for All: the whole team plays the same.
        let same = read(with(
            samples::GAME,
            &[("/participants/0/championId", json!(57))],
        ));
        assert!(find_you(&same, 100, 57).is_none());
    }

    #[test]
    fn keeps_only_games_that_count() {
        let count = |changes: &[(&str, Value)]| counts(&read(with(samples::GAME, changes)));
        assert!(count(&[]));
        for mode in ["ARAM", "KIWI", "SWIFTPLAY"] {
            assert!(count(&[("/gameMode", json!(mode))]), "{mode}");
        }
        for mode in ["CHERRY", "STRAWBERRY", "TFT", "PRACTICETOOL", "NEW", ""] {
            assert!(!count(&[("/gameMode", json!(mode))]), "{mode}");
        }
        let custom = ("/gameType", json!("CUSTOM_GAME"));
        assert!(!count(std::slice::from_ref(&custom)));
        // What the client calls a Clash game too.
        assert!(count(&[custom, ("/queueId", json!(720))]));
        assert!(!count(&[("/endOfGameResult", json!("Abort_Unexpected"))]));
        let remake = "/participants/1/stats/gameEndedInEarlySurrender";
        assert!(!count(&[(remake, json!(true))]));
    }

    #[test]
    fn a_game_without_a_timeline_or_runes_still_counts() {
        let game = read(with(
            samples::GAME,
            &[
                ("/participants/1/stats/perk0", json!(0)),
                ("/participants/1/stats/perkPrimaryStyle", json!(0)),
            ],
        ));
        let you = find_you(&game, 100, 57).unwrap();
        let played = Played::new(account(), &game, None, you, None, None);
        assert!(played.minutes.is_empty() && played.events.is_empty());
        assert_eq!((played.runes, played.kills), (None, 1));
    }

    #[test]
    fn comes_back_from_the_file_as_it_was() {
        let played = played();
        let line = serde_json::to_string(&played).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Played>(&line).unwrap(), played);
        assert!(line.contains(r#""you":[1302,700,3,0,16],"them":[1267,680,3,0,16]"#));
        assert!(line.contains(r#"{"at":45,"what":"kill","ours":true,"you":"did"}"#));
        assert!(line.contains(r#"{"at":70,"what":"dragon","ours":false}"#));
    }

    #[test]
    fn reads_games_of_other_versions() {
        let line = r#"{"start": 5, "from_a_newer_version": {}, "minutes": [
            {"at": 60, "you": [1, 2, 3, 4, 5, 6]}, {"at": 120, "lead": -3, "you": [7]}],
            "events": [{"at": 9, "what": "a new monster", "ours": true, "you": "saw it"}]}"#;
        let played: Played = serde_json::from_str(line).unwrap();
        assert_eq!((played.start, played.champion), (5, 0));
        assert_eq!(played.minutes[0].you.monsters, 5);
        assert_eq!(
            (played.minutes[1].lead, played.minutes[1].you.gold),
            (-3, 7)
        );
        assert_eq!(played.minutes[1].them, None);
        assert_eq!(played.events[0].what, What::Monster);
        assert_eq!(played.events[0].you, Some(Part::Other));
    }

    /// The replies name all ten players, and the id of the game leads to them.
    #[test]
    fn says_nothing_about_who_the_others_are() {
        let all = [
            samples::GAME,
            samples::TIMELINE,
            samples::LANES,
            samples::LP,
        ]
        .concat();
        let played = played();
        let kept = serde_json::to_string(&played).unwrap() + &format!("{played:?}");
        for secret in ["Player2", "TAG7", "puuid", "chat-", "7000000001", "1007"] {
            assert!(all.contains(secret), "{secret}");
            assert!(!kept.contains(secret), "{secret}");
        }
    }

    #[test]
    fn an_account_keeps_its_code() {
        // A new code would make every saved game that of somebody else.
        let code = |account: &Account| serde_json::to_string(account).unwrap();
        assert_eq!(code(&account()), r#""e01bbad7ac6f6b4b""#);
        assert_ne!(Account::of("puuid-1"), Account::of("puuid-2"));
        assert_eq!(Account::of(""), None);
        assert_eq!(format!("{:?}", account()), "Account(<hidden>)");
    }
}

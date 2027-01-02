//! Integration tests for finished games against a fake LCU. The replies in
//! `fixtures/finished_game` are made by hand in the client's shape, with
//! placeholder identities: the real ones name all ten players.

use oxward_lcu::end_of_game::{self, StatsBlock};
use oxward_lcu::match_history::{self, Event, Game, Timeline};
use oxward_lcu::ranked::{self, LpChange};
use oxward_lcu::{Credentials, Error, GameId, LcuClient};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const LIST: &str = "/lol-match-history/v1/products/lol/current-summoner/matches";
const GAME: &str = "/lol-match-history/v1/games/7000000001";
const TIMELINE: &str = "/lol-match-history/v1/game-timelines/7000000001";

const LIST_JSON: &str = include_str!("fixtures/finished_game/list.json");
const GAME_JSON: &str = include_str!("fixtures/finished_game/game.json");
const TIMELINE_JSON: &str = include_str!("fixtures/finished_game/timeline.json");
const END_OF_GAME_JSON: &str = include_str!("fixtures/finished_game/end_of_game.json");
const LP_CHANGE_JSON: &str = include_str!("fixtures/finished_game/lp_change.json");

fn id() -> GameId {
    GameId::new(7_000_000_001)
}

fn client_for(server: &MockServer) -> LcuClient {
    let port = server.address().port();
    let credentials = Credentials::parse(&format!("LeagueClient:1:{port}:pw:http")).unwrap();
    LcuClient::new(credentials).unwrap()
}

/// A fake client that answers these paths, and everything else with a 404.
async fn server_with(replies: &[(&str, &str)]) -> MockServer {
    let server = MockServer::start().await;
    for (at, body) in replies {
        Mock::given(method("GET"))
            .and(path(*at))
            .respond_with(ResponseTemplate::new(200).set_body_raw(*body, "application/json"))
            .mount(&server)
            .await;
    }
    server
}

fn game() -> Game {
    serde_json::from_str(GAME_JSON).unwrap()
}

fn timeline() -> Timeline {
    serde_json::from_str(TIMELINE_JSON).unwrap()
}

#[tokio::test]
async fn the_list_has_your_own_row_of_each_game() {
    let server = server_with(&[(LIST, LIST_JSON)]).await;
    let games = match_history::list(&client_for(&server)).await.unwrap();
    assert_eq!(games.len(), 2);
    assert_eq!(games[0].game_id, id());
    assert_eq!((games[0].queue_id, games[0].map_id), (440, 11));
    assert_eq!(games[1].game_mode, "KIWI");
    assert!(games[0].game_creation > games[1].game_creation);
    for game in &games {
        assert_eq!(game.participants.len(), 1);
        // Your number in the whole game.
        assert_eq!(game.participants[0].participant_id, 2);
    }
}

#[tokio::test]
async fn a_game_has_everyone_and_how_they_did() {
    let server = server_with(&[(GAME, GAME_JSON)]).await;
    let game = match_history::game(&client_for(&server), id())
        .await
        .unwrap();
    assert_eq!(game.game_creation, 1_700_000_000_000);
    assert_eq!(game.game_duration, 195);
    assert_eq!(game.game_version, "16.24.846.9498");
    assert!(!game.is_remake() && !game.is_custom());
    let champions: Vec<i64> = game.participants.iter().map(|p| p.champion_id).collect();
    assert_eq!(champions, [23, 57, 103, 51, 111, 8, 28, 711, 27, 114]);

    let you = &game.participants[1];
    assert_eq!((you.participant_id, you.team_id), (2, 100));
    let stats = &you.stats;
    assert!(stats.win);
    assert_eq!((stats.kills, stats.deaths, stats.assists), (1, 3, 9));
    assert_eq!(
        (stats.total_minions_killed, stats.neutral_minions_killed),
        (14, 154)
    );
    assert_eq!((stats.gold_earned, stats.vision_score), (9_750, 29));
    assert_eq!(
        (stats.perk_primary_style, stats.perk_sub_style),
        (8300, 8100)
    );
    assert_eq!(stats.runes(), [8369, 8304, 8313, 8347, 8126, 8106]);

    // On either key.
    let junglers = game.participants.iter().filter(|p| p.has_smite());
    let junglers: Vec<i64> = junglers.map(|p| p.champion_id).collect();
    assert_eq!(junglers, [57, 28]);
}

#[tokio::test]
async fn a_timeline_has_a_frame_per_minute_and_one_for_the_end() {
    let server = server_with(&[(TIMELINE, TIMELINE_JSON)]).await;
    let timeline = match_history::timeline(&client_for(&server), id())
        .await
        .unwrap();
    let times: Vec<i64> = timeline.frames.iter().map(|f| f.timestamp).collect();
    assert_eq!(times, [0, 60_015, 120_016, 180_028, 195_426]);
    let frame = &timeline.frames[2];
    assert_eq!(frame.players.len(), 10);
    let you = frame
        .players
        .iter()
        .find(|p| p.participant_id == 2)
        .unwrap();
    assert_eq!((you.total_gold, you.xp, you.level), (1_302, 700, 3));
    assert_eq!((you.minions_killed, you.jungle_minions_killed), (0, 16));
}

#[test]
fn an_event_says_which_team_it_was_good_for() {
    let game = game();
    let scored: Vec<(String, Option<i64>)> = timeline()
        .frames
        .iter()
        .flat_map(|frame| &frame.events)
        .map(|event| (event.kind.clone(), event.scored_by(&game)))
        .collect();
    let expected = [
        ("CHAMPION_KILL", Some(100)),
        ("ELITE_MONSTER_KILL", Some(200)),
        // Nobody had the last hit, but your jungler helped.
        ("ELITE_MONSTER_KILL", Some(100)),
        // Somebody died to a tower.
        ("CHAMPION_KILL", None),
        // Minions took the others' tower. The event names the team that lost it.
        ("BUILDING_KILL", Some(100)),
        ("BUILDING_KILL", Some(200)),
        ("SOMETHING_NEW", None),
    ];
    assert_eq!(scored, expected.map(|(kind, team)| (kind.to_owned(), team)));

    // Numbers that don't fit the game.
    let odd = |json: &str| -> Event { serde_json::from_str(json).unwrap() };
    for json in [
        r#"{"type": "BUILDING_KILL", "teamId": 0}"#,
        r#"{"type": "CHAMPION_KILL", "killerId": 11}"#,
        "{}",
    ] {
        assert_eq!(odd(json).scored_by(&game), None, "{json}");
    }
}

#[test]
fn tells_remakes_and_custom_games_apart() {
    let with = |from: &str, to: &str| -> Game {
        assert!(GAME_JSON.contains(from), "{from}");
        serde_json::from_str(&GAME_JSON.replace(from, to)).unwrap()
    };
    let early = with(
        r#""gameEndedInEarlySurrender": false"#,
        r#""gameEndedInEarlySurrender": true"#,
    );
    assert!(early.is_remake());
    let aborted = with("GameComplete", "Abort_TooFewPlayers");
    assert!(aborted.is_remake());
    // Giving up at 15 minutes is a loss like any other.
    assert!(GAME_JSON.contains(r#""gameEndedInSurrender": true"#));
    assert!(!game().is_remake());

    assert!(with("MATCHED_GAME", "CUSTOM_GAME").is_custom());
    assert!(with(r#""queueId": 440"#, r#""queueId": 0"#).is_custom());
    // ARAM Clash, as a real client has it.
    let clash = GAME_JSON.replace("MATCHED_GAME", "CUSTOM_GAME");
    let clash = clash.replace(r#""queueId": 440"#, r#""queueId": 720"#);
    assert!(!serde_json::from_str::<Game>(&clash).unwrap().is_custom());
}

#[tokio::test]
async fn the_post_game_screen_knows_the_lanes() {
    let server = server_with(&[(end_of_game::STATS_PATH, END_OF_GAME_JSON)]).await;
    let client = client_for(&server);
    let block = StatsBlock::fetch(&client).await.unwrap().unwrap();
    assert_eq!(block.game_id, id());
    let you: Vec<_> = block.players().filter(|p| p.is_local_player).collect();
    assert_eq!(you.len(), 1, "not `localPlayer` as well");
    assert_eq!((you[0].team_id, you[0].champion_id), (100, 57));
    let junglers = block
        .players()
        .filter(|p| p.detected_team_position == "JUNGLE");
    let junglers: Vec<i64> = junglers.map(|p| p.champion_id).collect();
    assert_eq!(junglers, [57, 28]);
}

#[tokio::test]
async fn knows_what_a_ranked_game_gave() {
    let server = server_with(&[(ranked::LP_CHANGE_PATH, LP_CHANGE_JSON)]).await;
    let change = LpChange::fetch(&client_for(&server)).await.unwrap();
    let expected = LpChange {
        game_id: id(),
        queue_type: "RANKED_FLEX_SR".to_owned(),
        tier: "GOLD".to_owned(),
        division: "II".to_owned(),
        league_points: 84,
        league_points_delta: 21,
    };
    assert_eq!(change, Some(expected));
}

#[tokio::test]
async fn outside_the_post_game_screens_there_is_nothing() {
    // A 404, and `null` as the events have it.
    for server in [
        server_with(&[]).await,
        server_with(&[
            (end_of_game::STATS_PATH, "null"),
            (ranked::LP_CHANGE_PATH, "null"),
        ])
        .await,
    ] {
        let client = client_for(&server);
        assert_eq!(StatsBlock::fetch(&client).await.unwrap(), None);
        assert_eq!(LpChange::fetch(&client).await.unwrap(), None);
    }
    // Something else is a problem, and not the same as nothing.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    assert!(StatsBlock::fetch(&client_for(&server)).await.is_err());
}

/// The replies hold ten names, ten account codes, and a password and a token
/// for the chat.
#[test]
fn says_nothing_about_who_the_players_are() {
    let replies = [
        LIST_JSON,
        GAME_JSON,
        TIMELINE_JSON,
        END_OF_GAME_JSON,
        LP_CHANGE_JSON,
    ];
    let secrets = ["Player2", "TAG2", "puuid", "chat-", "7000000001", "1002"];
    for secret in secrets {
        assert!(replies.iter().any(|r| r.contains(secret)), "{secret}");
    }
    let list: serde_json::Value = serde_json::from_str(LIST_JSON).unwrap();
    let list: Vec<Game> = serde_json::from_value(list["games"]["games"].clone()).unwrap();
    let block: StatsBlock = serde_json::from_str(END_OF_GAME_JSON).unwrap();
    let change: LpChange = serde_json::from_str(LP_CHANGE_JSON).unwrap();
    let all = format!(
        "{list:?} {:?} {:?} {block:?} {change:?}",
        game(),
        timeline()
    );
    for secret in secrets {
        assert!(!all.contains(secret), "{secret}");
    }
}

/// With the id of a game and an API key anyone can look up who played.
#[tokio::test]
async fn an_error_does_not_show_which_game_it_was() {
    let server = server_with(&[(GAME, "not json")]).await;
    let gone = LcuClient::new(Credentials::parse("LeagueClient:1:1:pw:http").unwrap()).unwrap();
    let client = client_for(&server);
    let errors = [
        match_history::timeline(&client, id()).await.unwrap_err(),
        match_history::game(&client, id()).await.unwrap_err(),
        match_history::game(&gone, id()).await.unwrap_err(),
    ];
    assert!(matches!(errors[0], Error::Status { .. }), "{}", errors[0]);
    assert!(matches!(errors[1], Error::Json { .. }), "{}", errors[1]);
    assert!(matches!(errors[2], Error::Http(_)), "{}", errors[2]);
    for error in &errors {
        let text = format!("{error} {error:?}");
        assert!(!text.contains("7000000001"), "{text}");
    }
    assert!(errors[0].to_string().contains("game-timelines"));
}

#[test]
fn ignores_what_is_missing() {
    let empty: Game = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, Game::default());
    assert!(!empty.is_remake());
    let timeline: Timeline = serde_json::from_str(r#"{"frames": [{}]}"#).unwrap();
    assert!(timeline.frames[0].players.is_empty());
    let block: StatsBlock = serde_json::from_str("{}").unwrap();
    assert_eq!(block.players().count(), 0);
}

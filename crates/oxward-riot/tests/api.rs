//! The typed endpoints against a fake Riot server. Nothing here calls the real
//! API, and the fixtures hold placeholder identities only.

use std::fs;
use std::path::Path;

use oxward_riot::account::Account;
use oxward_riot::league::{self, LeagueEntry, RANKED_FLEX, RANKED_SOLO};
use oxward_riot::mastery::ChampionMastery;
use oxward_riot::matches::{Info, Match, Metadata, Participant};
use oxward_riot::players::{PlayerLookup, RiotId};
use oxward_riot::{ApiKey, Error, Platform, Region, RiotClient, Target};
use serde_json::Value;
use wiremock::matchers::{header, method, path, path_regex, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ACCOUNT: &str = include_str!("fixtures/account.json");
const LEAGUE_ENTRIES: &str = include_str!("fixtures/league_entries.json");
const MASTERIES: &str = include_str!("fixtures/masteries.json");
const MATCH_IDS: &str = include_str!("fixtures/match_ids.json");
const MATCH: &str = include_str!("fixtures/match.json");

fn client(server: &MockServer) -> RiotClient {
    RiotClient::new(Target::Base(server.uri()), ApiKey::new("RGAPI-test")).unwrap()
}

fn json(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.to_owned(), "application/json")
}

fn entry(queue_type: &str, tier: &str) -> LeagueEntry {
    LeagueEntry {
        queue_type: queue_type.into(),
        tier: tier.into(),
        ..LeagueEntry::default()
    }
}

// ---- account-v1 ----

#[tokio::test]
async fn account_by_riot_id_parses_the_reply_and_uses_the_region_host() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/europe/riot/account/v1/accounts/by-riot-id/Player1/TAG1",
        ))
        .and(header("X-Riot-Token", "RGAPI-test"))
        .respond_with(json(ACCOUNT))
        .expect(1)
        .mount(&server)
        .await;

    let account = client(&server)
        .account_by_riot_id(Region::Europe, "Player1", "TAG1")
        .await
        .unwrap();
    assert_eq!(
        account,
        Account {
            puuid: "puuid-1".into(),
            game_name: "Player1".into(),
            tag_line: "TAG1".into(),
        }
    );
}

#[tokio::test]
async fn riot_ids_are_percent_encoded_in_the_path() {
    let server = MockServer::start().await;
    // "Žižek the Crab": a space and non-ASCII letters, as UTF-8 bytes.
    Mock::given(method("GET"))
        .and(path(
            "/americas/riot/account/v1/accounts/by-riot-id/%C5%BDi%C5%BEek%20the%20Crab/N%2FA",
        ))
        .respond_with(json(ACCOUNT))
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .account_by_riot_id(Region::Americas, "Žižek the Crab", "N/A")
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unknown_riot_id_is_not_found() {
    let server = MockServer::start().await;
    Mock::given(path(
        "/europe/riot/account/v1/accounts/by-riot-id/Nobody/TAG",
    ))
    .respond_with(ResponseTemplate::new(404))
    .expect(1)
    .mount(&server)
    .await;

    let e = client(&server)
        .account_by_riot_id(Region::Europe, "Nobody", "TAG")
        .await
        .unwrap_err();
    assert!(
        matches!(
            e,
            Error::NotFound {
                endpoint: "account-v1.by-riot-id"
            }
        ),
        "{e}"
    );
    // Errors name the endpoint, never the Riot ID.
    assert!(!format!("{e} {e:?}").contains("Nobody"));
}

// ---- league-v4 ----

#[tokio::test]
async fn league_entries_parse_the_reply_and_use_the_platform_host() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/euw1/lol/league/v4/entries/by-puuid/puuid-1"))
        .respond_with(json(LEAGUE_ENTRIES))
        .expect(1)
        .mount(&server)
        .await;

    let entries = client(&server)
        .league_entries(Platform::Euw1, "puuid-1")
        .await
        .unwrap();
    assert_eq!(entries.len(), 3);
    let solo = entries
        .iter()
        .find(|e| e.queue_type == RANKED_SOLO)
        .unwrap();
    assert_eq!(
        *solo,
        LeagueEntry {
            queue_type: "RANKED_SOLO_5x5".into(),
            tier: "PLATINUM".into(),
            rank: "IV".into(),
            league_points: 64,
            wins: 58,
            losses: 52,
        }
    );
    assert_eq!(league::for_queue(&entries, None), Some(solo));
}

#[tokio::test]
async fn an_unranked_player_gets_an_empty_list() {
    let server = MockServer::start().await;
    Mock::given(path("/na1/lol/league/v4/entries/by-puuid/puuid-2"))
        .respond_with(json("[]"))
        .expect(1)
        .mount(&server)
        .await;

    let entries = client(&server)
        .league_entries(Platform::Na1, "puuid-2")
        .await
        .unwrap();
    assert!(entries.is_empty());
    assert_eq!(league::for_queue(&entries, None), None);
}

#[test]
fn shows_the_rank_of_the_queue_or_else_the_other_one() {
    let solo = entry(RANKED_SOLO, "GOLD");
    let flex = entry(RANKED_FLEX, "SILVER");
    let cherry = entry("CHERRY", "");
    let (solo_queue, flex_queue, normal) = (Some(420), Some(440), Some(400));

    // Order in the reply doesn't matter.
    for both in [
        [cherry.clone(), flex.clone(), solo.clone()],
        [solo.clone(), flex.clone(), cherry.clone()],
    ] {
        for queue in [solo_queue, normal, None] {
            assert_eq!(league::for_queue(&both, queue), Some(&solo), "{queue:?}");
        }
        assert_eq!(league::for_queue(&both, flex_queue), Some(&flex));
    }

    let only_flex = [cherry.clone(), flex.clone()];
    let only_solo = [cherry.clone(), solo.clone()];
    for queue in [solo_queue, flex_queue, normal, None] {
        assert_eq!(league::for_queue(&only_flex, queue), Some(&flex));
        assert_eq!(league::for_queue(&only_solo, queue), Some(&solo));
        assert_eq!(
            league::for_queue(std::slice::from_ref(&cherry), queue),
            None
        );
        assert_eq!(league::for_queue(&[], queue), None);
    }
}

// ---- champion-mastery-v4 ----

#[tokio::test]
async fn champion_masteries_parse_the_reply_and_use_the_platform_host() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/kr/lol/champion-mastery/v4/champion-masteries/by-puuid/puuid-1",
        ))
        .respond_with(json(MASTERIES))
        .expect(1)
        .mount(&server)
        .await;

    let masteries = client(&server)
        .champion_masteries(Platform::Kr, "puuid-1")
        .await
        .unwrap();
    assert_eq!(
        masteries,
        [
            ChampionMastery {
                champion_id: 266,
                champion_level: 10,
                champion_points: 184230,
            },
            ChampionMastery {
                champion_id: 103,
                champion_level: 7,
                champion_points: 52110,
            },
            ChampionMastery {
                champion_id: 238,
                champion_level: 4,
                champion_points: 12840,
            },
        ]
    );
}

// ---- match-v5 ----

#[tokio::test]
async fn match_ids_send_start_count_and_queue() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/europe/lol/match/v5/matches/by-puuid/puuid-1/ids"))
        .and(query_param("start", "0"))
        .and(query_param("count", "5"))
        .and(query_param("queue", "420"))
        .respond_with(json(MATCH_IDS))
        .expect(1)
        .mount(&server)
        .await;

    let ids = client(&server)
        .match_ids(Region::Europe, "puuid-1", 5, Some(420))
        .await
        .unwrap();
    // Newest first, in the order Riot returned them.
    assert_eq!(
        ids,
        [
            "EUW1_1000000001",
            "EUW1_1000000002",
            "EUW1_1000000003",
            "EUW1_1000000004",
            "EUW1_1000000005",
        ]
    );
}

#[tokio::test]
async fn match_ids_send_no_queue_when_there_is_none() {
    let server = MockServer::start().await;
    Mock::given(path("/asia/lol/match/v5/matches/by-puuid/puuid-3/ids"))
        .and(query_param("start", "0"))
        .and(query_param("count", "20"))
        .and(query_param_is_missing("queue"))
        .respond_with(json("[]"))
        .expect(1)
        .mount(&server)
        .await;

    let ids = client(&server)
        .match_ids(Region::Asia, "puuid-3", 20, None)
        .await
        .unwrap();
    assert!(ids.is_empty());
}

#[tokio::test]
async fn match_by_id_parses_the_reply_and_ignores_unknown_fields() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/europe/lol/match/v5/matches/EUW1_1000000001"))
        .respond_with(json(MATCH))
        .expect(1)
        .mount(&server)
        .await;

    let game = client(&server)
        .match_by_id(Region::Europe, "EUW1_1000000001")
        .await
        .unwrap();
    assert_eq!(game.metadata.match_id, "EUW1_1000000001");
    assert_eq!(game.info.queue_id, 420);
    assert_eq!(game.info.game_duration, 1843);
    assert_eq!(game.info.game_end_timestamp, 1_700_001_900_000);
    assert_eq!(game.info.participants.len(), 10);

    // The fixture's first player won with 7/2/5 on Aatrox (266).
    assert_eq!(
        game.participant("puuid-1"),
        Some(&Participant {
            puuid: "puuid-1".into(),
            champion_id: 266,
            win: true,
            kills: 7,
            deaths: 2,
            assists: 5,
            game_ended_in_early_surrender: false,
        })
    );
    // The second team lost.
    assert!(!game.participant("puuid-10").unwrap().win);
}

#[test]
fn participant_finds_players_by_puuid() {
    let game = Match {
        metadata: Metadata {
            match_id: "EUW1_1000000001".into(),
        },
        info: Info {
            participants: vec![
                Participant {
                    puuid: "puuid-1".into(),
                    champion_id: 1,
                    ..Participant::default()
                },
                Participant {
                    puuid: "puuid-2".into(),
                    champion_id: 2,
                    game_ended_in_early_surrender: true,
                    ..Participant::default()
                },
            ],
            ..Info::default()
        },
    };
    assert_eq!(game.participant("puuid-2").unwrap().champion_id, 2);
    assert!(
        game.participant("puuid-2")
            .unwrap()
            .game_ended_in_early_surrender
    );
    assert!(game.participant("puuid-3").is_none());
    assert!(game.participant("").is_none());
    assert!(Match::default().participant("puuid-1").is_none());
}

// ---- models ----

#[test]
fn models_default_missing_fields_and_ignore_unknown_ones() {
    fn parse<T: serde::de::DeserializeOwned>(text: &str) -> T {
        serde_json::from_str(text).unwrap()
    }

    assert_eq!(parse::<Account>("{}"), Account::default());
    assert_eq!(parse::<LeagueEntry>("{}"), LeagueEntry::default());
    assert_eq!(parse::<ChampionMastery>("{}"), ChampionMastery::default());
    assert_eq!(parse::<Match>("{}"), Match::default());
    assert_eq!(parse::<Metadata>("{}"), Metadata::default());
    assert_eq!(parse::<Info>("{}"), Info::default());
    assert_eq!(parse::<Participant>("{}"), Participant::default());

    let account: Account = parse(r#"{"puuid": "puuid-1", "somethingNew": {"a": [1, 2]}}"#);
    assert_eq!(account.puuid, "puuid-1");
    assert_eq!(account.game_name, "");

    let game: Match = parse(r#"{"info": {"queueId": 450, "participants": [{"kills": 3}]}}"#);
    assert_eq!(game.info.queue_id, 450);
    assert_eq!(game.info.participants[0].kills, 3);
    assert_eq!(game.info.participants[0].puuid, "");
    assert_eq!(game.metadata.match_id, "");
}

// ---- PlayerLookup ----

/// A match that once failed to load leaves a gap in the cache. The games
/// behind it are still known, so they stay.
#[tokio::test]
async fn asking_for_fewer_games_again_returns_no_less_than_is_known() {
    let server = MockServer::start().await;
    Mock::given(path_regex("/accounts/by-riot-id/"))
        .respond_with(json(ACCOUNT))
        .mount(&server)
        .await;
    Mock::given(path_regex("/ids$"))
        .respond_with(json(MATCH_IDS))
        .mount(&server)
        .await;
    // The third match fails the first time (mounted first, so it wins).
    Mock::given(path("/europe/lol/match/v5/matches/EUW1_1000000003"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path_regex("/matches/EUW1_[0-9]+$"))
        .respond_with(json(MATCH))
        .mount(&server)
        .await;
    let mut lookup = PlayerLookup::new(client(&server), Platform::Euw1);
    let id = RiotId::new("Player1", "TAG1");

    let all = lookup.recent(&id, None, 15).await.unwrap();
    assert_eq!(all.len(), 4, "five games, one of which failed");
    let few = lookup.recent(&id, None, 1).await.unwrap();
    assert_eq!(few.len(), 4);
}

// ---- fixtures ----

/// Keys whose string values identify a person or a game.
const IDENTITY_KEYS: [&str; 8] = [
    "puuid",
    "gameName",
    "tagLine",
    "riotIdGameName",
    "riotIdTagline",
    "summonerName",
    "matchId",
    "summonerId",
];
const PLACEHOLDER_PREFIXES: [&str; 5] = ["puuid-", "Player", "TAG", "EUW1_100000", "id-"];

fn is_placeholder(text: &str) -> bool {
    text.is_empty() || PLACEHOLDER_PREFIXES.iter().any(|p| text.starts_with(p))
}

fn check_text(value: &Value, at: &str, bad: &mut Vec<String>) {
    match value.as_str() {
        Some(text) if is_placeholder(text) => {}
        _ => bad.push(format!("{at}: {value}")),
    }
}

fn check_identity(value: &Value, at: &str, bad: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_at = format!("{at}.{key}");
                if IDENTITY_KEYS.contains(&key.as_str()) {
                    check_text(child, &child_at, bad);
                }
                // metadata.participants: a plain list of PUUIDs.
                if key == "participants" {
                    check_text_list(child, &child_at, bad);
                }
                check_identity(child, &child_at, bad);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                check_identity(item, &format!("{at}[{i}]"), bad);
            }
        }
        _ => {}
    }
}

/// Checks every entry of `value` if it is a list of strings.
fn check_text_list(value: &Value, at: &str, bad: &mut Vec<String>) {
    if let Some(items) = value.as_array().filter(|a| a.iter().all(Value::is_string)) {
        for (i, item) in items.iter().enumerate() {
            check_text(item, &format!("{at}[{i}]"), bad);
        }
    }
}

fn json_files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            json_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "json") {
            found.push(path);
        }
    }
}

#[test]
fn fixtures_hold_placeholder_identities_only() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut files = Vec::new();
    json_files(&dir, &mut files);
    // The five fixtures of this file; an empty walk would prove nothing.
    assert!(files.len() >= 5, "found only {files:?}");

    let mut bad = Vec::new();
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let value: Value = serde_json::from_str(&fs::read_to_string(file).unwrap())
            .unwrap_or_else(|e| panic!("{name} is not JSON: {e}"));
        check_identity(&value, &name, &mut bad);
        // A file that is a plain list of strings holds match ids.
        check_text_list(&value, &name, &mut bad);
    }
    assert!(
        bad.is_empty(),
        "identity values that aren't placeholders:\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_identity_check_catches_real_looking_values() {
    let value: Value = serde_json::from_str(
        r#"{"metadata": {"matchId": "EUW1_7012345678", "participants": ["puuid-1", "Zm9vYmFy"]},
            "info": {"participants": [{"puuid": "puuid-2", "riotIdGameName": "RealName"}]}}"#,
    )
    .unwrap();
    let mut bad = Vec::new();
    check_identity(&value, "x", &mut bad);
    assert_eq!(bad.len(), 3, "{bad:?}");
}

//! Replays recorded client traffic (`tests/fixtures/*.jsonl`, written by
//! `cargo run -p oxward-lcu --example record`) through the public API.
//!
//! Every line of a recording is one WAMP event frame. The recordings are
//! committed to a public repository, so this also guards their privacy and
//! their size, and the privacy of the hand-made player list next to them.

use std::path::{Path, PathBuf};

use oxward_lcu::LcuEvent;
use oxward_lcu::champ_select::{SESSION_PATH, Session};
use oxward_lcu::live::{ACTIVE_PLAYER_NAME_PATH, PLAYER_LIST_PATH, Player};
use serde_json::{Map, Value};

const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";
/// A recording bigger than this is hard to review and bloats the repository.
const MAX_BYTES: u64 = 300 * 1024;
/// The recorder's stand-ins for numeric ids stay below this.
const MAX_FAKE_ID: u64 = 1_000_000;
/// Its stand-ins for game ids start here, far above the ids of other things.
const FIRST_FAKE_GAME_ID: u64 = 7_000_000_000;
/// The recorder's rule for keys that hold a secret (any case) and for game ids.
const SECRET_WORDS: [&str; 9] = [
    "password",
    "token",
    "jwt",
    "chatid",
    "secret",
    "auth",
    "spectatorkey",
    "encryptionkey",
    "serverip",
];
const GAME_ID_KEYS: [&str; 3] = ["gameId", "reconnectGameId", "platformGameId"];
/// A player list made by hand, in the shape the game sends it.
const PLAYER_LIST_FIXTURE: &str = "live_player_list.json";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Every `*.jsonl` file in the fixtures folder.
fn recordings() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .expect("tests/fixtures exists")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect();
    files.sort();
    files
}

fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// The non-empty lines of a recording, with their 1-based line numbers.
fn lines(path: &Path) -> Vec<(usize, String)> {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", name(path)))
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(i, line)| (i + 1, line.to_owned()))
        .collect()
}

/// Every event of a recording, in order.
fn events(path: &Path) -> Vec<(usize, LcuEvent)> {
    lines(path)
        .into_iter()
        .map(|(number, line)| {
            let event = LcuEvent::from_frame(&line).unwrap_or_else(|| {
                panic!("{}:{number} is not an event frame", name(path));
            });
            (number, event)
        })
        .collect()
}

#[test]
fn every_line_is_an_event_frame() {
    for path in recordings() {
        // `events` panics, naming the line, on anything that isn't one.
        let _ = events(&path);
    }
}

#[test]
fn champ_select_sessions_deserialize() {
    for path in recordings() {
        for (number, event) in events(&path) {
            if event.uri != SESSION_PATH || event.is_delete() {
                continue;
            }
            let _: Session = serde_json::from_value(event.data)
                .unwrap_or_else(|e| panic!("{}:{number}: bad session: {e}", name(&path)));
        }
    }
}

#[test]
fn game_phases_are_strings() {
    for path in recordings() {
        for (number, event) in events(&path) {
            if event.uri == GAMEFLOW_PHASE_PATH && !event.is_delete() {
                assert!(
                    event.data.is_string(),
                    "{}:{number}: the game phase is {}, not a string",
                    name(&path),
                    event.data
                );
            }
        }
    }
}

#[test]
fn recordings_are_small() {
    for path in recordings() {
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(
            size < MAX_BYTES,
            "{} is {} KB; recordings must stay under {} KB. Record a shorter \
             stretch, or cut some of the repeated champ select updates.",
            name(&path),
            size / 1024,
            MAX_BYTES / 1024
        );
    }
}

/// `prefix` followed by digits only.
fn is_stand_in(text: &str, prefix: &str) -> bool {
    text.strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn is_tag(tag: &str) -> bool {
    tag.is_empty() || is_stand_in(tag, "TAG")
}

/// A name, or a whole Riot ID, as the recorder leaves it. In streamer mode the
/// game puts champion names where names belong, and the recorder keeps those:
/// `champions` are the ones allowed here.
fn is_redacted_name(text: &str, champions: &[String]) -> bool {
    let (name, tag) = text.rsplit_once('#').unwrap_or((text, ""));
    let champion = champions.contains(&name.trim().to_lowercase());
    (name.is_empty() || is_stand_in(name, "Player") || champion) && is_tag(tag)
}

/// The champion's name and key of a player row, lowercase.
fn row_champions(row: &Map<String, Value>) -> Vec<String> {
    let name = row.get("championName").and_then(Value::as_str);
    let key = row
        .get("rawChampionName")
        .and_then(Value::as_str)
        .and_then(|raw| raw.strip_prefix("game_character_displayname_"));
    [name, key]
        .into_iter()
        .flatten()
        .map(|champion| champion.trim().to_lowercase())
        .filter(|champion| !champion.is_empty())
        .collect()
}

/// An id is a small number, maybe as a string, or the stand-in for a word.
fn is_fake_id(value: &Value) -> bool {
    let small = |id: Option<u64>| id.is_some_and(|id| id < MAX_FAKE_ID);
    match value {
        Value::Number(n) => small(n.as_u64()),
        Value::String(text) => {
            text.is_empty() || is_stand_in(text, "id-") || small(text.parse().ok())
        }
        Value::Array(items) => items.iter().all(is_fake_id),
        _ => true,
    }
}

fn is_secret_key(key: &str) -> bool {
    let key = key.to_lowercase();
    SECRET_WORDS.iter().any(|word| key.contains(word))
}

/// Nothing is left of a secret: empty, zero or the recorder's `redacted`.
fn is_scrubbed(value: &Value) -> bool {
    match value {
        Value::String(text) => text.is_empty() || text == "redacted",
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::Array(items) => items.iter().all(is_scrubbed),
        Value::Object(map) => map.values().all(is_scrubbed),
        _ => true,
    }
}

/// Zero or a stand-in, as a number or a string.
fn is_fake_game_id(value: &Value) -> bool {
    let fake = |id: Option<u64>| {
        id.is_some_and(|id| {
            id == 0 || (FIRST_FAKE_GAME_ID..FIRST_FAKE_GAME_ID + MAX_FAKE_ID).contains(&id)
        })
    };
    match value {
        Value::Number(n) => fake(n.as_u64()),
        Value::String(text) => text.is_empty() || fake(text.parse().ok()),
        Value::Array(items) => items.iter().all(is_fake_game_id),
        _ => true,
    }
}

/// The usual spelling: 8-4-4-4-12 hexadecimal digits.
fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Finds identity fields that were not replaced by the recorder, and UUIDs
/// anywhere: one can name a session or a player. Reports the field's path,
/// never its value.
fn privacy_problems(value: &Value, path: &mut Vec<String>, found: &mut Vec<String>) {
    match value {
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                path.push(i.to_string());
                privacy_problems(item, path, found);
                path.pop();
            }
        }
        Value::Object(map) => {
            let mut champions = row_champions(map);
            // The game names a bot after its champion.
            if map.get("isBot") == Some(&Value::Bool(true)) {
                let bots: Vec<String> = champions.iter().map(|c| format!("{c} bot")).collect();
                champions.extend(bots);
            }
            let has_identity = map.contains_key("puuid") || map.contains_key("summonerId");
            for (key, child) in map {
                path.push(key.clone());
                // Empty (a hidden player) is fine, anything else must be a
                // stand-in.
                let text = child.as_str().filter(|text| !text.is_empty());
                let leaked = match key.as_str() {
                    // Items, runes and spells have a `displayName` too.
                    "displayName" if map.contains_key("rawDisplayName") => false,
                    "gameName"
                    | "summonerName"
                    | "riotIdGameName"
                    | "riotId"
                    | "internalName"
                    | "playerAlias"
                    | "summonerInternalName"
                    | "displayName" => text.is_some_and(|text| !is_redacted_name(text, &champions)),
                    "tagLine" | "riotIdTagLine" | "riotIdTagline" => {
                        text.is_some_and(|text| !is_tag(text))
                    }
                    "puuid" | "obfuscatedPuuid" => {
                        text.is_some_and(|text| !is_stand_in(text, "puuid-"))
                    }
                    // Champions and queues have a `name` too.
                    "name" if has_identity => {
                        text.is_some_and(|text| !is_redacted_name(text, &champions))
                    }
                    "summonerId"
                    | "obfuscatedSummonerId"
                    | "accountId"
                    | "playerId"
                    | "profileIconId"
                    | "dodgeIds" => !is_fake_id(child),
                    key if GAME_ID_KEYS.contains(&key) => !is_fake_game_id(child),
                    key if is_secret_key(key) => !is_scrubbed(child),
                    _ => false,
                };
                if leaked {
                    found.push(path.join("."));
                }
                privacy_problems(child, path, found);
                path.pop();
            }
        }
        Value::String(text) if is_uuid(text) => found.push(path.join(".")),
        _ => {}
    }
}

/// The problems of a whole recording, each with its line number.
///
/// The active player's name is a bare string, so it is checked here, against
/// the champions of every player list in the recording.
fn recording_problems(frames: &[(usize, Value)]) -> Vec<(usize, String)> {
    let champions: Vec<String> = frames
        .iter()
        .filter(|(_, frame)| frame[2]["uri"] == PLAYER_LIST_PATH)
        .filter_map(|(_, frame)| frame[2]["data"].as_array())
        .flatten()
        .filter_map(Value::as_object)
        .flat_map(row_champions)
        .collect();
    let mut problems = Vec::new();
    for (number, frame) in frames {
        let mut found = Vec::new();
        privacy_problems(frame, &mut Vec::new(), &mut found);
        if frame[2]["uri"] == ACTIVE_PLAYER_NAME_PATH {
            let fine = match &frame[2]["data"] {
                Value::Null => true,
                Value::String(name) => name.is_empty() || is_redacted_name(name, &champions),
                _ => false,
            };
            if !fine {
                found.push("2.data".to_owned());
            }
        }
        problems.extend(found.into_iter().map(|path| (*number, path)));
    }
    problems
}

#[test]
fn recordings_hold_no_real_identities() {
    for path in recordings() {
        let frames: Vec<(usize, Value)> = lines(&path)
            .into_iter()
            .map(|(number, line)| {
                let frame = serde_json::from_str(&line)
                    .unwrap_or_else(|e| panic!("{}:{number} is not JSON: {e}", name(&path)));
                (number, frame)
            })
            .collect();
        let problems = recording_problems(&frames);
        assert!(
            problems.is_empty(),
            "{}: not redacted (line, field): {problems:?}. Do NOT commit this file; record it \
             again with the recorder.",
            name(&path),
        );
    }
}

#[test]
fn the_player_list_fixture_holds_no_real_identities() {
    let text = std::fs::read_to_string(fixtures_dir().join(PLAYER_LIST_FIXTURE)).unwrap();
    let data: Value = serde_json::from_str(&text).unwrap();
    // As the frame it would be in a recording.
    let frame = serde_json::json!([8, "", {"uri": PLAYER_LIST_PATH, "data": data}]);
    let problems = recording_problems(&[(1, frame)]);
    assert!(
        problems.is_empty(),
        "{PLAYER_LIST_FIXTURE}: not placeholders: {problems:?}"
    );
}

/// The recordings themselves are checked above; this checks the checker, so
/// a change to it can't make the guard pass everything.
#[test]
fn the_privacy_guard_catches_real_looking_values() {
    let check = |json: &str| {
        let mut found = Vec::new();
        privacy_problems(
            &serde_json::from_str(json).unwrap(),
            &mut Vec::new(),
            &mut found,
        );
        found
    };
    assert!(check(r#"{"gameName":"Player3","puuid":"puuid-1","summonerName":""}"#).is_empty());
    assert!(check(r#"[{"a":[{"gameName":"","puuid":null}]}]"#).is_empty());
    assert_eq!(
        check(r#"{"myTeam":[{"gameName":"Alice"}]}"#),
        ["myTeam.0.gameName"]
    );
    assert_eq!(check(r#"{"summonerName":"Bob"}"#), ["summonerName"]);
    assert_eq!(check(r#"{"x":{"puuid":"3f2a-91bc"}}"#), ["x.puuid"]);
    assert_eq!(check(r#"{"obfuscatedPuuid":"abc"}"#), ["obfuscatedPuuid"]);

    for key in [
        "gameName",
        "summonerName",
        "riotIdGameName",
        "riotId",
        "internalName",
        "summonerInternalName",
        "displayName",
        "playerAlias",
    ] {
        for good in ["", "Player1", "Player12#TAG3", "Player1#", "#TAG1"] {
            let json = format!(r#"{{"{key}":"{good}"}}"#);
            assert!(check(&json).is_empty(), "{json}");
        }
        for bad in ["Alice", "PlayerOne", "Player", "Player1#EUW", "Alice#TAG1"] {
            let json = format!(r#"{{"{key}":"{bad}"}}"#);
            assert_eq!(check(&json), [key], "{json}");
        }
    }
    for key in ["tagLine", "riotIdTagLine", "riotIdTagline"] {
        assert!(check(&format!(r#"{{"{key}":"TAG2"}}"#)).is_empty());
        assert_eq!(check(&format!(r#"{{"{key}":"EUW"}}"#)), [key]);
    }
    assert!(check(r#"{"puuid":"puuid-12"}"#).is_empty());
    assert_eq!(check(r#"{"puuid":"puuid-abc"}"#), ["puuid"]);
    for key in ["summonerId", "accountId", "playerId", "dodgeIds"] {
        assert!(check(&format!(r#"{{"{key}":1001}}"#)).is_empty());
        assert!(check(&format!(r#"{{"{key}":"1001"}}"#)).is_empty());
        assert_eq!(check(&format!(r#"{{"{key}":2345678901}}"#)), [key]);
        assert_eq!(check(&format!(r#"{{"{key}":"2345678901"}}"#)), [key]);
    }
    assert_eq!(check(r#"{"dodgeIds":[1001,2345678901]}"#), ["dodgeIds"]);
    for key in ["obfuscatedSummonerId", "profileIconId"] {
        assert!(check(&format!(r#"{{"{key}":0}}"#)).is_empty());
        assert!(check(&format!(r#"{{"{key}":1001}}"#)).is_empty());
        assert_eq!(check(&format!(r#"{{"{key}":2345678901}}"#)), [key]);
    }

    // A `name` is a player's only next to their ids.
    assert!(check(r#"{"name":"ARAM: Mayhem"}"#).is_empty());
    assert!(check(r#"{"name":"Player1","puuid":"puuid-1"}"#).is_empty());
    for id in [r#""puuid":"puuid-1""#, r#""summonerId":1001"#] {
        assert_eq!(check(&format!(r#"{{"name":"Alice",{id}}}"#)), ["name"]);
    }

    for key in ["gameId", "reconnectGameId", "platformGameId"] {
        for good in ["0", "\"\"", "7000000001", "\"7000000002\""] {
            let json = format!(r#"{{"{key}":{good}}}"#);
            assert!(check(&json).is_empty(), "{json}");
        }
        for bad in ["6912345678", "\"EUW1_6912345678\"", "[6912345678]"] {
            let json = format!(r#"{{"{key}":{bad}}}"#);
            assert_eq!(check(&json), [key], "{json}");
        }
    }

    // Anything under a secret's key is emptied, whatever its shape.
    for key in [
        "password",
        "idToken",
        "jwt",
        "multiUserChatId",
        "clientSecret",
        "authKey",
        "spectatorKey",
        "encryptionKey",
        "observerServerIp",
    ] {
        for good in [
            "\"\"",
            "\"redacted\"",
            "0",
            "null",
            "false",
            r#"{"a":["redacted",0]}"#,
        ] {
            let json = format!(r#"{{"{key}":{good}}}"#);
            assert!(check(&json).is_empty(), "{json}");
        }
        for bad in ["\"10.0.0.1\"", "42", r#"{"a":["x"]}"#] {
            let json = format!(r#"{{"{key}":{bad}}}"#);
            assert_eq!(check(&json), [key], "{json}");
        }
    }

    assert!(check(r#"{"id":"uuid-1"}"#).is_empty());
    assert_eq!(
        check(r#"{"ids":["0a1b2c3d-1111-4222-8333-444455556666"]}"#),
        ["ids.0"]
    );

    // An item's name is not a player's.
    assert!(check(r#"{"displayName":"Boots","rawDisplayName":"Item_1001_Name"}"#).is_empty());
    // Streamer mode: the champion of the same row may stand in for the name.
    let row = r#""championName":"Wukong",
        "rawChampionName":"game_character_displayname_MonkeyKing""#;
    for good in ["Wukong", " wukong#TAG1", "MonkeyKing#TAG1"] {
        assert!(check(&format!(r#"{{{row},"riotId":"{good}"}}"#)).is_empty());
    }
    for bad in ["Ahri", "Wukong#EUW"] {
        let json = format!(r#"{{{row},"riotId":"{bad}"}}"#);
        assert_eq!(check(&json), ["riotId"], "{json}");
    }
    // A bot is named after its champion.
    assert!(check(&format!(r#"{{{row},"isBot":true,"riotId":"Wukong Bot"}}"#)).is_empty());
    for bad in [
        r#""isBot":false,"riotId":"Wukong Bot""#,
        r#""isBot":true,"riotId":"Ahri Bot""#,
    ] {
        let json = format!("{{{row},{bad}}}");
        assert_eq!(check(&json), ["riotId"], "{json}");
    }
    let other_row = format!(r#"[{{{row}}},{{"championName":"Ahri","riotId":"Wukong"}}]"#);
    assert_eq!(check(&other_row), ["1.riotId"]);
}

#[test]
fn the_privacy_guard_checks_the_active_player_name() {
    let frame = |uri: &str, data: Value| serde_json::json!([8, "x", {"uri": uri, "data": data}]);
    let list = serde_json::json!([{"championName": "Ahri"}]);
    let check = |name: Value| {
        recording_problems(&[
            (1, frame(PLAYER_LIST_PATH, list.clone())),
            (2, frame(ACTIVE_PLAYER_NAME_PATH, name)),
        ])
    };
    for good in ["", "Player1", "Player1#TAG1", "Ahri", "ahri#TAG2"] {
        assert!(check(good.into()).is_empty(), "{good}");
    }
    for bad in ["Alice", "Alice#TAG1", "Garen", "Player1#EUW"] {
        assert_eq!(check(bad.into()), [(2, "2.data".to_owned())], "{bad}");
    }
    assert_eq!(check(serde_json::json!({"a": "Alice"})).len(), 1);
}

#[test]
fn recorded_player_lists_deserialize() {
    for path in recordings() {
        for (number, event) in events(&path) {
            if event.uri != PLAYER_LIST_PATH || event.is_delete() {
                continue;
            }
            let _: Vec<Player> = serde_json::from_value(event.data)
                .unwrap_or_else(|e| panic!("{}:{number}: bad player list: {e}", name(&path)));
        }
    }
}

/// The gate for names against real replies: a champion's name in
/// `summonerName` means the game hides the player, although their Riot ID is
/// still in the row. A full Riot ID there means it shows them.
#[test]
fn recorded_players_are_visible_only_when_the_game_shows_them() {
    for path in recordings() {
        for (number, event) in events(&path) {
            if event.uri != PLAYER_LIST_PATH || event.is_delete() {
                continue;
            }
            for row in event.data.as_array().into_iter().flatten() {
                let player: Player = serde_json::from_value(row.clone()).unwrap();
                let shown = row["summonerName"].as_str().unwrap_or_default();
                let champions = row_champions(row.as_object().unwrap());
                let at = format!("{}:{number}: {}", name(&path), player.champion_name);
                if champions.contains(&shown.trim().to_lowercase()) {
                    assert!(!player.name_visible(), "{at} is hidden");
                    assert!(!player.lookup_allowed(), "{at} is hidden");
                    assert_eq!(player.riot_id(), None, "{at} is hidden");
                } else if !player.is_bot && shown.contains('#') {
                    assert_eq!(player.riot_id().as_deref(), Some(shown), "{at} is shown");
                }
            }
        }
    }
}

/// The player lists of a recording, in order. At least one, with ten players
/// each, so a test on them can't pass on nothing.
fn player_lists(file: &str) -> Vec<Vec<Player>> {
    let lists: Vec<Vec<Player>> = events(&fixtures_dir().join(file))
        .into_iter()
        .filter(|(_, event)| event.uri == PLAYER_LIST_PATH)
        .map(|(_, event)| serde_json::from_value(event.data).unwrap())
        .collect();
    assert!(!lists.is_empty(), "{file} has no player list");
    assert!(lists.iter().all(|list| list.len() == 10), "{file}");
    lists
}

/// A normal draft: the game shows everyone's name.
#[test]
fn a_normal_game_shows_every_player() {
    for player in player_lists("normal.jsonl").iter().flatten() {
        let id = player.riot_id().expect("shown by the game");
        assert!(id.starts_with("Player"), "{id}");
        assert!(player.lookup_allowed());
    }
}

/// An ARAM Mayhem game with "Hide other players' names" on: no name may get
/// out, although the replies hold real Riot IDs. One enemy has none at all.
#[test]
fn a_game_with_hidden_names_shows_no_player() {
    for player in player_lists("hidden_names.jsonl").iter().flatten() {
        assert!(!player.name_visible(), "{player:?}");
        assert!(!player.lookup_allowed(), "{player:?}");
        assert_eq!(player.riot_id(), None);
    }
}

/// An ARAM Mayhem game recorded from queue to post-game: the whole gameflow,
/// one champ select from `Create` to `Delete`, five against five, no
/// positions (ARAM has none).
#[test]
fn aram_mayhem_covers_a_whole_game() {
    let path = fixtures_dir().join("aram_mayhem.jsonl");
    let events: Vec<LcuEvent> = events(&path).into_iter().map(|(_, e)| e).collect();

    let phases: Vec<&str> = events
        .iter()
        .filter(|e| e.uri == GAMEFLOW_PHASE_PATH)
        .filter_map(|e| e.data.as_str())
        .collect();
    assert_eq!(
        phases,
        [
            "Lobby",
            "Matchmaking",
            "ReadyCheck",
            "ChampSelect",
            "GameStart",
            "InProgress",
            "WaitingForStats",
            "PreEndOfGame",
            "EndOfGame",
            "Lobby",
        ]
    );

    let champ_select: Vec<&LcuEvent> = events.iter().filter(|e| e.uri == SESSION_PATH).collect();
    assert_eq!(champ_select.first().unwrap().event_type, "Create");
    assert!(champ_select.last().unwrap().is_delete());

    for event in champ_select.iter().filter(|e| !e.is_delete()) {
        let session: Session = serde_json::from_value(event.data.clone()).unwrap();
        assert_eq!((session.my_team.len(), session.their_team.len()), (5, 5));
        assert!(
            session
                .my_team
                .iter()
                .all(|p| p.assigned_position.is_empty())
        );
        // The local player is always one of the team, and shown by name.
        let me = session
            .my_team
            .iter()
            .find(|p| p.cell_id == session.local_player_cell_id)
            .expect("local player is on my team");
        assert!(me.riot_id().is_some_and(|id| id.starts_with("Player")));
    }
}

/// A Practice Tool game, left from inside the game: the client reports
/// `TerminatedInError` (twice) on the way back to the lobby.
#[test]
fn practice_tool_ends_in_terminated_in_error() {
    let path = fixtures_dir().join("practice_tool.jsonl");
    let events: Vec<LcuEvent> = events(&path).into_iter().map(|(_, e)| e).collect();

    let phases: Vec<&str> = events
        .iter()
        .filter(|e| e.uri == GAMEFLOW_PHASE_PATH)
        .filter_map(|e| e.data.as_str())
        .collect();
    assert_eq!(
        phases,
        [
            "Lobby",
            "Matchmaking",
            "ReadyCheck",
            "ChampSelect",
            "GameStart",
            "InProgress",
            "WaitingForStats",
            "TerminatedInError",
            "None",
            "TerminatedInError",
            "None",
            "Lobby",
        ]
    );

    let champ_select: Vec<&LcuEvent> = events.iter().filter(|e| e.uri == SESSION_PATH).collect();
    assert_eq!(champ_select.first().unwrap().event_type, "Create");
    assert!(champ_select.last().unwrap().is_delete());
    for event in champ_select.iter().filter(|e| !e.is_delete()) {
        let session: Session = serde_json::from_value(event.data.clone()).unwrap();
        assert_eq!(session.my_team.len(), 1, "practice tool is played alone");
    }
}

/// A champ select left by the local player (a Practice Tool dodge): the
/// gameflow session reports `PartyDodged` with the dodger's (redacted) id,
/// the phase goes straight back to `Lobby` and the session is deleted.
#[test]
fn dodge_returns_to_the_lobby() {
    let path = fixtures_dir().join("dodge.jsonl");
    let events: Vec<LcuEvent> = events(&path).into_iter().map(|(_, e)| e).collect();

    let phases: Vec<&str> = events
        .iter()
        .filter(|e| e.uri == GAMEFLOW_PHASE_PATH)
        .filter_map(|e| e.data.as_str())
        .collect();
    assert_eq!(phases, ["Lobby", "Matchmaking", "ChampSelect", "Lobby"]);

    let dodges: Vec<&Value> = events
        .iter()
        .filter(|e| e.uri == "/lol-gameflow/v1/session")
        .map(|e| &e.data["gameDodge"])
        .filter(|dodge| dodge["state"] == "PartyDodged")
        .collect();
    assert_eq!(dodges.len(), 1);
    let ids = dodges[0]["dodgeIds"].as_array().unwrap();
    assert_eq!(ids.len(), 1);
    // A stand-in from the recorder, never a real account id.
    assert!(ids[0].as_u64().is_some_and(|id| id < 1_000_000), "{ids:?}");

    let champ_select: Vec<&LcuEvent> = events.iter().filter(|e| e.uri == SESSION_PATH).collect();
    assert_eq!(champ_select.first().unwrap().event_type, "Create");
    assert!(champ_select.last().unwrap().is_delete());
}

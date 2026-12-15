//! Replays recorded client traffic (`tests/fixtures/*.jsonl`, written by
//! `cargo run -p oxward-lcu --example record`) through the public API.
//!
//! Every line of a recording is one WAMP event frame. The recordings are
//! committed to a public repository, so this also guards their privacy and
//! their size. With no recordings yet, every test passes trivially.

use std::path::{Path, PathBuf};

use oxward_lcu::LcuEvent;
use oxward_lcu::champ_select::{Champions, SESSION_PATH, Session};
use serde_json::Value;

const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";
/// A recording bigger than this is hard to review and bloats the repository.
const MAX_BYTES: u64 = 300 * 1024;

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
fn champ_select_sessions_deserialize_and_render() {
    let champions = Champions::default();
    for path in recordings() {
        for (number, event) in events(&path) {
            if event.uri != SESSION_PATH || event.is_delete() {
                continue;
            }
            let session: Session = serde_json::from_value(event.data)
                .unwrap_or_else(|e| panic!("{}:{number}: bad session: {e}", name(&path)));
            // Rendering must cope with anything the client sent.
            let _ = session.render(&champions);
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

/// Finds identity fields that were not replaced by the recorder. Reports the
/// field's path, never its value.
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
            for (key, child) in map {
                path.push(key.clone());
                let expected = match key.as_str() {
                    "gameName" | "summonerName" => Some("Player"),
                    "puuid" | "obfuscatedPuuid" => Some("puuid-"),
                    _ => None,
                };
                // Empty (a hidden player) is fine, anything else must be a
                // stand-in.
                let leaked = match (expected, child) {
                    (Some(prefix), Value::String(text)) => {
                        !text.is_empty() && !text.starts_with(prefix)
                    }
                    _ => false,
                };
                if leaked {
                    found.push(path.join("."));
                }
                privacy_problems(child, path, found);
                path.pop();
            }
        }
        _ => {}
    }
}

#[test]
fn recordings_hold_no_real_identities() {
    for path in recordings() {
        for (number, line) in lines(&path) {
            let frame: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("{}:{number} is not JSON: {e}", name(&path)));
            let mut found = Vec::new();
            privacy_problems(&frame, &mut Vec::new(), &mut found);
            assert!(
                found.is_empty(),
                "{}:{number}: not redacted (expected Player<n> names and puuid-<n> ids): {}. \
                 Do NOT commit this file; record it again with the recorder.",
                name(&path),
                found.join(", ")
            );
        }
    }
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

    let champions = Champions::default();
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
        assert!(session.render(&champions).contains("(you)"));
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

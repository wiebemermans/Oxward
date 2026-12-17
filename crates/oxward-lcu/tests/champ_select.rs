//! Integration tests for the public champ select API, using a full session
//! in the shape the client sends it (many fields Oxward does not model).

use oxward_lcu::LcuEvent;
use oxward_lcu::champ_select::{SESSION_PATH, Session};

const SESSION_JSON: &str = include_str!("fixtures/champ_select_session.json");

#[test]
fn full_session_deserializes() {
    let session: Session = serde_json::from_str(SESSION_JSON).unwrap();
    assert_eq!(session.local_player_cell_id, 2);
    assert_eq!(session.my_team.len(), 3);
    assert_eq!(session.their_team.len(), 2);
    assert_eq!(session.timer.phase, "BAN_PICK");
    assert_eq!(session.bans.my_team_bans, [238, 0]);
}

#[test]
fn only_named_allies_may_be_looked_up() {
    let session: Session = serde_json::from_str(SESSION_JSON).unwrap();
    let allowed: Vec<bool> = session.my_team.iter().map(|p| p.lookup_allowed()).collect();
    assert_eq!(allowed, [false, true, true]);
    assert!(session.their_team.iter().all(|p| !p.lookup_allowed()));
}

#[test]
fn session_arrives_through_an_event_frame() {
    let frame = format!(
        r#"[8,"OnJsonApiEvent_lol-champ-select_v1_session",{{"data":{SESSION_JSON},"eventType":"Update","uri":"{SESSION_PATH}"}}]"#
    );
    let event = LcuEvent::from_frame(&frame).unwrap();
    assert_eq!(event.uri, SESSION_PATH);
    let session: Session = serde_json::from_value(event.data).unwrap();
    assert_eq!(
        session.my_team[1].riot_id().as_deref(),
        Some("Example Ally#EUW")
    );
}

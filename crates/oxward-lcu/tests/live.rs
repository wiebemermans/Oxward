//! Integration tests for the game's local API against a fake game (a local
//! plain HTTP server).

use std::io::Read;
use std::net::{Shutdown, TcpListener};

use oxward_lcu::live::{ACTIVE_PLAYER_NAME_PATH, PLAYER_LIST_PATH};
use oxward_lcu::{Credentials, Error, EventStream, LiveClient};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Hand-made, with placeholder identities. It keeps the fields Oxward ignores.
const PLAYER_LIST: &str = include_str!("fixtures/live_player_list.json");

async fn server_with(at: &str, reply: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(reply)
        .mount(&server)
        .await;
    server
}

fn client_for(server: &MockServer) -> LiveClient {
    LiveClient::with_base_url(server.uri()).unwrap()
}

#[tokio::test]
async fn player_list_reads_the_players() {
    let reply = ResponseTemplate::new(200).set_body_raw(PLAYER_LIST, "application/json");
    let server = server_with(PLAYER_LIST_PATH, reply).await;

    let players = client_for(&server).player_list().await.unwrap();

    assert_eq!(players.len(), 10);
    for team in ["ORDER", "CHAOS"] {
        assert_eq!(players.iter().filter(|p| p.team == team).count(), 5);
    }

    let first = &players[0];
    assert_eq!(first.riot_id().as_deref(), Some("Player1#TAG1"));
    assert_eq!(first.position, "TOP");
    assert_eq!(first.level, 1);
    assert_eq!(first.scores.kills, 1);
    assert_eq!(first.scores.deaths, 1);
    assert_eq!(first.scores.assists, 1);
    assert_eq!(first.scores.creep_score, 10);
    let trinket = first.items.iter().find(|item| item.slot == 6).unwrap();
    assert_eq!(trinket.item_id, 3340);
    assert_eq!(trinket.display_name, "Stealth Ward");
    assert_eq!(trinket.count, 1);

    assert_eq!(players[1].champion_name, "Wukong");
    assert_eq!(players[1].champion_key(), Some("MonkeyKing"));
    assert!(players[1].is_dead);

    // In that order: the bot, a player without a name, and one whose name is
    // hidden by the setting. The last still arrives with a real Riot ID.
    assert!(players[7].is_bot);
    let hidden: Vec<usize> = (0..players.len())
        .filter(|&i| players[i].riot_id().is_none())
        .collect();
    assert_eq!(hidden, [7, 8, 9]);
}

#[tokio::test]
async fn an_empty_body_is_no_players() {
    let server = server_with(PLAYER_LIST_PATH, ResponseTemplate::new(200)).await;
    assert!(client_for(&server).player_list().await.unwrap().is_empty());
}

#[tokio::test]
async fn not_found_is_a_status_error() {
    let server = server_with(PLAYER_LIST_PATH, ResponseTemplate::new(404)).await;

    let error = client_for(&server).player_list().await.unwrap_err();

    assert!(!error.is_certificate_problem());
    assert_eq!(
        error.to_string(),
        "/liveclientdata/playerlist returned 404 Not Found"
    );
    match error {
        Error::Status { path, status } => {
            assert_eq!(path, PLAYER_LIST_PATH);
            assert_eq!(status.as_u16(), 404);
        }
        other => panic!("expected Error::Status, got {other:?}"),
    }
}

#[tokio::test]
async fn broken_json_is_a_json_error() {
    let reply = ResponseTemplate::new(200).set_body_string("[{");
    let server = server_with(PLAYER_LIST_PATH, reply).await;

    let error = client_for(&server).player_list().await.unwrap_err();

    assert!(matches!(error, Error::Json { .. }), "{error:?}");
    assert!(!error.is_certificate_problem());
}

#[tokio::test]
async fn active_player_name_is_a_bare_string() {
    let reply = ResponseTemplate::new(200).set_body_json("Player1#TAG1");
    let server = server_with(ACTIVE_PLAYER_NAME_PATH, reply).await;

    let name = client_for(&server).active_player_name().await.unwrap();

    assert_eq!(name, "Player1#TAG1");
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let reply = ResponseTemplate::new(302).insert_header("Location", "/elsewhere");
    let server = server_with(PLAYER_LIST_PATH, reply).await;
    Mock::given(path("/elsewhere"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("[]", "application/json"))
        .expect(0)
        .mount(&server)
        .await;

    let result = client_for(&server).player_list().await;

    assert!(
        matches!(result, Err(Error::Status { status, .. }) if status.as_u16() == 302),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_refused_connection_is_not_a_certificate_problem() {
    // A port that was free a moment ago and has no listener any more.
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    // `https`, like the real game: the failure comes before any handshake.
    let client = LiveClient::with_base_url(format!("https://127.0.0.1:{port}")).unwrap();

    let error = client.player_list().await.unwrap_err();

    assert!(matches!(error, Error::Http(_)), "{error:?}");
    assert!(!error.is_certificate_problem(), "{error:?}");
}

/// A server that goes away in the middle of the TLS handshake, as a game that
/// is closing does. With `read_hello` it closes neatly; without, the unread
/// bytes make the system reset the connection.
fn hang_up_during_handshake(read_hello: bool) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        // Waits for the client hello without taking it.
        let mut hello = [0u8; 4096];
        stream.peek(&mut hello).unwrap();
        if read_hello {
            let _ = stream.read(&mut hello);
            let _ = stream.shutdown(Shutdown::Write);
            // Until the client hangs up too.
            while stream.read(&mut hello).is_ok_and(|read| read > 0) {}
        }
    });
    port
}

#[tokio::test]
async fn a_dropped_handshake_is_not_a_certificate_problem() {
    for read_hello in [true, false] {
        let port = hang_up_during_handshake(read_hello);
        let client = LiveClient::with_base_url(format!("https://127.0.0.1:{port}")).unwrap();
        let error = client.player_list().await.unwrap_err();
        assert!(matches!(error, Error::Http(_)), "{error:?}");
        assert!(!error.is_certificate_problem(), "{read_hello}: {error:?}");

        let port = hang_up_during_handshake(read_hello);
        let lockfile = format!("LeagueClient:1:{port}:pw:https");
        let credentials = Credentials::parse(&lockfile).unwrap();
        let error = EventStream::connect(&credentials, &[])
            .await
            .err()
            .expect("no server to talk to");
        assert!(!error.is_certificate_problem(), "{read_hello}: {error:?}");
    }
}

//! Integration tests for the connection watcher against a fake LCU: a plain
//! WebSocket server on a local port, found through a lockfile whose protocol
//! is `http`.

use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use oxward_lcu::connection::{self, ConnectionEvent, Options};
use oxward_lcu::events::{CHAMP_SELECT_SESSION, GAMEFLOW_PHASE};
use oxward_lcu::{LcuClient, LcuEvent};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// Every wait is bounded, so a bug fails the test instead of hanging CI.
const WAIT: Duration = Duration::from_secs(5);

/// A fake client's WebSocket server. Hands out each accepted connection.
struct FakeLcu {
    port: u16,
    connections: mpsc::UnboundedReceiver<Connection>,
}

impl FakeLcu {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, connections) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Ok(socket) = tokio_tungstenite::accept_async(tcp).await {
                        let _ = tx.send(Connection { socket });
                    }
                });
            }
        });
        Self { port, connections }
    }

    /// Waits for the watcher to open the next connection.
    async fn accept(&mut self) -> Connection {
        timeout(WAIT, self.connections.recv())
            .await
            .expect("the watcher never connected")
            .expect("the fake server stopped")
    }
}

/// The server side of one accepted connection.
struct Connection {
    socket: WebSocketStream<TcpStream>,
}

impl Connection {
    /// Reads `count` subscribe frames (`[5, "<name>"]`) and returns the names.
    async fn subscriptions(&mut self, count: usize) -> Vec<String> {
        let mut names = Vec::new();
        while names.len() < count {
            let message = timeout(WAIT, self.socket.next())
                .await
                .expect("no subscribe frame arrived")
                .expect("the watcher closed the socket")
                .expect("socket error");
            let Message::Text(text) = message else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(frame[0], 5, "expected a subscribe frame, got {text}");
            names.push(frame[1].as_str().unwrap().to_owned());
        }
        names
    }

    /// Sends one `[8, name, {...}]` event frame.
    async fn push(&mut self, name: &str, uri: &str, data: Value) {
        let frame = json!([8, name, { "uri": uri, "eventType": "Update", "data": data }]);
        self.socket
            .send(Message::text(frame.to_string()))
            .await
            .unwrap();
    }

    /// Drops the socket without a closing handshake, like a crashed client.
    fn drop_socket(self) {}

    /// Closes the socket politely.
    async fn close(mut self) {
        self.socket.close(None).await.unwrap();
    }
}

fn options(install_dir: &Path) -> Options {
    let mut options = Options::new([GAMEFLOW_PHASE, CHAMP_SELECT_SESSION]);
    options.install_dir = install_dir.to_owned();
    options.poll_interval = Duration::from_millis(20);
    options.retry_min = Duration::from_millis(10);
    options.retry_max = Duration::from_millis(50);
    options
}

const SUBSCRIPTIONS: [&str; 2] = [GAMEFLOW_PHASE, CHAMP_SELECT_SESSION];

/// Replaces the lockfile in one step, so the watcher never reads half of it.
fn write_lockfile(dir: &Path, port: u16) {
    let temp = dir.join("lockfile.tmp");
    std::fs::write(&temp, format!("LeagueClient:1:{port}:pw:http")).unwrap();
    std::fs::rename(temp, dir.join("lockfile")).unwrap();
}

fn delete_lockfile(dir: &Path) {
    std::fs::remove_file(dir.join("lockfile")).unwrap();
}

async fn next_event(rx: &mut mpsc::Receiver<ConnectionEvent>) -> ConnectionEvent {
    timeout(WAIT, rx.recv())
        .await
        .expect("timed out waiting for a connection event")
        .expect("the watcher stopped")
}

async fn expect_connected(rx: &mut mpsc::Receiver<ConnectionEvent>) -> LcuClient {
    match next_event(rx).await {
        ConnectionEvent::Connected(client) => client,
        other => panic!("expected Connected, got {other:?}"),
    }
}

async fn expect_event(rx: &mut mpsc::Receiver<ConnectionEvent>) -> LcuEvent {
    match next_event(rx).await {
        ConnectionEvent::Event(event) => event,
        other => panic!("expected Event, got {other:?}"),
    }
}

async fn expect_disconnected(rx: &mut mpsc::Receiver<ConnectionEvent>) {
    match next_event(rx).await {
        ConnectionEvent::Disconnected => {}
        other => panic!("expected Disconnected, got {other:?}"),
    }
}

/// Asserts that nothing arrives for `duration`.
async fn expect_silence(rx: &mut mpsc::Receiver<ConnectionEvent>, duration: Duration) {
    if let Ok(event) = timeout(duration, rx.recv()).await {
        panic!("expected no event, got {event:?}");
    }
}

#[tokio::test]
async fn connects_once_the_lockfile_appears_and_subscribes() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = FakeLcu::start().await;
    let mut events = connection::watch(options(dir.path()));

    // No lockfile yet: the client isn't running, so nothing happens.
    expect_silence(&mut events, Duration::from_millis(200)).await;

    write_lockfile(dir.path(), server.port);
    let client = expect_connected(&mut events).await;
    assert_eq!(client.credentials().port, server.port);
    assert_eq!(server.accept().await.subscriptions(2).await, SUBSCRIPTIONS);
}

#[tokio::test]
async fn forwards_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = FakeLcu::start().await;
    write_lockfile(dir.path(), server.port);
    let mut events = connection::watch(options(dir.path()));

    expect_connected(&mut events).await;
    let mut connection = server.accept().await;
    connection.subscriptions(2).await;

    connection
        .push(
            GAMEFLOW_PHASE,
            "/lol-gameflow/v1/gameflow-phase",
            json!("ChampSelect"),
        )
        .await;
    let event = expect_event(&mut events).await;
    assert_eq!(event.uri, "/lol-gameflow/v1/gameflow-phase");
    assert_eq!(event.event_type, "Update");
    assert_eq!(event.data, json!("ChampSelect"));
}

#[tokio::test]
async fn reconnects_after_a_dropped_socket_without_disconnecting() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = FakeLcu::start().await;
    write_lockfile(dir.path(), server.port);
    let mut events = connection::watch(options(dir.path()));

    expect_connected(&mut events).await;
    let mut first = server.accept().await;
    first.subscriptions(2).await;

    // The client is still running (same lockfile), only the socket dropped.
    first.drop_socket();
    let client = expect_connected(&mut events).await;
    assert_eq!(client.credentials().port, server.port);
    let mut second = server.accept().await;
    assert_eq!(second.subscriptions(2).await, SUBSCRIPTIONS);

    // It keeps working on the new socket, and nothing else was reported.
    second
        .push(
            GAMEFLOW_PHASE,
            "/lol-gameflow/v1/gameflow-phase",
            json!("Lobby"),
        )
        .await;
    assert_eq!(expect_event(&mut events).await.data, json!("Lobby"));
}

#[tokio::test]
async fn reconnects_after_a_polite_close_too() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = FakeLcu::start().await;
    write_lockfile(dir.path(), server.port);
    let mut events = connection::watch(options(dir.path()));

    expect_connected(&mut events).await;
    let mut first = server.accept().await;
    first.subscriptions(2).await;

    first.close().await;
    expect_connected(&mut events).await;
    assert_eq!(server.accept().await.subscriptions(2).await, SUBSCRIPTIONS);
}

#[tokio::test]
async fn disconnects_when_the_lockfile_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = FakeLcu::start().await;
    write_lockfile(dir.path(), server.port);
    let mut events = connection::watch(options(dir.path()));

    expect_connected(&mut events).await;
    let socket = server.accept().await;

    // The client removes its lockfile on the way out, then the socket drops.
    delete_lockfile(dir.path());
    socket.drop_socket();
    expect_disconnected(&mut events).await;
    expect_silence(&mut events, Duration::from_millis(200)).await;

    // And it picks up the next run of the client.
    write_lockfile(dir.path(), server.port);
    expect_connected(&mut events).await;
}

#[tokio::test]
async fn follows_a_new_lockfile_with_new_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let mut old_server = FakeLcu::start().await;
    let mut new_server = FakeLcu::start().await;
    assert_ne!(old_server.port, new_server.port);
    write_lockfile(dir.path(), old_server.port);
    let mut events = connection::watch(options(dir.path()));

    let client = expect_connected(&mut events).await;
    assert_eq!(client.credentials().port, old_server.port);
    let old_socket = old_server.accept().await;

    // The client restarted: new port in the lockfile, old socket gone.
    write_lockfile(dir.path(), new_server.port);
    old_socket.drop_socket();
    expect_disconnected(&mut events).await;
    let client = expect_connected(&mut events).await;
    assert_eq!(client.credentials().port, new_server.port);
    assert_eq!(
        new_server.accept().await.subscriptions(2).await,
        SUBSCRIPTIONS
    );
}

#[tokio::test]
async fn stale_lockfile_stays_quiet() {
    // A port nothing listens on, like the lockfile a crashed client leaves.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let dir = tempfile::tempdir().unwrap();
    write_lockfile(dir.path(), port);
    let mut events = connection::watch(options(dir.path()));

    expect_silence(&mut events, Duration::from_millis(300)).await;
}

#[tokio::test]
async fn stops_when_the_receiver_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = FakeLcu::start().await;
    write_lockfile(dir.path(), server.port);
    let mut events = connection::watch(options(dir.path()));

    expect_connected(&mut events).await;
    let mut connection = server.accept().await;
    connection.subscriptions(2).await;

    // The watcher notices and closes its end of the socket.
    drop(events);
    let end = timeout(WAIT, connection.socket.next())
        .await
        .expect("the watcher kept the socket open");
    assert!(
        !matches!(end, Some(Ok(Message::Text(_)))),
        "unexpected frame: {end:?}"
    );
}

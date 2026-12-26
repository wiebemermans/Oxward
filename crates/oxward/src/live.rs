//! The player list of the running game, polled from the game's local API as a
//! background task so a slow or silent game never holds up the backend.
//!
//! The backend says whether a game is on over a `watch` channel; a list comes
//! back over an `mpsc` channel each time it differs from the one before. The
//! game has no events to subscribe to, so asking again and again is the only
//! way. Outside a game there is no client, timer or request.

use std::time::Duration;

use oxward_lcu::LiveClient;
use oxward_lcu::live::Player;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

/// How often the game is asked. Scores and items don't need to be fresher.
const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// The live game side of the app: asks the running game who is in it and hands
/// back each list that changed.
pub struct Live {
    wanted: watch::Sender<bool>,
    arrived: mpsc::Receiver<Vec<Player>>,
    handle: JoinHandle<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl Live {
    /// Starts the task. Needs a running tokio runtime. It stays idle until a
    /// game is on.
    pub fn start() -> Self {
        Self::spawn(None, POLL_INTERVAL)
    }

    /// `base_url` is `None` for the real game; tests give a fake server.
    pub(crate) fn spawn(base_url: Option<String>, interval: Duration) -> Self {
        let (wanted_tx, wanted_rx) = watch::channel(false);
        let (arrived_tx, arrived_rx) = mpsc::channel(1);
        Self {
            wanted: wanted_tx,
            arrived: arrived_rx,
            handle: tokio::spawn(run(wanted_rx, arrived_tx, base_url, interval)),
        }
    }

    /// Whether a game is on that Oxward follows. Repeating the same value is
    /// free.
    pub fn want(&self, on: bool) {
        self.wanted
            .send_if_modified(|current| std::mem::replace(current, on) != on);
    }

    /// The next player list. Waits forever when there is none, so it can sit
    /// in a `select!`.
    pub async fn next(&mut self) -> Vec<Player> {
        match self.arrived.recv().await {
            Some(players) => players,
            // The task ended, which it only does when this side is gone.
            None => std::future::pending().await,
        }
    }
}

/// Follows one game after another. An error from `wanted` means the app is
/// gone.
async fn run(
    mut wanted: watch::Receiver<bool>,
    arrived: mpsc::Sender<Vec<Player>>,
    base_url: Option<String>,
    interval: Duration,
) {
    loop {
        if wanted.wait_for(|&on| on).await.is_err() {
            return;
        }
        // Made per game: its TLS connector shouldn't take up memory while idle.
        let client = match &base_url {
            Some(url) => LiveClient::with_base_url(url),
            None => LiveClient::new(),
        };
        let game = async {
            match client {
                Ok(client) => poll(client, &arrived, interval).await,
                Err(e) => {
                    warn!("live game data is off for this game: {e}");
                    // Trying again would fail the same way.
                    std::future::pending().await
                }
            }
        };
        // The end of the game drops the client, along with a request or a
        // wait under way.
        tokio::select! {
            ended = wanted.wait_for(|&on| !on) => if ended.is_err() {
                return;
            },
            // Only returns when nobody is listening any more.
            () = game => return,
        }
    }
}

/// Asks for the player list of one game until the caller drops this.
async fn poll(client: LiveClient, arrived: &mpsc::Sender<Vec<Player>>, interval: Duration) {
    // Empty until a list has been sent, as empty lists never are.
    let mut last: Vec<Player> = Vec::new();
    // The game refuses connections or answers 404 while it loads, so each
    // kind of failure is logged once, not every few seconds.
    let mut last_error = String::new();
    let mut certificate_warned = false;
    loop {
        match client.player_list().await {
            Ok(players) => {
                last_error.clear();
                // An empty list means the game is still loading.
                if !players.is_empty() && players != last {
                    if arrived.send(players.clone()).await.is_err() {
                        return;
                    }
                    last = players;
                }
            }
            Err(e) if e.is_certificate_problem() => {
                if !certificate_warned {
                    warn!(
                        "the game's certificate was not accepted, \
                         so live game data stays off: {e}"
                    );
                    certificate_warned = true;
                }
            }
            Err(e) => {
                // This crate's errors never quote a reply.
                let error = e.to_string();
                if error != last_error {
                    debug!("no player list: {error}");
                    last_error = error;
                }
            }
        }
        tokio::time::sleep(interval).await;
    }
}

#[cfg(test)]
mod tests {
    use oxward_lcu::live::PLAYER_LIST_PATH;
    use serde_json::{Value, json};
    use tokio::time::{sleep, timeout};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const INTERVAL: Duration = Duration::from_millis(15);
    /// Far longer than anything here takes, and shorter than the client's own
    /// request timeout, so that can't be what ends a hanging request.
    const PATIENCE: Duration = Duration::from_secs(1);

    fn live(server: &MockServer) -> Live {
        Live::spawn(Some(server.uri()), INTERVAL)
    }

    /// Replaces what the server answers, and forgets the requests so far.
    async fn answer(server: &MockServer, reply: ResponseTemplate) {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path(PLAYER_LIST_PATH))
            .respond_with(reply)
            .mount(server)
            .await;
    }

    fn list(players: &Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(players)
    }

    fn ahri(level: i64) -> Value {
        json!([{"championName": "Ahri", "level": level}])
    }

    fn players(value: Value) -> Vec<Player> {
        serde_json::from_value(value).unwrap()
    }

    async fn requests(server: &MockServer) -> usize {
        server.received_requests().await.unwrap().len()
    }

    async fn until_requests(server: &MockServer, count: usize) {
        timeout(PATIENCE, async {
            while requests(server).await < count {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("too few requests");
    }

    async fn next(live: &mut Live) -> Vec<Player> {
        timeout(PATIENCE, live.next()).await.expect("no list")
    }

    /// Lets a few polls happen and checks that none of them sent a list.
    async fn assert_quiet(server: &MockServer, live: &mut Live) {
        let seen = requests(server).await;
        // One may have been under way with the previous reply.
        until_requests(server, seen + 3).await;
        assert!(timeout(INTERVAL, live.next()).await.is_err());
    }

    #[tokio::test]
    async fn asks_nothing_before_a_game() {
        let server = MockServer::start().await;
        answer(&server, list(&ahri(1))).await;
        let live = live(&server);
        live.want(false);
        sleep(INTERVAL * 5).await;
        assert_eq!(requests(&server).await, 0);
    }

    #[tokio::test]
    async fn sends_a_list_only_when_it_changed() {
        let server = MockServer::start().await;
        answer(&server, list(&ahri(1))).await;
        let mut live = live(&server);
        live.want(true);
        assert_eq!(next(&mut live).await, players(ahri(1)));
        assert_quiet(&server, &mut live).await;

        // A field Oxward doesn't model changes nothing.
        let timer = json!([{"championName": "Ahri", "level": 1, "respawnTimer": 7.5}]);
        answer(&server, list(&timer)).await;
        live.want(true);
        assert_quiet(&server, &mut live).await;

        answer(&server, list(&ahri(2))).await;
        assert_eq!(next(&mut live).await, players(ahri(2)));
    }

    #[tokio::test]
    async fn keeps_asking_while_the_game_loads() {
        let server = MockServer::start().await;
        answer(&server, ResponseTemplate::new(404)).await;
        let mut live = live(&server);
        live.want(true);
        assert_quiet(&server, &mut live).await;

        answer(&server, list(&ahri(1))).await;
        assert_eq!(next(&mut live).await, players(ahri(1)));
    }

    #[tokio::test]
    async fn skips_empty_and_broken_replies() {
        let server = MockServer::start().await;
        answer(&server, list(&ahri(1))).await;
        let mut live = live(&server);
        live.want(true);
        assert_eq!(next(&mut live).await, players(ahri(1)));

        answer(&server, list(&json!([]))).await;
        assert_quiet(&server, &mut live).await;
        answer(&server, ResponseTemplate::new(200).set_body_string("[{")).await;
        assert_quiet(&server, &mut live).await;

        // Neither counted as a list, so this one is nothing new.
        answer(&server, list(&ahri(1))).await;
        assert_quiet(&server, &mut live).await;
        answer(&server, list(&ahri(2))).await;
        assert_eq!(next(&mut live).await, players(ahri(2)));
    }

    #[tokio::test]
    async fn stops_after_the_game_and_starts_over_in_the_next() {
        let server = MockServer::start().await;
        answer(&server, list(&ahri(1))).await;
        let mut live = live(&server);
        live.want(true);
        assert_eq!(next(&mut live).await, players(ahri(1)));

        live.want(false);
        // The request under way may still arrive.
        sleep(INTERVAL * 3).await;
        let stopped_at = requests(&server).await;
        sleep(INTERVAL * 6).await;
        assert_eq!(requests(&server).await, stopped_at);

        // The same list as before, but another game.
        live.want(true);
        assert_eq!(next(&mut live).await, players(ahri(1)));
    }

    #[tokio::test]
    async fn the_end_of_a_game_drops_a_hanging_request() {
        let server = MockServer::start().await;
        answer(&server, list(&ahri(1)).set_delay(Duration::from_secs(30))).await;
        let mut live = live(&server);
        live.want(true);
        until_requests(&server, 1).await;

        live.want(false);
        // Let the task see that the game ended.
        sleep(INTERVAL).await;
        answer(&server, list(&ahri(2))).await;
        live.want(true);
        assert_eq!(next(&mut live).await, players(ahri(2)));
    }
}

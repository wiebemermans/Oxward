//! Riot API lookups for the players shown by name in champ select or in a
//! game, run as a background task so the view never waits for them.
//!
//! The view says who it wants over a `watch` channel; results come back over
//! an `mpsc` channel as each stage arrives. Everyone first gets rank and
//! mastery, then in champ select their recent games.

use oxward_lcu::LcuClient;
use oxward_lcu::champ_select::Session;
use oxward_lcu::region::RegionLocale;
use oxward_riot::players::{FORM_GAMES, PlayerInfo, PlayerLookup, RECENT_GAMES, RiotId};
use oxward_riot::{ApiKey, Platform, RiotClient, Target};
use oxward_ui::model::RiotStatus;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::config::Config;

pub const API_KEY_VAR: &str = "RIOT_API_KEY";
pub const PLATFORM_VAR: &str = "OXWARD_PLATFORM";

/// Who to look up, and for which queue's recent games.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub queue: Option<i64>,
    /// Your team first, then the enemies of a game.
    pub players: Vec<RiotId>,
    /// Whether to load their recent games too. Only for champ select: a game
    /// doesn't show them, and they are most of what a lookup costs
    /// (docs/riot-api.md).
    pub games: bool,
}

impl Wanted {
    /// The allies the game shows by name. Hidden players are never included,
    /// so they are never looked up.
    pub fn from_session(session: &Session) -> Self {
        let players: Vec<RiotId> = session
            .my_team
            .iter()
            .filter(|p| p.lookup_allowed())
            .map(|p| RiotId::new(&p.game_name, &p.tag_line))
            .collect();
        Self {
            queue: (session.queue_id > 0).then_some(session.queue_id),
            players,
            games: true,
        }
    }
}

/// The key and the server override from the settings, saying what is wrong
/// with them (nothing is secret in those messages).
fn read_settings(config: &Config) -> (Option<ApiKey>, Option<Platform>) {
    let raw_key = config.get(API_KEY_VAR);
    let key = raw_key.as_deref().and_then(ApiKey::new);
    match (&raw_key, &key) {
        (None, _) => {
            info!("No {API_KEY_VAR} set, so rank and mastery are off. See .env.example.");
        }
        (Some(_), None) => warn!(
            "{API_KEY_VAR} can't be sent as a key (a stray quote or line break?), \
             so rank and mastery are off."
        ),
        (Some(_), Some(_)) => {}
    }
    let platform_override = config.get(PLATFORM_VAR).and_then(|p| match p.parse() {
        Ok(platform) => Some(platform),
        Err(e) => {
            warn!("{PLATFORM_VAR}: {e}. Using the client's server instead.");
            None
        }
    });
    (key, platform_override)
}

pub enum Update {
    Player(RiotId, Box<PlayerInfo>),
    /// This player couldn't be looked up (not found, or the API failed).
    Unavailable(RiotId),
    /// The key was refused; no more lookups until the key is reloaded.
    KeyRejected,
}

struct Task {
    platform: Platform,
    wanted: watch::Sender<Wanted>,
    updates: mpsc::Receiver<Update>,
    handle: JoinHandle<()>,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

/// The Riot side of the app. Without a key it does nothing.
pub struct Riot {
    key: Option<ApiKey>,
    platform_override: Option<Platform>,
    task: Option<Task>,
    /// Starting failed for a reason that may pass (the client didn't say
    /// which server it is on yet), so try again once there is a champ select
    /// or a game.
    retry: bool,
    /// The client's server isn't one Oxward knows.
    unknown_server: bool,
    /// Riot refused the key.
    rejected: bool,
}

impl Riot {
    pub fn from_config(config: &Config) -> Self {
        let (key, platform_override) = read_settings(config);
        Self {
            key,
            platform_override,
            task: None,
            retry: false,
            unknown_server: false,
            rejected: false,
        }
    }

    /// Takes the key and server from `config` (read from `.env` again), and
    /// starts over: the lookup task is dropped along with its caches, a
    /// rejection is forgotten, and when `client` is the connected client the
    /// lookups start again for its server. Without a client, they start at
    /// the next connect.
    pub async fn reload(&mut self, config: &Config, client: Option<&LcuClient>) {
        let (key, platform_override) = read_settings(config);
        if key.is_some() {
            info!("Reloaded the Riot API key.");
        }
        self.key = key;
        self.platform_override = platform_override;
        self.task = None;
        self.retry = false;
        self.unknown_server = false;
        self.rejected = false;
        if let Some(client) = client {
            self.connected(client).await;
        }
    }

    pub fn status(&self) -> RiotStatus {
        if self.rejected {
            RiotStatus::Rejected
        } else if self.key.is_none() {
            RiotStatus::NoKey
        } else if let Some(task) = &self.task {
            RiotStatus::On(task.platform.to_string())
        } else if self.unknown_server {
            RiotStatus::UnknownServer
        } else {
            RiotStatus::Starting
        }
    }

    /// True when [`connected`](Self::connected) should be tried again.
    pub fn needs_retry(&self) -> bool {
        self.retry && self.key.is_some() && self.task.is_none()
    }

    /// Makes sure a lookup task runs for the server this client is signed
    /// in to. Call on every connect: another account may be on another
    /// server.
    pub async fn connected(&mut self, client: &LcuClient) {
        self.retry = false;
        self.unknown_server = false;
        let Some(key) = self.key.clone() else { return };
        let platform = match self.platform_override {
            Some(platform) => platform,
            None => match RegionLocale::fetch(client).await {
                Ok(locale) => match Platform::from_client_region(&locale.region) {
                    Some(platform) => platform,
                    None => {
                        warn!(
                            "Unknown server {:?}; set {PLATFORM_VAR} (for example euw1).",
                            locale.region
                        );
                        self.unknown_server = true;
                        return;
                    }
                },
                Err(e) => {
                    debug!("could not read the client's server: {e}");
                    self.retry = true;
                    return;
                }
            },
        };
        if self.task.as_ref().is_some_and(|t| t.platform == platform) {
            return;
        }
        let client = match RiotClient::new(Target::Riot, Some(key)) {
            Ok(client) => client,
            Err(e) => {
                warn!("Riot API client failed to start: {e}");
                return;
            }
        };
        debug!("Riot API lookups for {platform}.");
        let (wanted_tx, wanted_rx) = watch::channel(Wanted::default());
        let (updates_tx, updates_rx) = mpsc::channel(16);
        let handle = tokio::spawn(run(
            PlayerLookup::new(client, platform),
            wanted_rx,
            updates_tx,
        ));
        self.task = Some(Task {
            platform,
            wanted: wanted_tx,
            updates: updates_rx,
            handle,
        });
    }

    /// Asks for these players. Repeating the same request is free.
    pub fn want(&self, wanted: Wanted) {
        if let Some(task) = &self.task {
            task.wanted.send_if_modified(|current| {
                let changed = *current != wanted;
                *current = wanted;
                changed
            });
        }
    }

    /// The next result. Waits forever while no task runs, so it can sit in a
    /// `select!`.
    pub async fn next_update(&mut self) -> Update {
        loop {
            let Some(task) = &mut self.task else {
                return std::future::pending().await;
            };
            match task.updates.recv().await {
                Some(Update::KeyRejected) => {
                    self.key = None;
                    self.task = None;
                    self.rejected = true;
                    return Update::KeyRejected;
                }
                Some(update) => return update,
                // The task ended; it logged why.
                None => self.task = None,
            }
        }
    }
}

/// Looks up whoever is wanted: rank and mastery for everyone first, then, if
/// games are wanted, everyone's form and the older games behind their win
/// rates. When the wanted players change, the lookup under way is dropped and a new
/// pass starts; the caches make that cheap.
async fn run(
    mut lookup: PlayerLookup,
    mut wanted: watch::Receiver<Wanted>,
    updates: mpsc::Sender<Update>,
) {
    loop {
        let current = wanted.borrow_and_update().clone();
        match pass(&mut lookup, &current, &mut wanted, &updates).await {
            Pass::Changed => {}
            Pass::Done => {
                if wanted.changed().await.is_err() {
                    return;
                }
            }
            Pass::Stop => return,
        }
    }
}

enum Pass {
    /// Everyone was looked up.
    Done,
    /// The wanted players changed part way.
    Changed,
    /// The app is gone, or the key was rejected.
    Stop,
}

/// One pass over `current`.
async fn pass(
    lookup: &mut PlayerLookup,
    current: &Wanted,
    wanted: &mut watch::Receiver<Wanted>,
    updates: &mpsc::Sender<Update>,
) -> Pass {
    let mut infos: Vec<Option<PlayerInfo>> = vec![None; current.players.len()];

    for (id, slot) in current.players.iter().zip(&mut infos) {
        // Dropping a lookup part way is safe: the caches only change after
        // a reply has arrived, and the rate limiter only over-counts.
        let result = tokio::select! {
            changed = wanted.changed() => return if changed.is_ok() { Pass::Changed } else { Pass::Stop },
            result = lookup.basics(id) => result,
        };
        let update = match result {
            Ok(info) => {
                *slot = Some(info.clone());
                Update::Player(id.clone(), Box::new(info))
            }
            Err(e) if e.is_unauthorized() => return reject(updates, &e).await,
            Err(e) => {
                debug!("could not look up a player: {e}");
                Update::Unavailable(id.clone())
            }
        };
        if updates.send(update).await.is_err() {
            return Pass::Stop;
        }
    }

    let stages: &[u32] = if current.games {
        &[FORM_GAMES, RECENT_GAMES]
    } else {
        &[]
    };
    for &count in stages {
        for (id, slot) in current.players.iter().zip(&mut infos) {
            let Some(info) = slot else { continue };
            let result = tokio::select! {
                changed = wanted.changed() => return if changed.is_ok() { Pass::Changed } else { Pass::Stop },
                result = lookup.recent(id, current.queue, count) => result,
            };
            match result {
                // Nothing older to add.
                Ok(games) if info.recent.as_ref() == Some(&games) => {}
                Ok(games) => {
                    info.recent = Some(games);
                    let update = Update::Player(id.clone(), Box::new(info.clone()));
                    if updates.send(update).await.is_err() {
                        return Pass::Stop;
                    }
                }
                Err(e) if e.is_unauthorized() => return reject(updates, &e).await,
                // The line keeps what it had.
                Err(e) => debug!("could not load a player's recent games: {e}"),
            }
        }
    }
    Pass::Done
}

async fn reject(updates: &mpsc::Sender<Update>, error: &oxward_riot::Error) -> Pass {
    warn!("{error}. Rank and mastery are off until the key is reloaded.");
    let _ = updates.send(Update::KeyRejected).await;
    Pass::Stop
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION_JSON: &str =
        include_str!("../../oxward-lcu/tests/fixtures/champ_select_session.json");

    #[test]
    fn wants_only_allies_the_game_shows() {
        let session: Session = serde_json::from_str(SESSION_JSON).unwrap();
        let wanted = Wanted::from_session(&session);
        assert_eq!(
            wanted.players,
            [
                RiotId::new("Example Ally", "EUW"),
                RiotId::new("Example Me", "0001")
            ]
        );
        assert_eq!(wanted.queue, None);
    }

    mod lookups {
        //! The lookup task against a fake Riot server.

        use std::time::Duration;

        use oxward_riot::Target;
        use serde_json::json;
        use wiremock::matchers::{path, path_regex, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use super::*;

        const WAIT: Duration = Duration::from_secs(3);

        async fn server() -> MockServer {
            let server = MockServer::start().await;
            // "Slow" answers after a long delay; "Gone" doesn't exist.
            Mock::given(path(
                "/europe/riot/account/v1/accounts/by-riot-id/Slow/TAG1",
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"puuid": "puuid-1"}))
                    .set_delay(Duration::from_secs(30)),
            )
            .mount(&server)
            .await;
            Mock::given(path(
                "/europe/riot/account/v1/accounts/by-riot-id/Fast/TAG2",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"puuid": "puuid-2"})))
            .mount(&server)
            .await;
            Mock::given(path(
                "/europe/riot/account/v1/accounts/by-riot-id/Gone/TAG3",
            ))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
            Mock::given(path_regex("^/euw1/lol/(league|champion-mastery)/"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(&server)
                .await;
            Mock::given(path_regex("^/europe/lol/match/v5/matches/by-puuid/"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(&server)
                .await;
            server
        }

        fn start(
            server: &MockServer,
        ) -> (
            watch::Sender<Wanted>,
            mpsc::Receiver<Update>,
            JoinHandle<()>,
        ) {
            let client = RiotClient::new(Target::Base(server.uri()), None).unwrap();
            let (wanted_tx, wanted_rx) = watch::channel(Wanted::default());
            let (updates_tx, updates_rx) = mpsc::channel(16);
            let handle = tokio::spawn(run(
                PlayerLookup::new(client, Platform::Euw1),
                wanted_rx,
                updates_tx,
            ));
            (wanted_tx, updates_rx, handle)
        }

        fn wanted(names: &[(&str, &str)]) -> Wanted {
            Wanted {
                queue: Some(420),
                players: names.iter().map(|(n, t)| RiotId::new(*n, *t)).collect(),
                games: true,
            }
        }

        async fn next(updates: &mut mpsc::Receiver<Update>) -> Update {
            tokio::time::timeout(WAIT, updates.recv())
                .await
                .expect("an update in time")
                .expect("the task is running")
        }

        #[tokio::test]
        async fn a_change_drops_the_lookup_under_way() {
            let server = server().await;
            let (wanted_tx, mut updates, _task) = start(&server);
            wanted_tx.send(wanted(&[("Slow", "TAG1")])).unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
            wanted_tx.send(wanted(&[("Fast", "TAG2")])).unwrap();

            // The new player arrives without waiting 30 s for the old one.
            let Update::Player(id, info) = next(&mut updates).await else {
                panic!("expected player info");
            };
            assert_eq!(id, RiotId::new("Fast", "TAG2"));
            assert_eq!(info.ranks, Some(vec![]), "unranked, and known to be");
            assert_eq!(info.recent, None);
            let Update::Player(id, info) = next(&mut updates).await else {
                panic!("expected recent games");
            };
            assert_eq!(id, RiotId::new("Fast", "TAG2"));
            assert_eq!(info.recent, Some(vec![]));
        }

        /// Two premades who played the same games. Expects requests for
        /// `loaded` of those, checked when the server is dropped.
        async fn server_with_games(loaded: u32) -> MockServer {
            let server = MockServer::start().await;
            for (name, puuid) in [("Duo", "puuid-1"), ("Fast", "puuid-2")] {
                Mock::given(path_regex(format!(
                    "^/europe/riot/account/v1/accounts/by-riot-id/{name}/"
                )))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({"puuid": puuid})))
                .mount(&server)
                .await;
            }
            Mock::given(path_regex("^/euw1/lol/(league|champion-mastery)/"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(&server)
                .await;
            // Like Riot, no more ids than asked for.
            let ids: Vec<String> = (1..=RECENT_GAMES).map(|n| format!("EUW1_{n}")).collect();
            Mock::given(path_regex("^/europe/lol/match/v5/matches/by-puuid/"))
                .and(query_param("count", RECENT_GAMES.to_string()))
                .respond_with(ResponseTemplate::new(200).set_body_json(ids))
                .mount(&server)
                .await;
            // Shared and cached, so each game is asked for once.
            Mock::given(path_regex("^/europe/lol/match/v5/matches/EUW1_"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "info": {"participants": [
                        {"puuid": "puuid-1", "championId": 103, "win": true},
                        {"puuid": "puuid-2", "championId": 222, "win": true},
                    ]}
                })))
                .expect(u64::from(loaded))
                .mount(&server)
                .await;
            server
        }

        #[tokio::test]
        async fn older_games_come_after_everyones_form() {
            let server = server_with_games(RECENT_GAMES).await;
            let (wanted_tx, mut updates, _task) = start(&server);
            wanted_tx
                .send(wanted(&[("Duo", "TAG1"), ("Fast", "TAG2")]))
                .unwrap();

            let mut seen = Vec::new();
            for _ in 0..6 {
                let Update::Player(id, info) = next(&mut updates).await else {
                    panic!("expected player info");
                };
                seen.push((id.game_name, info.recent.map(|games| games.len())));
            }
            let expected = [
                ("Duo", None),
                ("Fast", None),
                ("Duo", Some(5)),
                ("Fast", Some(5)),
                ("Duo", Some(15)),
                ("Fast", Some(15)),
            ];
            assert_eq!(seen, expected.map(|(name, n)| (name.to_owned(), n)));

            // A new pass, because somebody left: the older games don't drop
            // out while it works, and nothing is asked twice.
            wanted_tx.send(wanted(&[("Fast", "TAG2")])).unwrap();
            assert!(matches!(next(&mut updates).await,
                Update::Player(_, info) if info.recent.is_none()));
            assert!(matches!(next(&mut updates).await,
                Update::Player(_, info) if info.recent.as_ref().is_some_and(|g| g.len() == 15)));
        }

        #[tokio::test]
        async fn a_game_asks_for_no_recent_games() {
            let server = server_with_games(0).await;
            let (wanted_tx, mut updates, _task) = start(&server);
            let game = Wanted {
                games: false,
                ..wanted(&[("Duo", "TAG1"), ("Fast", "TAG2")])
            };
            wanted_tx.send(game).unwrap();

            for name in ["Duo", "Fast"] {
                let Update::Player(id, info) = next(&mut updates).await else {
                    panic!("expected player info");
                };
                assert_eq!((id.game_name.as_str(), info.recent), (name, None));
            }
            let more = tokio::time::timeout(Duration::from_millis(300), updates.recv()).await;
            assert!(more.is_err(), "nothing after rank and mastery");
            let asked = server.received_requests().await.unwrap();
            assert!(!asked.iter().any(|r| r.url.path().contains("/match/")));
        }

        #[tokio::test]
        async fn a_failed_lookup_is_reported() {
            let server = server().await;
            let (wanted_tx, mut updates, _task) = start(&server);
            wanted_tx
                .send(wanted(&[("Gone", "TAG3"), ("Fast", "TAG2")]))
                .unwrap();
            let Update::Unavailable(id) = next(&mut updates).await else {
                panic!("expected the missing player to be reported");
            };
            assert_eq!(id, RiotId::new("Gone", "TAG3"));
            assert!(
                matches!(next(&mut updates).await, Update::Player(id, _) if id.game_name == "Fast")
            );
        }

        #[tokio::test]
        async fn a_rejected_key_stops_the_task() {
            let server = MockServer::start().await;
            Mock::given(path_regex("^/europe/riot/account/"))
                .respond_with(ResponseTemplate::new(403))
                .mount(&server)
                .await;
            let (wanted_tx, mut updates, task) = start(&server);
            wanted_tx.send(wanted(&[("Fast", "TAG2")])).unwrap();
            assert!(matches!(next(&mut updates).await, Update::KeyRejected));
            tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
        }
    }

    mod reload {
        //! Reloading the key. No test here reaches the network: with a
        //! server override the client is never asked anything, and the lookup
        //! task only waits for somebody to be wanted.

        use oxward_lcu::Credentials;

        use super::*;

        /// Riot as it is without a key. Built by hand, so a RIOT_API_KEY in
        /// the environment of whoever runs the tests changes nothing.
        fn without_key() -> Riot {
            Riot {
                key: None,
                platform_override: None,
                task: None,
                retry: false,
                unknown_server: false,
                rejected: false,
            }
        }

        fn client() -> LcuClient {
            LcuClient::new(Credentials::parse("LeagueClient:1:2:pw:https").unwrap()).unwrap()
        }

        fn key_and_server() -> Config {
            Config::parse("RIOT_API_KEY=RGAPI-test-key\nOXWARD_PLATFORM=euw1\n")
        }

        #[tokio::test]
        async fn a_new_key_turns_the_lookups_on() {
            let mut riot = without_key();
            assert_eq!(riot.status(), RiotStatus::NoKey);

            // With no client yet, the lookups wait for the connect.
            riot.reload(&key_and_server(), None).await;
            assert_eq!(riot.status(), RiotStatus::Starting);

            riot.reload(&key_and_server(), Some(&client())).await;
            assert!(matches!(riot.status(), RiotStatus::On(_)));
        }

        #[tokio::test]
        async fn a_rejected_key_gets_another_try() {
            let mut riot = without_key();
            riot.rejected = true;
            assert_eq!(riot.status(), RiotStatus::Rejected);

            riot.reload(&key_and_server(), Some(&client())).await;
            assert!(matches!(riot.status(), RiotStatus::On(_)));
            assert!(!riot.rejected);
        }

        #[tokio::test]
        async fn a_reload_starts_the_lookups_over() {
            let mut riot = without_key();
            riot.reload(&key_and_server(), Some(&client())).await;
            let first = riot.task.as_ref().unwrap().wanted.clone();

            riot.reload(&key_and_server(), Some(&client())).await;
            // The old task is gone (once the runtime has dropped it), and a
            // new one waits for somebody to want.
            tokio::task::yield_now().await;
            assert!(first.is_closed());
            assert!(riot.task.is_some());
        }

        #[tokio::test]
        async fn forgets_what_went_wrong_before() {
            let mut riot = without_key();
            riot.unknown_server = true;
            riot.retry = true;
            riot.reload(&key_and_server(), None).await;
            assert_eq!(riot.status(), RiotStatus::Starting);
            assert!(!riot.needs_retry());
        }
    }

    #[test]
    fn wants_nobody_when_everyone_is_hidden() {
        let mut session: Session = serde_json::from_str(SESSION_JSON).unwrap();
        for p in &mut session.my_team {
            p.name_visibility_type = "HIDDEN".into();
        }
        session.queue_id = 420;
        let wanted = Wanted::from_session(&session);
        assert!(wanted.players.is_empty());
        assert_eq!(wanted.queue, Some(420));
    }
}

//! Finished games, asked from the client's match history as a background task.
//!
//! The backend says over a `watch` channel which games ended, and they come back
//! over an `mpsc` channel. A game isn't there at once, so the task keeps asking
//! for a while. Once per client it also reads the client's own list, for the
//! games that were played while Oxward wasn't there.
//!
//! The post-game screens have the rest, and only while they are open. The client
//! has an event for the lanes but none for the LP, so the task asks for what is
//! still missing.
//!
//! The id of a game leads to all ten players, so the log never has one. The
//! errors of the client library leave it out as well.

use std::cmp::Reverse;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oxward_lcu::end_of_game::StatsBlock;
use oxward_lcu::match_history::{self, Game, Timeline};
use oxward_lcu::ranked::LpChange;
use oxward_lcu::{Credentials, Error, GameId, LcuClient};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::game_book::is_known;
use crate::played::{self, Account, Played};
use crate::rune_pages::in_time;

/// How long after a game its timeline may still come.
const RECENT: Duration = Duration::from_secs(15 * 60);

/// How often to ask for a game, and for how long. In tries and not in time, or
/// they would be used up while the PC sleeps.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// The wait between the first tries...
    pub first: Duration,
    /// ...of which there are this many...
    pub first_tries: u32,
    /// ...and after them.
    pub later: Duration,
    /// All tries together.
    pub tries: u32,
    /// How many times to ask for the timeline before passing on a game without
    /// one. It is still asked for after that.
    pub timeline_tries: u32,
    /// The wait between the first tries for what the post-game screens have:
    /// shorter, because those can close at any moment.
    pub screens: Duration,
}

impl Default for Pace {
    /// Every 3 seconds for a minute, then every 15: a quarter of an hour in all.
    fn default() -> Self {
        Self {
            first: Duration::from_secs(3),
            first_tries: 20,
            later: Duration::from_secs(15),
            tries: 76,
            timeline_tries: 20,
            screens: Duration::from_secs(2),
        }
    }
}

/// What to ask, and which client.
#[derive(Clone, Default)]
struct Wanted {
    client: Option<LcuClient>,
    account: Option<Account>,
    ask: Ask,
    /// A change in this alone doesn't start anything over.
    known: Known,
}

/// The games to ask for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    /// Those that ended.
    pub ended: Vec<GameId>,
    /// Those that are in, but without saying which of the ten is you.
    pub unclear: Vec<GameId>,
    /// What is missing of the post-game screens that are open.
    pub screens: Option<Screens>,
}

/// What the post-game screens of this game haven't said yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screens {
    pub game: GameId,
    /// Who played where.
    pub lanes: bool,
    /// What the game gave or cost.
    pub lp: bool,
}

/// The games that needn't come from the client's list.
#[derive(Clone, Debug, Default)]
pub struct Known {
    /// When the saved games started.
    pub starts: Vec<i64>,
    /// Those that Oxward saw being played. They are saved with more in them than
    /// the list can give.
    pub followed: Vec<GameId>,
}

/// What the task hands back.
#[derive(Debug)]
pub enum Arrived {
    /// A game that ended.
    Ended {
        id: GameId,
        game: Box<Game>,
        timeline: Option<Timeline>,
        /// False while the timeline may still come. Then the game comes again.
        complete: bool,
    },
    /// The client didn't have this game after all tries.
    GaveUp(GameId),
    /// Your number in a game that wasn't clear. `None` when the client's list
    /// doesn't have that game.
    Number(GameId, Option<i64>),
    /// Who played where in the game on the post-game screens.
    Lanes(StatsBlock),
    /// What that game gave or cost.
    Lp(LpChange),
    /// A game from the client's list that wasn't saved yet.
    Older(Box<Played>),
}

/// The match history side of the app.
pub struct History {
    wanted: watch::Sender<Wanted>,
    arrived: mpsc::Receiver<Arrived>,
    handle: JoinHandle<()>,
}

impl Drop for History {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl History {
    /// Starts the task. Needs a running tokio runtime. It stays idle until
    /// something is wanted.
    pub fn start() -> Self {
        Self::spawn(Pace::default())
    }

    /// With a `pace` of its own, for tests.
    pub(crate) fn spawn(pace: Pace) -> Self {
        let (wanted_tx, wanted_rx) = watch::channel(Wanted::default());
        let (arrived_tx, arrived_rx) = mpsc::channel(4);
        Self {
            wanted: wanted_tx,
            arrived: arrived_rx,
            handle: tokio::spawn(run(wanted_rx, arrived_tx, pace)),
        }
    }

    /// Asks `client` for these games of this account, and once for its list.
    /// Repeating the same request is free.
    pub fn want(
        &self,
        client: Option<&LcuClient>,
        account: Option<&Account>,
        ask: Ask,
        known: Known,
    ) {
        self.wanted.send_if_modified(|current| {
            current.known = known;
            // The same credentials are the same client.
            let same_client = current.client.as_ref().map(LcuClient::credentials)
                == client.map(LcuClient::credentials);
            if same_client && current.account.as_ref() == account && current.ask == ask {
                return false;
            }
            current.client = client.cloned();
            current.account = account.cloned();
            current.ask = ask;
            true
        });
    }

    /// The next game. Waits forever when there is none, so it can sit in a
    /// `select!`.
    pub async fn next(&mut self) -> Arrived {
        match self.arrived.recv().await {
            Some(arrived) => arrived,
            // The task ended, which it only does when this side is gone.
            None => std::future::pending().await,
        }
    }
}

/// When something else is wanted, the requests under way are dropped and the
/// task starts over. What was already passed on isn't asked for again.
async fn run(mut wanted: watch::Receiver<Wanted>, arrived: mpsc::Sender<Arrived>, pace: Pace) {
    // The client whose list has been read.
    let mut listed: Option<Credentials> = None;
    loop {
        let now = wanted.borrow_and_update().clone();
        let work = async {
            let (Some(client), Some(account)) = (&now.client, &now.account) else {
                return;
            };
            let list = async {
                if listed.as_ref() != Some(client.credentials())
                    && fill_in(client, account, &now.known, &arrived, pace).await
                {
                    listed = Some(client.credentials().clone());
                }
            };
            tokio::join!(
                look_up(client, &now.ask.ended, &arrived, pace),
                find_numbers(client, &now.ask.unclear, &arrived, pace),
                read_screens(client, now.ask.screens, &arrived, pace),
                list
            );
        };
        tokio::select! {
            changed = wanted.changed() => if changed.is_err() {
                return;
            },
            () = async { work.await; std::future::pending().await } => {}
        }
    }
}

/// A game that ended, and what the client has given of it so far.
struct Open {
    id: GameId,
    game: Option<Box<Game>>,
    /// How many times its timeline was asked for.
    timeline_tries: u32,
}

/// Asks for these games until they are all in, or the tries are used up.
async fn look_up(
    client: &LcuClient,
    ended: &[GameId],
    arrived: &mpsc::Sender<Arrived>,
    pace: Pace,
) {
    let mut open: Vec<Open> = ended
        .iter()
        .map(|&id| Open {
            id,
            game: None,
            timeline_tries: 0,
        })
        .collect();
    for round in 0..pace.tries {
        let mut still_open = Vec::new();
        for mut game in open {
            if !game.step(client, arrived, pace).await {
                still_open.push(game);
            }
        }
        open = still_open;
        if open.is_empty() {
            return;
        }
        let early = round < pace.first_tries;
        tokio::time::sleep(if early { pace.first } else { pace.later }).await;
    }
    for Open { id, game, .. } in open {
        let last = match game {
            Some(game) => Arrived::Ended {
                id,
                game,
                timeline: None,
                complete: true,
            },
            None => {
                info!("The client didn't give the game that ended.");
                Arrived::GaveUp(id)
            }
        };
        // Fails only when nobody is listening any more.
        let _ = arrived.send(last).await;
    }
}

impl Open {
    /// One try. True once the game and its timeline have been passed on.
    async fn step(
        &mut self,
        client: &LcuClient,
        arrived: &mpsc::Sender<Arrived>,
        pace: Pace,
    ) -> bool {
        if self.game.is_none() {
            let game = answer("the game", match_history::game(client, self.id)).await;
            self.game = game
                .filter(|game| !game.participants.is_empty())
                .map(Box::new);
        }
        let Some(game) = &self.game else {
            return false;
        };
        let timeline = answer("its timeline", match_history::timeline(client, self.id)).await;
        let timeline = timeline.filter(|timeline| !timeline.frames.is_empty());
        self.timeline_tries += 1;
        let complete = timeline.is_some();
        if complete || self.timeline_tries == pace.timeline_tries {
            let ended = Arrived::Ended {
                id: self.id,
                game: game.clone(),
                timeline,
                complete,
            };
            let _ = arrived.send(ended).await;
        }
        complete
    }
}

/// Finds out which player you are in these games: the client's list has only
/// your own row of each. It can lag behind, so this takes a few tries as well.
async fn find_numbers(
    client: &LcuClient,
    games: &[GameId],
    arrived: &mpsc::Sender<Arrived>,
    pace: Pace,
) {
    let mut open = games.to_vec();
    for round in 0..pace.first_tries {
        if open.is_empty() {
            return;
        }
        if round > 0 {
            tokio::time::sleep(pace.later).await;
        }
        let list = answer("the list of games", match_history::list(client)).await;
        for row in list.unwrap_or_default() {
            let Some(place) = open.iter().position(|id| *id == row.game_id) else {
                continue;
            };
            if let Some(you) = row.participants.first() {
                let id = open.swap_remove(place);
                let _ = arrived
                    .send(Arrived::Number(id, Some(you.participant_id)))
                    .await;
            }
        }
    }
    for id in open {
        let _ = arrived.send(Arrived::Number(id, None)).await;
    }
}

/// Asks for what is missing of the post-game screens. Once it is in, or when they
/// close, something else is wanted and this stops.
async fn read_screens(
    client: &LcuClient,
    missing: Option<Screens>,
    arrived: &mpsc::Sender<Arrived>,
    pace: Pace,
) {
    let Some(missing) = missing else {
        return;
    };
    let mut told = false;
    let mut not_read = |what: &str, e: anyhow::Error| {
        // Then the client changed, and once in the log is enough.
        if matches!(e.downcast_ref(), Some(Error::Json { .. })) && !told {
            told = true;
            warn!("could not read {what} on the post-game screens: {e:#}");
        } else {
            debug!("not yet {what}: {e:#}");
        }
    };
    for round in 0..pace.tries {
        // Either can still be of the game before.
        if missing.lanes {
            match in_time(StatsBlock::fetch(client)).await {
                Ok(Some(lanes)) if lanes.game_id == missing.game => {
                    let _ = arrived.send(Arrived::Lanes(lanes)).await;
                }
                Ok(_) => {}
                Err(e) => not_read("who played where", e),
            }
        }
        if missing.lp {
            match in_time(LpChange::fetch(client)).await {
                Ok(Some(lp)) if lp.game_id == missing.game => {
                    let _ = arrived.send(Arrived::Lp(lp)).await;
                }
                Ok(_) => {}
                Err(e) => not_read("the LP", e),
            }
        }
        let early = round < pace.first_tries;
        tokio::time::sleep(if early { pace.screens } else { pace.later }).await;
    }
}

/// Passes on the games of the client's list that aren't saved yet. False when
/// the list didn't come.
///
/// The newest first, because that is the one to look back at: the other way
/// round the view would go through all of them. A game that just ended comes
/// last, as it may have to wait for its timeline.
async fn fill_in(
    client: &LcuClient,
    account: &Account,
    known: &Known,
    arrived: &mpsc::Sender<Arrived>,
    pace: Pace,
) -> bool {
    let mut list = None;
    for _ in 0..pace.tries {
        list = answer("the list of games", match_history::list(client)).await;
        if list.is_some() {
            break;
        }
        tokio::time::sleep(pace.later).await;
    }
    let Some(mut list) = list else {
        return false;
    };
    list.retain(|game| {
        played::counts(game)
            && !is_known(&known.starts, game.game_creation)
            && !known.followed.contains(&game.game_id)
    });
    list.sort_by_key(|game| (just_ended(game), Reverse(game.game_creation)));
    let mut found = 0;
    for row in &list {
        let Some(game) = older(client, account, row, pace).await else {
            continue;
        };
        if arrived.send(Arrived::Older(Box::new(game))).await.is_err() {
            return false;
        }
        found += 1;
    }
    if found > 0 {
        info!("Found {found} games in the client's list that weren't saved yet.");
    }
    true
}

/// A game from the list, where `row` has only you in it. `None` when the client
/// can't give it now: then it is still in the list the next time.
async fn older(client: &LcuClient, account: &Account, row: &Game, pace: Pace) -> Option<Played> {
    let you = row.participants.first()?.participant_id;
    let game = answer("an older game", match_history::game(client, row.game_id)).await?;
    let you = game.participants.iter().find(|p| p.participant_id == you)?;
    // Of a game that just ended the timeline can still come, and once the game is
    // saved without one, that is for good.
    let tries = if just_ended(&game) { pace.tries } else { 1 };
    let mut timeline = None;
    for round in 0..tries {
        if round > 0 {
            tokio::time::sleep(pace.later).await;
        }
        timeline = match in_time(match_history::timeline(client, row.game_id)).await {
            Ok(timeline) => Some(timeline).filter(|timeline| !timeline.frames.is_empty()),
            Err(e) if is_not_found(&e) => None,
            Err(e) => {
                debug!("no timeline of an older game: {e:#}");
                return None;
            }
        };
        if timeline.is_some() {
            break;
        }
    }
    Some(Played::new(
        account.clone(),
        &game,
        timeline.as_ref(),
        you,
        None,
        None,
    ))
}

/// The client's answer, or `None` with a line in the log.
async fn answer<T>(what: &str, request: impl Future<Output = oxward_lcu::Result<T>>) -> Option<T> {
    in_time(request)
        .await
        .map_err(|e| debug!("not yet {what}: {e:#}"))
        .ok()
}

/// Whether the game ended so recently that more of it may still come.
fn just_ended(game: &Game) -> bool {
    let end = game.game_creation + game.game_duration * 1_000;
    let end = Duration::from_millis(u64::try_from(end).unwrap_or(0));
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().saturating_sub(end) < RECENT
}

fn is_not_found(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref(),
        Some(Error::Status { status, .. }) if status.as_u16() == 404
    )
}

#[cfg(test)]
mod tests {
    use oxward_lcu::{end_of_game, ranked};
    use serde_json::{Value, json};
    use tokio::time::timeout;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::played::samples::{self, account, with};

    const LIST: &str = "/lol-match-history/v1/products/lol/current-summoner/matches";
    const FIRST: i64 = 7_000_000_001;

    /// So fast that a test sees it give up.
    const PACE: Pace = Pace {
        first: Duration::from_millis(5),
        first_tries: 5,
        later: Duration::from_millis(10),
        tries: 12,
        timeline_tries: 3,
        screens: Duration::from_millis(5),
    };

    fn id(number: i64) -> GameId {
        GameId::new(number)
    }

    fn client_for(server: &MockServer, password: &str) -> LcuClient {
        let port = server.address().port();
        let lockfile = format!("LeagueClient:1:{port}:{password}:http");
        LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap()
    }

    fn game_path(number: i64) -> String {
        format!("/lol-match-history/v1/games/{number}")
    }

    fn timeline_path(number: i64) -> String {
        format!("/lol-match-history/v1/game-timelines/{number}")
    }

    fn ok(body: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_raw(body.to_owned(), "application/json")
    }

    async fn answer(server: &MockServer, at: &str, reply: ResponseTemplate) {
        Mock::given(path(at))
            .respond_with(reply)
            .mount(server)
            .await;
    }

    /// A client whose list has nothing in it.
    async fn server() -> MockServer {
        let server = MockServer::start().await;
        answer(&server, LIST, ok(r#"{"games": {"games": []}}"#)).await;
        server
    }

    async fn next(history: &mut History) -> Arrived {
        let arrived = timeout(Duration::from_secs(5), history.next()).await;
        arrived.expect("nothing arrived")
    }

    async fn nothing_more(history: &mut History) {
        let more = timeout(Duration::from_millis(60), history.next()).await;
        assert!(more.is_err(), "{more:?}");
    }

    /// How many times each path was asked for.
    async fn asked(server: &MockServer, at: &str) -> usize {
        let requests = server.received_requests().await.unwrap();
        requests.iter().filter(|r| r.url.path() == at).count()
    }

    /// Waits until a path was asked for this many times: how long that takes
    /// depends on how busy the PC is.
    async fn until_asked(server: &MockServer, at: &str, times: usize) {
        let enough = async {
            while asked(server, at).await < times {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waited = timeout(Duration::from_secs(5), enough).await;
        waited.expect("not asked often enough");
    }

    fn ended(games: &[i64]) -> Ask {
        Ask {
            ended: games.iter().copied().map(id).collect(),
            ..Ask::default()
        }
    }

    fn want(history: &History, client: &LcuClient, games: &[i64]) {
        history.want(
            Some(client),
            Some(&account()),
            ended(games),
            Known::default(),
        );
    }

    #[tokio::test]
    async fn keeps_asking_until_the_game_and_its_timeline_are_there() {
        let server = server().await;
        // Four times nothing, as right after a game.
        for at in [game_path(FIRST), timeline_path(FIRST)] {
            Mock::given(path(at))
                .respond_with(ResponseTemplate::new(404))
                .up_to_n_times(2)
                .mount(&server)
                .await;
        }
        answer(&server, &game_path(FIRST), ok(samples::GAME)).await;
        answer(&server, &timeline_path(FIRST), ok(samples::TIMELINE)).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        want(&history, &client, &[FIRST]);

        let Arrived::Ended {
            id: which,
            game,
            timeline,
            complete,
        } = next(&mut history).await
        else {
            panic!("another answer");
        };
        assert_eq!((which, game.participants.len()), (id(FIRST), 10));
        assert!(complete && timeline.unwrap().frames.len() == 5);
        // The game itself is asked for no more than needed.
        assert_eq!(asked(&server, &game_path(FIRST)).await, 3);
        nothing_more(&mut history).await;
        let before = server.received_requests().await.unwrap().len();
        // The same again is no reason to start over.
        want(&history, &client, &[FIRST]);
        nothing_more(&mut history).await;
        assert_eq!(server.received_requests().await.unwrap().len(), before);
    }

    #[tokio::test]
    async fn passes_on_a_game_whose_timeline_is_late_or_never_comes() {
        let server = server().await;
        answer(&server, &game_path(FIRST), ok(samples::GAME)).await;
        // No frames counts as no timeline.
        answer(&server, &timeline_path(FIRST), ok(r#"{"frames": []}"#)).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        want(&history, &client, &[FIRST]);
        let mut seen = Vec::new();
        for _ in 0..2 {
            match next(&mut history).await {
                Arrived::Ended {
                    timeline: None,
                    complete,
                    ..
                } => seen.push((complete, asked(&server, &timeline_path(FIRST)).await)),
                other => panic!("{other:?}"),
            }
        }
        let [(false, early), (true, late)] = seen[..] else {
            panic!("{seen:?}");
        };
        assert!(early >= 3 && late == 12, "{seen:?}");
        nothing_more(&mut history).await;
    }

    #[tokio::test]
    async fn says_so_when_a_game_never_comes() {
        let server = server().await;
        answer(&server, &game_path(FIRST), ok(samples::GAME)).await;
        answer(&server, &timeline_path(FIRST), ok(samples::TIMELINE)).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        // One that stays away doesn't hold up the other.
        want(&history, &client, &[5, FIRST]);
        assert!(matches!(next(&mut history).await, Arrived::Ended { .. }));
        match next(&mut history).await {
            Arrived::GaveUp(which) => assert_eq!(which, id(5)),
            other => panic!("{other:?}"),
        }
        assert_eq!(asked(&server, &game_path(5)).await, 12);
        nothing_more(&mut history).await;
        assert_eq!(asked(&server, &game_path(5)).await, 12, "it stopped");
    }

    #[tokio::test]
    async fn asks_nothing_without_a_client_or_an_account() {
        let server = server().await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        history.want(None, Some(&account()), ended(&[FIRST]), Known::default());
        history.want(Some(&client), None, ended(&[FIRST]), Known::default());
        nothing_more(&mut history).await;
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// The id of a game, when it started in minutes, and what is different.
    type Row<'a> = (i64, i64, &'a [(&'a str, Value)]);

    fn list(rows: &[Row]) -> String {
        let rows: Vec<Value> = rows
            .iter()
            .map(|(number, minutes, changes)| {
                let list = with(
                    include_str!("../../oxward-lcu/tests/fixtures/finished_game/list.json"),
                    &[],
                );
                let mut row = list["games"]["games"][0].clone();
                row["gameId"] = json!(number);
                row["gameCreation"] = json!(minutes * 60_000);
                for (place, value) in *changes {
                    *row.pointer_mut(place).unwrap() = value.clone();
                }
                row
            })
            .collect();
        json!({"games": {"games": rows}}).to_string()
    }

    /// The whole game that goes with a row of the list.
    async fn answer_game(server: &MockServer, number: i64, minutes: i64) {
        let changes = [
            ("/gameId", json!(number)),
            ("/gameCreation", json!(minutes * 60_000)),
        ];
        let game = with(samples::GAME, &changes).to_string();
        answer(server, &game_path(number), ok(&game)).await;
    }

    #[tokio::test]
    async fn finds_the_games_that_were_not_saved_yet() {
        let server = MockServer::start().await;
        let remake = "/participants/0/stats/gameEndedInEarlySurrender";
        // The newest first, like the client.
        let rows = list(&[
            (9, 90, &[]),
            (8, 80, &[("/gameMode", json!("CHERRY"))]),
            (7, 70, &[(remake, json!(true))]),
            (6, 60, &[("/gameType", json!("CUSTOM_GAME"))]),
            (5, 50, &[]),
            (4, 40, &[]),
            (3, 30, &[]),
            (2, 20, &[]),
        ]);
        // It doesn't answer at once.
        Mock::given(path(LIST))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        answer(&server, LIST, ok(&rows)).await;
        for (number, minutes) in [(9, 90), (5, 50), (4, 40), (3, 30), (2, 20)] {
            answer_game(&server, number, minutes).await;
        }
        answer(&server, &timeline_path(5), ok(samples::TIMELINE)).await;
        // One that is broken for now, and the rest without a timeline.
        answer(&server, &timeline_path(4), ResponseTemplate::new(500)).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        let known = Known {
            // Saved already, from another source with another clock.
            starts: vec![20 * 60_000 + 1_500],
            // Being looked up by its id.
            followed: vec![id(9)],
        };
        history.want(Some(&client), Some(&account()), Ask::default(), known);

        let mut found = Vec::new();
        for _ in 0..2 {
            match next(&mut history).await {
                Arrived::Older(played) => found.push(played),
                other => panic!("{other:?}"),
            }
        }
        nothing_more(&mut history).await;
        // The newest first: that is the one to look back at.
        let starts: Vec<i64> = found.iter().map(|p| p.start / 60_000).collect();
        assert_eq!(starts, [50, 30]);
        assert_eq!((found[0].minutes.len(), found[1].minutes.len()), (5, 0));
        assert_eq!((found[0].champion, found[0].opponent), (57, Some(28)));
        assert_eq!(found[0].account, account());
        for skipped in [9, 8, 7, 6, 2] {
            assert_eq!(asked(&server, &game_path(skipped)).await, 0, "{skipped}");
        }

        // Once per client, also after a game or a dropped connection.
        let lists = asked(&server, LIST).await;
        history.want(None, None, Ask::default(), Known::default());
        nothing_more(&mut history).await;
        want(&history, &client_for(&server, "pw"), &[]);
        nothing_more(&mut history).await;
        assert_eq!(asked(&server, LIST).await, lists);
        // Another client gets its turn.
        want(&history, &client_for(&server, "other"), &[]);
        assert!(matches!(next(&mut history).await, Arrived::Older(_)));
    }

    #[tokio::test]
    async fn a_list_that_never_came_is_asked_for_again_later() {
        let server = MockServer::start().await;
        Mock::given(path(LIST))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(12)
            .mount(&server)
            .await;
        answer(&server, LIST, ok(&list(&[(3, 30, &[])]))).await;
        answer_game(&server, 3, 30).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        want(&history, &client, &[]);
        until_asked(&server, LIST, 12).await;
        nothing_more(&mut history).await;
        assert_eq!(asked(&server, LIST).await, 12);
        // The next time something changes, such as when a game ends.
        want(&history, &client, &[FIRST]);
        assert!(matches!(next(&mut history).await, Arrived::Older(_)));
    }

    #[tokio::test]
    async fn a_game_that_just_ended_is_not_saved_without_its_timeline() {
        let server = MockServer::start().await;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let minutes = i64::try_from(now.as_secs() / 60).unwrap() - 5;
        let rows = list(&[(3, minutes, &[]), (2, 30, &[])]);
        answer(&server, LIST, ok(&rows)).await;
        answer_game(&server, 3, minutes).await;
        answer_game(&server, 2, 30).await;
        Mock::given(path(timeline_path(3)))
            .respond_with(ResponseTemplate::new(404))
            .up_to_n_times(4)
            .mount(&server)
            .await;
        answer(&server, &timeline_path(3), ok(samples::TIMELINE)).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        want(&history, &client, &[]);
        // And doesn't keep the others waiting.
        for (start, frames) in [(30, 0), (minutes, 5)] {
            match next(&mut history).await {
                Arrived::Older(played) => {
                    assert_eq!(
                        (played.start / 60_000, played.minutes.len()),
                        (start, frames)
                    );
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn finds_your_number_in_the_list() {
        let server = MockServer::start().await;
        // The list lags behind at first.
        Mock::given(path(LIST))
            .respond_with(ok(&list(&[])))
            .up_to_n_times(3)
            .mount(&server)
            .await;
        answer(&server, LIST, ok(&list(&[(3, 30, &[])]))).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        let games = vec![id(3), id(4)];
        let ask = Ask {
            unclear: games.clone(),
            ..Ask::default()
        };
        let known = Known {
            followed: games,
            ..Known::default()
        };
        history.want(Some(&client), Some(&account()), ask, known);
        let mut found = Vec::new();
        for _ in 0..2 {
            match next(&mut history).await {
                Arrived::Number(which, number) => found.push((which, number)),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(found, [(id(3), Some(2)), (id(4), None)]);
        nothing_more(&mut history).await;
    }

    #[tokio::test]
    async fn asks_for_what_the_post_game_screens_have_not_said() {
        let server = server().await;
        let lp = ranked::LP_CHANGE_PATH;
        let before = with(samples::LP, &[("/gameId", json!(5))]).to_string();
        // Nothing yet, and then still that of the game before.
        for reply in [ok("null"), ok(&before)] {
            let twice = Mock::given(path(lp)).respond_with(reply).up_to_n_times(2);
            twice.mount(&server).await;
        }
        answer(&server, lp, ok(samples::LP)).await;
        answer(&server, end_of_game::STATS_PATH, ok(samples::LANES)).await;
        let client = client_for(&server, "pw");
        let mut history = History::spawn(PACE);
        let missing = |lanes, lp| Ask {
            screens: Some(Screens {
                game: id(FIRST),
                lanes,
                lp,
            }),
            ..Ask::default()
        };
        let ask = |history: &History, ask| {
            history.want(Some(&client), Some(&account()), ask, Known::default());
        };
        ask(&history, missing(false, true));
        match next(&mut history).await {
            Arrived::Lp(lp) => assert_eq!(lp.league_points_delta, 21),
            other => panic!("{other:?}"),
        }
        assert!(asked(&server, lp).await >= 5);
        assert_eq!(asked(&server, end_of_game::STATS_PATH).await, 0);

        // And the lanes, for when Oxward missed their event.
        ask(&history, missing(true, false));
        loop {
            match next(&mut history).await {
                Arrived::Lanes(lanes) => break assert_eq!(lanes.players().count(), 10),
                // One more may have been on its way.
                Arrived::Lp(_) => {}
                other => panic!("{other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn another_game_does_not_wait_for_one_that_is_late() {
        let server = server().await;
        let client = client_for(&server, "pw");
        let slow = Pace {
            first: Duration::from_secs(60),
            ..PACE
        };
        let mut history = History::spawn(slow);
        want(&history, &client, &[5]);
        until_asked(&server, &game_path(5), 1).await;
        nothing_more(&mut history).await;
        answer(&server, &game_path(FIRST), ok(samples::GAME)).await;
        answer(&server, &timeline_path(FIRST), ok(samples::TIMELINE)).await;
        want(&history, &client, &[5, FIRST]);
        match next(&mut history).await {
            Arrived::Ended { id: which, .. } => assert_eq!(which, id(FIRST)),
            other => panic!("{other:?}"),
        }
        assert_eq!(asked(&server, &game_path(5)).await, 2, "another go");
    }

    #[test]
    fn asks_for_a_quarter_of_an_hour() {
        let pace = Pace::default();
        let later = pace.tries - pace.first_tries;
        let all = pace.first * pace.first_tries + pace.later * later;
        assert_eq!(all, Duration::from_secs(15 * 60));
        assert_eq!(pace.first * pace.timeline_tries, Duration::from_secs(60));
    }
}

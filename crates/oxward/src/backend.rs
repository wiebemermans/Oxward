//! The part of Oxward that talks to the outside: follows the League client
//! and runs the Riot lookups, keeps the [`State`], and hands a fresh
//! [`Snapshot`] to the view after every change. Views never call out
//! themselves.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use oxward_lcu::champ_select::{self, Champions, Session};
use oxward_lcu::connection::{self, ConnectionEvent, Options};
use oxward_lcu::end_of_game::StatsBlock;
use oxward_lcu::events::{
    CHAMP_SELECT_SESSION, CURRENT_SUMMONER, END_OF_GAME_STATS, GAMEFLOW_PHASE, GAMEFLOW_SESSION,
    LP_CHANGE,
};
use oxward_lcu::lockfile::INSTALL_DIR_ENV;
use oxward_lcu::ranked::LpChange;
use oxward_lcu::summoner::CurrentSummoner;
use oxward_lcu::{Credentials, Error, LcuClient, gameflow};
use oxward_riot::players::RiotId;
use oxward_ui::model::{Command, Snapshot};
use tokio::sync::mpsc::{Receiver, UnboundedReceiver};
use tracing::{debug, info, warn};

use crate::champion_cache;
use crate::config::Config;
use crate::game_book::{self, GameBook};
use crate::history::{self, Ask, History, Known};
use crate::icons::{Arrived, Icons};
use crate::live::Live;
use crate::paths;
use crate::played::{Account, Played};
use crate::recommended::Recommended;
use crate::riot::{Riot, Update};
use crate::rune_book;
use crate::rune_pages::RunePages;
use crate::state::{GAMEFLOW_PHASE_PATH, State};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// The client writes its lockfile before its API is ready to answer.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the client gets to say what it recommends before the window shows
/// your new champion without it. It takes some 10 ms.
const RECOMMENDED_WAIT: Duration = Duration::from_millis(50);

/// Reacts to the connection manager, the Riot lookups and the window's
/// `commands` until the connection manager stops, handing `publish` a
/// snapshot after each change. Commands stop coming when their sender is
/// dropped (the terminal has none); that doesn't end the loop.
pub async fn run(
    config: &Config,
    commands: UnboundedReceiver<Command>,
    publish: impl FnMut(Snapshot),
) {
    let mut options = Options::new([
        GAMEFLOW_PHASE,
        GAMEFLOW_SESSION,
        CHAMP_SELECT_SESSION,
        // Nothing reads what it says: after any event Oxward asks who is signed
        // in, for as long as it doesn't know.
        CURRENT_SUMMONER,
        END_OF_GAME_STATS,
        LP_CHANGE,
    ]);
    // The environment variable is already read; this adds `.env`.
    if let Some(dir) = config.get(INSTALL_DIR_ENV) {
        options.install_dir = PathBuf::from(dir);
    }
    let install_dir = options.install_dir.clone();
    let events = connection::watch(options);
    let file = |name| paths::config_dir().map(|dir| dir.join(name));
    let parts = Parts {
        game: Live::start(),
        runes: RunePages::load(file(rune_book::FILE_NAME)),
        history: History::start(),
        games: GameBook::load(file(game_book::FILE_NAME)),
    };
    run_with(config, commands, &install_dir, events, parts, publish).await;
}

/// What [`run_with`] works with, so tests can give their own.
struct Parts {
    /// The running game to ask.
    game: Live,
    /// The saved runes.
    runes: RunePages,
    history: History,
    /// The saved games.
    games: GameBook,
}

/// [`run`] with the client's events and its parts given.
async fn run_with(
    config: &Config,
    commands: UnboundedReceiver<Command>,
    install_dir: &Path,
    mut events: Receiver<ConnectionEvent>,
    parts: Parts,
    mut publish: impl FnMut(Snapshot),
) {
    let Parts {
        mut game,
        mut runes,
        mut history,
        mut games,
    } = parts;
    let mut state = State::new(Champions::default());
    let mut riot = Riot::from_config(config);
    let mut icons = Icons::start();
    let mut recommended = Recommended::default();
    // Which client the champion names were loaded from. Names only change
    // with a patch, so a reconnect to the same client keeps them.
    let mut loaded_for: Option<Credentials> = None;
    // The client of the current connection, to retry starting the Riot task.
    let mut lcu: Option<LcuClient> = None;
    let mut commands = Some(commands);

    state.set_riot(riot.status());
    publish(state.snapshot());
    loop {
        tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { return };
                match event {
                    ConnectionEvent::Connected(client) => {
                        if loaded_for.as_ref() != Some(client.credentials()) {
                            loaded_for = load_champions(install_dir, &client, &mut state).await;
                        }
                        riot.connected(&client).await;
                        state.connected();
                        catch_up(&client, &mut state).await;
                        lcu = Some(client);
                    }
                    ConnectionEvent::Event(event) => state.handle(&event),
                    ConnectionEvent::Disconnected => {
                        info!("League client closed. Waiting for it to start again...");
                        state.disconnected();
                        lcu = None;
                    }
                }
                if let Some(client) = &lcu {
                    // Reading the server can fail while the client boots; try
                    // again once there is somebody to look up.
                    if riot.needs_retry() && (state.in_champ_select() || state.wants_game()) {
                        riot.connected(client).await;
                    }
                    // The same goes for who is signed in, until someone is.
                    if state.needs_account() {
                        read_account(client, &mut state).await;
                    }
                }
            }
            update = riot.next_update() => match update {
                Update::Player(id, info) => state.player_info(id, *info),
                Update::Unavailable(id) => state.player_unavailable(id),
                Update::KeyRejected => {}
            },
            arrived = icons.next() => match arrived {
                Arrived::Icon(picture, icon) => state.icon(picture, icon),
                Arrived::Shop(shop) => state.set_shop(shop),
            },
            players = game.next() => state.game_players(players),
            arrived = history.next() => match arrived {
                history::Arrived::Ended { id, game, timeline, complete } => {
                    state.following().arrived(id, game, timeline, complete);
                }
                history::Arrived::GaveUp(id) => state.following().gave_up(id),
                history::Arrived::Number(id, number) => state.following().number(id, number),
                history::Arrived::Older(played) => save(&mut games, &mut state, *played),
            },
            () = runes.finished() => {}
            () = recommended.arrived() => {}
            command = next_command(&mut commands) => match command {
                Command::ReloadKey => {
                    riot.reload(&Config::load(), lcu.as_ref()).await;
                }
                Command::SaveRunes(id) => {
                    if let (Some(client), Some(champion)) = (&lcu, state.champion(id)) {
                        runes.save_current(client, champion);
                    }
                }
                Command::ImportRunes(id) => {
                    if let (Some(client), Some(champion)) = (&lcu, state.champion(id)) {
                        runes.import_saved(client, champion);
                    }
                }
                Command::ImportRecommended(id) => {
                    if let (Some(client), Some((champion, page))) = (&lcu, recommended.get(id)) {
                        runes.import(client, champion, page);
                    }
                }
                Command::OlderGame | Command::NewerGame => {
                    let older = command == Command::OlderGame;
                    state.go_to_game(older, |account, start| games.game(account, start));
                }
            },
        }
        for played in state.following().take_finished() {
            save(&mut games, &mut state, played);
        }
        if let Some(account) = state.needs_last_game().cloned() {
            let last = games.last(&account);
            state.set_last_game(account, last);
        }
        let account = state.account();
        let saved = account.map_or_else(Vec::new, |account| games.starts(account));
        state.set_saved(saved.clone());
        // Repeating a request is free, so these don't need to know what
        // changed.
        game.want(state.wants_game());
        want_games(&history, lcu.as_ref(), &mut state, saved);
        riot.want(state.wanted());
        icons.want(lcu.as_ref(), state.wanted_icons());
        state.set_riot(riot.status());
        if recommended.want(lcu.as_ref(), state.recommended_ask()) {
            // Two snapshots right after each other would make the window draw
            // twice, and wait for the screen in between.
            let _ = tokio::time::timeout(RECOMMENDED_WAIT, recommended.arrived()).await;
        }
        state.set_runes(runes.list(state.my_champion(), &recommended));
        publish(state.snapshot());
    }
}

/// Asks for the games that ended, and for those that were played while Oxward
/// wasn't there: that are not in `saved`, which says when the saved ones started.
fn want_games(history: &History, client: Option<&LcuClient>, state: &mut State, saved: Vec<i64>) {
    let account = state.account().cloned();
    let following = state.following();
    let (mut ask, mut known) = (Ask::default(), Known::default());
    if let Some(account) = &account {
        ask.ended = following.to_ask(account);
        ask.unclear = following.to_identify(account);
        known.starts = saved;
        known.followed = following.ids();
    }
    history.want(client, account.as_ref(), ask, known);
}

/// A failure costs this one game, at most until the client starts again: then
/// its list may still have it. It is shown all the same.
fn save(games: &mut GameBook, state: &mut State, played: Played) {
    match games.add(&played) {
        Ok(true) => info!(
            "Saved a game. {} in all.",
            games.starts(&played.account).len()
        ),
        Ok(false) => debug!("that game was saved already"),
        Err(e) => warn!("{e:#}"),
    }
    state.game_saved(played);
}

/// The next command from the window. Waits forever once the window's
/// sender is gone (or in the terminal, which has none), so it can sit in a
/// `select!` without spinning on a closed channel.
async fn next_command(commands: &mut Option<UnboundedReceiver<Command>>) -> Command {
    loop {
        let Some(receiver) = commands else {
            return std::future::pending().await;
        };
        match receiver.recv().await {
            Some(command) => return command,
            None => *commands = None,
        }
    }
}

/// Loads the champion names from this client, and returns the credentials
/// they were loaded for (`None`: try again at the next connect).
async fn load_champions(
    install_dir: &Path,
    client: &LcuClient,
    state: &mut State,
) -> Option<Credentials> {
    let result = wait_until_ready(install_dir, client.credentials(), || {
        Champions::fetch(client)
    })
    .await
    .context("could not load champion names from the client");
    match result {
        Ok(Some(champions)) => {
            debug!("Loaded {} champions.", champions.len());
            save_champion_names(&champions);
            state.set_champions(champions);
            Some(client.credentials().clone())
        }
        // The connection manager reports the disconnect next.
        Ok(None) => {
            debug!("The client closed before champion names loaded.");
            None
        }
        Err(e) => {
            // Show `#id` instead of names, and try again at the next connect.
            warn!("{e:#}. Champions will show as ids.");
            state.set_champions(Champions::default());
            None
        }
    }
}

/// Saves the names for replays, which have no client to ask. Best effort:
/// a replay only shows ids without them.
fn save_champion_names(champions: &Champions) {
    let Some(path) = champion_cache::default_path() else {
        return;
    };
    if let Err(e) = champion_cache::save(&path, champions) {
        debug!("could not save champion names: {e:#}");
    }
}

/// Asks the client who is signed in. Until someone is, it answers 404.
async fn read_account(client: &LcuClient, state: &mut State) {
    match CurrentSummoner::fetch(client).await {
        Ok(me) if !me.game_name.is_empty() && !me.tag_line.is_empty() => {
            let account = Account::of(&me.puuid);
            state.signed_in(RiotId::new(me.game_name, me.tag_line), account);
        }
        Ok(_) => debug!("the client didn't say who is signed in"),
        Err(e) => debug!("could not read who is signed in: {e}"),
    }
}

/// Reads the current phase, mode and champ select, which the event stream only
/// reports when they change.
async fn catch_up(client: &LcuClient, state: &mut State) {
    // A 404 outside a lobby.
    let flow = match client.get(gameflow::SESSION_PATH).await {
        Ok(flow) => Some(flow),
        Err(e) => {
            debug!("could not read the game mode: {e}");
            None
        }
    };
    let phase: String = match client.get(GAMEFLOW_PHASE_PATH).await {
        Ok(phase) => phase,
        Err(e) => {
            debug!("could not read the game phase: {e}");
            return;
        }
    };
    state.catch_up(flow, &phase);
    if state.on_post_game_screens() {
        read_post_game(client, state).await;
    }
    if phase == "ChampSelect" {
        match client.get::<Session>(champ_select::SESSION_PATH).await {
            Ok(session) => state.champ_select(session),
            Err(e) => debug!("could not read champ select: {e}"),
        }
    } else {
        // Its end is an event too, missed if the connection dropped then.
        state.end_champ_select();
    }
}

/// Reads what the client only has while its post-game screens are open.
async fn read_post_game(client: &LcuClient, state: &mut State) {
    let (lanes, lp) = tokio::join!(StatsBlock::fetch(client), LpChange::fetch(client));
    match lanes {
        Ok(Some(lanes)) => state.following().lanes(lanes),
        Ok(None) => {}
        Err(e) => debug!("could not read who played where: {e}"),
    }
    match lp {
        Ok(Some(lp)) => state.following().lp(lp),
        Ok(None) => {}
        Err(e) => debug!("could not read what the game gave: {e}"),
    }
}

/// Retries `request` while the freshly started client is still booting.
/// Gives up early with `Ok(None)` once that client's lockfile is gone or
/// replaced, instead of trying a closed client until the timeout.
async fn wait_until_ready<T, F, Fut>(
    install_dir: &Path,
    credentials: &Credentials,
    mut request: F,
) -> Result<Option<T>>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = oxward_lcu::Result<T>>,
{
    let deadline = tokio::time::Instant::now() + STARTUP_TIMEOUT;
    loop {
        match request().await {
            Ok(value) => return Ok(Some(value)),
            Err(_) if !still_running(install_dir, credentials) => return Ok(None),
            Err(e) if tokio::time::Instant::now() < deadline => {
                debug!("client not ready yet: {e}");
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Is the client with these credentials still the one in the lockfile? A
/// lockfile that can't be read right now (half written) counts as yes.
fn still_running(install_dir: &Path, credentials: &Credentials) -> bool {
    match Credentials::read_from(install_dir) {
        Ok(current) => current == *credentials,
        Err(Error::NotRunning(_)) => false,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use oxward_lcu::LcuEvent;
    use oxward_lcu::live::PLAYER_LIST_PATH;
    use oxward_ui::model::{OwnPage, RuneStatus};
    use serde_json::{Value, json};
    use tokio::sync::mpsc::unbounded_channel;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const LOCKFILE: &str = "LeagueClient:1:2:pw:https";

    #[tokio::test]
    async fn a_command_gets_a_fresh_snapshot_and_a_closed_channel_changes_nothing() {
        // A League folder without a lockfile: no client, and no network.
        let dir = tempfile::tempdir().unwrap();
        let config = Config::parse(&format!("{INSTALL_DIR_ENV}={}", dir.path().display()));
        let (command_sender, commands) = unbounded_channel();
        let (snapshots, mut published) = unbounded_channel();
        let backend = run(&config, commands, |snapshot| {
            let _ = snapshots.send(snapshot);
        });
        let window = async {
            let wait = Duration::from_secs(3);
            let first = tokio::time::timeout(wait, published.recv()).await;
            first.expect("a first snapshot");

            command_sender.send(Command::ReloadKey).unwrap();
            let after = tokio::time::timeout(wait, published.recv()).await;
            after.expect("a snapshot after the command");

            // The window's sender is gone. The backend carries on, quietly:
            // it neither ends nor publishes in a loop.
            drop(command_sender);
            let quiet = Duration::from_millis(100);
            assert!(tokio::time::timeout(quiet, published.recv()).await.is_err());
        };
        tokio::select! {
            () = backend => panic!("the backend ended"),
            () = window => {}
        }
    }

    #[tokio::test]
    async fn waits_for_commands_and_stops_listening_when_the_sender_is_gone() {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let mut commands = Some(receiver);
        sender.send(Command::ReloadKey).unwrap();
        assert_eq!(next_command(&mut commands).await, Command::ReloadKey);

        // Nothing sent: waits.
        let wait = Duration::from_millis(20);
        assert!(
            tokio::time::timeout(wait, next_command(&mut commands))
                .await
                .is_err()
        );

        // The sender is gone: waits too (instead of returning at once, which
        // would spin the loop), and lets go of the channel.
        drop(sender);
        assert!(
            tokio::time::timeout(wait, next_command(&mut commands))
                .await
                .is_err()
        );
        assert!(commands.is_none());
    }

    #[tokio::test]
    async fn catches_up_with_a_game_that_is_already_going_on() {
        let server = MockServer::start().await;
        let answer = async |at: &str, body: Value| {
            let reply = ResponseTemplate::new(200).set_body_json(body);
            Mock::given(path(at))
                .respond_with(reply)
                .mount(&server)
                .await;
        };
        let port = server.address().port();
        let lockfile = format!("LeagueClient:1:{port}:pw:http");
        let client = LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap();
        let mut state = State::new(Champions::default());
        state.connected();

        answer(GAMEFLOW_PHASE_PATH, json!("InProgress")).await;
        let session = json!({"gameData": {"queue": {"id": 450, "gameMode": "ARAM"}}});
        answer(gameflow::SESSION_PATH, session).await;
        catch_up(&client, &mut state).await;
        assert!(state.wants_game());

        // Nobody is signed in yet: 404, so it has to ask again.
        read_account(&client, &mut state).await;
        assert!(state.needs_account());
        let account = json!({"gameName": "Alice", "tagLine": "EUW1", "puuid": "p-alice"});
        answer("/lol-summoner/v1/current-summoner", account).await;
        read_account(&client, &mut state).await;
        assert!(!state.needs_account());
        assert_eq!(state.account(), Account::of("p-alice").as_ref());
    }

    #[tokio::test]
    async fn catching_up_ends_a_champ_select_whose_end_was_missed() {
        use serde_json::from_value;

        let server = MockServer::start().await;
        let phase = ResponseTemplate::new(200).set_body_json("InProgress");
        Mock::given(path(GAMEFLOW_PHASE_PATH))
            .respond_with(phase)
            .mount(&server)
            .await;
        let port = server.address().port();
        let lockfile = format!("LeagueClient:1:{port}:pw:http");
        let client = LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap();
        let mut state = State::new(Champions::default());
        state.connected();
        state.champ_select(from_value(json!({"myTeam": [{"cellId": 0}]})).unwrap());
        assert!(state.in_champ_select());

        catch_up(&client, &mut state).await;
        assert!(!state.in_champ_select());
    }

    /// Parts that save nothing.
    fn parts() -> Parts {
        Parts {
            game: Live::start(),
            runes: RunePages::load(None),
            history: History::start(),
            games: GameBook::load(None),
        }
    }

    /// The snapshots until one passes `wanted`.
    async fn until(
        published: &mut UnboundedReceiver<Snapshot>,
        wanted: impl Fn(&Snapshot) -> bool,
    ) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !wanted(&published.recv().await.expect("the backend ended")) {}
        })
        .await
        .expect("no such snapshot");
    }

    #[tokio::test]
    async fn follows_a_game_from_its_start_to_its_end() {
        let game = MockServer::start().await;
        // A hidden player, so there is nobody to look up.
        let players = json!([{"championName": "Ahri", "summonerName": "Ahri", "team": "ORDER"}]);
        Mock::given(path(PLAYER_LIST_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(players))
            .mount(&game)
            .await;
        let lcu = MockServer::start().await;
        // No champion names: an empty list, so nothing is saved. The rest is
        // a 404, so what follows comes from the events.
        Mock::given(path("/lol-game-data/assets/v1/champion-summary.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&lcu)
            .await;
        let port = lcu.address().port();
        let lockfile = format!("LeagueClient:1:{port}:pw:http");
        let lcu_client = LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (_command_sender, commands) = unbounded_channel();
        let (events, received) = tokio::sync::mpsc::channel(8);
        let (snapshots, mut published) = unbounded_channel();
        let live = Live::spawn(Some(game.uri()), Duration::from_millis(15));
        let config = Config::parse("");
        let publish = |snapshot| {
            let _ = snapshots.send(snapshot);
        };
        let parts = Parts {
            game: live,
            ..parts()
        };
        let backend = run_with(&config, commands, dir.path(), received, parts, publish);
        let client = async {
            events
                .send(ConnectionEvent::Connected(lcu_client))
                .await
                .unwrap();
            let push = async |uri: &str, data: Value| {
                let event = LcuEvent {
                    uri: uri.to_owned(),
                    event_type: "Update".to_owned(),
                    data,
                };
                events.send(ConnectionEvent::Event(event)).await.unwrap();
            };

            let flow = json!({"gameData": {"queue": {"id": 450, "gameMode": "ARAM"}}});
            push(gameflow::SESSION_PATH, flow).await;
            push(GAMEFLOW_PHASE_PATH, json!("InProgress")).await;
            until(&mut published, |s| s.game.is_some()).await;

            push(GAMEFLOW_PHASE_PATH, json!("Lobby")).await;
            until(&mut published, |s| s.game.is_none()).await;
            // The game isn't asked any more, give or take a request under way.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let requests = game.received_requests().await.unwrap().len();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(game.received_requests().await.unwrap().len(), requests);
        };
        // Bounded, so a broken backend fails the test instead of hanging it.
        tokio::select! {
            () = backend => panic!("the backend ended"),
            done = tokio::time::timeout(Duration::from_secs(20), client) => {
                done.expect("the backend didn't get that far");
            }
        }
    }

    #[tokio::test]
    async fn saves_and_imports_runes_in_champ_select() {
        const PAGES: &str = "/lol-perks/v1/pages";
        let lcu = MockServer::start().await;
        let answer = async |verb: &str, at: &str, body: Value| {
            Mock::given(method(verb))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&lcu)
                .await;
        };
        let names = "/lol-game-data/assets/v1/champion-summary.json";
        answer("GET", names, json!([])).await;
        let selected = json!({
            "id": 1, "name": "Mine",
            "primaryStyleId": 8100, "subStyleId": 8000, "selectedPerkIds": [1, 2, 3],
        });
        answer("GET", "/lol-perks/v1/currentpage", selected).await;
        answer("GET", PAGES, json!([])).await;
        let inventory = json!({"canAddCustomPage": true});
        answer("GET", "/lol-perks/v1/inventory", inventory).await;
        answer("POST", PAGES, json!({})).await;
        let port = lcu.address().port();
        let lockfile = format!("LeagueClient:1:{port}:pw:http");
        let lcu_client = LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(rune_book::FILE_NAME);
        let (command_sender, commands) = unbounded_channel();
        let (events, received) = tokio::sync::mpsc::channel(8);
        let (snapshots, mut published) = unbounded_channel();
        let config = Config::parse("");
        let publish = |snapshot| {
            let _ = snapshots.send(snapshot);
        };
        let parts = Parts {
            runes: RunePages::load(Some(file.clone())),
            ..parts()
        };
        let backend = run_with(&config, commands, dir.path(), received, parts, publish);
        let client = async {
            events
                .send(ConnectionEvent::Connected(lcu_client))
                .await
                .unwrap();
            let session = json!({
                "localPlayerCellId": 1,
                "myTeam": [{"cellId": 0, "championId": 222}, {"cellId": 1, "championId": 103}],
            });
            let event = |event_type: &str, data: Value| {
                ConnectionEvent::Event(LcuEvent {
                    uri: champ_select::SESSION_PATH.to_owned(),
                    event_type: event_type.to_owned(),
                    data,
                })
            };
            events.send(event("Update", session)).await.unwrap();
            let line = |s: &Snapshot| {
                let list = s.runes.as_ref()?;
                let saved = list.own != OwnPage::Missing;
                Some((list.champion.id, saved, list.status))
            };
            until(&mut published, |s| {
                line(s) == Some((103, false, RuneStatus::Idle))
            })
            .await;

            command_sender.send(Command::SaveRunes(103)).unwrap();
            until(&mut published, |s| {
                line(s) == Some((103, true, RuneStatus::Saved))
            })
            .await;
            assert!(file.exists());

            command_sender.send(Command::SaveRunes(103)).unwrap();
            until(&mut published, |s| {
                line(s) == Some((103, true, RuneStatus::AlreadySaved))
            })
            .await;

            command_sender.send(Command::ImportRunes(103)).unwrap();
            until(&mut published, |s| {
                line(s) == Some((103, true, RuneStatus::Imported))
            })
            .await;

            // The buttons go with champ select.
            events.send(event("Delete", Value::Null)).await.unwrap();
            until(&mut published, |s| s.runes.is_none()).await;
        };
        tokio::select! {
            () = backend => panic!("the backend ended"),
            done = tokio::time::timeout(Duration::from_secs(20), client) => {
                done.expect("the backend didn't get that far");
            }
        }
        let requests = lcu.received_requests().await.unwrap();
        let posted = requests.iter().find(|r| r.method.as_str() == "POST");
        let page: Value = serde_json::from_slice(&posted.unwrap().body).unwrap();
        assert_eq!(page["selectedPerkIds"], json!([1, 2, 3]));
        assert_eq!(page["current"], json!(true));
    }

    #[tokio::test]
    async fn shows_and_imports_the_runes_league_recommends() {
        const PAGES: &str = "/lol-perks/v1/pages";
        let lcu = MockServer::start().await;
        let answer = async |verb: &str, at: &str, body: Value| {
            Mock::given(method(verb))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&lcu)
                .await;
        };
        let names = "/lol-game-data/assets/v1/champion-summary.json";
        answer("GET", names, json!([])).await;
        let trees = json!([{"id": 8100, "name": "Domination"}, {"id": 8200, "name": "Sorcery"}]);
        answer("GET", "/lol-perks/v1/styles", trees).await;
        // The client is slow for champion 1.
        for (champion, keystone, delay) in [(103, 1, 0), (222, 5, 0), (1, 7, 300)] {
            let at = format!(
                "/lol-perks/v1/recommended-pages/champion/{champion}/position/UTILITY/map/11"
            );
            let page = json!({
                "position": "UTILITY", "primaryPerkStyleId": 8100, "secondaryPerkStyleId": 8200,
                "perks": [
                    {"id": keystone, "name": format!("Rune {keystone}"), "styleId": 8100},
                    {"id": 2, "name": "Rune 2", "styleId": 8200},
                    {"id": 3, "name": "Shard", "styleId": 8400, "slotType": "kStatMod"},
                ],
            });
            let reply = ResponseTemplate::new(200).set_body_json(json!([page]));
            Mock::given(path(at))
                .respond_with(reply.set_delay(Duration::from_millis(delay)))
                .mount(&lcu)
                .await;
        }
        answer("GET", PAGES, json!([])).await;
        let inventory = json!({"canAddCustomPage": true});
        answer("GET", "/lol-perks/v1/inventory", inventory).await;
        answer("POST", PAGES, json!({})).await;
        let port = lcu.address().port();
        let lockfile = format!("LeagueClient:1:{port}:pw:http");
        let lcu_client = LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (command_sender, commands) = unbounded_channel();
        let (events, received) = tokio::sync::mpsc::channel(8);
        let (snapshots, mut published) = unbounded_channel();
        let config = Config::parse("");
        let publish = |snapshot| {
            let _ = snapshots.send(snapshot);
        };
        let backend = run_with(&config, commands, dir.path(), received, parts(), publish);
        /// The champion on the rune line, and the page under it once the
        /// client has answered.
        fn on_screen(snapshot: &Snapshot) -> Option<(i64, Option<(u64, String)>)> {
            let line = snapshot.runes.as_ref()?;
            let page = line.recommended.as_ref().and_then(|pages| pages.first());
            let page = page.map(|page| (page.id, page.names.keystone().to_owned()));
            Some((line.champion.id, page))
        }
        let client = async {
            events
                .send(ConnectionEvent::Connected(lcu_client))
                .await
                .unwrap();
            let push = async |uri: &str, data: Value| {
                let event = LcuEvent {
                    uri: uri.to_owned(),
                    event_type: "Update".to_owned(),
                    data,
                };
                events.send(ConnectionEvent::Event(event)).await.unwrap();
            };
            let pick = |champion: i64| {
                json!({
                    "localPlayerCellId": 1,
                    "myTeam": [{"cellId": 1, "championId": champion, "assignedPosition": "utility"}],
                })
            };
            push(gameflow::SESSION_PATH, json!({"map": {"id": 11}})).await;
            push(champ_select::SESSION_PATH, pick(222)).await;
            let jinx = Some((222, Some((0, "Rune 5".to_owned()))));
            until(&mut published, |s| on_screen(s) == jinx).await;
            // The window doesn't wait for a slow client.
            push(champ_select::SESSION_PATH, pick(1)).await;
            until(&mut published, |s| on_screen(s) == Some((1, None))).await;
            let annie = Some((1, Some((1, "Rune 7".to_owned()))));
            until(&mut published, |s| on_screen(s) == annie).await;
            push(champ_select::SESSION_PATH, pick(103)).await;
            // No snapshot has one champion with the pages of another.
            let ahri = Some((103, Some((2, "Rune 1".to_owned()))));
            until(&mut published, |s| {
                let shown = on_screen(s);
                assert!(
                    shown == annie || shown == Some((103, None)) || shown == ahri,
                    "{shown:?}"
                );
                shown == ahri
            })
            .await;

            // A click on the button of a page that is gone does nothing.
            command_sender.send(Command::ImportRecommended(1)).unwrap();
            command_sender.send(Command::ImportRecommended(2)).unwrap();
            until(&mut published, |s| {
                s.runes.as_ref().map(|r| r.status) == Some(RuneStatus::Imported)
            })
            .await;
        };
        tokio::select! {
            () = backend => panic!("the backend ended"),
            done = tokio::time::timeout(Duration::from_secs(20), client) => {
                done.expect("the backend didn't get that far");
            }
        }
        let requests = lcu.received_requests().await.unwrap();
        let posted: Vec<Value> = requests
            .iter()
            .filter(|r| r.method.as_str() == "POST")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        // No names are loaded, so the page has the champion's number.
        let page = json!({
            "name": "Oxward: #103", "primaryStyleId": 8100, "subStyleId": 8200,
            "selectedPerkIds": [1, 2, 3], "current": true,
        });
        assert_eq!(posted, [page]);
    }

    fn failing() -> std::future::Ready<oxward_lcu::Result<()>> {
        std::future::ready(Err(Error::LockfileFormat("port")))
    }

    #[tokio::test]
    async fn stops_waiting_when_the_lockfile_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = Credentials::parse(LOCKFILE).unwrap();
        let result = wait_until_ready(dir.path(), &credentials, failing).await;
        assert!(matches!(result, Ok(None)));
    }

    #[tokio::test]
    async fn stops_waiting_when_another_client_started() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lockfile"), "LeagueClient:9:3:other:https").unwrap();
        let credentials = Credentials::parse(LOCKFILE).unwrap();
        let result = wait_until_ready(dir.path(), &credentials, failing).await;
        assert!(matches!(result, Ok(None)));
    }

    #[tokio::test]
    async fn returns_the_value_once_the_client_answers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lockfile"), LOCKFILE).unwrap();
        let credentials = Credentials::parse(LOCKFILE).unwrap();
        let result = wait_until_ready(dir.path(), &credentials, || async { Ok(7) }).await;
        assert_eq!(result.unwrap(), Some(7));
    }

    #[test]
    fn a_half_written_lockfile_counts_as_running() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lockfile"), "LeagueCli").unwrap();
        let credentials = Credentials::parse(LOCKFILE).unwrap();
        assert!(still_running(dir.path(), &credentials));
    }

    /// From the events of a fake client to the file with the games.
    mod saving_games {
        use std::cell::RefCell;
        use std::future::Future;

        use oxward_lcu::{end_of_game, ranked};
        use tokio::sync::mpsc::{Sender, UnboundedSender};

        use super::*;
        use crate::history::Pace;
        use crate::played::samples;

        const GAME: &str = "/lol-match-history/v1/games/7000000001";
        const TIMELINE: &str = "/lol-match-history/v1/game-timelines/7000000001";
        const LIST: &str = "/lol-match-history/v1/products/lol/current-summoner/matches";
        const SIGNED_IN: &str = "/lol-summoner/v1/current-summoner";
        const ME: &str = r#"{"gameName": "Player2", "tagLine": "TAG2", "puuid": "puuid-2"}"#;

        /// A fake client, the folder with Oxward's file, and what is on screen.
        struct Client {
            server: MockServer,
            dir: tempfile::TempDir,
            screen: RefCell<Snapshot>,
        }

        impl Client {
            /// Signed in, with an empty list of games. Everything else is a 404
            /// until it gets an answer.
            async fn new() -> Self {
                let client = Self::signed_out().await;
                client.answers(SIGNED_IN, ME).await;
                client
            }

            /// The same, before anybody is signed in.
            async fn signed_out() -> Self {
                let client = Self {
                    server: MockServer::start().await,
                    dir: tempfile::tempdir().unwrap(),
                    screen: RefCell::default(),
                };
                let names = "/lol-game-data/assets/v1/champion-summary.json";
                client.answers(names, "[]").await;
                client
            }

            async fn answers(&self, at: &str, body: &str) {
                let reply = ResponseTemplate::new(200);
                Mock::given(path(at))
                    .respond_with(reply.set_body_raw(body.to_owned(), "application/json"))
                    .mount(&self.server)
                    .await;
            }

            async fn has_the_game(&self) {
                self.answers(GAME, samples::GAME).await;
                self.answers(TIMELINE, samples::TIMELINE).await;
            }

            fn file(&self) -> PathBuf {
                self.dir.path().join(game_book::FILE_NAME)
            }

            fn games(&self) -> Vec<Played> {
                let text = std::fs::read_to_string(self.file()).unwrap_or_default();
                let lines = text.lines();
                lines
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect()
            }

            /// Waits until there are this many games in the file, and sees that
            /// it stays at that.
            async fn saves(&self, count: usize) -> Vec<Played> {
                let enough = async {
                    while self.games().len() < count {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                };
                let waited = tokio::time::timeout(Duration::from_secs(5), enough).await;
                waited.expect("too few games in the file");
                tokio::time::sleep(Duration::from_millis(50)).await;
                let games = self.games();
                assert_eq!(games.len(), count);
                games
            }

            fn connection(&self, password: &str) -> ConnectionEvent {
                let port = self.server.address().port();
                let lockfile = format!("LeagueClient:1:{port}:{password}:http");
                let credentials = Credentials::parse(&lockfile).unwrap();
                ConnectionEvent::Connected(LcuClient::new(credentials).unwrap())
            }

            /// Runs the backend while `session` plays.
            async fn plays<F: Future>(&self, session: impl FnOnce(Events) -> F) {
                let pace = Pace {
                    first: Duration::from_millis(5),
                    later: Duration::from_millis(5),
                    ..Pace::default()
                };
                let parts = Parts {
                    history: History::spawn(pace),
                    games: GameBook::load(Some(self.file())),
                    ..parts()
                };
                let (clicks, commands) = unbounded_channel();
                let (client, received) = tokio::sync::mpsc::channel(8);
                let config = Config::parse("");
                let dir = self.dir.path();
                let publish = |snapshot| *self.screen.borrow_mut() = snapshot;
                let backend = run_with(&config, commands, dir, received, parts, publish);
                let session = session(Events { client, clicks });
                tokio::select! {
                    () = backend => panic!("the backend ended"),
                    done = tokio::time::timeout(Duration::from_secs(20), session) => {
                        done.expect("the session took too long");
                    }
                }
            }

            /// Waits for a look back at the game of so many games ago, and says
            /// how long that one took.
            async fn looks_back(&self, games_ago: usize) -> u64 {
                let shown = async {
                    loop {
                        if let Some(review) = &self.screen.borrow().review
                            && review.games_ago == games_ago
                        {
                            return review.length.as_secs();
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                };
                let waited = tokio::time::timeout(Duration::from_secs(5), shown).await;
                waited.expect("no such look back on screen")
            }
        }

        struct Events {
            client: Sender<ConnectionEvent>,
            clicks: UnboundedSender<Command>,
        }

        impl Events {
            async fn send(&self, event: ConnectionEvent) {
                self.client.send(event).await.unwrap();
            }

            async fn push(&self, uri: &str, data: &str) {
                let event = LcuEvent {
                    uri: uri.to_owned(),
                    event_type: "Update".to_owned(),
                    data: serde_json::from_str(data).unwrap(),
                };
                self.send(ConnectionEvent::Event(event)).await;
            }

            async fn phase(&self, phase: &str) {
                self.push(GAMEFLOW_PHASE_PATH, &format!("{phase:?}")).await;
            }

            async fn game_starts(&self) {
                self.push(gameflow::SESSION_PATH, &flow(7_000_000_001))
                    .await;
                self.phase("InProgress").await;
            }
        }

        fn flow(id: i64) -> String {
            json!({"gameData": {
                "gameId": id, "queue": {"id": 440, "gameMode": "CLASSIC"},
            }})
            .to_string()
        }

        #[tokio::test]
        async fn a_ranked_game_is_saved_with_all_there_is() {
            let client = Client::new().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.game_starts().await;
                    events.phase("WaitingForStats").await;
                    events.phase("PreEndOfGame").await;
                    events.push(end_of_game::STATS_PATH, samples::LANES).await;
                    events.push(ranked::LP_CHANGE_PATH, samples::LP).await;
                    // The match history is the last to have it.
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    assert!(client.games().is_empty());
                    client.has_the_game().await;
                    let games = client.saves(1).await;
                    assert_eq!((games[0].champion, games[0].opponent), (57, Some(28)));
                    assert_eq!(games[0].rank.as_ref().unwrap().lp, 84);
                    assert_eq!(games[0].minutes.len(), 5);

                    events.push(end_of_game::STATS_PATH, "null").await;
                    events.phase("Lobby").await;
                    client.saves(1).await;
                })
                .await;
        }

        #[tokio::test]
        async fn play_again_at_once_still_saves_the_game() {
            let client = Client::new().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.game_starts().await;
                    for phase in ["WaitingForStats", "Lobby", "Matchmaking", "ChampSelect"] {
                        events.phase(phase).await;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    client.has_the_game().await;
                    // Nobody said who you are: no scoreboard and no screens. Nor
                    // does the list of this client.
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    assert!(client.games().is_empty());
                    // The next client has it in its list, with your row.
                    client.answers(LIST, &with_one_game()).await;
                    events.send(ConnectionEvent::Disconnected).await;
                    events.send(client.connection("next")).await;
                    let games = client.saves(1).await;
                    assert_eq!((games[0].champion, games[0].rank.as_ref()), (57, None));
                })
                .await;
        }

        /// The client's list with the game of the samples in it.
        fn with_one_game() -> String {
            let list: Value = serde_json::from_str(include_str!(
                "../../oxward-lcu/tests/fixtures/finished_game/list.json"
            ))
            .unwrap();
            let game = list["games"]["games"][0].clone();
            json!({"games": {"games": [game]}}).to_string()
        }

        #[tokio::test]
        async fn the_list_says_which_player_you_are_when_nothing_else_does() {
            let client = Client::new().await;
            client.has_the_game().await;
            client.answers(LIST, r#"{"games": {"games": []}}"#).await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.game_starts().await;
                    events.phase("WaitingForStats").await;
                    events.push(ranked::LP_CHANGE_PATH, samples::LP).await;
                    events.phase("Lobby").await;
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    assert!(client.games().is_empty());
                    // The list lagged behind.
                    client.server.reset().await;
                    client.has_the_game().await;
                    client.answers(LIST, &with_one_game()).await;
                    let games = client.saves(1).await;
                    assert_eq!(games[0].champion, 57);
                    assert_eq!(games[0].rank.as_ref().unwrap().change, 21);
                })
                .await;
        }

        #[tokio::test]
        async fn starting_on_the_post_game_screens_is_in_time() {
            let client = Client::new().await;
            for (at, body) in [
                (GAMEFLOW_PHASE_PATH, r#""EndOfGame""#),
                (gameflow::SESSION_PATH, &flow(7_000_000_001)),
                (end_of_game::STATS_PATH, samples::LANES),
                (ranked::LP_CHANGE_PATH, samples::LP),
                // It is in the list as well, but without the rank.
                (LIST, &with_one_game()),
            ] {
                client.answers(at, body).await;
            }
            client.has_the_game().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    let games = client.saves(1).await;
                    assert_eq!(games[0].rank.as_ref().unwrap().change, 21);
                    assert_eq!(games[0].opponent, Some(28));
                })
                .await;
            // The next Oxward knows that it is there.
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    client.saves(1).await;
                })
                .await;
        }

        #[tokio::test]
        async fn closing_the_client_saves_what_is_there() {
            let client = Client::new().await;
            client.has_the_game().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.game_starts().await;
                    events.phase("PreEndOfGame").await;
                    events.push(end_of_game::STATS_PATH, samples::LANES).await;
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    assert!(client.games().is_empty(), "the LP may still come");
                    events.send(ConnectionEvent::Disconnected).await;
                    let games = client.saves(1).await;
                    assert_eq!(
                        (games[0].opponent, games[0].rank.as_ref()),
                        (Some(28), None)
                    );
                })
                .await;
        }

        #[tokio::test]
        async fn a_game_that_is_late_goes_to_the_account_that_played_it() {
            let client = Client::new().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.game_starts().await;
                    events.phase("PreEndOfGame").await;
                    events.push(end_of_game::STATS_PATH, samples::LANES).await;
                    events.push(ranked::LP_CHANGE_PATH, samples::LP).await;
                    events.send(ConnectionEvent::Disconnected).await;

                    // Somebody else signs in, on a client that has the game.
                    let other = Client::signed_out().await;
                    let they = r#"{"gameName": "Player9", "tagLine": "T", "puuid": "puuid-9"}"#;
                    other.answers(SIGNED_IN, they).await;
                    other.has_the_game().await;
                    events.send(other.connection("pw")).await;
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    assert!(client.games().is_empty());
                    events.send(ConnectionEvent::Disconnected).await;

                    // And back to the first one.
                    client.has_the_game().await;
                    events.send(client.connection("again")).await;
                    let games = client.saves(1).await;
                    assert_eq!(games[0].account, samples::account());
                    assert_eq!(games[0].rank.as_ref().unwrap().lp, 84);
                })
                .await;
        }

        #[tokio::test]
        async fn the_first_start_adds_the_games_the_client_still_has() {
            let client = Client::new().await;
            client.answers(LIST, &with_one_game()).await;
            client.has_the_game().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.phase("ChampSelect").await;
                    let games = client.saves(1).await;
                    assert_eq!(
                        (games[0].start, games[0].role.as_str()),
                        (1_700_000_000_000, "JUNGLE")
                    );
                    assert!(games[0].rank.is_none());
                })
                .await;
        }

        #[tokio::test]
        async fn two_games_can_end_before_the_first_one_is_there() {
            let client = Client::new().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.game_starts().await;
                    events.phase("EndOfGame").await;
                    events.push(end_of_game::STATS_PATH, samples::LANES).await;
                    // Straight into the next one.
                    let second = |text: &str| text.replace("7000000001", "7000000002");
                    let session = flow(7_000_000_002);
                    events.push(gameflow::SESSION_PATH, &session).await;
                    events.phase("InProgress").await;
                    events.phase("EndOfGame").await;
                    let lanes = second(samples::LANES);
                    events.push(end_of_game::STATS_PATH, &lanes).await;
                    events.phase("Lobby").await;
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    assert!(client.games().is_empty());

                    let changes = [
                        ("/gameId", json!(7_000_000_002_i64)),
                        ("/gameCreation", json!(1_700_003_600_000_i64)),
                        ("/gameDuration", json!(1_234)),
                    ];
                    let game = samples::with(samples::GAME, &changes).to_string();
                    client.answers(&second(GAME), &game).await;
                    client.answers(&second(TIMELINE), samples::TIMELINE).await;
                    assert_eq!(client.looks_back(0).await, 1_234);
                    client.saves(1).await;
                    // The first one is saved as well, and doesn't take its place.
                    client.has_the_game().await;
                    let games = client.saves(2).await;
                    assert!(games.iter().all(|game| game.opponent == Some(28)));
                    assert_eq!(client.looks_back(0).await, 1_234);
                })
                .await;
        }

        #[tokio::test]
        async fn the_arrows_go_through_the_games_in_the_file() {
            let client = Client::new().await;
            let mut book = GameBook::load(Some(client.file()));
            for (start, seconds) in [(1, 100), (3, 300), (2, 200)] {
                let game = Played {
                    account: samples::account(),
                    start: start * 3_600_000,
                    seconds,
                    champion: 57,
                    ..Played::default()
                };
                book.add(&game).unwrap();
            }
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    events.phase("Lobby").await;
                    assert_eq!(client.looks_back(0).await, 300);
                    events.clicks.send(Command::OlderGame).unwrap();
                    assert_eq!(client.looks_back(1).await, 200);
                    events.clicks.send(Command::OlderGame).unwrap();
                    assert_eq!(client.looks_back(2).await, 100);
                    for games_ago in [1, 0] {
                        events.clicks.send(Command::NewerGame).unwrap();
                        client.looks_back(games_ago).await;
                    }
                })
                .await;
        }

        #[tokio::test]
        async fn waits_for_somebody_to_sign_in() {
            let client = Client::signed_out().await;
            client.answers(LIST, &with_one_game()).await;
            client.has_the_game().await;
            client
                .plays(async |events: Events| {
                    events.send(client.connection("pw")).await;
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    assert!(client.games().is_empty());
                    client.answers(SIGNED_IN, ME).await;
                    // The only thing that the client has to say about it.
                    events.push(SIGNED_IN, ME).await;
                    client.saves(1).await;
                })
                .await;
        }
    }
}

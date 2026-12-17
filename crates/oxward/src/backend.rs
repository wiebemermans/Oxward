//! The part of Oxward that talks to the outside: follows the League client
//! and runs the Riot lookups, keeps the [`State`], and hands a fresh
//! [`Snapshot`] to the view after every change. Views never call out
//! themselves.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use oxward_lcu::champ_select::{self, Champions, Session};
use oxward_lcu::connection::{self, ConnectionEvent, Options};
use oxward_lcu::events::{CHAMP_SELECT_SESSION, GAMEFLOW_PHASE};
use oxward_lcu::lockfile::INSTALL_DIR_ENV;
use oxward_lcu::{Credentials, Error, LcuClient};
use oxward_ui::model::Snapshot;
use tracing::{debug, info, warn};

use crate::champion_cache;
use crate::config::Config;
use crate::riot::{Riot, Update};
use crate::state::{GAMEFLOW_PHASE_PATH, State};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// The client writes its lockfile before its API is ready to answer.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

/// Reacts to the connection manager and the Riot lookups until the
/// connection manager stops, handing `publish` a snapshot after each
/// change.
pub async fn run(config: &Config, mut publish: impl FnMut(Snapshot)) {
    let mut options = Options::new([GAMEFLOW_PHASE, CHAMP_SELECT_SESSION]);
    // The environment variable is already read; this adds `.env`.
    if let Some(dir) = config.get(INSTALL_DIR_ENV) {
        options.install_dir = PathBuf::from(dir);
    }
    let install_dir = options.install_dir.clone();
    let mut events = connection::watch(options);
    let mut state = State::new(Champions::default());
    let mut riot = Riot::from_config(config);
    // Which client the champion names were loaded from. Names only change
    // with a patch, so a reconnect to the same client keeps them.
    let mut loaded_for: Option<Credentials> = None;
    // The client of the current connection, to retry starting the Riot task.
    let mut lcu: Option<LcuClient> = None;

    state.set_riot(riot.status());
    publish(state.snapshot());
    loop {
        tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { return };
                match event {
                    ConnectionEvent::Connected(client) => {
                        if loaded_for.as_ref() != Some(client.credentials()) {
                            loaded_for = load_champions(&install_dir, &client, &mut state).await;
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
                // Reading the server can fail while the client boots; try
                // again once champ select starts.
                if riot.needs_retry()
                    && state.in_champ_select()
                    && let Some(client) = &lcu
                {
                    riot.connected(client).await;
                }
                riot.want(state.wanted());
            }
            update = riot.next_update() => match update {
                Update::Player(id, info) => state.player_info(id, *info),
                Update::Unavailable(id) => state.player_unavailable(id),
                Update::KeyRejected => {}
            },
        }
        state.set_riot(riot.status());
        publish(state.snapshot());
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

/// Reads the current phase and champ select, which the event stream only
/// reports when they change.
async fn catch_up(client: &LcuClient, state: &mut State) {
    let phase: String = match client.get(GAMEFLOW_PHASE_PATH).await {
        Ok(phase) => phase,
        Err(e) => {
            debug!("could not read the game phase: {e}");
            return;
        }
    };
    state.set_phase(&phase);
    if phase == "ChampSelect" {
        match client.get::<Session>(champ_select::SESSION_PATH).await {
            Ok(session) => state.champ_select(session),
            Err(e) => debug!("could not read champ select: {e}"),
        }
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
    use super::*;

    const LOCKFILE: &str = "LeagueClient:1:2:pw:https";

    fn failing() -> std::future::Ready<oxward_lcu::Result<()>> {
        std::future::ready(Err(Error::LockfileFormat("not ready".into())))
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
}

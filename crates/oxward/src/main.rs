//! Oxward, terminal version.
//!
//! Waits for the League Client, then prints the game phase and a live view of
//! champ select, with rank, mastery and recent games for the allies the game
//! shows by name. Reconnects on its own when the client restarts.

mod config;
mod riot;
mod view;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use oxward_lcu::champ_select::{self, Champions, Session};
use oxward_lcu::connection::{self, ConnectionEvent, Options};
use oxward_lcu::events::{CHAMP_SELECT_SESSION, GAMEFLOW_PHASE};
use oxward_lcu::lockfile::INSTALL_DIR_ENV;
use oxward_lcu::{Credentials, Error, LcuClient};
use tracing::{debug, info, warn};

use config::Config;
use riot::{Riot, Update};
use view::{GAMEFLOW_PHASE_PATH, View};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// The client writes its lockfile before its API is ready to answer.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "oxward=info,oxward_lcu=info".into()),
        )
        .with_target(false)
        .init();

    info!(
        "Oxward {} started. Press Ctrl+C to quit.",
        env!("CARGO_PKG_VERSION")
    );
    let config = Config::load();
    tokio::select! {
        () = run(&config) => {}
        _ = tokio::signal::ctrl_c() => info!("Bye."),
    }
    Ok(())
}

/// Reacts to the connection manager and the Riot lookups until the
/// connection manager stops.
async fn run(config: &Config) {
    let mut options = Options::new([GAMEFLOW_PHASE, CHAMP_SELECT_SESSION]);
    // The environment variable is already read; this adds `.env`.
    if let Some(dir) = config.get(INSTALL_DIR_ENV) {
        options.install_dir = PathBuf::from(dir);
    }
    let install_dir = options.install_dir.clone();
    let mut events = connection::watch(options);
    let mut view = View::new(Champions::default());
    let mut riot = Riot::from_config(config);
    view.set_riot_enabled(riot.enabled());
    // Which client the champion names were loaded from. Names only change
    // with a patch, so a reconnect to the same client keeps them.
    let mut loaded_for: Option<Credentials> = None;
    // The client of the current connection, to retry starting the Riot task.
    let mut lcu: Option<LcuClient> = None;

    loop {
        let event = tokio::select! {
            event = events.recv() => match event {
                Some(event) => event,
                None => return,
            },
            update = riot.next_update() => {
                match update {
                    Update::Player(id, info) => view.player_info(id, *info),
                    Update::Unavailable(id) => view.player_unavailable(id),
                    Update::KeyRejected => view.set_riot_enabled(false),
                }
                continue;
            }
        };
        match event {
            ConnectionEvent::Connected(client) => {
                if loaded_for.as_ref() != Some(client.credentials()) {
                    match load_champions(&install_dir, &client).await {
                        Ok(Some(champions)) => {
                            debug!("Loaded {} champions.", champions.len());
                            view.set_champions(champions);
                            loaded_for = Some(client.credentials().clone());
                        }
                        // The connection manager reports the disconnect next.
                        Ok(None) => {
                            debug!("The client closed before champion names loaded.");
                            loaded_for = None;
                        }
                        Err(e) => {
                            // Show `#id` instead of names, and try again at
                            // the next connect.
                            warn!("{e:#}. Champions will show as ids.");
                            view.set_champions(Champions::default());
                            loaded_for = None;
                        }
                    }
                }
                riot.connected(&client).await;
                snapshot(&client, &mut view).await;
                lcu = Some(client);
            }
            ConnectionEvent::Event(event) => view.handle(&event),
            ConnectionEvent::Disconnected => {
                info!("League client closed. Waiting for it to start again...");
                view.reset();
                lcu = None;
            }
        }
        // Reading the server can fail while the client boots; try again
        // once champ select starts.
        if riot.needs_retry()
            && view.in_champ_select()
            && let Some(client) = &lcu
        {
            riot.connected(client).await;
        }
        riot.want(view.wanted());
    }
}

async fn load_champions(install_dir: &Path, client: &LcuClient) -> Result<Option<Champions>> {
    wait_until_ready(install_dir, client.credentials(), || {
        Champions::fetch(client)
    })
    .await
    .context("could not load champion names from the client")
}

/// Shows the current phase and champ select, which the event stream only
/// reports when they change.
async fn snapshot(client: &LcuClient, view: &mut View) {
    let phase: String = match client.get(GAMEFLOW_PHASE_PATH).await {
        Ok(phase) => phase,
        Err(e) => {
            debug!("could not read the game phase: {e}");
            return;
        }
    };
    view.phase(&phase);
    if phase == "ChampSelect" {
        match client.get::<Session>(champ_select::SESSION_PATH).await {
            Ok(session) => view.champ_select(session),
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

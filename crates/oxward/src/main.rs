//! Oxward, terminal version.
//!
//! Waits for the League Client, then prints the game phase and a live view of
//! champ select. Reconnects on its own when the client restarts.

mod view;

use std::time::Duration;

use anyhow::{Context, Result};
use oxward_lcu::champ_select::{self, Champions, Session};
use oxward_lcu::connection::{self, ConnectionEvent, Options};
use oxward_lcu::events::{CHAMP_SELECT_SESSION, GAMEFLOW_PHASE};
use oxward_lcu::{Credentials, LcuClient};
use tracing::{debug, info, warn};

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
    tokio::select! {
        () = run() => {}
        _ = tokio::signal::ctrl_c() => info!("Bye."),
    }
    Ok(())
}

/// Reacts to the connection manager until it stops.
async fn run() {
    let mut events = connection::watch(Options::new([GAMEFLOW_PHASE, CHAMP_SELECT_SESSION]));
    let mut view = View::new(Champions::default());
    // Which client the champion names were loaded from. Names only change
    // with a patch, so a reconnect to the same client keeps them.
    let mut loaded_for: Option<Credentials> = None;

    while let Some(event) = events.recv().await {
        match event {
            ConnectionEvent::Connected(client) => {
                if loaded_for.as_ref() != Some(client.credentials()) {
                    match load_champions(&client).await {
                        Ok(champions) => {
                            debug!("Loaded {} champions.", champions.len());
                            view.set_champions(champions);
                            loaded_for = Some(client.credentials().clone());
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
                snapshot(&client, &mut view).await;
            }
            ConnectionEvent::Event(event) => view.handle(&event),
            ConnectionEvent::Disconnected => {
                info!("League client closed. Waiting for it to start again...");
                view.reset();
            }
        }
    }
}

async fn load_champions(client: &LcuClient) -> Result<Champions> {
    wait_until_ready(|| Champions::fetch(client))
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
            Ok(session) => view.champ_select(&session),
            Err(e) => debug!("could not read champ select: {e}"),
        }
    }
}

/// Retries `request` while the freshly started client is still booting.
async fn wait_until_ready<T, F, Fut>(mut request: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = oxward_lcu::Result<T>>,
{
    let deadline = tokio::time::Instant::now() + STARTUP_TIMEOUT;
    loop {
        match request().await {
            Ok(value) => return Ok(value),
            Err(e) if tokio::time::Instant::now() < deadline => {
                debug!("client not ready yet: {e}");
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

//! Oxward, terminal version.
//!
//! Waits for the League Client, then prints the game phase and a live view of
//! champ select. Reconnects on its own when the client restarts.

use std::time::Duration;

use anyhow::{Context, Result};
use oxward_lcu::champ_select::{self, Champions, Session};
use oxward_lcu::events::{CHAMP_SELECT_SESSION, GAMEFLOW_PHASE};
use oxward_lcu::{Credentials, Error, EventStream, LcuClient, LcuEvent};
use tracing::{debug, info, warn};

const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// The client writes its lockfile before its API is ready to answer.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";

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
        () = run_forever() => {}
        _ = tokio::signal::ctrl_c() => info!("Bye."),
    }
    Ok(())
}

async fn run_forever() {
    loop {
        let credentials = wait_for_client().await;
        info!("Found the League client (port {}).", credentials.port);
        match watch(credentials).await {
            Ok(()) => info!("League client closed. Waiting for it to start again..."),
            Err(e) => warn!("Lost the League client: {e:#}. Retrying..."),
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn wait_for_client() -> Credentials {
    let mut told_user = false;
    loop {
        match Credentials::discover() {
            Ok(credentials) => return credentials,
            Err(Error::NotRunning(path)) => {
                if !told_user {
                    info!(
                        "Waiting for the League client (looking for {}).",
                        path.display()
                    );
                    told_user = true;
                }
            }
            Err(e) => debug!("lockfile not usable yet: {e}"),
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Follows one run of the client until it closes.
async fn watch(credentials: Credentials) -> Result<()> {
    let client = LcuClient::new(credentials.clone())?;

    let champions = wait_until_ready(|| Champions::fetch(&client))
        .await
        .context("loading champion names from the client")?;
    debug!("Loaded {} champions.", champions.len());

    let mut events = EventStream::connect(&credentials, &[GAMEFLOW_PHASE, CHAMP_SELECT_SESSION])
        .await
        .context("connecting to the client's event stream")?;

    let mut view = View::new(champions);
    let phase: String = client.get(GAMEFLOW_PHASE_PATH).await?;
    view.phase(&phase);
    if phase == "ChampSelect" {
        if let Ok(session) = client.get::<Session>(champ_select::SESSION_PATH).await {
            view.champ_select(&session);
        }
    }

    while let Some(event) = events.next().await {
        view.handle(&event?);
    }
    Ok(())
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

/// What the terminal shows. Only prints when something actually changed.
struct View {
    champions: Champions,
    last_phase: String,
    last_champ_select: String,
}

impl View {
    fn new(champions: Champions) -> Self {
        Self {
            champions,
            last_phase: String::new(),
            last_champ_select: String::new(),
        }
    }

    fn handle(&mut self, event: &LcuEvent) {
        match event.uri.as_str() {
            GAMEFLOW_PHASE_PATH => {
                if let Some(phase) = event.data.as_str() {
                    self.phase(phase);
                }
            }
            champ_select::SESSION_PATH if event.is_delete() => {
                self.last_champ_select.clear();
            }
            champ_select::SESSION_PATH => match serde_json::from_value(event.data.clone()) {
                Ok(session) => self.champ_select(&session),
                Err(e) => debug!("could not read champ select update: {e}"),
            },
            _ => {}
        }
    }

    fn phase(&mut self, phase: &str) {
        if phase != self.last_phase {
            info!("Phase: {}", describe_phase(phase));
            self.last_phase = phase.to_owned();
        }
    }

    fn champ_select(&mut self, session: &Session) {
        let text = session.render(&self.champions);
        if text != self.last_champ_select {
            println!("\n{text}");
            self.last_champ_select = text;
        }
    }
}

fn describe_phase(phase: &str) -> &str {
    match phase {
        "None" => "in the client",
        "Lobby" => "in a lobby",
        "Matchmaking" => "in queue",
        "ReadyCheck" => "match found",
        "ChampSelect" => "champ select",
        "GameStart" | "InProgress" => "in game",
        "Reconnect" => "waiting to reconnect",
        "WaitingForStats" | "PreEndOfGame" | "EndOfGame" => "post game",
        other => other,
    }
}

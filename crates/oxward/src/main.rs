//! Oxward, terminal version.
//!
//! Waits for the League Client, then prints the game phase and a live view of
//! champ select, with rank, mastery and recent games for the allies the game
//! shows by name. Reconnects on its own when the client restarts.

mod backend;
mod config;
mod riot;
mod state;
mod terminal;

use anyhow::Result;
use tracing::info;

use config::Config;
use terminal::Terminal;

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
    let mut terminal = Terminal::default();
    tokio::select! {
        () = backend::run(&config, |snapshot| terminal.show(&snapshot)) => {}
        _ = tokio::signal::ctrl_c() => info!("Bye."),
    }
    Ok(())
}

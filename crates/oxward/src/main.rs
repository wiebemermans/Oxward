//! Oxward, terminal version.
//!
//! Waits for the League Client, then prints the game phase and a live view of
//! champ select, with rank, mastery and recent games for the allies the game
//! shows by name. Reconnects on its own when the client restarts.
//!
//! `--replay <file>` plays a recording instead, without the client or the
//! Riot API, and `--demo` adds made-up player data to it; see `--help`.

mod args;
mod backend;
mod champion_cache;
mod config;
mod demo;
mod paths;
mod replay;
mod riot;
mod state;
mod terminal;

use anyhow::Result;
use tracing::info;

use args::Args;
use config::Config;
use replay::ReplayOptions;
use terminal::Terminal;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args = match read_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("oxward: {message}\n\n{}", args::USAGE);
            std::process::exit(2);
        }
    };
    if args.help {
        println!("{}", args::USAGE);
        return Ok(());
    }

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
    let mut terminal = Terminal::default();
    if let Some(path) = args.replay {
        let options = ReplayOptions {
            path,
            events_per_second: args.speed,
            demo: args.demo,
            champions: champion_cache::load_or_default(),
        };
        tokio::select! {
            result = replay::run(options, |snapshot| terminal.show(&snapshot)) => {
                result?;
            }
            _ = tokio::signal::ctrl_c() => info!("Bye."),
        }
    } else {
        let config = Config::load();
        tokio::select! {
            () = backend::run(&config, |snapshot| terminal.show(&snapshot)) => {}
            _ = tokio::signal::ctrl_c() => info!("Bye."),
        }
    }
    Ok(())
}

fn read_args() -> Result<Args, String> {
    std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be valid Unicode".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(args::parse)
}

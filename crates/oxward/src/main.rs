//! Oxward: waits for the League Client, then shows the game phase and a
//! live view of champ select, with rank, mastery and recent games for the
//! allies the game shows by name. Reconnects on its own when the client
//! restarts.
//!
//! The window is the default; `--terminal` prints instead. `--replay
//! <file>` plays a recording without the client or the Riot API, and
//! `--demo` adds made-up player data to it; see `--help`.

// Release builds are window apps, without a console. Debug builds keep the
// console for the logs and `--terminal`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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

use std::fs::File;
use std::process::ExitCode;
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow};
use oxward_ui::model::Snapshot;
use oxward_ui::window::{self, Feed};
use tracing::{error, info};

use args::Args;
use config::Config;
use replay::{Replay, ReplayOptions};
use terminal::Terminal;

const LOG_FILE: &str = "oxward.log";
const OLD_LOG_FILE: &str = "oxward.old.log";

fn main() -> ExitCode {
    let args = match read_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("oxward: {message}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{}", args::USAGE);
        return ExitCode::SUCCESS;
    }
    init_logging();
    info!("Oxward {} started.", env!("CARGO_PKG_VERSION"));

    let result = source(&args).and_then(|source| {
        if args.terminal {
            run_terminal(source)
        } else {
            run_window(source)
        }
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e:#}");
            ExitCode::FAILURE
        }
    }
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

/// What feeds the view.
enum Source {
    Live(Config),
    Replay(Replay),
}

/// Reads the settings, or the recording. A recording that can't be read
/// fails here, before any window opens.
fn source(args: &Args) -> Result<Source> {
    Ok(match &args.replay {
        None => Source::Live(Config::load()),
        Some(path) => Source::Replay(Replay::load(ReplayOptions {
            path: path.clone(),
            events_per_second: args.speed,
            demo: args.demo,
            champions: champion_cache::load_or_default(),
        })?),
    })
}

/// Follows the client (or plays the recording), handing `publish` a
/// snapshot after every change. Only returns when the client watcher stops.
async fn feed(source: Source, publish: impl FnMut(Snapshot)) {
    match source {
        Source::Live(config) => backend::run(&config, publish).await,
        Source::Replay(replay) => match replay.play(publish).await {},
    }
}

/// The client and Riot tasks are light, so one thread runs them all.
fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")
}

fn run_terminal(source: Source) -> Result<()> {
    info!("Press Ctrl+C to quit.");
    let mut terminal = Terminal::default();
    runtime()?.block_on(async {
        tokio::select! {
            () = feed(source, |snapshot| terminal.show(&snapshot)) => {}
            _ = tokio::signal::ctrl_c() => info!("Bye."),
        }
    });
    Ok(())
}

/// The window owns the main thread; the client and Riot tasks run on a
/// thread of their own and publish snapshots to it. Closing the window ends
/// the process, and that thread with it.
fn run_window(source: Source) -> Result<()> {
    let feed_to_window = Feed::default();
    let publisher = feed_to_window.clone();
    let runtime = runtime()?;
    std::thread::Builder::new()
        .name("oxward-backend".to_owned())
        .spawn(move || {
            runtime.block_on(feed(source, |snapshot| publisher.publish(snapshot)));
        })
        .context("could not start the background thread")?;
    window::run(feed_to_window).map_err(|e| anyhow!("the window failed: {e}"))
}

/// Debug builds log to the console. Release builds have none, so they log
/// to `%LOCALAPPDATA%\Oxward\oxward.log`, keeping the previous run's log as
/// `oxward.old.log`. Panics are logged too, so a crash leaves a trace.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "oxward=info,oxward_lcu=info".into());
    let logger = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false);
    match log_file() {
        Some(file) if !cfg!(debug_assertions) => {
            logger.with_ansi(false).with_writer(Mutex::new(file)).init()
        }
        _ => logger.init(),
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        error!("{panic}");
        default_hook(panic);
    }));
}

fn log_file() -> Option<File> {
    if cfg!(debug_assertions) {
        return None;
    }
    let dir = paths::data_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    // Best effort: a missing old log is fine.
    let _ = std::fs::rename(dir.join(LOG_FILE), dir.join(OLD_LOG_FILE));
    File::create(dir.join(LOG_FILE)).ok()
}

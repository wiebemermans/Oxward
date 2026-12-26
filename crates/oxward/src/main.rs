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
mod icons;
mod live;
mod paths;
mod phase_log;
mod replay;
mod riot;
mod settings_file;
mod single_instance;
mod state;
mod terminal;

use std::fs::File;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow};
use oxward_ui::model::{Command, Snapshot};
use oxward_ui::settings::Settings;
use oxward_ui::window::{self, Feed, Launch};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tracing::{error, info, warn};

use args::Args;
use config::Config;
use phase_log::PhaseLog;
use replay::{Replay, ReplayOptions};
use single_instance::Instance;
use terminal::Terminal;

const LOG_FILE: &str = "oxward.log";
const OLD_LOG_FILE: &str = "oxward.old.log";
const LOCK_FILE: &str = "oxward.lock";
/// eframe's file for the window's position and size, next to the settings.
const WINDOW_STATE_FILE: &str = "window.ron";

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
    // Before the log is opened, which starts it over: a second Oxward must
    // leave the first one's log alone. Only the live window takes the lock,
    // so a replay or the terminal view can run next to it, which development
    // needs.
    let mut lock_error = None;
    let _only_instance = if args.terminal || args.replay.is_some() {
        None
    } else {
        match paths::data_dir().map(|dir| single_instance::take(&dir.join(LOCK_FILE))) {
            Some(Ok(Instance::Only(lock))) => Some(lock),
            Some(Ok(Instance::Another)) => {
                eprintln!("Oxward is already running. Look for its icon in the tray.");
                return ExitCode::SUCCESS;
            }
            // Two windows are better than none: carry on, and say so once
            // there is a log.
            Some(Err(e)) => {
                lock_error = Some(e);
                None
            }
            None => None,
        }
    };
    init_logging();
    info!("Oxward {} started.", env!("CARGO_PKG_VERSION"));
    if let Some(e) = lock_error {
        warn!("Could not check for another Oxward: {e}");
    }

    let result = source(&args).and_then(|source| {
        if args.terminal {
            run_terminal(source)
        } else {
            run_window(source, args.minimized)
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
/// snapshot after every change and acting on the window's `commands`. Only
/// returns when the client watcher stops.
async fn feed(source: Source, commands: UnboundedReceiver<Command>, publish: impl FnMut(Snapshot)) {
    match source {
        Source::Live(config) => backend::run(&config, commands, publish).await,
        Source::Replay(replay) => {
            // A recording has no key to reload and nothing else to ask of.
            drop(commands);
            match replay.play(publish).await {}
        }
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
    // The terminal has no buttons, so nothing will ever send a command.
    let (_, commands) = mpsc::unbounded_channel();
    runtime()?.block_on(async {
        tokio::select! {
            () = feed(source, commands, |snapshot| terminal.show(&snapshot)) => {}
            _ = tokio::signal::ctrl_c() => info!("Bye."),
        }
    });
    Ok(())
}

/// The window owns the main thread; the client and Riot tasks run on a
/// thread of their own and publish snapshots to it, while the window sends
/// back commands. The window ends the process (and that thread with it) when
/// it is closed for good: "Quit" in the tray, or the close button when there
/// is no tray.
fn run_window(source: Source, start_minimized: bool) -> Result<()> {
    let feed_to_window = Feed::default();
    let publisher = feed_to_window.clone();
    let (command_sender, commands) = mpsc::unbounded_channel();
    let runtime = runtime()?;
    std::thread::Builder::new()
        .name("oxward-backend".to_owned())
        .spawn(move || {
            // The log file is the only trace of a session in a release build.
            let mut phases = PhaseLog::default();
            runtime.block_on(feed(source, commands, |snapshot| {
                phases.log(&snapshot);
                publisher.publish(snapshot);
            }));
        })
        .context("could not start the background thread")?;

    let config_dir = paths::config_dir();
    let settings_path = config_dir
        .as_ref()
        .map(|dir| dir.join(settings_file::FILE_NAME));
    let launch = Launch {
        settings: settings_path
            .as_deref()
            .map(settings_file::load)
            .unwrap_or_default(),
        start_minimized,
        window_state: config_dir.map(|dir| dir.join(WINDOW_STATE_FILE)),
        // Fails only when the backend is gone, and then the window is too.
        on_command: Box::new(move |command| {
            let _ = command_sender.send(command);
        }),
        on_settings_changed: Box::new(move |settings| {
            save_settings(settings_path.as_deref(), settings);
        }),
    };
    window::run(feed_to_window, launch).map_err(|e| anyhow!("the window failed: {e}"))
}

/// Saves after a change. A failure only costs the change at the next start.
fn save_settings(path: Option<&Path>, settings: &Settings) {
    let Some(path) = path else { return };
    if let Err(e) = settings_file::save(path, settings) {
        warn!(path = %path.display(), "{e:#}");
    }
}

/// Debug builds log to the console. Release builds have none, so they log
/// to `%LOCALAPPDATA%\Oxward\oxward.log`, keeping the previous run's log as
/// `oxward.old.log`. Panics are logged too, so a crash leaves a trace.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "oxward=info,oxward_lcu=info".into())
        // The WebSocket library logs the client's password and every message,
        // names included, at trace level. This wins over `RUST_LOG`.
        .add_directive("tungstenite=info".parse().expect("a valid directive"));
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

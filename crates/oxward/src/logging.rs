//! Where the log goes, and what may never be in it.

use std::fs::File;
use std::sync::Mutex;

use tracing::{Level, Metadata, Subscriber, error};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

use crate::paths;

const LOG_FILE: &str = "oxward.log";
const OLD_LOG_FILE: &str = "oxward.old.log";

/// What is logged when `RUST_LOG` isn't set.
const DEFAULT_FILTER: &str = "oxward=info,oxward_lcu=info";

/// Debug builds log to the console. Release builds have none, so they log
/// to `%LOCALAPPDATA%\Oxward\oxward.log`, keeping the previous run's log as
/// `oxward.old.log`. Panics are logged too, so a crash leaves a trace.
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| DEFAULT_FILTER.into());
    let logger = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false);
    match log_file() {
        Some(file) if !cfg!(debug_assertions) => {
            let logger = logger.with_ansi(false).with_writer(Mutex::new(file));
            without_secrets(logger.finish()).init();
        }
        _ => without_secrets(logger.finish()).init(),
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        error!("{panic}");
        default_hook(panic);
    }));
}

/// `logger` without the lines that hold secrets, whatever `RUST_LOG` says. A
/// filter of its own, because within an [`EnvFilter`] the most specific
/// directive wins: `tungstenite::handshake=trace` beats `tungstenite=info`.
fn without_secrets<S>(logger: S) -> impl Subscriber + Send + Sync
where
    S: Subscriber + for<'a> LookupSpan<'a> + Send + Sync,
{
    logger.with(filter_fn(|line| !may_hold_secrets(line)))
}

/// Below `info`, the WebSocket library logs the client's password and every
/// message, names included.
fn may_hold_secrets(line: &Metadata<'_>) -> bool {
    line.target().split("::").next() == Some("tungstenite") && *line.level() > Level::INFO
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

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::Arc;

    use tracing::level_filters::LevelFilter;
    use tracing::{debug, info, trace, warn};

    use super::*;

    /// A log to read back.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl Write for Log {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn logger(rust_log: &str, log: Log) -> impl Subscriber + Send + Sync + use<> {
        let logger = tracing_subscriber::fmt()
            .with_env_filter(rust_log)
            .with_ansi(false)
            .with_writer(move || log.clone());
        without_secrets(logger.finish())
    }

    /// What `lines` leave in the log with this `RUST_LOG`.
    fn logged(rust_log: &str, lines: impl FnOnce()) -> String {
        let log = Log::default();
        tracing::subscriber::with_default(logger(rust_log, log.clone()), lines);
        let bytes = log.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn the_websocket_librarys_secrets_stay_out_whatever_rust_log_says() {
        for rust_log in [
            "trace",
            "tungstenite=trace",
            "tungstenite::handshake=trace",
            "tungstenite::handshake::client=trace,tungstenite::protocol=debug",
            "info,tungstenite::handshake::client[{}]=trace",
        ] {
            let log = logged(rust_log, || {
                // The targets the library logs under.
                trace!(target: "tungstenite::handshake::client", "SECRET password");
                trace!(target: "tungstenite::protocol", "SECRET message");
                debug!(target: "tungstenite::protocol", "SECRET close");
                debug!(target: "tungstenite", "SECRET");
            });
            assert_eq!(log, "", "{rust_log}");
        }
    }

    #[test]
    fn everything_else_is_up_to_rust_log() {
        let lines = || {
            warn!(target: "tungstenite::protocol", "a warning");
            trace!(target: "tungstenite_like", "another library");
            trace!(target: "oxward::state", "a detail");
            info!(target: "oxward::state", "news");
        };
        let all = logged("trace", lines);
        for line in ["a warning", "another library", "a detail", "news"] {
            assert!(all.contains(line), "{line} in {all}");
        }
        let default = logged(DEFAULT_FILTER, lines);
        assert!(default.contains("news"), "{default}");
        assert_eq!(default.lines().count(), 1, "{default}");
    }

    /// Lines nobody asked for must stay as cheap as without the extra filter.
    #[test]
    fn the_extra_filter_does_not_raise_the_level() {
        let level = |rust_log| logger(rust_log, Log::default()).max_level_hint();
        assert_eq!(level(DEFAULT_FILTER), Some(LevelFilter::INFO));
        assert_eq!(level("oxward=debug"), Some(LevelFilter::DEBUG));
    }
}

use std::path::PathBuf;

use tokio_tungstenite::tungstenite::error::TlsError;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("League client is not running (no lockfile at {0})")]
    NotRunning(PathBuf),

    #[error("could not read lockfile {path}: {source}")]
    LockfileIo {
        path: PathBuf,
        source: std::io::Error,
    },

    /// Names the part that is wrong. Never quotes the file, which holds the
    /// client's password; `&'static str` keeps it that way.
    #[error("lockfile has an unexpected format: no valid {0}")]
    LockfileFormat(&'static str),

    #[error("TLS setup failed: {0}")]
    Tls(#[from] native_tls::Error),

    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("{path} returned {status}")]
    Status {
        path: String,
        status: reqwest::StatusCode,
    },

    #[error("WebSocket error: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),

    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// Whether a TLS handshake or certificate check failed. A refused
    /// connection, a timeout or an HTTP status is not one: those can mean a
    /// server that is still starting, this means something is broken.
    pub fn is_certificate_problem(&self) -> bool {
        let mut next: Option<&(dyn std::error::Error + 'static)> = Some(self);
        while let Some(error) = next {
            // The WebSocket library boxes the `native_tls::Error` and doesn't
            // report it as a `source()`.
            if error.is::<native_tls::Error>()
                || matches!(error.downcast_ref(), Some(TlsError::Native(_)))
            {
                return true;
            }
            // The `source()` of a custom `io::Error` skips the error it wraps,
            // so look inside it first.
            next = match error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref)
            {
                Some(inner) => Some(inner),
                None => error.source(),
            };
        }
        false
    }
}

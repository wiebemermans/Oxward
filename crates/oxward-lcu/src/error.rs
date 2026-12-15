use std::path::PathBuf;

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

    #[error("lockfile has an unexpected format: {0:?}")]
    LockfileFormat(String),

    #[error("TLS setup failed: {0}")]
    Tls(#[from] native_tls::Error),

    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("LCU returned {status} for {path}")]
    Status {
        path: String,
        status: reqwest::StatusCode,
    },

    #[error("WebSocket error: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),

    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

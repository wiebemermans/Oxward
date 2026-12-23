use std::path::PathBuf;

use serde_json::error::Category;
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

    /// Says what kind of problem and where, never what was there: replies
    /// hold names, and serde's own message can quote one.
    #[error("invalid JSON ({kind:?} error at line {line}, column {column})")]
    Json {
        kind: Category,
        line: usize,
        column: usize,
    },
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json {
            kind: e.classify(),
            line: e.line(),
            column: e.column(),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_error_never_quotes_the_reply() {
        let quoting = serde_json::from_str::<u64>(r#""Alice""#).unwrap_err();
        assert!(
            quoting.to_string().contains("Alice"),
            "or this proves nothing"
        );

        let error = Error::from(quoting);
        assert_eq!(
            error.to_string(),
            "invalid JSON (Data error at line 1, column 7)"
        );
        assert!(!format!("{error:?}").contains("Alice"));
        // Nor through the chain that `{e:#}` prints.
        assert!(std::error::Error::source(&error).is_none());
    }
}

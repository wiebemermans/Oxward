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
    /// Whether a TLS handshake or certificate check failed. A refused or
    /// dropped connection, a timeout or an HTTP status is not one: those can
    /// mean a server that is starting or stopping, this means something is
    /// broken.
    pub fn is_certificate_problem(&self) -> bool {
        let mut next: Option<&(dyn std::error::Error + 'static)> = Some(self);
        while let Some(error) = next {
            // The WebSocket library boxes the `native_tls::Error` and doesn't
            // report it as a `source()`.
            let tls = match error.downcast_ref() {
                Some(TlsError::Native(tls)) => Some(&**tls),
                _ => error.downcast_ref::<native_tls::Error>(),
            };
            if let Some(tls) = tls {
                return !connection_dropped(tls);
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

/// Whether a handshake failed only because the connection went away.
fn connection_dropped(error: &native_tls::Error) -> bool {
    use std::io::ErrorKind;

    // OpenSSL keeps the I/O error as the source.
    let io = std::error::Error::source(error).and_then(|e| e.downcast_ref::<std::io::Error>());
    io.is_some_and(|e| {
        matches!(
            e.kind(),
            ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
                | ErrorKind::UnexpectedEof
        )
    }) || says_dropped(&error.to_string())
}

/// Schannel, and OpenSSL at an end of file, only tell by their message.
fn says_dropped(message: &str) -> bool {
    // Windows: connection aborted (10053) and reset (10054).
    message.ends_with("(os error 10053)")
        || message.ends_with("(os error 10054)")
        || message.to_ascii_lowercase().contains("unexpected eof")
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

    #[test]
    fn a_dropped_connection_is_told_by_its_message() {
        let os = |code| std::io::Error::from_raw_os_error(code).to_string();
        assert!(says_dropped(&os(10053)));
        assert!(says_dropped(&os(10054)));
        assert!(says_dropped("unexpected EOF during handshake"));
        // CERT_E_UNTRUSTEDROOT and CERT_E_CN_NO_MATCH: real certificate
        // problems.
        assert!(!says_dropped(&os(0x800B_0109_u32.cast_signed())));
        assert!(!says_dropped(&os(0x800B_010F_u32.cast_signed())));
        assert!(!says_dropped("certificate verify failed"));
    }
}

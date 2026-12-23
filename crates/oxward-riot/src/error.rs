use serde_json::error::Category;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request never got a reply (network down, timeout, TLS).
    #[error("Riot API request failed: {0}")]
    Http(#[from] reqwest::Error),

    // Errors name the endpoint, never the path: paths hold PUUIDs and Riot
    // IDs, and logs get pasted into public issues.
    /// 401 or 403. Development keys expire 24 hours after they're made.
    #[error("the Riot API rejected the key ({endpoint}); development keys expire after 24 hours")]
    Unauthorized { endpoint: &'static str },

    /// 404: no such player, match or entry.
    #[error("Riot API found nothing ({endpoint})")]
    NotFound { endpoint: &'static str },

    /// 429 that persisted after waiting once.
    #[error("Riot API rate limit hit ({endpoint})")]
    RateLimited { endpoint: &'static str },

    #[error("Riot API returned {status} ({endpoint})")]
    Status {
        endpoint: &'static str,
        status: reqwest::StatusCode,
    },

    /// Says what kind of problem and where, never what was there: replies
    /// hold names, and serde's own message can quote one.
    #[error("invalid JSON from the Riot API ({kind:?} error at line {line}, column {column})")]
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
    /// True when no request will work until the key is replaced.
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Unauthorized { .. })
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
            "invalid JSON from the Riot API (Data error at line 1, column 7)"
        );
        assert!(!format!("{error:?}").contains("Alice"));
        // Nor through the chain that `{e:#}` prints.
        assert!(std::error::Error::source(&error).is_none());
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request never got a reply (network down, timeout, TLS).
    #[error("Riot API request failed: {0}")]
    Http(#[from] reqwest::Error),

    /// 401 or 403. Development keys expire 24 hours after they're made.
    #[error("the Riot API rejected the key for {path} (development keys expire after 24 hours)")]
    Unauthorized { path: String },

    /// 404: no such player, match or entry.
    #[error("Riot API has nothing at {path}")]
    NotFound { path: String },

    /// 429 that persisted after waiting once.
    #[error("Riot API rate limit hit for {path}")]
    RateLimited { path: String },

    #[error("Riot API returned {status} for {path}")]
    Status {
        path: String,
        status: reqwest::StatusCode,
    },

    #[error("invalid JSON from the Riot API: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// True when no request will work until the key is replaced.
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Unauthorized { .. })
    }
}

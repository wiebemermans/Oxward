use std::fmt::{self, Write as _};
use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::HeaderValue;
use serde::de::DeserializeOwned;
use tracing::debug;

use crate::rate_limit::RateLimiter;
use crate::routing::{Platform, Region};
use crate::{Error, Result};

/// Riot reads the key from this header. Sending it as a header instead of a
/// query parameter keeps it out of URLs, and so out of error messages.
const KEY_HEADER: &str = "X-Riot-Token";
const TIMEOUT: Duration = Duration::from_secs(10);

/// Where requests go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Riot itself: `https://{host}.api.riotgames.com{path}`. Needs a key.
    Riot,
    /// A server that mirrors Riot's paths under a host prefix:
    /// `{base}/{host}{path}`, such as `https://proxy.example/euw1/lol/...`.
    /// Used by tests, and later by the proxy that holds the key for a public
    /// release.
    Base(String),
}

/// A Riot API key, kept as a ready, sensitive header value. Its `Debug`
/// hides it, so it can't leak into logs.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(HeaderValue);

impl ApiKey {
    /// `None` when the key is empty, only whitespace, or can't be sent as a
    /// header (such as a stray quote or a line break).
    pub fn new(key: &str) -> Option<Self> {
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        let mut value = HeaderValue::from_str(key).ok()?;
        value.set_sensitive(true);
        Some(Self(value))
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<hidden>)")
    }
}

/// The host a request goes to: a platform or a region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Host {
    Platform(Platform),
    Region(Region),
}

impl Host {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Platform(p) => p.host(),
            Self::Region(r) => r.host(),
        }
    }
}

impl From<Platform> for Host {
    fn from(p: Platform) -> Self {
        Self::Platform(p)
    }
}

impl From<Region> for Host {
    fn from(r: Region) -> Self {
        Self::Region(r)
    }
}

/// HTTP client for Riot's API. Cheap to clone; clones share the connection
/// pool and the rate limits.
#[derive(Clone, Debug)]
pub struct RiotClient {
    http: reqwest::Client,
    target: Target,
    key: Option<ApiKey>,
    limiter: Arc<RateLimiter>,
}

impl RiotClient {
    pub fn new(target: Target, key: Option<ApiKey>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            // reqwest keeps custom headers such as `X-Riot-Token` across a
            // redirect to another host. Riot never redirects, so never follow.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Oxward/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            http,
            target,
            key,
            limiter: Arc::new(RateLimiter::new()),
        })
    }

    /// `GET`s `path` (which starts with `/` and may carry a query) from
    /// `host`. `method` names the endpoint, for example
    /// `"league-v4.entries-by-puuid"`: it keys the endpoint's own rate limit
    /// and is what errors mention, because the path holds PUUIDs and Riot
    /// IDs. Use [`segment`] for values put into the path.
    ///
    /// Waits for the rate limits first. A 429 is retried once, after the wait
    /// Riot asks for.
    pub async fn get<T: DeserializeOwned>(
        &self,
        host: impl Into<Host>,
        method: &'static str,
        path: &str,
    ) -> Result<T> {
        let host = host.into().as_str();
        let url = match &self.target {
            Target::Riot => format!("https://{host}.api.riotgames.com{path}"),
            Target::Base(base) => format!("{}/{host}{path}", base.trim_end_matches('/')),
        };

        let mut retried = false;
        let response = loop {
            self.limiter.acquire(host, method).await;
            let mut request = self.http.get(&url);
            if let Some(key) = &self.key {
                request = request.header(KEY_HEADER, key.0.clone());
            }
            // `without_url`: the URL holds PUUIDs and Riot IDs, which have
            // no place in logs.
            let response = request.send().await.map_err(|e| e.without_url())?;
            let status = response.status();
            let retry_after = self
                .limiter
                .update(host, method, response.headers(), status);
            match retry_after {
                Some(wait) if !retried => {
                    debug!("rate limited on {host} {method}; retrying in {wait:?}");
                    retried = true;
                    tokio::time::sleep(wait).await;
                }
                _ => break response,
            }
        };

        let status = response.status();
        if !status.is_success() {
            let endpoint = method;
            return Err(match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    Error::Unauthorized { endpoint }
                }
                StatusCode::NOT_FOUND => Error::NotFound { endpoint },
                StatusCode::TOO_MANY_REQUESTS => Error::RateLimited { endpoint },
                status => Error::Status { endpoint, status },
            });
        }
        let bytes = response.bytes().await.map_err(|e| e.without_url())?;
        let json: &[u8] = if bytes.is_empty() { b"null" } else { &bytes };
        Ok(serde_json::from_slice(json)?)
    }
}

/// Percent-encodes one path segment, such as a Riot ID's game name (which may
/// hold spaces and non-ASCII letters).
pub fn segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_hidden_from_debug() {
        let key = ApiKey::new(" RGAPI-secret ").unwrap();
        assert_eq!(format!("{key:?}"), "ApiKey(<hidden>)");
        let client = RiotClient::new(Target::Riot, Some(key)).unwrap();
        let debug = format!("{client:?}");
        assert!(!debug.contains("secret"), "{debug}");
    }

    #[test]
    fn empty_keys_are_none() {
        assert!(ApiKey::new("").is_none());
        assert!(ApiKey::new("   ").is_none());
        assert!(ApiKey::new("RGAPI-a\nb").is_none());
    }

    #[test]
    fn encodes_segments() {
        assert_eq!(segment("Ferris"), "Ferris");
        assert_eq!(segment("Ferris the Crab"), "Ferris%20the%20Crab");
        assert_eq!(segment("Žižek/#?"), "%C5%BDi%C5%BEek%2F%23%3F");
    }
}

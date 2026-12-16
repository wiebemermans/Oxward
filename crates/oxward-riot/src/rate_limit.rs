//! Riot's rate limits. Placeholder: filled in by step 2b.
//!
//! The interface the client uses is fixed: [`RateLimiter::acquire`] before
//! each request, [`RateLimiter::update`] with each reply.

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::HeaderMap;

#[derive(Debug, Default)]
pub(crate) struct RateLimiter {}

impl RateLimiter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Waits until one more request to `method` on `host` fits every known
    /// limit, and counts it.
    pub(crate) async fn acquire(&self, _host: &'static str, _method: &'static str) {}

    /// Learns limits and counts from a reply. On a 429, returns how long to
    /// wait before retrying.
    pub(crate) fn update(
        &self,
        _host: &'static str,
        _method: &'static str,
        _headers: &HeaderMap,
        status: StatusCode,
    ) -> Option<Duration> {
        (status == StatusCode::TOO_MANY_REQUESTS).then_some(Duration::from_secs(1))
    }
}

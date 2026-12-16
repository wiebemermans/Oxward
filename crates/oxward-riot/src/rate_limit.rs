//! Riot's rate limits.
//!
//! Riot limits requests per routing host. *App* limits are shared by every
//! endpoint on a host; *method* limits belong to one endpoint on one host.
//! Each limit is a window of `count` requests per `seconds`, and replies say
//! which limits apply and how much of each Riot has already counted.
//!
//! Every window keeps a small log of when recent requests were sent.
//! [`RateLimiter::acquire`] sends a request only when every window that
//! applies has room, so a burst of callers waits instead of drawing a 429.
//! [`RateLimiter::update`] learns the real limits from reply headers, and
//! catches up when Riot has counted more than we sent (another program using
//! the same key, or Oxward restarted).
//!
//! The interface the client uses: `acquire` before each request, `update`
//! with each reply. No background tasks: waiting happens in `acquire`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use tokio::time::{Instant, sleep};
use tracing::debug;

/// A development key's app limits: 20 per second and 100 per two minutes.
/// Used for a host until its first reply says what applies.
const DEFAULT_APP_LIMITS: [(usize, Duration); 2] = [
    (20, Duration::from_secs(1)),
    (100, Duration::from_secs(120)),
];

/// The longest `Retry-After` honoured: a little over the longest window.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(130);

/// How long to back off after a 429 that names no wait, such as a `service`
/// one (Riot's backend is overloaded, not our key).
const SERVICE_BACKOFF: Duration = Duration::from_secs(2);

/// Sanity bounds for what headers may claim, so a garbled header can't make a
/// window enormous or overflow time arithmetic.
const MAX_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_COUNT: usize = 1_000_000;

/// `(requests, per this long)`.
type Pairs = Vec<(usize, Duration)>;

#[derive(Debug, Default)]
pub(crate) struct RateLimiter {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// By host.
    apps: HashMap<&'static str, Scope>,
    /// By host and endpoint.
    methods: HashMap<(&'static str, &'static str), Scope>,
}

/// All the limits of one host (app) or one endpoint on a host (method).
#[derive(Debug, Default)]
struct Scope {
    windows: Vec<Window>,
    /// After a 429 that named this scope, nothing may be sent until then.
    blocked_until: Option<Instant>,
}

/// One limit: at most `limit` requests in any `period`.
#[derive(Debug)]
struct Window {
    limit: usize,
    period: Duration,
    /// Send times, oldest first. Pruned as entries expire.
    log: VecDeque<Instant>,
}

impl RateLimiter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Waits until one more request to `method` on `host` fits every known
    /// limit, and counts it.
    pub(crate) async fn acquire(&self, host: &'static str, method: &'static str) {
        while let Some(wait) = self.try_acquire(host, method) {
            sleep(wait).await;
        }
    }

    /// Counts the request and returns `None` when it fits everywhere, else how
    /// long to wait before trying again. The lock is never held while waiting,
    /// and checking and counting happen under one lock, so concurrent callers
    /// can't overshoot a limit.
    fn try_acquire(&self, host: &'static str, method: &'static str) -> Option<Duration> {
        let mut state = self.lock();
        // Read the clock under the lock, so logs stay in order.
        let now = Instant::now();
        let State { apps, methods } = &mut *state;
        let app = apps.entry(host).or_insert_with(Scope::app);
        let method = methods.entry((host, method)).or_default();

        let wait = app.wait(now).max(method.wait(now));
        if !wait.is_zero() {
            return Some(wait);
        }
        app.record(now);
        method.record(now);
        None
    }

    /// Learns limits and counts from a reply. On a 429, returns how long to
    /// wait before retrying.
    pub(crate) fn update(
        &self,
        host: &'static str,
        method: &'static str,
        headers: &HeaderMap,
        status: StatusCode,
    ) -> Option<Duration> {
        let app_limits = limits(headers, "x-app-rate-limit");
        let app_counts = pairs(headers, "x-app-rate-limit-count");
        let method_limits = limits(headers, "x-method-rate-limit");
        let method_counts = pairs(headers, "x-method-rate-limit-count");

        let mut state = self.lock();
        let now = Instant::now();
        let State { apps, methods } = &mut *state;
        let app = apps.entry(host).or_insert_with(Scope::app);
        let method_scope = methods.entry((host, method)).or_default();
        app.learn(app_limits, app_counts, now);
        method_scope.learn(method_limits, method_counts, now);

        if status != StatusCode::TOO_MANY_REQUESTS {
            return None;
        }
        let Some(wait) = retry_after(headers) else {
            debug!("429 without Retry-After on {host} {method}; backing off briefly");
            return Some(SERVICE_BACKOFF);
        };
        let kind = headers
            .get("x-rate-limit-type")
            .and_then(|v| v.to_str().ok())
            .map(str::trim);
        debug!("429 ({kind:?}) on {host} {method}; Retry-After {wait:?}");
        match kind {
            Some(k) if k.eq_ignore_ascii_case("application") => app.block(now + wait),
            Some(k) if k.eq_ignore_ascii_case("method") => method_scope.block(now + wait),
            // `service`, or no idea whose limit it was: only this caller waits.
            _ => {}
        }
        Some(wait)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is plain counters, so it stays usable after a panic.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Scope {
    /// An app scope starts with a development key's limits.
    fn app() -> Self {
        Self {
            windows: DEFAULT_APP_LIMITS
                .iter()
                .map(|&(limit, period)| Window::new(limit, period))
                .collect(),
            blocked_until: None,
        }
    }

    /// How long until one more request fits every window and any block has
    /// passed. Zero means it fits now.
    fn wait(&mut self, now: Instant) -> Duration {
        let mut wait = Duration::ZERO;
        if let Some(until) = self.blocked_until {
            if until > now {
                wait = until - now;
            } else {
                self.blocked_until = None;
            }
        }
        for window in &mut self.windows {
            wait = wait.max(window.wait(now));
        }
        wait
    }

    fn record(&mut self, now: Instant) {
        for window in &mut self.windows {
            window.log.push_back(now);
        }
    }

    fn block(&mut self, until: Instant) {
        self.blocked_until = Some(self.blocked_until.map_or(until, |old| old.max(until)));
    }

    /// Takes the limits Riot reports (when the header was usable), then makes
    /// sure no window has fewer requests logged than Riot has counted.
    fn learn(&mut self, limits: Option<Pairs>, counts: Option<Pairs>, now: Instant) {
        if let Some(limits) = limits {
            // Windows Riot no longer lists go; the rest keep their logs.
            self.windows
                .retain(|w| limits.iter().any(|&(_, period)| period == w.period));
            for (limit, period) in limits {
                match self.windows.iter_mut().find(|w| w.period == period) {
                    Some(window) => window.limit = limit,
                    None => self.windows.push(Window::new(limit, period)),
                }
            }
        }
        for (count, period) in counts.into_iter().flatten() {
            if let Some(window) = self.windows.iter_mut().find(|w| w.period == period) {
                window.pad(count, now);
            }
        }
    }
}

impl Window {
    fn new(limit: usize, period: Duration) -> Self {
        Self {
            limit,
            period,
            log: VecDeque::new(),
        }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&sent) = self.log.front() {
            if sent + self.period > now {
                break;
            }
            self.log.pop_front();
        }
    }

    /// How long until one more request fits this window. A request leaves the
    /// window exactly `period` after it was sent.
    fn wait(&mut self, now: Instant) -> Duration {
        self.prune(now);
        let len = self.log.len();
        if len < self.limit {
            return Duration::ZERO;
        }
        // `len - limit + 1` requests must expire; the last of them is this one.
        self.log
            .get(len - self.limit)
            .map_or(Duration::ZERO, |&sent| {
                (sent + self.period).saturating_duration_since(now)
            })
    }

    /// Makes the log hold at least `count` requests (up to the limit, which
    /// already blocks everything), by assuming the missing ones were sent now.
    /// That is the safe guess: they leave the window as late as possible.
    fn pad(&mut self, count: usize, now: Instant) {
        self.prune(now);
        let target = count.min(self.limit);
        while self.log.len() < target {
            self.log.push_back(now);
        }
    }
}

/// Parses `20:1,100:120` into `[(20, 1 s), (100, 120 s)]`. Anything else, an
/// empty value included, is `None`: the caller keeps what it knew.
fn parse_pairs(value: &str) -> Option<Pairs> {
    let mut pairs = Pairs::new();
    for pair in value.split(',') {
        let (count, seconds) = pair.split_once(':')?;
        let count: usize = count.trim().parse().ok()?;
        let seconds: u64 = seconds.trim().parse().ok()?;
        let period = Duration::from_secs(seconds);
        if count > MAX_COUNT || period.is_zero() || period > MAX_WINDOW {
            return None;
        }
        pairs.push((count, period));
    }
    Some(pairs)
}

/// A `count:seconds` header, such as `X-App-Rate-Limit-Count`.
fn pairs(headers: &HeaderMap, name: &str) -> Option<Pairs> {
    parse_pairs(headers.get(name)?.to_str().ok()?)
}

/// A limit header, such as `X-App-Rate-Limit`. A limit of zero requests would
/// block everything forever, so it counts as malformed.
fn limits(headers: &HeaderMap, name: &str) -> Option<Pairs> {
    pairs(headers, name).filter(|p| p.iter().all(|&(limit, _)| limit > 0))
}

/// `Retry-After` in whole seconds, at most [`MAX_RETRY_AFTER`].
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let seconds: u64 = headers
        .get("retry-after")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use reqwest::header::{HeaderName, HeaderValue};

    use super::*;

    const HOST: &str = "euw1";
    const OK: StatusCode = StatusCode::OK;
    const TOO_MANY: StatusCode = StatusCode::TOO_MANY_REQUESTS;

    fn headers(entries: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for &(name, value) in entries {
            map.insert(
                HeaderName::from_static(name),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    /// How long `acquire` took. Time is paused, so no time passes unless
    /// `acquire` sleeps.
    async fn waited(limiter: &RateLimiter, host: &'static str, method: &'static str) -> Duration {
        let start = Instant::now();
        limiter.acquire(host, method).await;
        start.elapsed()
    }

    /// Sleeping rounds up to the clock's tick, so allow a few milliseconds.
    #[track_caller]
    fn assert_waited(actual: Duration, expected: Duration) {
        assert!(
            actual >= expected && actual < expected + Duration::from_millis(10),
            "waited {actual:?}, expected {expected:?}"
        );
    }

    async fn acquire_n(limiter: &RateLimiter, host: &'static str, method: &'static str, n: usize) {
        for _ in 0..n {
            assert_eq!(waited(limiter, host, method).await, Duration::ZERO);
        }
    }

    #[test]
    fn parses_limit_headers() {
        let secs = Duration::from_secs;
        assert_eq!(
            parse_pairs("20:1,100:120"),
            Some(vec![(20, secs(1)), (100, secs(120))])
        );
        assert_eq!(parse_pairs("3:1"), Some(vec![(3, secs(1))]));
        assert_eq!(
            parse_pairs(" 20 : 1 , 100:120 "),
            Some(vec![(20, secs(1)), (100, secs(120))])
        );
        // Counts may be zero: nothing was counted yet.
        assert_eq!(parse_pairs("0:1"), Some(vec![(0, secs(1))]));
    }

    #[test]
    fn ignores_malformed_headers() {
        for bad in [
            "",
            " ",
            ",",
            "20",
            "20:",
            ":1",
            "a:b",
            "20:1,",
            "20:1,x",
            "20:1:2",
            "-1:1",
            "20:-1",
            "20:0",
            "20:1.5",
            "20:99999999999999999999",
            "20:9999999",
            "99999999999999:1",
        ] {
            assert_eq!(parse_pairs(bad), None, "{bad:?}");
        }

        let mut map = HeaderMap::new();
        assert_eq!(pairs(&map, "x-app-rate-limit"), None, "missing header");
        map.insert(
            "x-app-rate-limit",
            HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
        );
        assert_eq!(pairs(&map, "x-app-rate-limit"), None, "not text");

        // A limit of zero requests is not a limit worth believing.
        let zero = headers(&[("x-app-rate-limit", "0:1")]);
        assert_eq!(limits(&zero, "x-app-rate-limit"), None);
        assert!(pairs(&zero, "x-app-rate-limit").is_some());
    }

    #[test]
    fn parses_retry_after() {
        let secs = Duration::from_secs;
        assert_eq!(
            retry_after(&headers(&[("retry-after", "7")])),
            Some(secs(7))
        );
        assert_eq!(
            retry_after(&headers(&[("retry-after", " 7 ")])),
            Some(secs(7))
        );
        assert_eq!(
            retry_after(&headers(&[("retry-after", "0")])),
            Some(secs(0))
        );
        assert_eq!(
            retry_after(&headers(&[("retry-after", "99999")])),
            Some(MAX_RETRY_AFTER)
        );
        assert_eq!(retry_after(&headers(&[("retry-after", "soon")])), None);
        assert_eq!(retry_after(&headers(&[("retry-after", "")])), None);
        assert_eq!(retry_after(&headers(&[])), None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_21st_request_in_a_second_waits() {
        let limiter = RateLimiter::new();
        acquire_n(&limiter, HOST, "m", 20).await;
        assert_waited(waited(&limiter, HOST, "m").await, Duration::from_secs(1));
        // The window freed at 1 s, so 20 more fit before the next wait.
        acquire_n(&limiter, HOST, "m", 19).await;
        assert_waited(waited(&limiter, HOST, "m").await, Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn the_101st_request_in_two_minutes_waits() {
        let limiter = RateLimiter::new();
        let start = Instant::now();
        // 20 per second for 5 seconds is within both limits so far.
        for _ in 0..100 {
            limiter.acquire(HOST, "m").await;
        }
        assert_waited(start.elapsed(), Duration::from_secs(4));
        limiter.acquire(HOST, "m").await;
        assert_waited(start.elapsed(), Duration::from_secs(120));
    }

    #[tokio::test(start_paused = true)]
    async fn method_limits_are_per_method() {
        let limiter = RateLimiter::new();
        limiter.update(HOST, "a", &headers(&[("x-method-rate-limit", "2:10")]), OK);
        acquire_n(&limiter, HOST, "a", 2).await;
        // Another endpoint on the same host has no such limit.
        acquire_n(&limiter, HOST, "b", 3).await;
        assert_waited(waited(&limiter, HOST, "a").await, Duration::from_secs(10));
    }

    #[tokio::test(start_paused = true)]
    async fn hosts_are_independent() {
        let limiter = RateLimiter::new();
        acquire_n(&limiter, "euw1", "m", 20).await;
        acquire_n(&limiter, "europe", "m", 20).await;
        assert_waited(waited(&limiter, "euw1", "m").await, Duration::from_secs(1));

        // A method limit on one host leaves the same endpoint elsewhere alone.
        limiter.update("na1", "a", &headers(&[("x-method-rate-limit", "1:30")]), OK);
        acquire_n(&limiter, "na1", "a", 1).await;
        acquire_n(&limiter, "kr", "a", 5).await;
    }

    #[tokio::test(start_paused = true)]
    async fn count_headers_pad_the_log() {
        let limiter = RateLimiter::new();
        // Riot has seen 19 requests we don't know about.
        let reply = headers(&[
            ("x-app-rate-limit", "20:1,100:120"),
            ("x-app-rate-limit-count", "19:1,19:120"),
        ]);
        limiter.update(HOST, "m", &reply, OK);
        acquire_n(&limiter, HOST, "m", 1).await;
        assert_waited(waited(&limiter, HOST, "m").await, Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn count_headers_never_shrink_the_log() {
        let limiter = RateLimiter::new();
        acquire_n(&limiter, HOST, "m", 5).await;
        // Riot reports fewer than we sent (replies can arrive out of order).
        let reply = headers(&[("x-app-rate-limit-count", "1:1,1:120")]);
        limiter.update(HOST, "m", &reply, OK);
        acquire_n(&limiter, HOST, "m", 15).await;
        assert_waited(waited(&limiter, HOST, "m").await, Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn count_headers_pad_method_windows_too() {
        let limiter = RateLimiter::new();
        let reply = headers(&[
            ("x-method-rate-limit", "5:10"),
            ("x-method-rate-limit-count", "5:10"),
        ]);
        limiter.update(HOST, "a", &reply, OK);
        assert_waited(waited(&limiter, HOST, "a").await, Duration::from_secs(10));
        // A count for a window we don't have is ignored.
        let reply = headers(&[("x-method-rate-limit-count", "50:77")]);
        limiter.update(HOST, "b", &reply, OK);
        acquire_n(&limiter, HOST, "b", 3).await;
    }

    #[tokio::test(start_paused = true)]
    async fn huge_counts_are_capped_by_the_limit() {
        let limiter = RateLimiter::new();
        let reply = headers(&[("x-app-rate-limit-count", "900000:1,900000:120")]);
        limiter.update(HOST, "m", &reply, OK);
        // Padding stops at each limit, so both windows are full now, and the
        // 120 s one frees last.
        assert_waited(waited(&limiter, HOST, "m").await, Duration::from_secs(120));
    }

    #[tokio::test(start_paused = true)]
    async fn header_limits_replace_the_defaults() {
        let limiter = RateLimiter::new();
        let reply = headers(&[("x-app-rate-limit", "200:1,1000:120")]);
        limiter.update(HOST, "m", &reply, OK);
        // Past the default 20 per second, and the default 100 per 2 minutes.
        acquire_n(&limiter, HOST, "m", 150).await;

        // A lower limit applies too, including to requests already logged.
        let reply = headers(&[("x-app-rate-limit", "150:1")]);
        limiter.update(HOST, "m", &reply, OK);
        assert_waited(waited(&limiter, HOST, "m").await, Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn unusable_headers_keep_the_old_limits() {
        let limiter = RateLimiter::new();
        for bad in ["", "garbage", "0:1", "20:0"] {
            limiter.update(HOST, "m", &headers(&[("x-app-rate-limit", bad)]), OK);
        }
        acquire_n(&limiter, HOST, "m", 20).await;
        assert_waited(waited(&limiter, HOST, "m").await, Duration::from_secs(1));
    }

    #[test]
    fn replies_without_a_429_say_nothing_about_waiting() {
        let limiter = RateLimiter::new();
        let reply = headers(&[("retry-after", "5"), ("x-rate-limit-type", "application")]);
        for status in [OK, StatusCode::NOT_FOUND, StatusCode::SERVICE_UNAVAILABLE] {
            assert_eq!(limiter.update(HOST, "m", &reply, status), None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_application_429_blocks_the_whole_host() {
        let limiter = RateLimiter::new();
        let reply = headers(&[("retry-after", "3"), ("x-rate-limit-type", "application")]);
        let wait = limiter.update(HOST, "a", &reply, TOO_MANY);
        assert_eq!(wait, Some(Duration::from_secs(3)));

        assert_waited(waited(&limiter, HOST, "b").await, Duration::from_secs(3));
        // Other hosts have their own application limits.
        acquire_n(&limiter, "europe", "a", 1).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_method_429_blocks_only_that_method() {
        let limiter = RateLimiter::new();
        let reply = headers(&[("retry-after", "4"), ("x-rate-limit-type", "method")]);
        let wait = limiter.update(HOST, "a", &reply, TOO_MANY);
        assert_eq!(wait, Some(Duration::from_secs(4)));

        acquire_n(&limiter, HOST, "b", 1).await;
        assert_waited(waited(&limiter, HOST, "a").await, Duration::from_secs(4));
    }

    #[tokio::test(start_paused = true)]
    async fn a_429_that_names_no_scope_or_no_wait_blocks_nothing() {
        let limiter = RateLimiter::new();
        for kind in ["service", "application", "method"] {
            let reply = headers(&[("x-rate-limit-type", kind)]);
            let wait = limiter.update(HOST, "a", &reply, TOO_MANY);
            assert_eq!(wait, Some(SERVICE_BACKOFF), "{kind}");
        }
        // A `service` 429 with a wait names nobody's limit either.
        let reply = headers(&[("retry-after", "9"), ("x-rate-limit-type", "service")]);
        assert_eq!(
            limiter.update(HOST, "a", &reply, TOO_MANY),
            Some(Duration::from_secs(9))
        );
        // And neither does one with no type at all.
        let reply = headers(&[("retry-after", "9")]);
        assert_eq!(
            limiter.update(HOST, "a", &reply, TOO_MANY),
            Some(Duration::from_secs(9))
        );

        acquire_n(&limiter, HOST, "a", 5).await;
        acquire_n(&limiter, HOST, "b", 5).await;
    }

    #[test]
    fn retry_after_is_clamped() {
        let limiter = RateLimiter::new();
        let reply = headers(&[
            ("retry-after", "86400"),
            ("x-rate-limit-type", "application"),
        ]);
        assert_eq!(
            limiter.update(HOST, "a", &reply, TOO_MANY),
            Some(MAX_RETRY_AFTER)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn blocks_only_ever_extend() {
        let limiter = RateLimiter::new();
        let long = headers(&[("retry-after", "10"), ("x-rate-limit-type", "application")]);
        let short = headers(&[("retry-after", "2"), ("x-rate-limit-type", "application")]);
        limiter.update(HOST, "a", &long, TOO_MANY);
        limiter.update(HOST, "a", &short, TOO_MANY);
        assert_waited(waited(&limiter, HOST, "a").await, Duration::from_secs(10));
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_callers_never_overshoot() {
        let limiter = Arc::new(RateLimiter::new());
        let start = Instant::now();
        let tasks: Vec<_> = (0..45)
            .map(|_| {
                let limiter = Arc::clone(&limiter);
                tokio::spawn(async move {
                    limiter.acquire(HOST, "m").await;
                    start.elapsed()
                })
            })
            .collect();

        let mut per_second = [0; 4];
        for task in tasks {
            let seconds = task.await.unwrap().as_secs();
            per_second[usize::try_from(seconds).unwrap()] += 1;
        }
        // 20 in the first second, 20 in the second, the last 5 in the third.
        assert_eq!(per_second, [20, 20, 5, 0]);
    }
}

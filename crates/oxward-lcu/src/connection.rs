//! Keeps a connection to the League Client alive and reports what happens.
//!
//! [`watch`] spawns a task that moves between three states:
//!
//! - **Waiting**: no lockfile yet. Polls for it every `poll_interval`.
//! - **Connecting**: opens the event stream with the lockfile's credentials,
//!   retrying with a growing delay. The lockfile is re-read before every
//!   attempt, so a client that was closed (lockfile gone) or restarted
//!   (credentials changed) is noticed. A client that is still booting and a
//!   stale lockfile left by a crash both look like "connection refused", so
//!   this keeps trying quietly instead of warning on every attempt.
//! - **Connected**: forwards events until the stream ends, then goes back to
//!   Connecting with the same credentials.
//!
//! The receiver gets [`ConnectionEvent::Connected`] each time a stream is
//! open (also after a dropped connection, so the app can take a fresh
//! snapshot), and [`ConnectionEvent::Disconnected`] only when the client
//! itself went away. A dropped WebSocket to a client that is still running is
//! not a disconnect. The task ends when the receiver is dropped.

use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::{Credentials, Error, EventStream, LcuClient, LcuEvent, lockfile};

/// How many events can wait for a slow receiver before the stream is paused.
const CHANNEL_CAPACITY: usize = 64;
/// A connection attempt that takes longer than this counts as failed.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long attempts may fail before we say so at `info` level.
const SLOW_START_NOTICE: Duration = Duration::from_secs(30);

/// What the connection task reports.
#[derive(Debug)]
pub enum ConnectionEvent {
    /// The event stream is open. Take fresh snapshots now: events may have
    /// been missed since the last `Connected`.
    Connected(LcuClient),
    /// An update from the client.
    Event(LcuEvent),
    /// The client closed or was replaced. Only sent after a `Connected`.
    Disconnected,
}

/// Settings for [`watch`].
#[derive(Clone, Debug)]
pub struct Options {
    /// Folder that holds the `lockfile`.
    pub install_dir: PathBuf,
    /// Event names to subscribe to, e.g. `events::GAMEFLOW_PHASE`.
    pub subscriptions: Vec<String>,
    /// How often to look for the lockfile while the client isn't running.
    pub poll_interval: Duration,
    /// Delay before the first reconnect attempt. It doubles after every
    /// failure.
    pub retry_min: Duration,
    /// The reconnect delay never grows beyond this.
    pub retry_max: Duration,
}

impl Options {
    /// Options for the given subscriptions, with the install folder from
    /// [`lockfile::install_dir`] and default timings.
    pub fn new(subscriptions: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            install_dir: lockfile::install_dir(),
            subscriptions: subscriptions.into_iter().map(Into::into).collect(),
            poll_interval: Duration::from_secs(2),
            retry_min: Duration::from_millis(500),
            retry_max: Duration::from_secs(5),
        }
    }
}

/// Starts watching for the League client. Needs a running tokio runtime.
/// The task stops once the returned receiver is dropped.
pub fn watch(options: Options) -> mpsc::Receiver<ConnectionEvent> {
    let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
    let watcher = Watcher {
        options,
        tx,
        announced: false,
        told_waiting: false,
    };
    tokio::spawn(watcher.run());
    rx
}

enum State {
    Waiting,
    Connecting(Credentials),
    Connected(Credentials, Box<EventStream>),
}

/// What the lockfile says compared to the credentials we are using.
enum Lockfile {
    Unchanged,
    Gone,
    Changed(Credentials),
}

struct Watcher {
    options: Options,
    tx: mpsc::Sender<ConnectionEvent>,
    /// True between a sent `Connected` and the `Disconnected` that follows.
    announced: bool,
    /// The "waiting" line is shown once, at startup. After a disconnect the
    /// app says it is waiting, so repeating it would only add noise.
    told_waiting: bool,
}

// The state functions return `None` when the receiver is gone, which ends
// the task.
impl Watcher {
    async fn run(mut self) {
        let mut state = State::Waiting;
        loop {
            let next = match state {
                State::Waiting => self.wait().await,
                State::Connecting(credentials) => self.connect(credentials).await,
                State::Connected(credentials, stream) => self.forward(credentials, stream).await,
            };
            match next {
                Some(next) => state = next,
                None => return,
            }
        }
    }

    /// Polls for the lockfile.
    async fn wait(&mut self) -> Option<State> {
        loop {
            match Credentials::read_from(&self.options.install_dir) {
                Ok(credentials) => return Some(State::Connecting(credentials)),
                Err(Error::NotRunning(path)) => {
                    if !self.told_waiting {
                        info!(
                            "Waiting for the League client (looking for {}).",
                            path.display()
                        );
                        self.told_waiting = true;
                    }
                }
                Err(e) => debug!("Lockfile not usable yet: {e}"),
            }
            self.pause(self.options.poll_interval).await?;
        }
    }

    /// Retries until the event stream opens or the lockfile changes.
    async fn connect(&mut self, credentials: Credentials) -> Option<State> {
        let mut delay = self.options.retry_min.min(self.options.retry_max);
        let started = Instant::now();
        let mut told_user = false;
        loop {
            match self.check_lockfile(&credentials) {
                Lockfile::Unchanged => {}
                Lockfile::Gone => {
                    self.disconnect().await?;
                    return Some(State::Waiting);
                }
                Lockfile::Changed(new) => {
                    self.disconnect().await?;
                    return Some(State::Connecting(new));
                }
            }

            // Stay responsive to a dropped receiver even if the attempt hangs.
            let attempt = tokio::select! {
                () = self.tx.closed() => return None,
                attempt = self.open(&credentials) => attempt,
            };
            if let Some((client, stream)) = attempt {
                if self.announced {
                    info!("Reconnected to the League client.");
                } else {
                    info!(
                        "Connected to the League client (port {}).",
                        credentials.port
                    );
                }
                self.announced = true;
                self.send(ConnectionEvent::Connected(client)).await?;
                return Some(State::Connected(credentials, Box::new(stream)));
            }

            if !told_user && started.elapsed() >= SLOW_START_NOTICE {
                info!(
                    "The League client isn't answering yet (port {}). Still trying...",
                    credentials.port
                );
                told_user = true;
            }
            self.pause(delay).await?;
            delay = delay.saturating_mul(2).min(self.options.retry_max);
        }
    }

    /// Opens the event stream and builds the REST client. Failures are
    /// logged here; an unreachable client is expected while it boots.
    async fn open(&self, credentials: &Credentials) -> Option<(LcuClient, EventStream)> {
        let subscriptions: Vec<&str> = self
            .options
            .subscriptions
            .iter()
            .map(String::as_str)
            .collect();
        let stream = tokio::time::timeout(
            CONNECT_TIMEOUT,
            EventStream::connect(credentials, &subscriptions),
        )
        .await;
        let stream = match stream {
            Ok(Ok(stream)) => stream,
            Ok(Err(e)) => {
                debug!("Could not connect to port {}: {e}", credentials.port);
                return None;
            }
            Err(_) => {
                debug!("Connecting to port {} timed out.", credentials.port);
                return None;
            }
        };
        match LcuClient::new(credentials.clone()) {
            Ok(client) => Some((client, stream)),
            Err(e) => {
                warn!("Could not set up the REST client: {e}");
                None
            }
        }
    }

    /// Forwards events until the stream ends.
    async fn forward(
        &mut self,
        credentials: Credentials,
        mut stream: Box<EventStream>,
    ) -> Option<State> {
        loop {
            let next = tokio::select! {
                () = self.tx.closed() => return None,
                next = stream.next() => next,
            };
            match next {
                Some(Ok(event)) => self.send(ConnectionEvent::Event(event)).await?,
                Some(Err(e)) => {
                    debug!("Event stream failed: {e}");
                    break;
                }
                None => {
                    debug!("Event stream closed.");
                    break;
                }
            }
        }
        // Whether the client is gone or only the socket dropped is decided
        // in `connect`, which looks at the lockfile first.
        Some(State::Connecting(credentials))
    }

    /// Re-reads the lockfile. A file we can't read right now (for example one
    /// that is being written) counts as unchanged.
    fn check_lockfile(&self, current: &Credentials) -> Lockfile {
        match Credentials::read_from(&self.options.install_dir) {
            Ok(new) if new == *current => Lockfile::Unchanged,
            Ok(new) => Lockfile::Changed(new),
            Err(Error::NotRunning(_)) => Lockfile::Gone,
            Err(e) => {
                debug!("Lockfile not usable: {e}");
                Lockfile::Unchanged
            }
        }
    }

    /// Sends `Disconnected` if a `Connected` is still open.
    async fn disconnect(&mut self) -> Option<()> {
        if self.announced {
            self.announced = false;
            debug!("The League client went away.");
            self.send(ConnectionEvent::Disconnected).await?;
        }
        Some(())
    }

    async fn send(&self, event: ConnectionEvent) -> Option<()> {
        self.tx.send(event).await.ok()
    }

    /// Sleeps, but wakes up early (returning `None`) if the receiver is gone.
    async fn pause(&self, duration: Duration) -> Option<()> {
        tokio::select! {
            () = tokio::time::sleep(duration) => Some(()),
            () = self.tx.closed() => None,
        }
    }
}

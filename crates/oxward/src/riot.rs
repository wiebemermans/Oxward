//! Riot API lookups for the players in champ select, run as a background
//! task so the champ select view never waits for them.
//!
//! The view says who it wants over a `watch` channel; results come back over
//! an `mpsc` channel as each stage arrives. Allies first get rank and
//! mastery, then recent games.

use oxward_lcu::LcuClient;
use oxward_lcu::champ_select::Session;
use oxward_lcu::region::RegionLocale;
use oxward_riot::players::{PlayerInfo, PlayerLookup, RiotId};
use oxward_riot::{ApiKey, Platform, RiotClient, Target};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::config::Config;

pub const API_KEY_VAR: &str = "RIOT_API_KEY";
pub const PLATFORM_VAR: &str = "OXWARD_PLATFORM";

/// Who to look up, and for which queue's recent games.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub queue: Option<i64>,
    pub players: Vec<RiotId>,
}

impl Wanted {
    /// The allies the game shows by name. Hidden players are never included,
    /// so they are never looked up.
    pub fn from_session(session: &Session) -> Self {
        Self {
            queue: (session.queue_id > 0).then_some(session.queue_id),
            players: session
                .my_team
                .iter()
                .filter(|p| p.lookup_allowed())
                .map(|p| RiotId::new(&p.game_name, &p.tag_line))
                .collect(),
        }
    }
}

pub enum Update {
    Player(RiotId, Box<PlayerInfo>),
    /// The key was refused; no more lookups until Oxward restarts.
    KeyRejected,
}

struct Task {
    platform: Platform,
    wanted: watch::Sender<Wanted>,
    updates: mpsc::Receiver<Update>,
    handle: JoinHandle<()>,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

/// The Riot side of the app. Without a key it does nothing.
pub struct Riot {
    key: Option<ApiKey>,
    platform_override: Option<Platform>,
    task: Option<Task>,
}

impl Riot {
    pub fn from_config(config: &Config) -> Self {
        let key = config.get(API_KEY_VAR).as_deref().and_then(ApiKey::new);
        if key.is_none() {
            info!("No {API_KEY_VAR} set, so rank and mastery are off. See .env.example.");
        }
        let platform_override = config.get(PLATFORM_VAR).and_then(|p| match p.parse() {
            Ok(platform) => Some(platform),
            Err(e) => {
                warn!("{PLATFORM_VAR}: {e}. Using the client's server instead.");
                None
            }
        });
        Self {
            key,
            platform_override,
            task: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.key.is_some()
    }

    /// Makes sure a lookup task runs for the server this client is signed
    /// in to. Call on every connect: another account may be on another
    /// server.
    pub async fn connected(&mut self, client: &LcuClient) {
        let Some(key) = self.key.clone() else { return };
        let platform = match self.platform_override {
            Some(platform) => platform,
            None => match RegionLocale::fetch(client).await {
                Ok(locale) => match Platform::from_client_region(&locale.region) {
                    Some(platform) => platform,
                    None => {
                        warn!(
                            "Unknown server {:?}; set {PLATFORM_VAR} (for example euw1).",
                            locale.region
                        );
                        return;
                    }
                },
                Err(e) => {
                    debug!("could not read the client's server: {e}");
                    return;
                }
            },
        };
        if self.task.as_ref().is_some_and(|t| t.platform == platform) {
            return;
        }
        let client = match RiotClient::new(Target::Riot, Some(key)) {
            Ok(client) => client,
            Err(e) => {
                warn!("Riot API client failed to start: {e}");
                return;
            }
        };
        debug!("Riot API lookups for {platform}.");
        let (wanted_tx, wanted_rx) = watch::channel(Wanted::default());
        let (updates_tx, updates_rx) = mpsc::channel(16);
        let handle = tokio::spawn(run(
            PlayerLookup::new(client, platform),
            wanted_rx,
            updates_tx,
        ));
        self.task = Some(Task {
            platform,
            wanted: wanted_tx,
            updates: updates_rx,
            handle,
        });
    }

    /// Asks for these players. Repeating the same request is free.
    pub fn want(&self, wanted: Wanted) {
        if let Some(task) = &self.task {
            task.wanted.send_if_modified(|current| {
                let changed = *current != wanted;
                *current = wanted;
                changed
            });
        }
    }

    /// The next result. Waits forever while no task runs, so it can sit in a
    /// `select!`.
    pub async fn next_update(&mut self) -> Update {
        loop {
            let Some(task) = &mut self.task else {
                return std::future::pending().await;
            };
            match task.updates.recv().await {
                Some(Update::KeyRejected) => {
                    self.key = None;
                    self.task = None;
                    return Update::KeyRejected;
                }
                Some(update) => return update,
                // The task ended; it logged why.
                None => self.task = None,
            }
        }
    }
}

/// Looks up whoever is wanted: rank and mastery for everyone first, then
/// recent games. Starts over when the wanted players change; the caches make
/// that cheap.
async fn run(
    mut lookup: PlayerLookup,
    mut wanted: watch::Receiver<Wanted>,
    updates: mpsc::Sender<Update>,
) {
    loop {
        let current = wanted.borrow_and_update().clone();
        let mut infos: Vec<Option<PlayerInfo>> = vec![None; current.players.len()];

        'pass: {
            for (id, slot) in current.players.iter().zip(&mut infos) {
                if wanted.has_changed().unwrap_or(true) {
                    break 'pass;
                }
                match lookup.basics(id).await {
                    Ok(info) => {
                        *slot = Some(info.clone());
                        if updates
                            .send(Update::Player(id.clone(), Box::new(info)))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(e) if e.is_unauthorized() => return reject(&updates, &e).await,
                    Err(e) => debug!("could not look up an ally: {e}"),
                }
            }
            for (id, slot) in current.players.iter().zip(&mut infos) {
                let Some(info) = slot else { continue };
                if wanted.has_changed().unwrap_or(true) {
                    break 'pass;
                }
                match lookup.recent(id, current.queue).await {
                    Ok(games) => {
                        info.recent = Some(games);
                        let update = Update::Player(id.clone(), Box::new(info.clone()));
                        if updates.send(update).await.is_err() {
                            return;
                        }
                    }
                    Err(e) if e.is_unauthorized() => return reject(&updates, &e).await,
                    Err(e) => debug!("could not load an ally's recent games: {e}"),
                }
            }
        }

        if wanted.changed().await.is_err() {
            return;
        }
    }
}

async fn reject(updates: &mpsc::Sender<Update>, error: &oxward_riot::Error) {
    warn!("{error}. Rank and mastery are off until Oxward restarts.");
    let _ = updates.send(Update::KeyRejected).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION_JSON: &str =
        include_str!("../../oxward-lcu/tests/fixtures/champ_select_session.json");

    #[test]
    fn wants_only_allies_the_game_shows() {
        let session: Session = serde_json::from_str(SESSION_JSON).unwrap();
        let wanted = Wanted::from_session(&session);
        assert_eq!(
            wanted.players,
            [
                RiotId::new("Example Ally", "EUW"),
                RiotId::new("Example Me", "0001")
            ]
        );
        assert_eq!(wanted.queue, None);
    }

    #[test]
    fn wants_nobody_when_everyone_is_hidden() {
        let mut session: Session = serde_json::from_str(SESSION_JSON).unwrap();
        for p in &mut session.my_team {
            p.name_visibility_type = "HIDDEN".into();
        }
        session.queue_id = 420;
        let wanted = Wanted::from_session(&session);
        assert!(wanted.players.is_empty());
        assert_eq!(wanted.queue, Some(420));
    }
}

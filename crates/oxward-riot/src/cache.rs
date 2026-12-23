//! A small map whose entries expire, used to keep Riot lookups from repeating.
//!
//! Expiry uses tokio's clock, so tests can pause time and move it forward.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::time::Duration;
use tokio::time::Instant; // tokio's Instant, so tests can pause time

/// A map whose entries expire. Holds at most `capacity` entries.
pub struct TtlCache<K, V> {
    entries: HashMap<K, (Instant /* expires at */, V)>,
    capacity: usize,
}

// Only the size: the keys are Riot IDs and PUUIDs.
impl<K, V> fmt::Debug for TtlCache<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TtlCache")
            .field("entries", &self.entries.len())
            .field("capacity", &self.capacity)
            .finish()
    }
}

impl<K: Eq + Hash, V> TtlCache<K, V> {
    /// An empty cache that holds at most `capacity` entries.
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity,
        }
    }

    /// The value, if present and not expired.
    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let now = Instant::now();
        self.entries
            .get(key)
            .filter(|(expires_at, _)| now < *expires_at)
            .map(|(_, value)| value)
    }

    /// Inserts or replaces. When full: first drop expired entries; if still
    /// full, drop the entry that expires soonest.
    pub fn insert(&mut self, key: K, value: V, ttl: Duration) {
        if self.capacity == 0 {
            return;
        }
        let now = Instant::now();
        if !self.entries.contains_key(&key) && self.entries.len() >= self.capacity {
            self.entries.retain(|_, (expires_at, _)| now < *expires_at);
            if self.entries.len() >= self.capacity {
                self.drop_soonest_expiring();
            }
        }
        self.entries.insert(key, (now + ttl, value));
    }

    /// Removes the entry and returns its value, if it was present and not expired.
    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let now = Instant::now();
        let (expires_at, value) = self.entries.remove(key)?;
        (now < expires_at).then_some(value)
    }

    /// Drops every expired entry.
    pub fn purge_expired(&mut self) {
        let now = Instant::now();
        self.entries.retain(|_, (expires_at, _)| now < *expires_at);
    }

    /// Number of stored entries. Expired entries count until they are purged
    /// (by `purge_expired`, or when an insert needs room).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no entries are stored (expired ones included, as with `len`).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Removes one entry with the earliest expiry time. Written with `retain`
    /// so keys need no `Clone`.
    fn drop_soonest_expiring(&mut self) {
        let Some(soonest) = self
            .entries
            .values()
            .map(|(expires_at, _)| *expires_at)
            .min()
        else {
            return;
        };
        let mut dropped = false;
        self.entries.retain(|_, (expires_at, _)| {
            if !dropped && *expires_at == soonest {
                dropped = true;
                false
            } else {
                true
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[tokio::test(start_paused = true)]
    async fn fresh_entry_is_returned() {
        let mut cache = TtlCache::new(4);
        cache.insert("a", 1, 10 * SECOND);
        tokio::time::advance(5 * SECOND).await;
        assert_eq!(cache.get("a"), Some(&1));
    }

    #[tokio::test(start_paused = true)]
    async fn expired_entry_is_not_returned() {
        let mut cache = TtlCache::new(4);
        cache.insert("a", 1, 10 * SECOND);
        tokio::time::advance(10 * SECOND).await;
        assert_eq!(cache.get("a"), None);
    }

    #[tokio::test(start_paused = true)]
    async fn replacing_resets_the_ttl() {
        let mut cache = TtlCache::new(4);
        cache.insert("a", 1, 10 * SECOND);
        tokio::time::advance(8 * SECOND).await;
        cache.insert("a", 2, 10 * SECOND);
        tokio::time::advance(8 * SECOND).await;
        assert_eq!(cache.get("a"), Some(&2));
        assert_eq!(cache.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn full_cache_evicts_expired_before_live_entries() {
        let mut cache = TtlCache::new(2);
        cache.insert("short", 1, 5 * SECOND);
        cache.insert("long", 2, 100 * SECOND);
        tokio::time::advance(5 * SECOND).await;
        cache.insert("new", 3, 100 * SECOND);
        assert_eq!(cache.get("long"), Some(&2));
        assert_eq!(cache.get("new"), Some(&3));
        assert_eq!(cache.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn full_cache_evicts_soonest_expiring_when_nothing_expired() {
        let mut cache = TtlCache::new(2);
        cache.insert("soon", 1, 10 * SECOND);
        cache.insert("later", 2, 50 * SECOND);
        cache.insert("newest", 3, 50 * SECOND);
        assert_eq!(cache.get("soon"), None);
        assert_eq!(cache.get("later"), Some(&2));
        assert_eq!(cache.get("newest"), Some(&3));
        assert_eq!(cache.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn string_keys_look_up_with_str() {
        let mut cache: TtlCache<String, u32> = TtlCache::new(4);
        cache.insert("Faker#KR1".to_string(), 7, 10 * SECOND);
        assert_eq!(cache.get("Faker#KR1"), Some(&7));
        assert_eq!(cache.remove("Faker#KR1"), Some(7));
        assert!(cache.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn purge_drops_only_expired_entries() {
        let mut cache = TtlCache::new(4);
        cache.insert("a", 1, 5 * SECOND);
        cache.insert("b", 2, 50 * SECOND);
        tokio::time::advance(5 * SECOND).await;
        cache.purge_expired();
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("b"), Some(&2));
    }

    #[tokio::test(start_paused = true)]
    async fn remove_of_expired_entry_returns_none() {
        let mut cache = TtlCache::new(4);
        cache.insert("a", 1, 5 * SECOND);
        tokio::time::advance(5 * SECOND).await;
        assert_eq!(cache.remove("a"), None);
        assert!(cache.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn zero_capacity_stores_nothing() {
        let mut cache = TtlCache::new(0);
        cache.insert("a", 1, 10 * SECOND);
        assert_eq!(cache.get("a"), None);
        assert!(cache.is_empty());
    }
}

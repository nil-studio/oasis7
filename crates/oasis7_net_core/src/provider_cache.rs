use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

const DEFAULT_MAX_LOCAL_CONTENT_ENTRIES: usize = 4_096;

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

use super::distributed_dht::{DistributedDht, ProviderRecord};
use super::distributed_index_store::DistributedIndexStore;
use super::error::WorldError;
use super::provider_trim::trim_providers_by_recency;

#[derive(Debug, Clone)]
pub struct ProviderCacheConfig {
    pub provider_ttl_ms: i64,
    pub republish_interval_ms: i64,
    pub max_providers_per_content: usize,
}

impl Default for ProviderCacheConfig {
    fn default() -> Self {
        Self {
            provider_ttl_ms: 10 * 60 * 1000,
            republish_interval_ms: 5 * 60 * 1000,
            max_providers_per_content: 8,
        }
    }
}

#[derive(Clone)]
pub struct ProviderCache {
    dht: Arc<dyn DistributedDht + Send + Sync>,
    store: Arc<dyn DistributedIndexStore + Send + Sync>,
    provider_id: String,
    config: ProviderCacheConfig,
    max_local_content_entries: usize,
    local_content: Arc<Mutex<BTreeMap<(String, String), i64>>>,
    last_republish_ms: Arc<Mutex<i64>>,
}

impl ProviderCache {
    pub fn new(
        dht: Arc<dyn DistributedDht + Send + Sync>,
        store: Arc<dyn DistributedIndexStore + Send + Sync>,
        provider_id: impl Into<String>,
        config: ProviderCacheConfig,
    ) -> Self {
        Self {
            dht,
            store,
            provider_id: provider_id.into(),
            config,
            max_local_content_entries: DEFAULT_MAX_LOCAL_CONTENT_ENTRIES,
            local_content: Arc::new(Mutex::new(BTreeMap::new())),
            last_republish_ms: Arc::new(Mutex::new(0)),
        }
    }

    pub fn with_max_local_content_entries(mut self, max_entries: usize) -> Self {
        self.max_local_content_entries = max_entries.max(1);
        self
    }

    fn insert_bounded_local_content(&self, world_id: String, content_hash: String, now_ms: i64) {
        let mut local = lock_unpoisoned(&self.local_content);
        let key = (world_id, content_hash);
        if !local.contains_key(&key)
            && local.len() >= self.max_local_content_entries
            && let Some(oldest_key) = local
                .iter()
                .min_by_key(|(_, seen_ms)| **seen_ms)
                .map(|(entry_key, _)| entry_key.clone())
        {
            local.remove(&oldest_key);
        }
        local.insert(key, now_ms);
    }

    pub fn register_local_content(
        &self,
        world_id: &str,
        content_hash: &str,
    ) -> Result<(), WorldError> {
        let now = now_ms();
        self.register_local_content_at(world_id, content_hash, now)
    }

    pub fn register_local_content_at(
        &self,
        world_id: &str,
        content_hash: &str,
        now_ms: i64,
    ) -> Result<(), WorldError> {
        let record = ProviderRecord {
            provider_id: self.provider_id.clone(),
            last_seen_ms: now_ms,
            storage_total_bytes: None,
            storage_available_bytes: None,
            uptime_ratio_per_mille: None,
            challenge_pass_ratio_per_mille: None,
            load_ratio_per_mille: None,
            p50_read_latency_ms: None,
        };
        self.dht
            .publish_provider(world_id, content_hash, &self.provider_id)?;
        self.store.put_provider(world_id, content_hash, record)?;
        self.insert_bounded_local_content(world_id.to_string(), content_hash.to_string(), now_ms);
        Ok(())
    }

    pub fn query_providers(
        &self,
        world_id: &str,
        content_hash: &str,
    ) -> Result<Vec<ProviderRecord>, WorldError> {
        let now = now_ms();
        self.query_providers_at(world_id, content_hash, now)
    }

    pub fn query_providers_at(
        &self,
        world_id: &str,
        content_hash: &str,
        now_ms: i64,
    ) -> Result<Vec<ProviderRecord>, WorldError> {
        let cached = self.cached_providers(world_id, content_hash, now_ms)?;
        if !cached.is_empty() {
            return Ok(cached);
        }
        let providers = self.trim_providers(self.dht.get_providers(world_id, content_hash)?);
        self.cache_providers(world_id, content_hash, &providers)?;
        Ok(providers)
    }

    pub fn republish_local(&self) -> Result<usize, WorldError> {
        let now = now_ms();
        self.republish_local_at(now)
    }

    pub fn republish_local_at(&self, now_ms: i64) -> Result<usize, WorldError> {
        if self.config.republish_interval_ms > 0 {
            let last = lock_unpoisoned(&self.last_republish_ms);
            if now_ms >= *last
                && now_ms
                    .checked_sub(*last)
                    .is_some_and(|elapsed| elapsed < self.config.republish_interval_ms)
            {
                return Ok(0);
            }
        }

        let items: Vec<(String, String)> = {
            let local = lock_unpoisoned(&self.local_content);
            local
                .keys()
                .map(|(world_id, content_hash)| (world_id.clone(), content_hash.clone()))
                .collect()
        };

        let mut republished = 0usize;
        for (world_id, content_hash) in items {
            self.dht
                .publish_provider(&world_id, &content_hash, &self.provider_id)?;
            let record = ProviderRecord {
                provider_id: self.provider_id.clone(),
                last_seen_ms: now_ms,
                storage_total_bytes: None,
                storage_available_bytes: None,
                uptime_ratio_per_mille: None,
                challenge_pass_ratio_per_mille: None,
                load_ratio_per_mille: None,
                p50_read_latency_ms: None,
            };
            self.store.put_provider(&world_id, &content_hash, record)?;
            self.insert_bounded_local_content(world_id, content_hash, now_ms);
            republished = republished.saturating_add(1);
        }

        if self.config.republish_interval_ms > 0 {
            let mut last = lock_unpoisoned(&self.last_republish_ms);
            *last = now_ms;
        }

        Ok(republished)
    }

    fn cached_providers(
        &self,
        world_id: &str,
        content_hash: &str,
        now_ms: i64,
    ) -> Result<Vec<ProviderRecord>, WorldError> {
        let mut providers = self.store.get_providers(world_id, content_hash)?;
        if self.config.provider_ttl_ms > 0 {
            providers.retain(|record| {
                record.last_seen_ms <= now_ms
                    && now_ms
                        .checked_sub(record.last_seen_ms)
                        .is_some_and(|age| age <= self.config.provider_ttl_ms)
            });
        }
        Ok(self.trim_providers(providers))
    }

    fn cache_providers(
        &self,
        world_id: &str,
        content_hash: &str,
        providers: &[ProviderRecord],
    ) -> Result<(), WorldError> {
        for record in providers {
            self.store
                .put_provider(world_id, content_hash, record.clone())?;
        }
        Ok(())
    }

    fn trim_providers(&self, providers: Vec<ProviderRecord>) -> Vec<ProviderRecord> {
        trim_providers_by_recency(providers, self.config.max_providers_per_content)
    }
}

fn now_ms() -> i64 {
    super::util::unix_now_ms_i64()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use oasis7_proto::distributed::WorldHeadAnnounce;
    use oasis7_proto::distributed_dht::DistributedDht as ProtoDistributedDht;

    use super::super::distributed_dht::{MembershipDirectorySnapshot, SignedPeerRecord};
    use super::super::{InMemoryDht, InMemoryIndexStore};
    use super::*;

    #[derive(Default)]
    struct ToggleFailDht {
        inner: InMemoryDht,
        fail_publish: AtomicBool,
    }

    impl ProtoDistributedDht<WorldError> for ToggleFailDht {
        fn publish_provider(
            &self,
            world_id: &str,
            content_hash: &str,
            provider_id: &str,
        ) -> Result<(), WorldError> {
            if self.fail_publish.load(Ordering::SeqCst) {
                return Err(WorldError::NetworkProtocolUnavailable {
                    protocol: "test-dht-publish-failed".to_string(),
                });
            }
            self.inner
                .publish_provider(world_id, content_hash, provider_id)
        }

        fn get_providers(
            &self,
            world_id: &str,
            content_hash: &str,
        ) -> Result<Vec<ProviderRecord>, WorldError> {
            self.inner.get_providers(world_id, content_hash)
        }

        fn put_world_head(
            &self,
            world_id: &str,
            head: &WorldHeadAnnounce,
        ) -> Result<(), WorldError> {
            self.inner.put_world_head(world_id, head)
        }

        fn get_world_head(&self, world_id: &str) -> Result<Option<WorldHeadAnnounce>, WorldError> {
            self.inner.get_world_head(world_id)
        }

        fn put_membership_directory(
            &self,
            world_id: &str,
            snapshot: &MembershipDirectorySnapshot,
        ) -> Result<(), WorldError> {
            self.inner.put_membership_directory(world_id, snapshot)
        }

        fn get_membership_directory(
            &self,
            world_id: &str,
        ) -> Result<Option<MembershipDirectorySnapshot>, WorldError> {
            self.inner.get_membership_directory(world_id)
        }

        fn put_peer_record(
            &self,
            world_id: &str,
            record: &SignedPeerRecord,
        ) -> Result<(), WorldError> {
            self.inner.put_peer_record(world_id, record)
        }

        fn get_peer_record(
            &self,
            world_id: &str,
            peer_id: &str,
        ) -> Result<Option<SignedPeerRecord>, WorldError> {
            self.inner.get_peer_record(world_id, peer_id)
        }
    }

    fn cache_with_config(config: ProviderCacheConfig) -> ProviderCache {
        ProviderCache::new(
            Arc::new(InMemoryDht::new()),
            Arc::new(InMemoryIndexStore::new()),
            "node-1",
            config,
        )
    }

    #[test]
    fn provider_cache_returns_cached_entries() {
        let config = ProviderCacheConfig {
            provider_ttl_ms: 1000,
            ..ProviderCacheConfig::default()
        };
        let cache = cache_with_config(config);
        cache
            .register_local_content_at("w1", "hash-a", 100)
            .expect("register");

        let providers = cache
            .query_providers_at("w1", "hash-a", 150)
            .expect("query");
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].provider_id, "node-1");
    }

    #[test]
    fn provider_cache_refreshes_when_expired() {
        let config = ProviderCacheConfig {
            provider_ttl_ms: 10,
            ..ProviderCacheConfig::default()
        };
        let dht = Arc::new(InMemoryDht::new());
        let store = Arc::new(InMemoryIndexStore::new());
        let cache = ProviderCache::new(dht.clone(), store.clone(), "node-1", config);

        store
            .put_provider(
                "w1",
                "hash-b",
                ProviderRecord {
                    provider_id: "old".to_string(),
                    last_seen_ms: 1,
                    storage_total_bytes: None,
                    storage_available_bytes: None,
                    uptime_ratio_per_mille: None,
                    challenge_pass_ratio_per_mille: None,
                    load_ratio_per_mille: None,
                    p50_read_latency_ms: None,
                },
            )
            .expect("put provider");

        dht.publish_provider("w1", "hash-b", "peer-2")
            .expect("publish");

        let providers = cache
            .query_providers_at("w1", "hash-b", 1000)
            .expect("query");
        assert!(!providers.is_empty());
        let cached = store.get_providers("w1", "hash-b").expect("get cached");
        assert!(!cached.is_empty());
    }

    #[test]
    fn provider_cache_republishes_local_content() {
        let config = ProviderCacheConfig {
            republish_interval_ms: 50,
            ..ProviderCacheConfig::default()
        };
        let cache = cache_with_config(config);

        cache
            .register_local_content_at("w1", "hash-c", 10)
            .expect("register");
        let republished = cache.republish_local_at(100).expect("republish");
        assert_eq!(republished, 1);

        let providers = cache
            .query_providers_at("w1", "hash-c", 110)
            .expect("query");
        assert!(!providers.is_empty());
    }

    #[test]
    fn provider_cache_failed_register_does_not_pollute_local_set() {
        let dht = Arc::new(ToggleFailDht::default());
        dht.fail_publish.store(true, Ordering::SeqCst);
        let store = Arc::new(InMemoryIndexStore::new());
        let cache = ProviderCache::new(
            dht.clone(),
            store.clone(),
            "node-1",
            ProviderCacheConfig {
                republish_interval_ms: 50,
                ..ProviderCacheConfig::default()
            },
        );

        let err = cache
            .register_local_content_at("w1", "hash-fail", 100)
            .expect_err("publish should fail");
        assert!(matches!(err, WorldError::NetworkProtocolUnavailable { .. }));
        assert!(
            store
                .get_providers("w1", "hash-fail")
                .expect("stored providers")
                .is_empty()
        );

        dht.fail_publish.store(false, Ordering::SeqCst);
        let republished = cache.republish_local_at(200).expect("republish");
        assert_eq!(republished, 0);
    }

    #[test]
    fn provider_cache_handles_future_skew_and_clock_rollback() {
        let config = ProviderCacheConfig {
            provider_ttl_ms: 100,
            republish_interval_ms: 50,
            max_providers_per_content: 8,
        };
        let dht = Arc::new(InMemoryDht::new());
        let store = Arc::new(InMemoryIndexStore::new());
        let cache = ProviderCache::new(dht.clone(), store.clone(), "node-1", config);

        store
            .put_provider(
                "w1",
                "hash-skew",
                ProviderRecord {
                    provider_id: "future-peer".to_string(),
                    last_seen_ms: 5_000,
                    storage_total_bytes: None,
                    storage_available_bytes: None,
                    uptime_ratio_per_mille: None,
                    challenge_pass_ratio_per_mille: None,
                    load_ratio_per_mille: None,
                    p50_read_latency_ms: None,
                },
            )
            .expect("put future provider");
        dht.publish_provider("w1", "hash-skew", "fresh-peer")
            .expect("publish fresh provider");

        let providers = cache
            .query_providers_at("w1", "hash-skew", 1_000)
            .expect("query after rollback");
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].provider_id, "fresh-peer");

        cache
            .register_local_content_at("w1", "hash-local", 1_000)
            .expect("register");
        assert_eq!(cache.republish_local_at(1_100).expect("first republish"), 1);
        assert_eq!(cache.republish_local_at(1_120).expect("throttled"), 0);
        assert_eq!(
            cache
                .republish_local_at(900)
                .expect("clock rollback recovers republish"),
            1
        );
    }

    #[test]
    fn provider_cache_trims_dht_response_before_persisting_into_index_store() {
        let config = ProviderCacheConfig {
            provider_ttl_ms: 1_000,
            republish_interval_ms: 50,
            max_providers_per_content: 2,
        };
        let dht = Arc::new(InMemoryDht::new());
        let store = Arc::new(InMemoryIndexStore::new());
        let cache = ProviderCache::new(dht.clone(), store.clone(), "node-1", config);

        for idx in 0..5 {
            dht.publish_provider("w1", "hash-cap", &format!("peer-{idx}"))
                .expect("publish provider");
        }

        let returned = cache
            .query_providers_at("w1", "hash-cap", 5_000)
            .expect("query providers");
        assert_eq!(returned.len(), 2);
        let stored = store
            .get_providers("w1", "hash-cap")
            .expect("stored providers");
        assert_eq!(stored.len(), 2);
    }

    #[test]
    fn provider_cache_evicts_oldest_local_content_and_recovers_from_poisoned_locks() {
        let config = ProviderCacheConfig {
            provider_ttl_ms: 1_000,
            republish_interval_ms: 10,
            max_providers_per_content: 4,
        };
        let dht = Arc::new(InMemoryDht::new());
        let store = Arc::new(InMemoryIndexStore::new());
        let cache =
            ProviderCache::new(dht, store, "node-1", config).with_max_local_content_entries(2);

        cache
            .register_local_content_at("w1", "oldest", 100)
            .expect("register oldest");
        cache
            .register_local_content_at("w1", "middle", 200)
            .expect("register middle");
        cache
            .register_local_content_at("w1", "newest", 300)
            .expect("register newest");

        {
            let local = lock_unpoisoned(&cache.local_content);
            assert_eq!(local.len(), 2);
            assert!(!local.contains_key(&("w1".to_string(), "oldest".to_string())));
            assert!(local.contains_key(&("w1".to_string(), "middle".to_string())));
            assert!(local.contains_key(&("w1".to_string(), "newest".to_string())));
        }

        let poisoned_cache = cache.clone();
        let _ = std::thread::spawn(move || {
            let _g1 = poisoned_cache.local_content.lock().unwrap();
            let _g2 = poisoned_cache.last_republish_ms.lock().unwrap();
            panic!("simulate lock holder panic");
        })
        .join();

        assert_eq!(
            cache
                .republish_local_at(400)
                .expect("recover poisoned locks"),
            2
        );
    }
}

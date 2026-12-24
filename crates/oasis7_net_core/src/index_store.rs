use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use oasis7_proto::distributed::WorldHeadAnnounce;

use super::distributed_dht::ProviderRecord;
use super::error::WorldError;

const DEFAULT_MAX_INDEXED_WORLDS: usize = 1_024;
const DEFAULT_MAX_CONTENTS_PER_WORLD: usize = 4_096;
const DEFAULT_MAX_PROVIDERS_PER_CONTENT: usize = 64;

type ProviderRecordsByProvider = BTreeMap<String, ProviderRecord>;
type ProviderRecordsByContent = BTreeMap<String, ProviderRecordsByProvider>;
type ProviderRecordsByWorld = BTreeMap<String, ProviderRecordsByContent>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadIndexRecord {
    pub head: WorldHeadAnnounce,
    pub updated_at_ms: i64,
}

pub trait DistributedIndexStore {
    fn put_head(&self, head: WorldHeadAnnounce) -> Result<(), WorldError>;
    fn get_head(&self, world_id: &str) -> Result<Option<HeadIndexRecord>, WorldError>;

    fn put_provider(
        &self,
        world_id: &str,
        content_hash: &str,
        record: ProviderRecord,
    ) -> Result<(), WorldError>;
    fn get_providers(
        &self,
        world_id: &str,
        content_hash: &str,
    ) -> Result<Vec<ProviderRecord>, WorldError>;
}

#[derive(Debug, Clone)]
pub struct InMemoryIndexStore {
    heads: Arc<Mutex<BTreeMap<String, HeadIndexRecord>>>,
    providers: Arc<Mutex<ProviderRecordsByWorld>>,
    max_worlds: usize,
    max_contents_per_world: usize,
    max_providers_per_content: usize,
}

impl Default for InMemoryIndexStore {
    fn default() -> Self {
        Self::with_limits(
            DEFAULT_MAX_INDEXED_WORLDS,
            DEFAULT_MAX_CONTENTS_PER_WORLD,
            DEFAULT_MAX_PROVIDERS_PER_CONTENT,
        )
    }
}

impl InMemoryIndexStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(
        max_worlds: usize,
        max_contents_per_world: usize,
        max_providers_per_content: usize,
    ) -> Self {
        Self {
            heads: Arc::new(Mutex::new(BTreeMap::new())),
            providers: Arc::new(Mutex::new(BTreeMap::new())),
            max_worlds: max_worlds.max(1),
            max_contents_per_world: max_contents_per_world.max(1),
            max_providers_per_content: max_providers_per_content.max(1),
        }
    }
}

impl DistributedIndexStore for InMemoryIndexStore {
    fn put_head(&self, head: WorldHeadAnnounce) -> Result<(), WorldError> {
        let mut heads = self
            .heads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !heads.contains_key(&head.world_id)
            && heads.len() >= self.max_worlds
            && let Some(oldest_world) = heads
                .iter()
                .min_by_key(|(world, rec)| (rec.updated_at_ms, *world))
                .map(|(world, _)| world.clone())
        {
            heads.remove(&oldest_world);
        }
        heads.insert(
            head.world_id.clone(),
            HeadIndexRecord {
                head,
                updated_at_ms: now_ms(),
            },
        );
        Ok(())
    }

    fn get_head(&self, world_id: &str) -> Result<Option<HeadIndexRecord>, WorldError> {
        let heads = self
            .heads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(heads.get(world_id).cloned())
    }

    fn put_provider(
        &self,
        world_id: &str,
        content_hash: &str,
        record: ProviderRecord,
    ) -> Result<(), WorldError> {
        let mut providers = self
            .providers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !providers.contains_key(world_id)
            && providers.len() >= self.max_worlds
            && let Some(oldest_world) = providers.keys().next().cloned()
        {
            providers.remove(&oldest_world);
        }
        let by_content = providers.entry(world_id.to_string()).or_default();
        if !by_content.contains_key(content_hash)
            && by_content.len() >= self.max_contents_per_world
            && let Some(oldest_content) = by_content
                .iter()
                .min_by_key(|(hash, records)| {
                    let newest_seen = records
                        .values()
                        .map(|r| r.last_seen_ms)
                        .max()
                        .unwrap_or(i64::MIN);
                    (newest_seen, *hash)
                })
                .map(|(hash, _)| hash.clone())
        {
            by_content.remove(&oldest_content);
        }
        let by_provider = by_content.entry(content_hash.to_string()).or_default();
        if !by_provider.contains_key(&record.provider_id)
            && by_provider.len() >= self.max_providers_per_content
            && let Some(stale_provider) = by_provider
                .iter()
                .min_by_key(|(pid, rec)| (rec.last_seen_ms, *pid))
                .map(|(pid, _)| pid.clone())
        {
            by_provider.remove(&stale_provider);
        }
        by_provider.insert(record.provider_id.clone(), record);
        Ok(())
    }

    fn get_providers(
        &self,
        world_id: &str,
        content_hash: &str,
    ) -> Result<Vec<ProviderRecord>, WorldError> {
        let providers = self
            .providers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(providers
            .get(world_id)
            .and_then(|records_by_hash| records_by_hash.get(content_hash))
            .map(|records| records.values().cloned().collect())
            .unwrap_or_default())
    }
}

fn now_ms() -> i64 {
    super::util::unix_now_ms_i64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider_record(id: &str, last_seen_ms: i64) -> ProviderRecord {
        ProviderRecord {
            provider_id: id.to_string(),
            last_seen_ms,
            storage_total_bytes: None,
            storage_available_bytes: None,
            uptime_ratio_per_mille: None,
            challenge_pass_ratio_per_mille: None,
            load_ratio_per_mille: None,
            p50_read_latency_ms: None,
        }
    }

    #[test]
    fn index_store_round_trip_head() {
        let store = InMemoryIndexStore::new();
        let head = WorldHeadAnnounce {
            world_id: "w1".to_string(),
            height: 5,
            block_hash: "b1".to_string(),
            state_root: "s1".to_string(),
            timestamp_ms: 1,
            signature: "sig".to_string(),
        };
        store.put_head(head.clone()).expect("put head");
        let loaded = store.get_head("w1").expect("get head");
        assert!(loaded.is_some());
        assert_eq!(loaded.expect("head").head, head);
    }

    #[test]
    fn index_store_round_trip_providers() {
        let store = InMemoryIndexStore::new();
        store
            .put_provider("w1", "hash", provider_record("p1", 1))
            .expect("put provider");
        store
            .put_provider("w1", "hash", provider_record("p2", 2))
            .expect("put provider");
        let providers = store.get_providers("w1", "hash").expect("get providers");
        assert_eq!(providers.len(), 2);
    }

    #[test]
    fn index_store_evicts_oldest_entries_when_capacity_exceeded() {
        let store = InMemoryIndexStore::with_limits(2, 2, 2);
        store
            .put_provider("w1", "h1", provider_record("p1", 10))
            .expect("put p1");
        store
            .put_provider("w1", "h1", provider_record("p2", 20))
            .expect("put p2");
        store
            .put_provider("w1", "h1", provider_record("p3", 30))
            .expect("put p3");
        let providers = store.get_providers("w1", "h1").expect("get h1");
        assert_eq!(providers.len(), 2);
        assert!(providers.iter().any(|p| p.provider_id == "p2"));
        assert!(providers.iter().any(|p| p.provider_id == "p3"));
    }
}

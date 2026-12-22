use std::collections::{BTreeMap, VecDeque};

use super::ModuleArtifact;

#[derive(Debug, Clone)]
pub struct BoundedLruCache<V> {
    capacity: usize,
    cache: BTreeMap<String, V>,
    recent_by_key: BTreeMap<String, u128>,
    keys_by_recent: BTreeMap<u128, String>,
    next_recent: u128,
}
impl<V: PartialEq> PartialEq for BoundedLruCache<V> {
    fn eq(&self, other: &Self) -> bool {
        self.capacity == other.capacity
            && self.cache == other.cache
            && self.lru_keys().eq(other.lru_keys())
    }
}
impl<V: Eq> Eq for BoundedLruCache<V> {}
impl<V> BoundedLruCache<V> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            cache: BTreeMap::new(),
            recent_by_key: BTreeMap::new(),
            keys_by_recent: BTreeMap::new(),
            next_recent: 0,
        }
    }
    pub fn capacity(&self) -> usize {
        self.capacity
    }
    pub fn len(&self) -> usize {
        self.cache.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        self.prune();
    }
    pub fn insert(&mut self, key: String, value: V) {
        self.cache.insert(key.clone(), value);
        self.touch(&key);
        self.prune();
    }
    pub fn lru_keys(&self) -> impl Iterator<Item = &str> {
        self.keys_by_recent.values().map(String::as_str)
    }
    fn touch(&mut self, key: &str) {
        if !self.cache.contains_key(key) {
            return;
        }
        let recent = self.next_recent;
        self.next_recent = self.next_recent.saturating_add(1);
        if let Some(previous_recent) = self.recent_by_key.insert(key.to_string(), recent) {
            self.keys_by_recent.remove(&previous_recent);
        }
        self.keys_by_recent.insert(recent, key.to_string());
    }
    fn prune(&mut self) {
        if self.capacity == 0 {
            self.cache.clear();
            self.recent_by_key.clear();
            self.keys_by_recent.clear();
            return;
        }
        while self.cache.len() > self.capacity {
            if let Some((recent, evicted)) = self.keys_by_recent.pop_first() {
                self.cache.remove(&evicted);
                self.recent_by_key.remove(&evicted);
                debug_assert!(!self.keys_by_recent.contains_key(&recent));
            } else {
                break;
            }
        }
    }
    pub fn get_cloned(&mut self, key: &str) -> Option<V>
    where
        V: Clone,
    {
        let value = self.cache.get(key)?.clone();
        self.touch(key);
        Some(value)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedFifoCache<V> {
    capacity: usize,
    cache: BTreeMap<String, V>,
    insertion_order: VecDeque<String>,
}
impl<V> BoundedFifoCache<V> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            cache: BTreeMap::new(),
            insertion_order: VecDeque::new(),
        }
    }
    pub fn len(&self) -> usize {
        self.cache.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
    pub fn insert(&mut self, key: String, value: V) {
        if self.capacity == 0 {
            self.cache.clear();
            self.insertion_order.clear();
            return;
        }
        if let Some(entry) = self.cache.get_mut(&key) {
            *entry = value;
            return;
        }
        while self.cache.len() >= self.capacity {
            if let Some(evicted) = self.insertion_order.pop_front() {
                self.cache.remove(&evicted);
            } else {
                break;
            }
        }

        self.insertion_order.push_back(key.clone());
        self.cache.insert(key, value);
    }

    pub fn get_cloned(&self, key: &str) -> Option<V>
    where
        V: Clone,
    {
        self.cache.get(key).cloned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleCache {
    pub(crate) artifacts: BoundedLruCache<ModuleArtifact>,
}

impl ModuleCache {
    pub fn new(max_cached_modules: usize) -> Self {
        Self {
            artifacts: BoundedLruCache::new(max_cached_modules),
        }
    }

    pub fn max_cached_modules(&self) -> usize {
        self.artifacts.capacity()
    }

    pub fn len(&self) -> usize {
        self.artifacts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.artifacts.is_empty()
    }

    /// Borrow the cached keys and artifacts without refreshing their LRU order.
    /// The iterator is in key order and does not clone artifact byte owners.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &ModuleArtifact)> {
        self.artifacts
            .cache
            .iter()
            .map(|(key, artifact)| (key.as_str(), artifact))
    }

    pub fn set_max_cached_modules(&mut self, max_cached_modules: usize) {
        self.artifacts.set_capacity(max_cached_modules);
    }

    /// Borrow an artifact without changing the cache's recency ordering.
    pub fn peek(&self, wasm_hash: &str) -> Option<&ModuleArtifact> {
        self.artifacts.cache.get(wasm_hash)
    }

    pub fn get(&mut self, wasm_hash: &str) -> Option<ModuleArtifact> {
        self.artifacts.get_cloned(wasm_hash)
    }

    pub fn insert(&mut self, artifact: ModuleArtifact) {
        let key = artifact.wasm_hash.clone();
        self.artifacts.insert(key, artifact);
    }
}

impl Default for ModuleCache {
    fn default() -> Self {
        Self::new(8)
    }
}

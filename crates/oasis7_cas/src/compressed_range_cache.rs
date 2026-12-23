use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use oasis7_proto::world_error::WorldError;

pub(super) const ENTRY_MAX_BYTES: u64 = 32 * 1024 * 1024;
pub(super) const MAX_ZSTD_WINDOW_LOG: u32 = 23;
const MAX_ENTRIES: usize = 2;
const INITIAL_DECODE_CAPACITY_CAP: usize = 256 * 1024;
type CacheKey = (PathBuf, u64, u64);
type CacheEntry = Arc<Mutex<Option<Vec<u8>>>>;
type Cache = HashMap<CacheKey, CacheEntry>;
#[derive(Default)]
struct CacheState {
    entries: Cache,
    fifo: VecDeque<CacheKey>,
}
impl CacheState {
    fn entry_for(&mut self, cache_key: CacheKey) -> CacheEntry {
        if let Some(entry) = self.entries.get(&cache_key) {
            Arc::clone(entry)
        } else {
            if self.entries.len() >= MAX_ENTRIES
                && let Some(evicted) = self.fifo.pop_front()
            {
                self.entries.remove(&evicted);
            }
            let entry = Arc::new(Mutex::new(None));
            self.entries.insert(cache_key.clone(), Arc::clone(&entry));
            self.fifo.push_back(cache_key);
            entry
        }
    }
}
static CACHE: OnceLock<Mutex<CacheState>> = OnceLock::new();

pub(super) fn read_cached_range(
    file: fs::File,
    path: PathBuf,
    offset: u64,
    limit: usize,
    raw_len: u64,
) -> Result<(Vec<u8>, bool), WorldError> {
    let physical_len = file.metadata()?.len();
    let cache_key = (path, physical_len, raw_len);
    let entry = {
        let mut cache = CACHE
            .get_or_init(|| Mutex::new(CacheState::default()))
            .lock()
            .expect("compressed range cache");
        cache.entry_for(cache_key)
    };
    let mut decoded = entry.lock().expect("compressed range cache entry");
    if decoded.is_none() {
        let mut decoder = zstd::stream::read::Decoder::new(file)?;
        decoder.window_log_max(MAX_ZSTD_WINDOW_LOG)?;
        let probe_limit =
            raw_len
                .checked_add(1)
                .ok_or_else(|| WorldError::DistributedValidationFailed {
                    reason: "compressed blob raw_len overflow".to_string(),
                })?;
        let alloc_hint = usize::try_from(raw_len)
            .unwrap_or(INITIAL_DECODE_CAPACITY_CAP)
            .min(INITIAL_DECODE_CAPACITY_CAP);
        let mut bytes = Vec::with_capacity(alloc_hint);
        decoder.take(probe_limit).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != raw_len {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "compressed blob decoded length mismatch: expected={raw_len}, actual={}",
                    bytes.len()
                ),
            });
        }
        *decoded = Some(bytes);
    }
    let bytes = decoded.as_ref().expect("cache entry just populated");
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    if offset >= bytes.len() {
        return Ok((Vec::new(), true));
    }
    let end = offset.saturating_add(limit).min(bytes.len());
    Ok((bytes[offset..end].to_vec(), end == bytes.len()))
}

#[test]
fn fifo_cache_rotation_isolated_from_other_readers() {
    let mut cache = CacheState::default();
    let key = |name: &str| (PathBuf::from(name), 10, 20);
    let a = key("a");
    let b = key("b");
    let c = key("c");

    let first = cache.entry_for(a.clone());
    let _second = cache.entry_for(b.clone());
    assert!(Arc::ptr_eq(&first, &cache.entry_for(a.clone())));
    let retained = cache.entry_for(c.clone());
    assert_eq!(cache.entries.len(), 2);
    assert_eq!(cache.fifo, VecDeque::from([b, c.clone()]));
    assert!(!cache.entries.contains_key(&a));

    // Eviction removes the cache's reference, not an in-flight reader's entry.
    // As in production, decoding may finish after two unrelated insertions.
    let mut decoding = retained.lock().expect("retained cache entry");
    let d = key("d");
    let e = key("e");
    let _fourth = cache.entry_for(d.clone());
    let _fifth = cache.entry_for(e.clone());
    assert_eq!(cache.entries.len(), 2);
    assert_eq!(cache.fifo, VecDeque::from([d, e]));
    assert!(!cache.entries.contains_key(&c));
    *decoding = Some(vec![b'c'; 20]);
    drop(decoding);

    assert_eq!(
        retained.lock().expect("in-flight reader").as_deref(),
        Some(&[b'c'; 20][..])
    );
    let fresh = cache.entry_for(c);
    assert!(!Arc::ptr_eq(&retained, &fresh));
    assert!(fresh.lock().expect("fresh entry").is_none());
}

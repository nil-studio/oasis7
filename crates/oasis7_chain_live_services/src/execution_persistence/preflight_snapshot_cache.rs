use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

use crate::oasis7_runtime::{
    Journal, ReleaseSecurityPolicy, Snapshot, World as RuntimeWorld, WorldState,
};

use super::driver_persistence::{
    load_execution_world, normalize_execution_world_main_token_config_for_policy,
};

const MAX_PREFLIGHT_CACHE_ENTRIES: usize = 64;

pub struct PreflightWorldView {
    snapshot: Snapshot,
    journal: Journal,
}

impl PreflightWorldView {
    fn from_world(execution_world: &RuntimeWorld) -> Self {
        let policy = ReleaseSecurityPolicy::production_hardened();
        let mut normalized = execution_world
            .clone()
            .with_release_security_policy(policy.clone());
        normalize_execution_world_main_token_config_for_policy(&mut normalized, policy);
        Self {
            snapshot: normalized.snapshot(),
            journal: normalized.journal().clone(),
        }
    }

    pub fn state(&self) -> &WorldState {
        &self.snapshot.state
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    pub fn policy_epoch(&self) -> u64 {
        let epoch_len = self
            .snapshot
            .governance_execution_policy
            .epoch_length_ticks
            .max(1);
        self.snapshot.state.time / epoch_len
    }

    pub fn materialize_dry_run_world(&self) -> Result<RuntimeWorld, String> {
        let policy = ReleaseSecurityPolicy::production_hardened();
        let mut world =
            oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
                self.snapshot.clone(),
                self.journal.clone(),
                policy.clone(),
            )
            .map_err(|err| format!("materialize cached preflight world failed: {err:?}"))?;
        normalize_execution_world_main_token_config_for_policy(&mut world, policy);
        Ok(world)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileMetaStamp {
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskPersistenceStamp {
    snapshot: Option<FileMetaStamp>,
    journal: Option<FileMetaStamp>,
}

impl DiskPersistenceStamp {
    fn probe(world_dir: &Path) -> Self {
        Self {
            snapshot: probe_file(world_dir.join("snapshot.json").as_path()),
            journal: probe_file(world_dir.join("journal.json").as_path()),
        }
    }

    fn both_files_exist(&self) -> bool {
        self.snapshot.is_some() && self.journal.is_some()
    }
}

fn probe_file(path: &Path) -> Option<FileMetaStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(FileMetaStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

struct CachedPreflightWorld {
    view: Arc<PreflightWorldView>,
    committed_in_process: bool,
    disk_stamp: Option<DiskPersistenceStamp>,
}

static PREFLIGHT_WORLD_CACHE: OnceLock<RwLock<HashMap<PathBuf, CachedPreflightWorld>>> =
    OnceLock::new();
static PREFLIGHT_DISK_DESERIALIZATIONS: AtomicU64 = AtomicU64::new(0);
static PREFLIGHT_DIR_DISK_DESERIALIZATIONS: OnceLock<RwLock<HashMap<PathBuf, u64>>> =
    OnceLock::new();

fn cache_lock() -> &'static RwLock<HashMap<PathBuf, CachedPreflightWorld>> {
    PREFLIGHT_WORLD_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn dir_counter_lock() -> &'static RwLock<HashMap<PathBuf, u64>> {
    PREFLIGHT_DIR_DISK_DESERIALIZATIONS.get_or_init(|| RwLock::new(HashMap::new()))
}

fn record_dir_disk_deserialization(world_dir: &Path, canonical_key: &Path) {
    let mut guard = dir_counter_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !guard.contains_key(canonical_key)
        && guard.len() >= MAX_PREFLIGHT_CACHE_ENTRIES
        && let Some(evict_key) = guard.keys().next().cloned()
    {
        guard.remove(&evict_key);
    }
    *guard.entry(canonical_key.to_path_buf()).or_insert(0) += 1;
    if canonical_key != world_dir {
        *guard.entry(world_dir.to_path_buf()).or_insert(0) += 1;
    }
}

fn normalize_cache_key(world_dir: &Path) -> PathBuf {
    fs::canonicalize(world_dir).unwrap_or_else(|_| world_dir.to_path_buf())
}

fn insert_bounded_cache_entry(
    cache: &mut HashMap<PathBuf, CachedPreflightWorld>,
    key: PathBuf,
    entry: CachedPreflightWorld,
) {
    if !cache.contains_key(&key) && cache.len() >= MAX_PREFLIGHT_CACHE_ENTRIES {
        let evict_key = cache
            .iter()
            .find(|(_, candidate)| !candidate.committed_in_process)
            .or_else(|| cache.iter().next())
            .map(|(k, _)| k.clone());
        if let Some(evict_key) = evict_key {
            cache.remove(&evict_key);
        }
    }
    cache.insert(key, entry);
}

pub fn preflight_disk_deserialization_count() -> u64 {
    PREFLIGHT_DISK_DESERIALIZATIONS.load(Ordering::SeqCst)
}

pub fn preflight_disk_deserialization_count_for_dir(world_dir: &Path) -> u64 {
    let canonical_key = normalize_cache_key(world_dir);
    let guard = dir_counter_lock()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .get(&canonical_key)
        .or_else(|| guard.get(world_dir))
        .copied()
        .unwrap_or(0)
}

pub fn invalidate_preflight_execution_world_cache(world_dir: &Path) {
    let canonical_key = normalize_cache_key(world_dir);
    {
        let mut guard = cache_lock()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(world_dir);
        guard.remove(canonical_key.as_path());
    }
    let mut counts = dir_counter_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    counts.remove(world_dir);
    counts.remove(canonical_key.as_path());
}

pub fn refresh_preflight_execution_world_cache(world_dir: &Path, execution_world: &RuntimeWorld) {
    let shared = Arc::new(PreflightWorldView::from_world(execution_world));
    let key = normalize_cache_key(world_dir);
    let mut guard = cache_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if key.as_path() != world_dir {
        insert_bounded_cache_entry(
            &mut guard,
            world_dir.to_path_buf(),
            CachedPreflightWorld {
                view: Arc::clone(&shared),
                committed_in_process: true,
                disk_stamp: None,
            },
        );
    }
    insert_bounded_cache_entry(
        &mut guard,
        key,
        CachedPreflightWorld {
            view: shared,
            committed_in_process: true,
            disk_stamp: None,
        },
    );
}

pub fn load_cached_execution_world_for_preflight(
    world_dir: &Path,
) -> Result<Arc<PreflightWorldView>, String> {
    {
        let guard = cache_lock()
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get(world_dir)
            && entry.committed_in_process
        {
            return Ok(Arc::clone(&entry.view));
        }
    }

    let key = normalize_cache_key(world_dir);
    {
        let guard = cache_lock()
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get(&key) {
            if entry.committed_in_process {
                return Ok(Arc::clone(&entry.view));
            }
            let current_stamp = DiskPersistenceStamp::probe(world_dir);
            if entry.disk_stamp.as_ref() == Some(&current_stamp) {
                return Ok(Arc::clone(&entry.view));
            }
        }
    }

    let stamp = DiskPersistenceStamp::probe(world_dir);
    if stamp.both_files_exist() {
        PREFLIGHT_DISK_DESERIALIZATIONS.fetch_add(1, Ordering::SeqCst);
        record_dir_disk_deserialization(world_dir, key.as_path());
    }
    let loaded_world = load_execution_world(world_dir)?;
    let loaded = Arc::new(PreflightWorldView::from_world(&loaded_world));
    let mut guard = cache_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(existing) = guard.get(&key)
        && existing.committed_in_process
    {
        return Ok(Arc::clone(&existing.view));
    }
    insert_bounded_cache_entry(
        &mut guard,
        key,
        CachedPreflightWorld {
            view: Arc::clone(&loaded),
            committed_in_process: false,
            disk_stamp: Some(stamp),
        },
    );
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_persistence::persist_execution_world;

    #[test]
    fn commit_refreshed_cache_serves_1000_concurrent_reads_with_zero_disk_deserializations() {
        // keep(raw_temp_dir): oasis7_chain_live_services avoids dev-dependency cycles on oasis7_test_support and removes uniquely-suffixed directory before exit
        let temp_dir = std::env::temp_dir().join(format!(
            "oasis7-preflight-cache-unit-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp dir");

        let mut world = oasis7_runtime_world_host::world::new_production_hardened();
        world
            .set_main_token_account_balance(
                "oc:pk:1111111111111111111111111111111111111111111111111111111111111111",
                50_000_000,
                0,
            )
            .expect("seed balance");
        persist_execution_world(temp_dir.as_path(), &world).expect("persist block 1");

        // Remove snapshot/journal files from disk so any fallback disk load would either
        // reset to empty state or increment the disk deserialization counter.
        let _ = fs::remove_file(temp_dir.join("snapshot.json"));
        let _ = fs::remove_file(temp_dir.join("journal.json"));

        let loads_before = preflight_disk_deserialization_count_for_dir(temp_dir.as_path());
        let shared_dir = Arc::new(temp_dir.clone());
        let mut threads = Vec::with_capacity(8);
        for _ in 0..8 {
            let dir = Arc::clone(&shared_dir);
            threads.push(std::thread::spawn(move || {
                for _ in 0..125 {
                    let view = load_cached_execution_world_for_preflight(dir.as_path())
                        .expect("cached preflight view");
                    let bal = view
                        .state()
                        .main_token_balances
                        .get(
                            "oc:pk:1111111111111111111111111111111111111111111111111111111111111111",
                        )
                        .expect("seeded account exists in cached snapshot");
                    assert_eq!(bal.liquid_balance, 50_000_000);
                }
            }));
        }
        for handle in threads {
            handle.join().expect("worker join");
        }
        assert_eq!(
            preflight_disk_deserialization_count_for_dir(temp_dir.as_path()) - loads_before,
            0
        );

        invalidate_preflight_execution_world_cache(temp_dir.as_path());
        let _ = fs::remove_dir_all(temp_dir);
    }
}

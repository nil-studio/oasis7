use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use oasis7_proto::storage_profile::{StorageProfile, StorageProfileConfig};
use oasis7_runtime::LocalCasStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::RuntimePaths;
use crate::EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER;

#[path = "storage_metrics_sidecar.rs"]
mod storage_metrics_sidecar;

use storage_metrics_sidecar::read_sidecar_metrics;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct StorageReplaySummary {
    pub retained_height_count: usize,
    pub earliest_retained_height: Option<u64>,
    pub latest_retained_height: Option<u64>,
    pub earliest_checkpoint_height: Option<u64>,
    pub latest_checkpoint_height: Option<u64>,
    pub mode: String,
}

impl Default for StorageReplaySummary {
    fn default() -> Self {
        Self {
            retained_height_count: 0,
            earliest_retained_height: None,
            latest_retained_height: None,
            earliest_checkpoint_height: None,
            latest_checkpoint_height: None,
            mode: "latest_only".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct StorageMetricsSnapshot {
    pub storage_profile: String,
    pub effective_budget: StorageProfileConfig,
    pub bytes_by_dir: BTreeMap<String, u64>,
    pub blob_counts: BTreeMap<String, u64>,
    pub ref_count: u64,
    pub pin_count: u64,
    pub retained_heights: Vec<u64>,
    pub checkpoint_count: usize,
    pub replay_summary: StorageReplaySummary,
    pub orphan_blob_count: u64,
    pub last_gc_at_ms: Option<i64>,
    pub last_gc_result: String,
    pub last_gc_error: Option<String>,
    pub degraded_reason: Option<String>,
}

impl StorageMetricsSnapshot {
    fn empty(profile: StorageProfile) -> Self {
        Self {
            storage_profile: profile.as_str().to_string(),
            effective_budget: StorageProfileConfig::from(profile),
            bytes_by_dir: BTreeMap::new(),
            blob_counts: BTreeMap::new(),
            ref_count: 0,
            pin_count: 0,
            retained_heights: Vec::new(),
            checkpoint_count: 0,
            replay_summary: StorageReplaySummary::default(),
            orphan_blob_count: 0,
            last_gc_at_ms: None,
            last_gc_result: "not_available".to_string(),
            last_gc_error: None,
            degraded_reason: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ExecutionRefCountCache {
    record_ref_counts: BTreeMap<u64, CachedRefCount>,
    checkpoint_ref_counts: BTreeMap<u64, CachedRefCount>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedRefCount {
    file_stamp: FileStamp,
    ref_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified_at_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SharedStorageMetricsState {
    snapshot: StorageMetricsSnapshot,
    execution_ref_count_cache: ExecutionRefCountCache,
    storage_collection_degraded_reason: Option<String>,
    runtime_degraded_reason: Option<String>,
}

pub(super) type SharedStorageMetrics = Arc<Mutex<SharedStorageMetricsState>>;

pub(super) fn init_shared_storage_metrics(profile: StorageProfile) -> SharedStorageMetrics {
    Arc::new(Mutex::new(SharedStorageMetricsState {
        snapshot: StorageMetricsSnapshot::empty(profile),
        execution_ref_count_cache: ExecutionRefCountCache::default(),
        storage_collection_degraded_reason: None,
        runtime_degraded_reason: None,
    }))
}

pub(super) fn snapshot_storage_metrics(metrics: &SharedStorageMetrics) -> StorageMetricsSnapshot {
    match metrics.lock() {
        Ok(locked) => locked.snapshot.clone(),
        Err(_) => StorageMetricsSnapshot {
            degraded_reason: Some("storage metrics lock poisoned".to_string()),
            ..StorageMetricsSnapshot::empty(StorageProfile::DevLocal)
        },
    }
}

pub(super) fn refresh_shared_storage_metrics(
    metrics: &SharedStorageMetrics,
    paths: &RuntimePaths,
    profile: StorageProfile,
    degraded_reason: Option<String>,
) -> Result<StorageMetricsSnapshot, String> {
    let mut execution_ref_count_cache = {
        let mut locked = metrics
            .lock()
            .map_err(|_| "storage metrics lock poisoned".to_string())?;
        std::mem::take(&mut locked.execution_ref_count_cache)
    };
    let snapshot = collect_storage_metrics(paths, profile, None, &mut execution_ref_count_cache);
    let storage_collection_degraded_reason = snapshot.degraded_reason.clone();
    let mut snapshot = snapshot;
    snapshot.degraded_reason = merge_degraded_reasons(
        storage_collection_degraded_reason.clone(),
        degraded_reason.clone(),
    );
    {
        let mut locked = metrics
            .lock()
            .map_err(|_| "storage metrics lock poisoned".to_string())?;
        locked.execution_ref_count_cache = execution_ref_count_cache;
        locked.storage_collection_degraded_reason = storage_collection_degraded_reason;
        locked.runtime_degraded_reason = degraded_reason;
        locked.snapshot = snapshot.clone();
    }
    persist_storage_metrics_snapshot(
        paths.reward_runtime_storage_metrics_path.as_path(),
        &snapshot,
    )?;
    Ok(snapshot)
}

pub(super) fn update_shared_storage_metrics_degraded_reason(
    metrics: &SharedStorageMetrics,
    degraded_reason: Option<String>,
) -> Result<(), String> {
    let mut locked = metrics
        .lock()
        .map_err(|_| "storage metrics lock poisoned".to_string())?;
    locked.runtime_degraded_reason = degraded_reason;
    locked.snapshot.degraded_reason = merge_degraded_reasons(
        locked.storage_collection_degraded_reason.clone(),
        locked.runtime_degraded_reason.clone(),
    );
    Ok(())
}

pub(super) fn collect_storage_metrics(
    paths: &RuntimePaths,
    profile: StorageProfile,
    degraded_reason: Option<String>,
    execution_ref_count_cache: &mut ExecutionRefCountCache,
) -> StorageMetricsSnapshot {
    let mut snapshot = StorageMetricsSnapshot::empty(profile);
    let mut issues = Vec::new();

    if paths
        .execution_records_dir
        .join(EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER)
        .exists()
    {
        issues.push("execution retention reconciliation pending".to_string());
    }

    snapshot.bytes_by_dir = collect_storage_bytes_by_dir(paths);

    snapshot.blob_counts.insert(
        "execution_store_blobs".to_string(),
        safe_blob_count(paths.storage_root.as_path(), &mut issues),
    );
    let sidecar_store_root = sidecar_store_root(paths.execution_world_dir.as_path());
    let sidecar_blob_count = safe_blob_count(sidecar_store_root.as_path(), &mut issues);
    snapshot
        .blob_counts
        .insert("execution_sidecar_blobs".to_string(), sidecar_blob_count);
    snapshot.blob_counts.insert(
        "replication_blobs".to_string(),
        safe_blob_count(paths.replication_root.as_path(), &mut issues),
    );

    let mut checkpoint_heights = Vec::new();
    match list_retained_heights(paths.execution_records_dir.as_path()) {
        Ok(heights) => snapshot.retained_heights = heights,
        Err(err) => issues.push(err),
    }
    match list_checkpoint_heights(paths.execution_records_dir.as_path()) {
        Ok(heights) => {
            snapshot.checkpoint_count = heights.len();
            checkpoint_heights = heights;
        }
        Err(err) => issues.push(err),
    }
    snapshot.replay_summary = build_replay_summary(
        snapshot.retained_heights.as_slice(),
        checkpoint_heights.as_slice(),
    );
    match count_execution_refs(
        paths.execution_records_dir.as_path(),
        snapshot.retained_heights.as_slice(),
        checkpoint_heights.as_slice(),
        execution_ref_count_cache,
    ) {
        Ok(ref_count) => snapshot.ref_count = ref_count,
        Err(err) => issues.push(err),
    }
    match read_sidecar_metrics(sidecar_store_root.as_path()) {
        Ok(sidecar_metrics) => {
            snapshot.pin_count = sidecar_metrics.pin_count;
            snapshot.orphan_blob_count =
                sidecar_blob_count.saturating_sub(sidecar_metrics.pin_count);
            snapshot.last_gc_at_ms = sidecar_metrics.last_gc_at_ms;
            snapshot.last_gc_result = sidecar_metrics.last_gc_result;
            snapshot.last_gc_error = sidecar_metrics.last_gc_error;
        }
        Err(err) => issues.push(err),
    }

    if !issues.is_empty() {
        snapshot.degraded_reason = Some(issues.join("; "));
    }
    if degraded_reason.is_some() {
        snapshot.degraded_reason = degraded_reason;
    }
    snapshot
}

fn collect_storage_bytes_by_dir(paths: &RuntimePaths) -> BTreeMap<String, u64> {
    collect_requested_directory_storage_bytes(&[
        ("runtime_root", paths.runtime_root.as_path()),
        ("execution_world_dir", paths.execution_world_dir.as_path()),
        (
            "execution_records_dir",
            paths.execution_records_dir.as_path(),
        ),
        ("execution_store_root", paths.storage_root.as_path()),
        (
            "reward_runtime_report_dir",
            paths.reward_runtime_report_dir.as_path(),
        ),
        ("replication_root", paths.replication_root.as_path()),
    ])
}

fn collect_requested_directory_storage_bytes(requests: &[(&str, &Path)]) -> BTreeMap<String, u64> {
    let requested_paths: BTreeSet<PathBuf> = requests
        .iter()
        .map(|(_, path)| (*path).to_path_buf())
        .collect();
    let maximal_roots: Vec<&PathBuf> = requested_paths
        .iter()
        .filter(|candidate| {
            !requested_paths
                .iter()
                .any(|root| *candidate != root && candidate.starts_with(root))
        })
        .collect();
    let mut measured = BTreeMap::new();

    for root in maximal_roots {
        collect_directory_storage_bytes(root.as_path(), &requested_paths, &mut measured);
    }
    for path in &requested_paths {
        if !measured.contains_key(path) {
            collect_directory_storage_bytes(path.as_path(), &requested_paths, &mut measured);
        }
    }

    requests
        .iter()
        .map(|(key, path)| {
            (
                (*key).to_string(),
                measured.get(*path).copied().unwrap_or_default(),
            )
        })
        .collect()
}

fn collect_directory_storage_bytes(
    path: &Path,
    requested_paths: &BTreeSet<PathBuf>,
    measured: &mut BTreeMap<PathBuf, u64>,
) -> u64 {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => {
            if requested_paths.contains(path) {
                measured.insert(path.to_path_buf(), 0);
            }
            return 0;
        }
    };
    let total = if metadata.is_file() {
        metadata.len()
    } else if metadata.is_dir() {
        match fs::read_dir(path) {
            Ok(entries) => entries.flatten().fold(0_u64, |total, entry| {
                total.saturating_add(collect_directory_storage_bytes(
                    entry.path().as_path(),
                    requested_paths,
                    measured,
                ))
            }),
            Err(_) => 0,
        }
    } else {
        0
    };
    if requested_paths.contains(path) {
        measured.insert(path.to_path_buf(), total);
    }
    total
}

fn merge_degraded_reasons(
    storage_collection_degraded_reason: Option<String>,
    runtime_degraded_reason: Option<String>,
) -> Option<String> {
    match (storage_collection_degraded_reason, runtime_degraded_reason) {
        (Some(storage), Some(runtime)) => Some(format!("{storage}; {runtime}")),
        (Some(storage), None) => Some(storage),
        (None, Some(runtime)) => Some(runtime),
        (None, None) => None,
    }
}

fn persist_storage_metrics_snapshot(
    path: &Path,
    snapshot: &StorageMetricsSnapshot,
) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(snapshot)
        .map_err(|err| format!("serialize storage metrics snapshot failed: {err}"))?;
    super::write_bytes_atomic(path, bytes.as_slice())
}

fn sidecar_store_root(execution_world_dir: &Path) -> PathBuf {
    execution_world_dir.join(".distfs-state")
}

fn safe_blob_count(root: &Path, issues: &mut Vec<String>) -> u64 {
    match LocalCasStore::new(root).list_blob_hashes() {
        Ok(hashes) => hashes.len() as u64,
        Err(err) => {
            if root.exists() {
                issues.push(format!(
                    "list blobs under {} failed: {err:?}",
                    root.display()
                ));
            }
            0
        }
    }
}

fn list_retained_heights(execution_records_dir: &Path) -> Result<Vec<u64>, String> {
    let mut heights = Vec::new();
    if !execution_records_dir.exists() {
        return Ok(heights);
    }
    for entry in fs::read_dir(execution_records_dir).map_err(|err| {
        format!(
            "read execution records dir {} failed: {err}",
            execution_records_dir.display()
        )
    })? {
        let entry = entry.map_err(|err| format!("read execution records entry failed: {err}"))?;
        let file_type = entry
            .file_type()
            .map_err(|err| format!("read execution records entry type failed: {err}"))?;
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if stem == "latest" {
            continue;
        }
        if stem.len() != 20 || !stem.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let height = stem
            .parse::<u64>()
            .map_err(|err| format!("parse retained height `{stem}` failed: {err}"))?;
        heights.push(height);
    }
    heights.sort_unstable();
    Ok(heights)
}

fn list_checkpoint_heights(execution_records_dir: &Path) -> Result<Vec<u64>, String> {
    let checkpoint_root = execution_records_dir.join("checkpoints");
    if !checkpoint_root.exists() {
        return Ok(Vec::new());
    }
    let mut heights = Vec::new();
    for entry in fs::read_dir(checkpoint_root.as_path()).map_err(|err| {
        format!(
            "read checkpoint root {} failed: {err}",
            checkpoint_root.display()
        )
    })? {
        let entry = entry.map_err(|err| format!("read checkpoint entry failed: {err}"))?;
        if !entry
            .file_type()
            .map_err(|err| format!("read checkpoint entry type failed: {err}"))?
            .is_dir()
        {
            continue;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(height) = name.parse::<u64>() else {
            continue;
        };
        if path.join("manifest.json").exists() {
            heights.push(height);
        }
    }
    heights.sort_unstable();
    Ok(heights)
}

fn build_replay_summary(
    retained_heights: &[u64],
    checkpoint_heights: &[u64],
) -> StorageReplaySummary {
    let retained_height_count = retained_heights.len();
    let mode = if retained_heights.is_empty() {
        "latest_only"
    } else if checkpoint_heights.is_empty() {
        "full_log_only"
    } else {
        "checkpoint_plus_log"
    };
    StorageReplaySummary {
        retained_height_count,
        earliest_retained_height: retained_heights.first().copied(),
        latest_retained_height: retained_heights.last().copied(),
        earliest_checkpoint_height: checkpoint_heights.first().copied(),
        latest_checkpoint_height: checkpoint_heights.last().copied(),
        mode: mode.to_string(),
    }
}

fn count_execution_refs(
    execution_records_dir: &Path,
    retained_heights: &[u64],
    checkpoint_heights: &[u64],
    cache: &mut ExecutionRefCountCache,
) -> Result<u64, String> {
    let retained_set: BTreeSet<u64> = retained_heights.iter().copied().collect();
    cache
        .record_ref_counts
        .retain(|height, _| retained_set.contains(height));
    for height in retained_heights {
        let path = execution_records_dir.join(format!("{height:020}.json"));
        refresh_cached_ref_count(path.as_path(), &mut cache.record_ref_counts, *height)?;
    }

    let checkpoint_set: BTreeSet<u64> = checkpoint_heights.iter().copied().collect();
    cache
        .checkpoint_ref_counts
        .retain(|height, _| checkpoint_set.contains(height));
    for height in checkpoint_heights {
        let manifest_path = execution_records_dir
            .join("checkpoints")
            .join(format!("{height:020}"))
            .join("manifest.json");
        refresh_cached_ref_count(
            manifest_path.as_path(),
            &mut cache.checkpoint_ref_counts,
            *height,
        )?;
    }

    Ok(cache
        .record_ref_counts
        .values()
        .map(|entry| entry.ref_count)
        .sum::<u64>()
        + cache
            .checkpoint_ref_counts
            .values()
            .map(|entry| entry.ref_count)
            .sum::<u64>())
}

fn count_refs_in_json_file(path: &Path) -> Result<u64, String> {
    let bytes =
        fs::read(path).map_err(|err| format!("read JSON file {} failed: {err}", path.display()))?;
    let value: Value = serde_json::from_slice(bytes.as_slice())
        .map_err(|err| format!("parse JSON file {} failed: {err}", path.display()))?;
    Ok(count_ref_like_fields(&value))
}

fn count_ref_like_fields(value: &Value) -> u64 {
    match value {
        Value::Array(items) => items.iter().map(count_ref_like_fields).sum(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| {
                let mut total = count_ref_like_fields(value);
                if key.ends_with("_ref")
                    && value
                        .as_str()
                        .map(|item| !item.trim().is_empty())
                        .unwrap_or(false)
                {
                    total = total.saturating_add(1);
                }
                total
            })
            .sum(),
        _ => 0,
    }
}

fn refresh_cached_ref_count(
    path: &Path,
    cache: &mut BTreeMap<u64, CachedRefCount>,
    height: u64,
) -> Result<(), String> {
    let metadata = fs::metadata(path)
        .map_err(|err| format!("read metadata for {} failed: {err}", path.display()))?;
    let file_stamp = file_stamp_from_metadata(path, &metadata)?;
    let should_refresh = cache
        .get(&height)
        .map(|cached| cached.file_stamp != file_stamp)
        .unwrap_or(true);
    if !should_refresh {
        return Ok(());
    }
    let ref_count = count_refs_in_json_file(path)?;
    cache.insert(
        height,
        CachedRefCount {
            file_stamp,
            ref_count,
        },
    );
    Ok(())
}

fn file_stamp_from_metadata(path: &Path, metadata: &Metadata) -> Result<FileStamp, String> {
    let modified = metadata
        .modified()
        .map_err(|err| format!("read modified time for {} failed: {err}", path.display()))?;
    let modified_at_ms = modified
        .duration_since(UNIX_EPOCH)
        .map_err(|err| format!("convert modified time for {} failed: {err}", path.display()))?
        .as_millis();
    Ok(FileStamp {
        len: metadata.len(),
        modified_at_ms,
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "storage_metrics_tests.rs"]
mod tests;

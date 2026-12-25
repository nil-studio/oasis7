use super::*;

pub(in super::super) fn sync_execution_bridge_pin_set(
    execution_records_dir: &Path,
    execution_store: &LocalCasStore,
    hot_window_heights: u64,
) -> Result<ExecutionBridgePinSet, String> {
    let pin_set =
        build_execution_bridge_pin_set(execution_records_dir, execution_store, hot_window_heights)?;
    let protected = all_protected_heights(execution_records_dir, execution_store)?;
    let mut desired_pins = pin_set.pinned_refs.clone();
    for pinned_ref in pin_set
        .best_effort_pinned_refs
        .difference(&pin_set.pinned_refs)
    {
        if execution_store
            .has(pinned_ref.as_str())
            .map_err(|err| format!("check execution store ref {} failed: {:?}", pinned_ref, err))?
        {
            desired_pins.insert(pinned_ref.clone());
        }
    }
    execution_store
        .replace_pins(&desired_pins)
        .map_err(|err| format!("replace execution store pins failed: {:?}", err))?;
    // Full maintenance is the authoritative rebuild path. Publish the complete
    // legacy pin set first, then discard incremental shards so a crash can only
    // leave redundant pins, never an unprotected live ref.
    execution_store
        .clear_pin_scope(EXECUTION_BRIDGE_PIN_SCOPE)
        .map_err(|err| format!("clear execution bridge pin scope failed: {:?}", err))?;
    for height in list_execution_bridge_record_heights(execution_records_dir)? {
        let record = load_execution_bridge_record(
            execution_bridge_record_path(execution_records_dir, height).as_path(),
        )?;
        let retain_archive = retain_record_archive(&record, &pin_set, &protected);
        let retain_latest = pin_set.latest_height == Some(height);
        let retain_hot = pin_set
            .hot_window_start_height
            .is_some_and(|start_height| height >= start_height)
            || protected.contains(&height);
        replace_execution_bridge_record_pin_shard(
            &record,
            retain_archive,
            retain_latest,
            retain_hot,
            execution_store,
        )?;
    }
    for height in &pin_set.checkpoint_heights {
        replace_execution_bridge_checkpoint_pin_shard(
            execution_records_dir,
            execution_store,
            *height,
        )?;
    }
    execution_store
        .replace_pins(&BTreeSet::new())
        .map_err(|err| {
            format!(
                "clear execution store reconciliation pins failed: {:?}",
                err
            )
        })?;

    Ok(ExecutionBridgePinSet {
        pinned_refs: desired_pins,
        ..pin_set
    })
}

fn execution_bridge_record_pin_shard_id(height: u64) -> String {
    format!("record-{height:020}")
}

fn execution_bridge_checkpoint_pin_shard_id(height: u64) -> String {
    format!("checkpoint-{height:020}")
}

fn build_execution_bridge_record_pin_shard(
    record: &ExecutionBridgeRecord,
    retain_archive: bool,
    retain_latest_head: bool,
    retain_hot_window: bool,
    execution_store: &LocalCasStore,
) -> Result<BTreeSet<String>, String> {
    let mut required_refs = BTreeSet::new();
    let mut best_effort_refs = BTreeSet::new();
    collect_execution_bridge_record_retained_refs(
        record,
        retain_archive,
        retain_latest_head,
        retain_hot_window,
        &mut required_refs,
        &mut best_effort_refs,
    );
    for content_ref in best_effort_refs {
        if execution_store.has(content_ref.as_str()).map_err(|err| {
            format!(
                "check execution store ref {} failed: {:?}",
                content_ref, err
            )
        })? {
            required_refs.insert(content_ref);
        }
    }
    Ok(required_refs)
}

pub(super) fn replace_execution_bridge_record_pin_shard(
    record: &ExecutionBridgeRecord,
    retain_archive: bool,
    retain_latest_head: bool,
    retain_hot_window: bool,
    execution_store: &LocalCasStore,
) -> Result<(), String> {
    let pins = build_execution_bridge_record_pin_shard(
        record,
        retain_archive,
        retain_latest_head,
        retain_hot_window,
        execution_store,
    )?;
    if pins.is_empty() {
        return execution_store
            .remove_pin_scope_shard(
                EXECUTION_BRIDGE_PIN_SCOPE,
                execution_bridge_record_pin_shard_id(record.height).as_str(),
            )
            .map(|_| ())
            .map_err(|err| {
                format!(
                    "remove empty execution bridge record pin shard height={} failed: {:?}",
                    record.height, err
                )
            });
    }
    execution_store
        .replace_pin_scope_shard(
            EXECUTION_BRIDGE_PIN_SCOPE,
            execution_bridge_record_pin_shard_id(record.height).as_str(),
            &pins,
        )
        .map_err(|err| {
            format!(
                "replace execution bridge record pin shard height={} failed: {:?}",
                record.height, err
            )
        })
}

fn replace_execution_bridge_checkpoint_pin_shard(
    execution_records_dir: &Path,
    execution_store: &LocalCasStore,
    height: u64,
) -> Result<(), String> {
    let manifest = load_execution_checkpoint_manifest(
        execution_checkpoint_manifest_path(execution_records_dir, height).as_path(),
    )?;
    let pins = manifest.pinned_refs.into_iter().collect::<BTreeSet<_>>();
    execution_store
        .replace_pin_scope_shard(
            EXECUTION_BRIDGE_PIN_SCOPE,
            execution_bridge_checkpoint_pin_shard_id(height).as_str(),
            &pins,
        )
        .map_err(|err| {
            format!(
                "replace execution bridge checkpoint pin shard height={} failed: {:?}",
                height, err
            )
        })
}

fn remove_pruned_execution_bridge_checkpoint_pin_shards(
    execution_records_dir: &Path,
    execution_store: &LocalCasStore,
) -> Result<(), String> {
    let retained_heights = list_execution_checkpoint_heights(execution_records_dir)?
        .into_iter()
        .collect::<BTreeSet<_>>();
    for shard in execution_store
        .list_pin_scope_shards(EXECUTION_BRIDGE_PIN_SCOPE)
        .map_err(|err| format!("list execution bridge pin shards failed: {:?}", err))?
    {
        let Some(height) = shard
            .strip_prefix("checkpoint-")
            .and_then(|value| value.parse::<u64>().ok())
        else {
            continue;
        };
        if shard != execution_bridge_checkpoint_pin_shard_id(height) {
            continue;
        }
        if retained_heights.contains(&height) {
            continue;
        }
        execution_store
            .remove_pin_scope_shard(EXECUTION_BRIDGE_PIN_SCOPE, shard.as_str())
            .map_err(|err| {
                format!(
                    "remove pruned execution bridge checkpoint pin shard height={} failed: {:?}",
                    height, err
                )
            })?;
    }
    Ok(())
}

pub(super) fn compact_execution_bridge_record_at_height(
    execution_records_dir: &Path,
    height: u64,
) -> Result<Option<ExecutionBridgeRecord>, String> {
    let path = execution_bridge_record_path(execution_records_dir, height);
    if !path.exists() {
        return Ok(None);
    }
    let mut record = load_execution_bridge_record(path.as_path())?;
    if record.schema_version < EXECUTION_BRIDGE_RECORD_SCHEMA_V2 {
        return Ok(Some(record));
    }
    record.latest_state_ref = None;
    record.snapshot_ref = None;
    record.journal_ref = None;
    record.simulator_mirror = None;
    if record
        .checkpoint_ref
        .as_ref()
        .is_some_and(|checkpoint_ref| {
            !execution_checkpoint_root_dir(execution_records_dir)
                .join(checkpoint_ref)
                .exists()
        })
    {
        record.checkpoint_ref = None;
    }
    persist_execution_bridge_record_only(execution_records_dir, &record)?;
    Ok(Some(record))
}

pub(super) fn prune_execution_bridge_record_archive_at_height(
    execution_records_dir: &Path,
    height: u64,
) -> Result<(), String> {
    let path = execution_bridge_record_path(execution_records_dir, height);
    if !path.exists() {
        return Ok(());
    }
    let mut record = load_execution_bridge_record(path.as_path())?;
    if record.schema_version < EXECUTION_BRIDGE_RECORD_SCHEMA_V2 {
        return Ok(());
    }
    record.commit_log_ref = None;
    record.external_effect_ref = None;
    record.world_head_proof_ref = None;
    record.world_head_proof_hash = None;
    persist_execution_bridge_record_only(execution_records_dir, &record).map(|_| ())
}

/// Advances retention by the delta introduced by one durable record.
///
/// Record/shard publication and compaction are serial within the execution
/// hook. Full CAS GC runs only at the existing checkpoint cadence, after all
/// live refs for the height are atomically pinned. This removes the per-block
/// full record/blob scans without introducing a concurrent put-vs-GC race.
fn run_execution_bridge_incremental_retention_maintenance_inner(
    execution_records_dir: &Path,
    execution_store: &LocalCasStore,
    record: &ExecutionBridgeRecord,
    protected: &BTreeSet<u64>,
    hot_window_heights: u64,
    checkpoint_policy: CheckpointRetentionPolicy,
    gc_allowed: bool,
) -> Result<u64, String> {
    let (checkpoint_interval_heights, checkpoint_keep_latest) = checkpoint_policy;
    replace_execution_bridge_record_pin_shard(record, true, true, true, execution_store)?;

    if record.checkpoint_ref.is_some() {
        replace_execution_bridge_checkpoint_pin_shard(
            execution_records_dir,
            execution_store,
            record.height,
        )?;
    }

    let retained_hot_window = hot_window_heights.max(1);
    if let Some(evicted_height) = record.height.checked_sub(retained_hot_window)
        && !protected.contains(&evicted_height)
        && let Some(evicted_record) =
            compact_execution_bridge_record_at_height(execution_records_dir, evicted_height)?
    {
        replace_execution_bridge_record_pin_shard(
            &evicted_record,
            true,
            false,
            false,
            execution_store,
        )?;
    }

    if gc_allowed
        && checkpoint_interval_heights > 0
        && record.height.is_multiple_of(checkpoint_interval_heights)
    {
        // A hot service view still needs its original archive/proof dependencies.
        // Keep the cadence unchanged, and sweep every height after both windows expire.
        let retained_span = checkpoint_interval_heights
            .saturating_mul(checkpoint_keep_latest.max(1) as u64)
            .max(retained_hot_window);
        if let Some(pruned_height) = record.height.checked_sub(retained_span) {
            let prune_start = pruned_height
                .saturating_sub(checkpoint_interval_heights.saturating_sub(1))
                .max(1);
            for archive_height in prune_start..=pruned_height {
                if protected.contains(&archive_height) {
                    continue;
                }
                prune_execution_bridge_record_archive_at_height(
                    execution_records_dir,
                    archive_height,
                )?;
                execution_store
                    .remove_pin_scope_shard(
                        EXECUTION_BRIDGE_PIN_SCOPE,
                        execution_bridge_record_pin_shard_id(archive_height).as_str(),
                    )
                    .map_err(|err| {
                        format!(
                            "remove execution bridge record pin shard height={} failed: {:?}",
                            archive_height, err
                        )
                    })?;
            }
        }
        remove_pruned_execution_bridge_checkpoint_pin_shards(
            execution_records_dir,
            execution_store,
        )?;
        return execution_store
            .prune_orphan_blobs()
            .map_err(|err| format!("prune execution store orphan blobs failed: {:?}", err));
    }

    Ok(0)
}

pub(in super::super) fn run_execution_bridge_incremental_retention_maintenance(
    execution_records_dir: &Path,
    execution_store: &LocalCasStore,
    record: &ExecutionBridgeRecord,
    hot_window_heights: u64,
    checkpoint_interval_heights: u64,
    checkpoint_keep_latest: usize,
) -> Result<u64, String> {
    let protected = all_protected_heights(execution_records_dir, execution_store)?;
    let degraded_marker = execution_records_dir.join(EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER);
    let was_degraded = degraded_marker.exists();
    run_execution_bridge_incremental_retention_maintenance_inner(
        execution_records_dir,
        execution_store,
        record,
        &protected,
        hot_window_heights,
        (checkpoint_interval_heights, checkpoint_keep_latest),
        !was_degraded,
    )
}

/// Completes the incremental half of the same retention transaction that
/// produced `validated`. Standalone callers must use the full-validating
/// wrapper above.
pub(in super::super) fn run_execution_bridge_incremental_retention_maintenance_after_task_refresh(
    execution_records_dir: &Path,
    execution_store: &LocalCasStore,
    record: &ExecutionBridgeRecord,
    validated: ValidatedTaskRetention,
    hot_window_heights: u64,
    checkpoint_interval_heights: u64,
    checkpoint_keep_latest: usize,
) -> Result<u64, String> {
    let mut protected = validated.into_protected(execution_records_dir, execution_store, record)?;
    protected.extend(super::super::historical_material::protected_heights(
        execution_records_dir,
        execution_store,
    )?);
    let degraded_marker = execution_records_dir.join(EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER);
    let was_degraded = degraded_marker.exists();
    run_execution_bridge_incremental_retention_maintenance_inner(
        execution_records_dir,
        execution_store,
        record,
        &protected,
        hot_window_heights,
        (checkpoint_interval_heights, checkpoint_keep_latest),
        !was_degraded,
    )
}

pub(in super::super) fn begin_execution_bridge_retention_transaction(
    execution_records_dir: &Path,
) -> Result<(), String> {
    write_bytes_atomic(
        execution_records_dir
            .join(EXECUTION_BRIDGE_RETENTION_IN_PROGRESS_MARKER)
            .as_path(),
        b"execution retention transaction in progress\n",
    )
}

pub(in super::super) fn complete_execution_bridge_retention_transaction(
    execution_records_dir: &Path,
) -> Result<(), String> {
    remove_retention_marker_if_present(
        execution_records_dir
            .join(EXECUTION_BRIDGE_RETENTION_IN_PROGRESS_MARKER)
            .as_path(),
        "complete execution bridge retention transaction",
    )
}

pub(in super::super) fn fail_execution_bridge_retention_transaction(
    execution_records_dir: &Path,
) -> Result<(), String> {
    write_bytes_atomic(
        execution_records_dir
            .join(EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER)
            .as_path(),
        b"execution retention reconciliation pending\n",
    )?;
    complete_execution_bridge_retention_transaction(execution_records_dir)
}

pub(in super::super) fn promote_interrupted_execution_bridge_retention(
    execution_records_dir: &Path,
) -> Result<bool, String> {
    let in_progress = execution_records_dir.join(EXECUTION_BRIDGE_RETENTION_IN_PROGRESS_MARKER);
    if !in_progress.exists() {
        return Ok(false);
    }
    fail_execution_bridge_retention_transaction(execution_records_dir)?;
    Ok(true)
}

pub(super) fn remove_retention_marker_if_present(
    path: &Path,
    operation: &str,
) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("{operation} {} failed: {err}", path.display())),
    }
}

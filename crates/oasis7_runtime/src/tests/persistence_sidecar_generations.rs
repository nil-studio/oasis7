use super::*;

#[test]
fn persist_writes_sidecar_generation_index_and_pinset() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("step");

    let dir = temp_dir("persist-sidecar-generation-index");
    world
        .save_to_dir(&dir)
        .expect("save world with sidecar generation index");

    let index_path = dir.join(".distfs-state/sidecar-generations/index.json");
    let index: serde_json::Value = serde_json::from_slice(
        &fs::read(index_path.as_path()).expect("read sidecar generation index"),
    )
    .expect("decode sidecar generation index");
    let latest_generation = index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("latest generation");
    assert!(index.get("rollback_safe_generation").is_none());
    assert!(
        dir.join(".distfs-state/sidecar-generations/generation.tmp")
            .exists()
    );
    assert!(
        dir.join(format!(
            ".distfs-state/sidecar-generations/generations/{latest_generation}.json"
        ))
        .exists()
    );

    let generation = index
        .get("generations")
        .and_then(|value| value.get(latest_generation))
        .expect("latest generation entry");
    let pinned_blob_hashes = generation
        .get("pinned_blob_hashes")
        .and_then(|value| value.as_array())
        .expect("pinned blob hashes");
    assert!(!pinned_blob_hashes.is_empty());
    let manifest: oasis7_proto::distributed::SnapshotManifest = serde_json::from_slice(
        &fs::read(dir.join("snapshot.manifest.json")).expect("read snapshot manifest"),
    )
    .expect("decode snapshot manifest");
    let journal_segments: Vec<oasis7_proto::distributed_storage::JournalSegmentRef> =
        serde_json::from_slice(
            &fs::read(dir.join("journal.segments.json")).expect("read journal segments"),
        )
        .expect("decode journal segments");
    let expected_pins = manifest
        .chunks
        .iter()
        .map(|chunk| chunk.content_hash.clone())
        .chain(
            journal_segments
                .iter()
                .map(|segment| segment.content_hash.clone()),
        )
        .collect::<std::collections::BTreeSet<_>>();
    let actual_pins = pinned_blob_hashes
        .iter()
        .map(|value| value.as_str().expect("pin string").to_string())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(actual_pins, expected_pins);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_sidecar_generation_record_points_to_generation_local_payloads() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-local-payload".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("step");

    let dir = temp_dir("persist-sidecar-generation-local-payload");
    world.save_to_dir(&dir).expect("save world");

    let index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read sidecar generation index"),
    )
    .expect("decode sidecar generation index");
    let latest_generation = index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("latest generation");
    let generation_record: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(format!(
            ".distfs-state/sidecar-generations/generations/{latest_generation}.json"
        )))
        .expect("read sidecar generation record"),
    )
    .expect("decode sidecar generation record");
    let snapshot_manifest_path = generation_record
        .get("snapshot_manifest_path")
        .and_then(|value| value.as_str())
        .expect("snapshot manifest path");
    let journal_segments_path = generation_record
        .get("journal_segments_path")
        .and_then(|value| value.as_str())
        .expect("journal segments path");
    assert!(snapshot_manifest_path.contains(&format!("payloads/{latest_generation}/")));
    assert!(journal_segments_path.contains(&format!("payloads/{latest_generation}/")));
    assert!(
        dir.join(".distfs-state")
            .join(snapshot_manifest_path)
            .exists()
    );
    assert!(
        dir.join(".distfs-state")
            .join(journal_segments_path)
            .exists()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_sidecar_generation_switch_keeps_latest_and_rollback_safe_only() {
    let mut world = World::new();
    let dir = temp_dir("persist-sidecar-generation-keep-two");

    for step_index in 0..3 {
        world.submit_action(Action::RegisterAgent {
            agent_id: format!("agent-sidecar-keep-{step_index}"),
            pos: pos(step_index as i64, step_index as i64),
        });
        world.step().expect("step before save");
        world.save_to_dir(&dir).expect("save world");
    }

    let index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read sidecar generation index"),
    )
    .expect("decode sidecar generation index");
    let latest_generation = index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("latest generation")
        .to_string();
    let rollback_safe_generation = index
        .get("rollback_safe_generation")
        .and_then(|value| value.as_str())
        .expect("rollback safe generation")
        .to_string();
    let generations = index
        .get("generations")
        .and_then(|value| value.as_object())
        .expect("generation map");
    assert_eq!(generations.len(), 2);
    assert!(generations.contains_key(latest_generation.as_str()));
    assert!(generations.contains_key(rollback_safe_generation.as_str()));
    assert!(
        dir.join(format!(
            ".distfs-state/sidecar-generations/payloads/{latest_generation}"
        ))
        .exists()
    );
    assert!(
        dir.join(format!(
            ".distfs-state/sidecar-generations/payloads/{rollback_safe_generation}"
        ))
        .exists()
    );
    let staging_entries =
        fs::read_dir(dir.join(".distfs-state/sidecar-generations/generation.tmp"))
            .expect("read staging dir")
            .count();
    assert_eq!(staging_entries, 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_sidecar_generation_sweep_keeps_only_retained_blobs() {
    let mut world = World::new();
    let dir = temp_dir("persist-sidecar-generation-sweep");

    for step_index in 0..3 {
        world.submit_action(Action::RegisterAgent {
            agent_id: format!("agent-sidecar-sweep-{step_index}"),
            pos: pos(step_index as i64, step_index as i64),
        });
        world.step().expect("step before save");
        world.save_to_dir(&dir).expect("save world");
    }

    let index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read sidecar generation index"),
    )
    .expect("decode sidecar generation index");
    let latest_generation = index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("latest generation")
        .to_string();
    let rollback_safe_generation = index
        .get("rollback_safe_generation")
        .and_then(|value| value.as_str())
        .expect("rollback safe generation")
        .to_string();
    let generations = index
        .get("generations")
        .and_then(|value| value.as_object())
        .expect("generation map");
    let retained_blob_hashes = [
        latest_generation.as_str(),
        rollback_safe_generation.as_str(),
    ]
    .into_iter()
    .flat_map(|generation_id| {
        generations
            .get(generation_id)
            .and_then(|value| value.get("pinned_blob_hashes"))
            .and_then(|value| value.as_array())
            .expect("generation pinned blob hashes")
            .iter()
            .map(|value| value.as_str().expect("pin string").to_string())
            .collect::<Vec<_>>()
    })
    .collect::<std::collections::BTreeSet<_>>();
    let actual_blob_hashes = LocalCasStore::new(dir.join(".distfs-state"))
        .list_blob_hashes()
        .expect("list blob hashes")
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(actual_blob_hashes, retained_blob_hashes);
    assert_eq!(
        index
            .get("last_gc_result")
            .and_then(|value| value.get("status"))
            .and_then(|value| value.as_str()),
        Some("success")
    );
    assert!(
        index
            .get("last_gc_result")
            .and_then(|value| value.get("error"))
            .is_none()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_sidecar_generation_gc_failure_preserves_latest_and_rollback_blobs() {
    let mut world = World::new();
    let dir = temp_dir("persist-sidecar-generation-gc-failure");

    for step_index in 0..2 {
        world.submit_action(Action::RegisterAgent {
            agent_id: format!("agent-sidecar-gc-failure-{step_index}"),
            pos: pos(step_index as i64, step_index as i64),
        });
        world.step().expect("step before save");
        world.save_to_dir(&dir).expect("save world");
    }

    let second_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read second sidecar generation index"),
    )
    .expect("decode second sidecar generation index");
    let second_latest_generation = second_index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("second latest generation")
        .to_string();
    fs::write(
        dir.join(format!(
            ".distfs-state/sidecar-generations/payloads/{second_latest_generation}/journal.segments.json"
        )),
        b"not-json",
    )
    .expect("corrupt rollback-safe generation payload");

    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-gc-failure-2".to_string(),
        pos: pos(2, 2),
    });
    world.step().expect("third step before save");
    world
        .save_to_dir(&dir)
        .expect("save world should degrade instead of failing");

    let third_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read third sidecar generation index"),
    )
    .expect("decode third sidecar generation index");
    let latest_generation = third_index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("latest generation")
        .to_string();
    let rollback_safe_generation = third_index
        .get("rollback_safe_generation")
        .and_then(|value| value.as_str())
        .expect("rollback safe generation")
        .to_string();
    assert_eq!(rollback_safe_generation, second_latest_generation);
    assert_eq!(
        third_index
            .get("last_gc_result")
            .and_then(|value| value.get("status"))
            .and_then(|value| value.as_str()),
        Some("failed")
    );
    assert!(
        third_index
            .get("last_gc_result")
            .and_then(|value| value.get("error"))
            .and_then(|value| value.as_str())
            .is_some()
    );

    let generations = third_index
        .get("generations")
        .and_then(|value| value.as_object())
        .expect("generation map");
    let retained_blob_hashes = [
        latest_generation.as_str(),
        rollback_safe_generation.as_str(),
    ]
    .into_iter()
    .flat_map(|generation_id| {
        generations
            .get(generation_id)
            .and_then(|value| value.get("pinned_blob_hashes"))
            .and_then(|value| value.as_array())
            .expect("generation pinned blob hashes")
            .iter()
            .map(|value| value.as_str().expect("pin string").to_string())
            .collect::<Vec<_>>()
    })
    .collect::<std::collections::BTreeSet<_>>();
    let actual_blob_hashes = LocalCasStore::new(dir.join(".distfs-state"))
        .list_blob_hashes()
        .expect("list blob hashes")
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    assert!(retained_blob_hashes.is_subset(&actual_blob_hashes));

    let restored =
        World::load_from_dir(&dir).expect("restore from latest generation after gc failure");
    assert_eq!(restored.state(), world.state());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_sidecar_generation_interrupted_save_rolls_back_and_retry_cleans_staging() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-interrupt-0".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("first step");

    let dir = temp_dir("persist-sidecar-generation-interrupt");
    world.save_to_dir(&dir).expect("first save");
    let first_restored = World::load_from_dir(&dir).expect("load first saved world");
    let first_state = first_restored.state().clone();
    let first_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read first sidecar generation index"),
    )
    .expect("decode first sidecar generation index");
    let first_latest_generation = first_index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("first latest generation")
        .to_string();

    fs::write(
        dir.join(".distfs-state/sidecar-generations/.test-fail-after-stage"),
        b"1",
    )
    .expect("install sidecar failpoint");
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-interrupt-1".to_string(),
        pos: pos(1, 1),
    });
    world.step().expect("second step");
    let err = world
        .save_to_dir(&dir)
        .expect_err("interrupted save should fail after staging");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { .. }
    ));
    assert!(
        fs::read_dir(dir.join(".distfs-state/sidecar-generations/generation.tmp"))
            .expect("read staging dir after interrupted save")
            .count()
            > 0
    );

    let rolled_back = World::load_from_dir(&dir).expect("load after interrupted save");
    assert_eq!(rolled_back.state(), &first_state);
    let interrupted_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read interrupted sidecar generation index"),
    )
    .expect("decode interrupted sidecar generation index");
    assert_eq!(
        interrupted_index
            .get("latest_generation")
            .and_then(|value| value.as_str()),
        Some(first_latest_generation.as_str())
    );

    fs::remove_file(dir.join(".distfs-state/sidecar-generations/.test-fail-after-stage"))
        .expect("remove sidecar failpoint");
    world
        .save_to_dir(&dir)
        .expect("retry save after interruption");

    let staging_entries =
        fs::read_dir(dir.join(".distfs-state/sidecar-generations/generation.tmp"))
            .expect("read staging dir after retry")
            .count();
    assert_eq!(staging_entries, 0);
    let restored = World::load_from_dir(&dir).expect("load after retry save");
    assert_eq!(restored.state(), world.state());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_sidecar_generation_retry_cleans_partial_staging_and_orphan_blob() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-partial-0".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("first step");

    let dir = temp_dir("persist-sidecar-generation-partial-staging");
    world.save_to_dir(&dir).expect("first save");

    let partial_staging_dir =
        dir.join(".distfs-state/sidecar-generations/generation.tmp/interrupted-partial");
    fs::create_dir_all(partial_staging_dir.as_path()).expect("create partial staging dir");
    fs::write(
        partial_staging_dir.join("snapshot.manifest.json"),
        br#"{"partial""#,
    )
    .expect("write partial snapshot manifest");
    fs::write(
        partial_staging_dir.join("journal.segments.json"),
        br#"[{"partial""#,
    )
    .expect("write partial journal segments");
    fs::write(partial_staging_dir.join("generation.json"), b"not-json")
        .expect("write partial generation record");

    let orphan_bytes = b"sidecar-orphan-after-interrupt";
    let orphan_hash = oasis7_cas::blake3_hex(orphan_bytes);
    let orphan_blob_path = dir.join(format!(".distfs-state/blobs/{orphan_hash}.blob"));
    fs::write(orphan_blob_path.as_path(), orphan_bytes).expect("write orphan blob");

    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-partial-1".to_string(),
        pos: pos(1, 1),
    });
    world.step().expect("second step");
    world
        .save_to_dir(&dir)
        .expect("retry save after partial staging");

    let staging_entries =
        fs::read_dir(dir.join(".distfs-state/sidecar-generations/generation.tmp"))
            .expect("read staging dir after cleanup")
            .count();
    assert_eq!(staging_entries, 0);
    assert!(!orphan_blob_path.exists());
    let restored = World::load_from_dir(&dir).expect("load after cleanup save");
    assert_eq!(restored.state(), world.state());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_updates_sidecar_generation_index_with_rollback_safe_generation() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-2".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("first step");

    let dir = temp_dir("persist-sidecar-generation-rollback-safe");
    world.save_to_dir(&dir).expect("first save");

    let first_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read first sidecar generation index"),
    )
    .expect("decode first sidecar generation index");
    let first_latest = first_index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("first latest generation")
        .to_string();

    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-sidecar-3".to_string(),
        pos: pos(1, 1),
    });
    world.step().expect("second step");
    world.save_to_dir(&dir).expect("second save");

    let second_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join(".distfs-state/sidecar-generations/index.json"))
            .expect("read second sidecar generation index"),
    )
    .expect("decode second sidecar generation index");
    let latest_generation = second_index
        .get("latest_generation")
        .and_then(|value| value.as_str())
        .expect("latest generation");
    let rollback_safe_generation = second_index
        .get("rollback_safe_generation")
        .and_then(|value| value.as_str())
        .expect("rollback safe generation");
    assert_ne!(latest_generation, rollback_safe_generation);
    assert_eq!(rollback_safe_generation, first_latest);
    assert!(
        second_index
            .get("generations")
            .and_then(|value| value.get(latest_generation))
            .is_some()
    );
    assert!(
        second_index
            .get("generations")
            .and_then(|value| value.get(rollback_safe_generation))
            .is_some()
    );

    let _ = fs::remove_dir_all(&dir);
}

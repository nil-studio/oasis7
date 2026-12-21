use super::super::*;
use super::pos;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "persistence_generation_tests.rs"]
mod generation_tests;
#[path = "persistence_module_artifact_tests.rs"]
mod module_artifact_tests;
#[path = "persistence_recovery_exact_retry_tests.rs"]
mod recovery_exact_retry_tests;
#[path = "persistence_recovery_tests.rs"]
mod recovery_tests;
#[path = "persistence_resource_tests.rs"]
mod resource_tests;
#[path = "persistence_retention_tests.rs"]
mod retention_tests;

fn temp_dir(prefix: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    std::env::temp_dir().join(format!("oasis7-runtime-{prefix}-{unique}"))
}

fn install_test_module(world: &mut World, module_id: &str, wasm_bytes: &[u8]) -> String {
    world.set_policy(PolicySet::allow_all());
    let wasm_hash = util::sha256_hex(wasm_bytes);
    world
        .register_module_artifact(wasm_hash.clone(), wasm_bytes)
        .expect("register module artifact");

    let module_manifest = ModuleManifest {
        module_id: module_id.to_string(),
        name: "Persistence Module".to_string(),
        version: "0.1.0".to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".to_string()],
        subscriptions: Vec::new(),
        required_caps: Vec::new(),
        artifact_identity: Some(super::signed_test_artifact_identity(wasm_hash.as_str())),
        limits: ModuleLimits::unbounded(),
    };
    let changes = ModuleChangeSet {
        register: vec![module_manifest.clone()],
        activate: vec![ModuleActivation {
            module_id: module_manifest.module_id.clone(),
            version: module_manifest.version.clone(),
        }],
        ..ModuleChangeSet::default()
    };
    let manifest = Manifest {
        version: 2,
        content: json!({
            "module_changes": changes,
        }),
    };

    let proposal_id = world
        .propose_manifest_update(manifest, "alice")
        .expect("propose module manifest");
    world.shadow_proposal(proposal_id).expect("shadow proposal");
    world
        .approve_proposal(proposal_id, "bob", ProposalDecision::Approve)
        .expect("approve proposal");
    world.apply_proposal(proposal_id).expect("apply proposal");
    wasm_hash
}

#[test]
fn persist_and_restore_world() {
    assert_persistence_recovery_roundtrip();
}

fn assert_persistence_recovery_roundtrip() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        pos: pos(0, 0),
    });
    world.step().unwrap();

    let dir = temp_dir("persist-restore");

    world.save_to_dir(&dir).unwrap();

    let restored = World::load_from_dir(&dir).unwrap();
    assert_eq!(restored.state(), world.state());
    assert_eq!(
        restored.tick_consensus_records(),
        world.tick_consensus_records()
    );
    restored
        .verify_tick_consensus_chain()
        .expect("verify persisted tick consensus chain");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_and_restore_world_defaults_to_module_store_roundtrip() {
    let mut world = World::new();
    let wasm_hash = install_test_module(&mut world, "m.persistence.default", b"persist-default");
    let module_record_key = ModuleRegistry::record_key("m.persistence.default", "0.1.0");
    let dir = temp_dir("persist-module-store-default");

    world
        .save_to_dir(&dir)
        .expect("save with default module store");
    assert!(
        dir.join("module_registry.json").exists(),
        "default save should persist module registry"
    );
    assert!(
        dir.join("modules")
            .join(format!("{wasm_hash}.wasm"))
            .exists(),
        "default save should persist module artifact bytes"
    );

    let mut restored = World::load_from_dir(&dir).expect("load with default module store");
    assert!(
        restored
            .module_registry()
            .records
            .contains_key(&module_record_key)
    );
    let artifact = restored
        .load_module(&wasm_hash)
        .expect("module bytes hydrated from default load");
    assert_eq!(artifact.bytes, b"persist-default".to_vec().into());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn load_from_dir_ignores_tampered_module_cache_when_snapshot_has_inline_bytes() {
    let mut world = World::new();
    let wasm_hash = install_test_module(&mut world, "m.persistence.tamper", b"persist-tamper");
    let dir = temp_dir("persist-module-store-tamper");

    world.save_to_dir(&dir).expect("save world");
    fs::write(
        dir.join("modules").join(format!("{wasm_hash}.wasm")),
        b"tampered-bytes",
    )
    .expect("tamper module artifact");

    let mut restored = World::load_from_dir(&dir).expect("snapshot artifact remains canonical");
    let artifact = restored
        .load_module(&wasm_hash)
        .expect("inline snapshot bytes should be used");
    assert_eq!(artifact.bytes, b"persist-tamper".to_vec().into());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn load_from_dir_without_module_store_restores_inline_module_artifacts() {
    let mut world = World::new();
    let wasm_hash = install_test_module(&mut world, "m.persistence.legacy", b"persist-legacy");
    let module_record_key = ModuleRegistry::record_key("m.persistence.legacy", "0.1.0");
    let dir = temp_dir("persist-module-store-legacy");

    world.save_to_dir(&dir).expect("save world");
    fs::remove_file(dir.join("module_registry.json")).expect("remove module registry");
    fs::remove_dir_all(dir.join("modules")).expect("remove module store modules dir");

    let mut restored = World::load_from_dir(&dir).expect("load without module store");
    assert!(
        restored
            .module_registry()
            .records
            .contains_key(&module_record_key)
    );
    let artifact = restored
        .load_module(&wasm_hash)
        .expect("inline snapshot should hydrate module bytes");
    assert_eq!(artifact.bytes, b"persist-legacy".to_vec().into());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_writes_distfs_sidecar_and_restores_without_json_files() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        pos: pos(0, 0),
    });
    world.step().unwrap();

    let dir = temp_dir("persist-distfs-sidecar");
    world.save_to_dir(&dir).expect("save world with sidecar");

    assert!(dir.join("snapshot.manifest.json").exists());
    assert!(dir.join("journal.segments.json").exists());
    assert!(dir.join(".distfs-state").exists());

    fs::remove_file(dir.join("snapshot.json")).expect("remove legacy snapshot");
    fs::remove_file(dir.join("journal.json")).expect("remove legacy journal");

    let restored = World::load_from_dir(&dir).expect("restore from distfs sidecar");
    assert_eq!(restored.state(), world.state());
    let audit_value: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("distfs.recovery.audit.json")).expect("read distfs audit"),
    )
    .expect("decode distfs audit");
    assert_eq!(
        audit_value.get("status").and_then(|value| value.as_str()),
        Some("distfs_restored")
    );
    assert!(audit_value.get("reason").is_none());
    assert!(
        audit_value
            .get("timestamp_ms")
            .and_then(|value| value.as_i64())
            .is_some()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_splits_tick_consensus_records_into_hot_snapshot_and_archive() {
    let mut world = World::new();
    for _ in 0..140 {
        world.step().expect("step");
    }
    let full_snapshot = world.snapshot();
    let full_snapshot_json_len = full_snapshot
        .to_json()
        .expect("serialize full snapshot")
        .len();
    assert!(full_snapshot.tick_consensus_records.len() > 128);

    let dir = temp_dir("persist-tick-consensus-archive");
    world
        .save_to_dir(&dir)
        .expect("save world with tick archive");

    let persisted_snapshot: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("snapshot.json")).expect("read persisted snapshot json"),
    )
    .expect("decode persisted snapshot json");
    let hot_records = persisted_snapshot
        .get("tick_consensus_records")
        .and_then(|value| value.as_array())
        .expect("hot tick consensus records");
    let total_record_count = persisted_snapshot
        .get("tick_consensus_total_record_count")
        .and_then(|value| value.as_u64())
        .expect("tick consensus total record count") as usize;
    let archived_record_count = persisted_snapshot
        .get("tick_consensus_archived_record_count")
        .and_then(|value| value.as_u64())
        .expect("tick consensus archived record count") as usize;
    assert_eq!(total_record_count, world.tick_consensus_records().len());
    assert_eq!(
        hot_records.len() + archived_record_count,
        total_record_count
    );
    assert!(hot_records.len() < total_record_count);
    let persisted_snapshot_json_len = fs::read(dir.join("snapshot.json"))
        .expect("read snapshot json bytes")
        .len();
    assert!(persisted_snapshot_json_len < full_snapshot_json_len);

    let archive_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("tick-consensus.archive.index.json"))
            .expect("read tick consensus archive index json"),
    )
    .expect("decode tick consensus archive index json");
    let archived_segments = archive_index
        .get("archived_segments")
        .and_then(|value| value.as_array())
        .expect("archived tick consensus segments");
    let indexed_record_count = archived_segments
        .iter()
        .map(|segment| {
            segment
                .get("record_count")
                .and_then(|value| value.as_u64())
                .expect("segment record count") as usize
        })
        .sum::<usize>();
    assert_eq!(indexed_record_count, archived_record_count);
    assert!(dir.join("tick-consensus.archive.json").exists());
    assert!(dir.join("tick-consensus.archive.index.json").exists());
    assert!(dir.join("tick-consensus.archive.segments").exists());

    let restored = World::load_from_dir(&dir).expect("restore world with tick archive");
    assert_eq!(
        restored.tick_consensus_records(),
        world.tick_consensus_records()
    );
    restored
        .verify_tick_consensus_chain()
        .expect("verify restored tick consensus chain");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_writes_tick_consensus_archive_index_and_segments() {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct ArchiveSegmentFile {
        records: Vec<TickConsensusRecord>,
    }

    let mut world = World::new();
    for _ in 0..260 {
        world.step().expect("step");
    }

    let dir = temp_dir("persist-tick-consensus-archive-index");
    world
        .save_to_dir(&dir)
        .expect("save world with archive index");

    let persisted_snapshot: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("snapshot.json")).expect("read persisted snapshot json"),
    )
    .expect("decode persisted snapshot json");
    let archive_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("tick-consensus.archive.index.json"))
            .expect("read tick consensus archive index json"),
    )
    .expect("decode tick consensus archive index json");
    assert_eq!(
        archive_index
            .get("hot_from_tick")
            .and_then(|value| value.as_u64()),
        persisted_snapshot
            .get("tick_consensus_hot_from_tick")
            .and_then(|value| value.as_u64())
    );
    assert_eq!(
        archive_index
            .get("hot_to_tick")
            .and_then(|value| value.as_u64()),
        persisted_snapshot
            .get("tick_consensus_hot_to_tick")
            .and_then(|value| value.as_u64())
    );
    let archived_segments = archive_index
        .get("archived_segments")
        .and_then(|value| value.as_array())
        .expect("archived tick consensus segments");
    assert!(archived_segments.len() >= 2);

    for segment in archived_segments {
        let relative_path = segment
            .get("relative_path")
            .and_then(|value| value.as_str())
            .expect("segment relative path");
        let from_tick = segment
            .get("from_tick")
            .and_then(|value| value.as_u64())
            .expect("segment from tick");
        let to_tick = segment
            .get("to_tick")
            .and_then(|value| value.as_u64())
            .expect("segment to tick");
        let record_count = segment
            .get("record_count")
            .and_then(|value| value.as_u64())
            .expect("segment record count") as usize;
        let expected_content_hash = segment
            .get("content_hash")
            .and_then(|value| value.as_str())
            .expect("segment content hash");
        let expected_anchor = segment
            .get("hash_chain_anchor")
            .and_then(|value| value.as_str())
            .expect("segment anchor");
        let segment_file: ArchiveSegmentFile = serde_json::from_slice(
            &fs::read(dir.join(relative_path)).expect("read archive segment file"),
        )
        .expect("decode archive segment file");
        assert_eq!(segment_file.records.len(), record_count);
        assert_eq!(
            segment_file
                .records
                .first()
                .map(|record| record.block.header.tick),
            Some(from_tick)
        );
        assert_eq!(
            segment_file
                .records
                .last()
                .map(|record| record.block.header.tick),
            Some(to_tick)
        );
        assert_eq!(
            util::hash_json(&segment_file).expect("hash archive segment file"),
            expected_content_hash
        );
        assert_eq!(
            segment_file
                .records
                .last()
                .map(|record| record.certificate.block_hash.as_str()),
            Some(expected_anchor)
        );
    }

    let restored = World::load_from_dir(&dir).expect("restore world with archive index");
    assert_eq!(
        restored.tick_consensus_records(),
        world.tick_consensus_records()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_reads_tick_consensus_archive_range_and_verifies_archive() {
    let mut world = World::new();
    for _ in 0..260 {
        world.step().expect("step");
    }

    let dir = temp_dir("persist-tick-consensus-archive-range");
    world
        .save_to_dir(&dir)
        .expect("save world with archive range");

    let range_records = World::load_tick_consensus_records_from_dir(&dir, Some(64), Some(192))
        .expect("load tick consensus range from dir");
    let expected_records = world
        .tick_consensus_records()
        .iter()
        .filter(|record| {
            let tick = record.block.header.tick;
            (64..=192).contains(&tick)
        })
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(range_records, expected_records);
    World::verify_tick_consensus_archive_from_dir(&dir)
        .expect("verify tick consensus archive from dir");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_loads_legacy_tick_consensus_archive_without_index() {
    #[derive(serde::Serialize)]
    struct LegacyArchiveFile {
        archived_records: Vec<TickConsensusRecord>,
    }

    let mut world = World::new();
    for _ in 0..180 {
        world.step().expect("step");
    }

    let dir = temp_dir("persist-tick-consensus-legacy-archive");
    world
        .save_to_dir(&dir)
        .expect("save world with archive index");
    fs::remove_file(
        dir.join(".distfs-state")
            .join("sidecar-generations")
            .join("index.json"),
    )
    .expect("remove sidecar generation index");

    let archived_record_count = world.tick_consensus_records().len().saturating_sub(128);
    let legacy_archive = LegacyArchiveFile {
        archived_records: world.tick_consensus_records()[..archived_record_count].to_vec(),
    };
    fs::write(
        dir.join("tick-consensus.archive.json"),
        serde_json::to_vec_pretty(&legacy_archive).expect("encode legacy archive"),
    )
    .expect("write legacy archive");
    fs::remove_file(dir.join("tick-consensus.archive.index.json")).expect("remove archive index");
    fs::remove_dir_all(dir.join("tick-consensus.archive.segments"))
        .expect("remove archive segments");

    let restored = World::load_from_dir(&dir).expect("restore world from legacy archive");
    assert_eq!(
        restored.tick_consensus_records(),
        world.tick_consensus_records()
    );
    let loaded_records = World::load_tick_consensus_records_from_dir(&dir, None, None)
        .expect("load tick consensus records from legacy archive");
    assert_eq!(loaded_records, world.tick_consensus_records());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_uses_legacy_tick_consensus_archive_when_index_segment_is_missing() {
    let mut world = World::new();
    for _ in 0..260 {
        world.step().expect("step");
    }

    let dir = temp_dir("persist-tick-consensus-missing-segment-legacy-fallback");
    world
        .save_to_dir(&dir)
        .expect("save world with archive index");
    fs::remove_file(
        dir.join(".distfs-state")
            .join("sidecar-generations")
            .join("index.json"),
    )
    .expect("remove sidecar generation index");

    let archive_index: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("tick-consensus.archive.index.json"))
            .expect("read tick consensus archive index json"),
    )
    .expect("decode tick consensus archive index json");
    let missing_segment_path = archive_index
        .get("archived_segments")
        .and_then(|value| value.as_array())
        .and_then(|segments| segments.first())
        .and_then(|segment| segment.get("relative_path"))
        .and_then(|value| value.as_str())
        .expect("first segment relative path");
    fs::remove_file(dir.join(missing_segment_path)).expect("remove archive segment");

    let restored = World::load_from_dir(&dir).expect("restore world from legacy archive");
    assert_eq!(
        restored.tick_consensus_records(),
        world.tick_consensus_records()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_rejects_tampered_selected_tick_consensus_archive_hash() {
    let mut world = World::new();
    for _ in 0..260 {
        world.step().expect("step");
    }

    let dir = temp_dir("persist-tick-consensus-archive-tamper");
    world
        .save_to_dir(&dir)
        .expect("save world with archive index");

    let generation_index: serde_json::Value = serde_json::from_slice(
        &fs::read(
            dir.join(".distfs-state")
                .join("sidecar-generations")
                .join("index.json"),
        )
        .expect("read sidecar generation index"),
    )
    .expect("decode sidecar generation index");
    let latest_generation = generation_index["latest_generation"]
        .as_str()
        .expect("latest generation id");
    let archive_ref =
        generation_index["generations"][latest_generation]["tick_consensus_archive_ref"]
            .as_str()
            .expect("selected archive ref");
    let cas_path = dir
        .join(".distfs-state")
        .join("blobs")
        .join(format!("{archive_ref}.blob"));
    let mut archive_bytes = fs::read(&cas_path).expect("read selected archive blob");
    archive_bytes[0] ^= 0x01;
    fs::write(&cas_path, archive_bytes).expect("write tampered archive blob");

    let err = World::verify_tick_consensus_archive_from_dir(&dir)
        .expect_err("tampered archive segment should be rejected");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { .. }
    ));
    let WorldError::DistributedValidationFailed { reason } = err else {
        unreachable!("validated above");
    };
    assert!(
        reason.contains("content hash mismatch")
            || reason.contains("block hash mismatch")
            || reason.contains("no valid latest or rollback-safe generation"),
        "unexpected error reason: {reason}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persist_does_not_write_tick_consensus_archive_within_hot_limit() {
    let mut world = World::new();
    for _ in 0..8 {
        world.step().expect("step");
    }

    let dir = temp_dir("persist-tick-consensus-hot-only");
    world
        .save_to_dir(&dir)
        .expect("save world within hot limit");

    assert!(!dir.join("tick-consensus.archive.json").exists());
    let persisted_snapshot: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("snapshot.json")).expect("read persisted snapshot json"),
    )
    .expect("decode persisted snapshot json");
    assert_eq!(
        persisted_snapshot
            .get("tick_consensus_archived_record_count")
            .and_then(|value| value.as_u64()),
        Some(0)
    );
    assert_eq!(
        persisted_snapshot
            .get("tick_consensus_total_record_count")
            .and_then(|value| value.as_u64()),
        Some(world.tick_consensus_records().len() as u64)
    );

    let restored = World::load_from_dir(&dir).expect("restore world within hot limit");
    assert_eq!(
        restored.tick_consensus_records(),
        world.tick_consensus_records()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[path = "persistence_sidecar_generations.rs"]
mod sidecar_generations_tests;

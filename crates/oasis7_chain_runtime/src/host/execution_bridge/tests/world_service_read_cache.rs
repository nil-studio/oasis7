use super::super::{checkpoint, driver::NodeRuntimeExecutionDriver};
use super::*;
use oasis7_node::{NodeExecutionCommitContext, NodeExecutionHook, compute_consensus_action_root};
use oasis7_runtime::{Action, BlobStore};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

const RC_PIN_ERR: &[&str] = &[
    "pinned", "record", "CAS", "NotFound", "missing", "corrupt", "mismatch", "disagree", "proof",
];
const RC_READ_ERR: &[&str] = &[
    "pinned",
    "fixed",
    "world",
    "offline",
    "guarded",
    "archived",
    "record",
    "CAS",
    "mismatch",
    "conflict",
    "invalid",
    "unavailable",
    "head",
    "tail",
];

#[track_caller]
fn assert_err_any<T, E: std::fmt::Debug>(result: std::result::Result<T, E>, expected: &[&str]) {
    let Some(err) = result.err() else {
        panic!("expected error matching {expected:?}");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}

struct Fixture {
    root: PathBuf,
    driver: NodeRuntimeExecutionDriver,
    cache: Mutex<restore_cache::RestoreCache>,
    identity: WorldIdentity,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "oasis7-pin-cache-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let mut driver = NodeRuntimeExecutionDriver::new(
            root.join("state.json"),
            root.join("world"),
            root.join("records"),
            root.join("store"),
        )
        .unwrap();
        driver
            .execution_world
            .bind_cognition_runtime("w1", "main", 0, None, "pending", 0)
            .unwrap();
        let mut fixture = Self {
            root,
            driver,
            cache: Mutex::new(restore_cache::RestoreCache::default()),
            identity: WorldIdentity {
                world_id: "w1".into(),
                genesis_digest: "explicit-test-genesis".into(),
            },
        };
        fixture.commit(1);
        fixture
    }
    fn commit(&mut self, height: u64) {
        self.driver
            .on_commit(NodeExecutionCommitContext {
                world_id: "w1".into(),
                node_id: "node-a".into(),
                proposer_id: "node-a".into(),
                height,
                slot: height,
                epoch: 0,
                node_block_hash: format!("test-node-{height}"),
                action_root: compute_consensus_action_root(&[]).unwrap(),
                committed_actions: Vec::new(),
                committed_at_unix_ms: height as i64 * 1000,
            })
            .unwrap();
    }
    fn pin(&self, height: u64) -> Result<PinnedWorld, String> {
        load_with_cache(
            &self.root.join("records"),
            &self.root.join("store"),
            &self.identity,
            Some(height),
            None,
            &self.cache,
        )
    }
    fn record_path(&self, height: u64) -> PathBuf {
        checkpoint::execution_bridge_record_path(&self.root.join("records"), height)
    }
    fn record(&self, height: u64) -> ExecutionBridgeRecord {
        checkpoint::load_execution_bridge_record(&self.record_path(height)).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn warm_restore_still_requires_each_real_cas_blob_and_record() {
    let fixture = Fixture::new();
    let baseline = fixture.pin(1).unwrap();
    let record = fixture.record(1);
    for reference in [
        record.snapshot_ref.as_ref().unwrap(),
        record.journal_ref.as_ref().unwrap(),
        record.world_head_proof_ref.as_ref().unwrap(),
    ] {
        let path = fixture
            .root
            .join("store/blobs")
            .join(format!("{reference}.blob"));
        let original = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_err_any(fixture.pin(1), RC_PIN_ERR);
        fs::write(&path, b"corrupt-cas").unwrap();
        assert_err_any(fixture.pin(1), RC_PIN_ERR);
        fs::write(&path, original).unwrap();
        assert_eq!(fixture.pin(1).unwrap().commit, baseline.commit);
    }
    let path = fixture.record_path(1);
    let original = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_err_any(fixture.pin(1), RC_PIN_ERR);
    fs::write(&path, b"malformed-record").unwrap();
    assert_err_any(fixture.pin(1), RC_PIN_ERR);
    fs::write(&path, original).unwrap();
    assert_eq!(fixture.pin(1).unwrap().commit, baseline.commit);
}

#[test]
fn warm_restore_cannot_hide_proof_identity_fixed_or_current_head_changes() {
    let mut fixture = Fixture::new();
    let baseline = fixture.pin(1).unwrap();
    let mut returned = fixture.pin(1).unwrap();
    returned.world.submit_action(Action::RegisterAgent {
        agent_id: "consumer-only".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    returned.world.step().unwrap();
    assert!(
        !fixture
            .pin(1)
            .unwrap()
            .world
            .state()
            .agents
            .contains_key("consumer-only")
    );
    let mut wrong_identity = fixture.identity.clone();
    wrong_identity.world_id = "another-world".into();
    assert_err_any(
        load_with_cache(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &wrong_identity,
            Some(1),
            None,
            &fixture.cache,
        ),
        RC_READ_ERR,
    );
    let mut wrong_fixed = baseline.commit.clone();
    wrong_fixed.world.genesis_digest = "other-genesis".into();
    assert_err_any(
        load_with_cache(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            Some(1),
            Some(&wrong_fixed),
            &fixture.cache,
        ),
        RC_READ_ERR,
    );
    wrong_fixed = baseline.commit.clone();
    wrong_fixed.binding.reorg_generation += 1;
    assert_err_any(
        load_with_cache(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            Some(1),
            Some(&wrong_fixed),
            &fixture.cache,
        ),
        RC_READ_ERR,
    );
    let path = fixture.record_path(1);
    let original = fs::read(&path).unwrap();
    let mut record = fixture.record(1);
    record.execution_block_hash = "wrong-execution-hash".into();
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert_err_any(fixture.pin(1), RC_PIN_ERR);
    fs::write(&path, original).unwrap();
    fixture.commit(2);
    let latest = load_with_cache(
        &fixture.root.join("records"),
        &fixture.root.join("store"),
        &fixture.identity,
        None,
        None,
        &fixture.cache,
    )
    .unwrap();
    assert_eq!(latest.commit.position, 2);
    assert_ne!(latest.commit, baseline.commit);
    assert_eq!(fixture.pin(1).unwrap().commit, baseline.commit);
}

#[test]
fn alternate_hash_valid_proof_and_invalid_snapshot_fail_after_warm_restore() {
    let fixture = Fixture::new();
    fixture.pin(1).unwrap();
    let original = fixture.record(1);
    let store = LocalCasStore::new(fixture.root.join("store"));
    let mut proof: WorldHeadProofV1 = serde_cbor::from_slice(
        &store
            .get_verified(original.world_head_proof_ref.as_ref().unwrap())
            .unwrap(),
    )
    .unwrap();
    proof.execution.node_block_hash = "different-node-block".into();
    let mut changed = original.clone();
    changed.world_head_proof_ref = Some(
        store
            .put_bytes(&serde_cbor::to_vec(&proof).unwrap())
            .unwrap(),
    );
    changed.world_head_proof_hash = Some(proof.proof_hash().unwrap());
    fs::write(
        fixture.record_path(1),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    assert_err_any(fixture.pin(1), RC_PIN_ERR);
    fs::write(
        fixture.record_path(1),
        serde_json::to_vec(&original).unwrap(),
    )
    .unwrap();
    assert!(fixture.pin(1).is_ok());
    // Hash-valid malformed artifact cannot be replaced by an unrelated warm restore.
    changed = original;
    changed.snapshot_ref = Some(store.put_bytes(b"not-a-snapshot").unwrap());
    changed.latest_state_ref = changed.snapshot_ref.clone();
    changed.execution_state_root = changed.snapshot_ref.clone().unwrap();
    fs::write(
        fixture.record_path(1),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    assert_err_any(fixture.pin(1), &["EOF while parsing a value"]);
}

#[test]
fn compacted_historical_record_is_unavailable_while_partial_or_corrupt_fails_closed() {
    let fixture = Fixture::new();
    assert!(
        pin_retained_at_height(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            1
        )
        .unwrap()
        .is_some()
    );
    assert!(
        pin_retained_at_height(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            2
        )
        .unwrap()
        .is_none()
    );
    let mut record = fixture.record(1);
    record.snapshot_ref = None;
    record.latest_state_ref = None;
    record.journal_ref = None;
    checkpoint::persist_execution_bridge_record_only(&fixture.root.join("records"), &record)
        .unwrap();
    let result = pin_retained_at_height(
        &fixture.root.join("records"),
        &fixture.root.join("store"),
        &fixture.identity,
        1,
    );
    assert!(
        matches!(result, Ok(None)),
        "compacted record header is not a transient service error"
    );
    let wrong_world = WorldIdentity {
        world_id: "other".into(),
        genesis_digest: fixture.identity.genesis_digest.clone(),
    };
    assert_err_any(
        pin_retained_at_height(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &wrong_world,
            1,
        ),
        RC_READ_ERR,
    );
    record.snapshot_ref = Some(record.execution_state_root.clone());
    checkpoint::persist_execution_bridge_record_only(&fixture.root.join("records"), &record)
        .unwrap();
    assert_err_any(
        pin_retained_at_height(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            1,
        ),
        RC_READ_ERR,
    );
}

#[test]
fn retained_history_material_rejects_malformed_record_and_missing_cas() {
    let fixture = Fixture::new();
    let path = fixture.record_path(1);
    let original = fs::read(&path).unwrap();
    fs::write(&path, b"{").unwrap();
    assert_err_any(
        pin_retained_at_height(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            1,
        ),
        RC_READ_ERR,
    );
    fs::write(&path, original).unwrap();
    let mut record = fixture.record(1);
    record.journal_ref = Some("0".repeat(64));
    checkpoint::persist_execution_bridge_record_only(&fixture.root.join("records"), &record)
        .unwrap();
    assert_err_any(
        pin_retained_at_height(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            1,
        ),
        RC_READ_ERR,
    );
}

#[test]
fn effective_host_config_flows_into_current_and_historical_service_reads() {
    let fixture = Fixture::new();
    let release = oasis7_runtime::ReleaseSecurityPolicy::default();
    let options = crate::cli::CliOptions {
        development_runtime: true,
        devlocal_participant_operator_public_key: Some(
            oasis7_world_service::sign_read_request("test", (), &hex::encode([77; 32]))
                .unwrap()
                .subject_public_key,
        ),
        ..Default::default()
    };
    let authority = crate::cli::devlocal_participant_config(&options)
        .unwrap()
        .authority;
    assert!(authority.is_some());
    let context = RestoreContext::new(release.clone(), authority.clone()).unwrap();
    let current = pin_with_context(
        &fixture.root.join("records"),
        &fixture.root.join("store"),
        &fixture.identity,
        None,
        &context,
    )
    .unwrap();
    assert_eq!(
        current.world.devlocal_participant_authority(),
        authority.as_ref()
    );
    assert_eq!(current.world.release_security_policy(), &release);
    let historical = pin_retained_at_height_with_context(
        &fixture.root.join("records"),
        &fixture.root.join("store"),
        &fixture.identity,
        1,
        &context,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        historical.world.devlocal_participant_authority(),
        authority.as_ref()
    );
    let governed = fixture.pin(1).unwrap();
    assert!(governed.world.devlocal_participant_authority().is_none());
    assert_eq!(
        governed.world.release_security_policy(),
        &oasis7_runtime::ReleaseSecurityPolicy::default()
    );
}

#[test]
fn offline_current_uses_canonical_head_not_stale_world_cache_or_latest_pointer() {
    let mut fixture = Fixture::new();
    let old = fixture.pin(1).unwrap().commit;
    let original_cache = fs::read(fixture.root.join("world/snapshot.json")).unwrap();
    fixture
        .driver
        .execution_world
        .submit_action(Action::RegisterAgent {
            agent_id: "canonical-only-agent".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
    fixture.commit(2);
    let expected = fixture.pin(2).unwrap().commit;
    fs::write(fixture.root.join("world/snapshot.json"), &original_cache).unwrap();
    fs::copy(
        fixture.record_path(1),
        fixture.root.join("records/latest.json"),
    )
    .unwrap();
    let context = RestoreContext::default();
    let pinned = pin_offline_current_with_context(
        &fixture.root.join("records"),
        &fixture.root.join("store"),
        &fixture.identity,
        Some(&expected),
        &context,
    )
    .unwrap();
    assert!(
        pinned
            .world
            .state()
            .agents
            .contains_key("canonical-only-agent")
    );
    assert_eq!(pinned.commit, expected);
    assert_eq!(
        fs::read(fixture.root.join("world/snapshot.json")).unwrap(),
        original_cache
    );
    assert_err_any(
        pin_offline_current_with_context(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            Some(&old),
            &context,
        ),
        RC_READ_ERR,
    );
    assert_eq!(
        pin_offline_current_with_context(
            &fixture.root.join("records"),
            &fixture.root.join("store"),
            &fixture.identity,
            None,
            &context
        )
        .unwrap()
        .commit,
        expected
    );
}

#[test]
fn offline_current_refuses_bad_newest_record_and_no_numbered_history() {
    let fixture = Fixture::new();
    let expected = fixture.pin(1).unwrap().commit;
    let records = fixture.root.join("records");
    let store = fixture.root.join("store");
    fs::write(fixture.record_path(2), b"bad newest record").unwrap();
    // Ordinary recovery keeps its existing ability to find an older valid
    // prefix. Offline administration must not confuse that with current head.
    assert_eq!(
        pin_with_context(
            &records,
            &store,
            &fixture.identity,
            None,
            &RestoreContext::default()
        )
        .unwrap()
        .commit,
        expected
    );
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            Some(&expected),
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            None,
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
    fs::remove_file(fixture.record_path(2)).unwrap();
    fs::remove_file(fixture.record_path(1)).unwrap();
    assert!(records.join("latest.json").exists());
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            None,
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
}

#[test]
fn offline_current_refuses_wrong_complete_head_and_missing_or_corrupt_cas() {
    let fixture = Fixture::new();
    let expected = fixture.pin(1).unwrap().commit;
    let records = fixture.root.join("records");
    let store = fixture.root.join("store");
    for variant in 0..4 {
        let mut wrong = expected.clone();
        match variant {
            0 => wrong.world.genesis_digest.push('x'),
            1 => wrong.binding.branch_id.push('x'),
            2 => wrong.execution_block_hash.push('x'),
            _ => wrong.state_root_ref.push('x'),
        }
        assert_err_any(
            pin_offline_current_with_context(
                &records,
                &store,
                &fixture.identity,
                Some(&wrong),
                &RestoreContext::default(),
            ),
            RC_READ_ERR,
        );
    }
    let record = fixture.record(1);
    for reference in [
        record.snapshot_ref.unwrap(),
        record.journal_ref.unwrap(),
        record.world_head_proof_ref.unwrap(),
    ] {
        let path = store.join("blobs").join(format!("{reference}.blob"));
        let original = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_err_any(
            pin_offline_current_with_context(
                &records,
                &store,
                &fixture.identity,
                Some(&expected),
                &RestoreContext::default(),
            ),
            RC_READ_ERR,
        );
        fs::write(&path, b"bad CAS").unwrap();
        assert_err_any(
            pin_offline_current_with_context(
                &records,
                &store,
                &fixture.identity,
                None,
                &RestoreContext::default(),
            ),
            RC_READ_ERR,
        );
        fs::write(&path, original).unwrap();
    }
}

#[test]
fn offline_current_treats_newer_latest_as_missing_tail_evidence_only() {
    let mut fixture = Fixture::new();
    fixture.commit(2);
    let expected = fixture.pin(2).unwrap().commit;
    let records = fixture.root.join("records");
    let store = fixture.root.join("store");
    fs::remove_file(fixture.record_path(2)).unwrap();
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            None,
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            Some(&expected),
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
    // A synchronized removal of both caches/tail cannot be inferred without a
    // trusted external floor: prepare still refuses the original expected head.
    fs::copy(fixture.record_path(1), records.join("latest.json")).unwrap();
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            Some(&expected),
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
    assert_eq!(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            None,
            &RestoreContext::default()
        )
        .unwrap()
        .commit
        .position,
        1
    );
    fs::write(records.join("latest.json"), b"malformed latest").unwrap();
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &store,
            &fixture.identity,
            None,
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
}

#[test]
fn offline_current_rejects_valid_older_record_under_newer_numbered_filename() {
    let fixture = Fixture::new();
    let records = fixture.root.join("records");
    fs::copy(fixture.record_path(1), fixture.record_path(2)).unwrap();
    assert_err_any(
        pin_offline_current_with_context(
            &records,
            &fixture.root.join("store"),
            &fixture.identity,
            None,
            &RestoreContext::default(),
        ),
        RC_READ_ERR,
    );
}

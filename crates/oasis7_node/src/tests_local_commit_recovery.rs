use crate::node_engine_core::PosDecision;
use crate::{
    NodeError, NodeReplicationConfig, PosConsensusStatus, compute_consensus_action_root,
    load_commit_message_from_root,
};
use ed25519_dalek::SigningKey;
use oasis7_node_replication::replication::ReplicationRuntime;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(prefix: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    std::env::temp_dir().join(format!("oasis7-replication-tests-{prefix}-{unique}"))
}

fn deterministic_keypair_hex(seed: u8) -> (String, String) {
    let signing_key = SigningKey::from_bytes(&[seed; 32]);
    let verifying_key = signing_key.verifying_key();
    (
        hex::encode(signing_key.to_bytes()),
        hex::encode(verifying_key.to_bytes()),
    )
}

fn empty_action_root() -> String {
    compute_consensus_action_root(&[]).expect("empty action root")
}

fn remove_signed_tail(dir: &Path, config: &NodeReplicationConfig) {
    fs::remove_file(config.commit_message_path(2)).unwrap();
    let outbox = dir.join("replication_local_commit_node-a.json");
    if outbox.exists() {
        fs::remove_file(outbox).unwrap();
    }
}

fn decision(height: u64) -> PosDecision {
    PosDecision {
        height,
        slot: height,
        epoch: 0,
        proposer_id: "node-a".into(),
        status: PosConsensusStatus::Committed,
        block_hash: format!("block-{height}"),
        action_root: empty_action_root(),
        committed_actions: vec![],
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    }
}

struct ReplayHook {
    restored: Vec<u64>,
    replayed: Vec<u64>,
}
impl crate::NodeExecutionHook for ReplayHook {
    fn on_commit(
        &mut self,
        c: crate::NodeExecutionCommitContext,
    ) -> Result<crate::NodeExecutionCommitResult, String> {
        assert_eq!(c.committed_at_unix_ms, 1000 * c.height as i64);
        self.replayed.push(c.height);
        Ok(crate::NodeExecutionCommitResult {
            execution_height: c.height,
            execution_block_hash: format!("exec-block-{}", c.height),
            execution_state_root: format!("exec-state-{}", c.height),
        })
    }
    fn restore_to_height(&mut self, _: &str, h: u64) -> Result<bool, String> {
        self.restored.push(h);
        Ok(true)
    }
    fn restore_to_verified_commit(
        &mut self,
        c: &crate::NodeExecutionCommitContext,
        e: &crate::NodeExecutionCommitResult,
    ) -> Result<bool, String> {
        assert_eq!(c.committed_actions.len(), 1);
        assert_eq!(c.committed_actions[0].payload_cbor.as_slice(), &[1, 2, 3]);
        assert_eq!(
            c.action_root,
            crate::compute_consensus_action_root(&c.committed_actions).unwrap()
        );
        assert_eq!(c.node_block_hash, format!("block-{}", c.height));
        assert_eq!(e.execution_state_root, format!("exec-state-{}", c.height));
        self.restored.push(c.height);
        Ok(true)
    }
}
fn same_height_fixture(recovered: bool) -> (PathBuf, ReplicationRuntime, crate::PosNodeEngine) {
    same_height_fixture_with_binding(recovered, true)
}
fn same_height_fixture_with_binding(
    recovered: bool,
    original_binding: bool,
) -> (PathBuf, ReplicationRuntime, crate::PosNodeEngine) {
    same_height_fixture_for_signer(recovered, original_binding, Some(84))
}
fn same_height_fixture_for_signer(
    recovered: bool,
    original_binding: bool,
    seed: Option<u8>,
) -> (PathBuf, ReplicationRuntime, crate::PosNodeEngine) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = temp_dir(&format!(
        "same-height-publication-replay-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut rc = NodeReplicationConfig::new(&dir).unwrap();
    if let Some(seed) = seed {
        let (private, public) = deterministic_keypair_hex(seed);
        rc = rc.with_signing_keypair(private, public).unwrap();
    }
    let mut replication = ReplicationRuntime::new(&rc, "node-a").unwrap();
    for h in 1..=2 {
        let block = format!("exec-block-{h}");
        let root = format!("exec-state-{h}");
        let binding = h == 1 || original_binding;
        let mut committed = decision(h);
        if h == 1 {
            committed
                .committed_actions
                .push(crate::NodeConsensusAction::from_payload(1, "test", vec![1, 2, 3]).unwrap());
            committed.action_root =
                crate::compute_consensus_action_root(&committed.committed_actions).unwrap();
        }
        replication
            .build_local_commit_message(
                "node-a",
                "world-a",
                1000 * h as i64,
                &committed,
                binding.then_some(block.as_str()),
                binding.then_some(root.as_str()),
            )
            .unwrap();
    }
    drop(replication);
    if recovered {
        let original = load_commit_message_from_root(&dir, "world-a", 2)
            .unwrap()
            .unwrap();
        remove_signed_tail(&dir, &rc);
        if seed.is_none() {
            ReplicationRuntime::from_config(&rc, "node-a")
                .unwrap()
                .stage_local_commit_original("node-a", &original)
                .unwrap();
        }
    }
    let replication = ReplicationRuntime::new(&rc, "node-a").unwrap();
    let pos = crate::NodePosConfig::ethereum_like(vec![crate::PosValidator {
        validator_id: "node-a".into(),
        stake: 100,
    }])
    .with_validator_signer_public_keys(BTreeMap::from([(
        "node-a".into(),
        deterministic_keypair_hex(84).1,
    )]))
    .unwrap();
    let cfg = crate::NodeConfig::new("node-a", "world-a", crate::NodeRole::Sequencer)
        .unwrap()
        .with_pos_config(pos)
        .unwrap()
        .with_replication(rc);
    let mut engine = crate::PosNodeEngine::new(&cfg).unwrap();
    engine.committed_height = 2;
    engine.network_committed_height = 2;
    engine.next_height = 3;
    engine.last_committed_block_hash = Some("unreplicated-reexecution".into());
    engine.last_execution_height = 2;
    engine.last_execution_block_hash = Some("wrong-exec".into());
    engine.last_execution_state_root = Some("wrong-root".into());
    (dir, replication, engine)
}
#[test]
fn recovered_publication_replays_same_height_conflict_from_verified_predecessor() {
    for execution_only in [false, true] {
        let (dir, replication, mut engine) = same_height_fixture(true);
        if execution_only {
            engine.last_committed_block_hash = Some("block-2".into());
        }
        let mut hook = ReplayHook {
            restored: vec![],
            replayed: vec![],
        };
        crate::replication_state_reconcile::reconcile_engine_with_persisted_replication(
            &mut engine,
            &replication,
            "world-a",
            Some(&mut hook),
        )
        .unwrap();
        assert_eq!(engine.last_committed_block_hash.as_deref(), Some("block-2"));
        assert_eq!(
            engine.last_execution_state_root.as_deref(),
            Some("exec-state-2")
        );
        assert_eq!(hook.restored, vec![1]);
        assert_eq!(hook.replayed, vec![2]);
        drop(replication);
        fs::remove_dir_all(dir).unwrap();
    }
}
#[test]
fn same_height_conflict_without_local_recovery_proof_remains_rejected() {
    let (dir, replication, mut engine) = same_height_fixture(false);
    let mut hook = ReplayHook {
        restored: vec![],
        replayed: vec![],
    };
    let error = crate::replication_state_reconcile::reconcile_engine_with_persisted_replication(
        &mut engine,
        &replication,
        "world-a",
        Some(&mut hook),
    )
    .unwrap_err();
    assert!(
        matches!(error,NodeError::Replication{reason} if reason.contains("no exact local recovery proof"))
    );
    assert!(hook.restored.is_empty());
    assert!(hook.replayed.is_empty());
    drop(replication);
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn recovered_publication_rejects_unverified_predecessor_without_restoring() {
    let (dir, replication, mut engine) = same_height_fixture(true);
    let path = replication.config.commit_message_path(1);
    let mut message: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    message["signature_hex"] = "00".repeat(64).into();
    fs::write(path, serde_json::to_vec(&message).unwrap()).unwrap();
    let mut hook = ReplayHook {
        restored: vec![],
        replayed: vec![],
    };
    assert!(
        crate::replication_state_reconcile::reconcile_engine_with_persisted_replication(
            &mut engine,
            &replication,
            "world-a",
            Some(&mut hook)
        )
        .is_err()
    );
    assert!(hook.restored.is_empty());
    assert!(hook.replayed.is_empty());
    drop(replication);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn same_height_repair_rejects_ahead_execution_before_any_hook() {
    let (dir, replication, mut engine) = same_height_fixture(true);
    engine.last_execution_height = 3;
    let before = engine.last_committed_block_hash.clone();
    let mut hook = ReplayHook {
        restored: vec![],
        replayed: vec![],
    };
    let error = crate::replication_state_reconcile::reconcile_engine_with_persisted_replication(
        &mut engine,
        &replication,
        "world-a",
        Some(&mut hook),
    )
    .unwrap_err();
    assert!(
        matches!(error,NodeError::Replication{reason} if reason.contains("same execution height"))
    );
    assert_eq!(engine.last_committed_block_hash, before);
    assert!(hook.restored.is_empty());
    assert!(hook.replayed.is_empty());
    drop(replication);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn same_height_repair_requires_original_execution_binding_before_any_hook() {
    let (dir, replication, mut engine) = same_height_fixture_with_binding(true, false);
    let before = engine.last_committed_block_hash.clone();
    let mut hook = ReplayHook {
        restored: vec![],
        replayed: vec![],
    };
    let error = crate::replication_state_reconcile::reconcile_engine_with_persisted_replication(
        &mut engine,
        &replication,
        "world-a",
        Some(&mut hook),
    )
    .unwrap_err();
    assert!(
        matches!(error,NodeError::Replication{reason} if reason.contains("original execution binding is incomplete"))
    );
    assert_eq!(engine.last_committed_block_hash, before);
    assert!(hook.restored.is_empty());
    assert!(hook.replayed.is_empty());
    drop(replication);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsigned_pending_recovery_preserves_outbox_but_cannot_authorize_same_height_repair() {
    let (dir, replication, mut engine) = same_height_fixture_for_signer(true, true, None);
    // Ordinary unsigned pending publication did recover exactly, including its marker.
    let restored = load_commit_message_from_root(&dir, "world-a", 2)
        .unwrap()
        .unwrap();
    assert!(restored.signature_hex.is_none());
    assert_eq!(replication.writer_state.last_replicated_height, 2);
    let wrapper: serde_json::Value = serde_json::from_slice(
        &fs::read(replication.local_commit_original_path("node-a")).unwrap(),
    )
    .unwrap();
    assert_eq!(wrapper["recovered"], true);
    let before = engine.last_committed_block_hash.clone();
    let mut hook = ReplayHook {
        restored: vec![],
        replayed: vec![],
    };
    let error = crate::replication_state_reconcile::reconcile_engine_with_persisted_replication(
        &mut engine,
        &replication,
        "world-a",
        Some(&mut hook),
    )
    .unwrap_err();
    assert!(
        matches!(error,NodeError::Replication{reason} if reason.contains("no exact local recovery proof"))
    );
    assert_eq!(engine.last_committed_block_hash, before);
    assert!(hook.restored.is_empty());
    assert!(hook.replayed.is_empty());
    drop(replication);
    fs::remove_dir_all(dir).unwrap();
}

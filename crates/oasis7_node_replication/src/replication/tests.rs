use super::commit_retention::CommitMessageColdIndex;
use super::*;
use crate::NodeExecutionCheckpointBlob;
use oasis7_proto::storage_cold_index::{
    STORAGE_COLD_INDEX_MANIFEST_FILE, STORAGE_COLD_INDEX_VALUE_KIND_COMMIT_PACK_REF,
    storage_cold_index_dir_name,
};
use std::path::PathBuf;

#[cfg(unix)]
#[path = "latest_head_tests.rs"]
mod latest_head_tests;

fn temp_dir(prefix: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    std::env::temp_dir().join(format!("oasis7-replication-tests-{prefix}-{unique}"))
}

#[test]
fn stale_corruption_observation_cannot_discard_a_valid_pinned_member() {
    let dir = temp_dir("retention-corrupt-repair");
    let config = NodeReplicationConfig::new(&dir).unwrap();
    let runtime = ReplicationRuntime::new(&config, "node-a").unwrap();
    let original = b"authenticated checkpoint material";
    let hash = runtime.store.put_bytes(original).unwrap();
    runtime.store.pin(&hash).unwrap();
    assert!(!runtime.discard_blob_by_hash(&hash).unwrap());
    assert_eq!(runtime.store.get_verified(&hash).unwrap(), original);
    fs::write(
        runtime.store.blobs_dir().join(format!("{hash}.blob")),
        b"corrupt",
    )
    .unwrap();
    assert!(runtime.discard_blob_by_hash(&hash).unwrap());
    runtime.store.put(&hash, original).unwrap();
    assert!(runtime.store.is_effectively_pinned(&hash).unwrap());
    assert!(!runtime.discard_blob_by_hash(&hash).unwrap());
    assert_eq!(runtime.store.get_verified(&hash).unwrap(), original);
    drop(runtime);
    fs::remove_dir_all(dir).unwrap();
}

pub(super) fn empty_action_root() -> String {
    crate::compute_consensus_action_root(&[]).expect("empty action root")
}

pub(super) fn committed_decision(height: u64) -> PosDecision {
    PosDecision {
        height,
        slot: height,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Committed,
        block_hash: format!("block-{height}"),
        action_root: empty_action_root(),
        committed_actions: Vec::new(),
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    }
}

pub(super) fn deterministic_keypair_hex(seed: u8) -> (String, String) {
    let bytes = [seed; 32];
    let signing_key = SigningKey::from_bytes(&bytes);
    (
        hex::encode(signing_key.to_bytes()),
        hex::encode(signing_key.verifying_key().to_bytes()),
    )
}

pub(super) fn signed_remote_message(
    seed: u8,
    world_id: &str,
    node_id: &str,
    sequence: u64,
) -> GossipReplicationMessage {
    let (private_hex, public_hex) = deterministic_keypair_hex(seed);
    let signer = ReplicationSigningKey {
        signing_key: signing_key_from_hex(private_hex.as_str()).expect("signing key"),
        public_key_hex: public_hex.clone(),
    };
    let payload = format!("payload-{seed}-{sequence}").into_bytes();
    let path = format!("{COMMIT_FILE_PREFIX}/{:020}.json", sequence.max(1));
    let record = build_replication_record_with_epoch(
        world_id,
        public_hex.as_str(),
        1,
        sequence.max(1),
        path.as_str(),
        payload.as_slice(),
        1_000,
    )
    .expect("record");
    let mut message = GossipReplicationMessage {
        version: REPLICATION_VERSION,
        world_id: world_id.to_string(),
        node_id: node_id.to_string(),
        record,
        payload,
        public_key_hex: Some(public_hex),
        signature_hex: None,
    };
    message.signature_hex = Some(sign_replication_message(&message, &signer).expect("sign"));
    message
}

fn cold_entry_content_hash(
    cold_index: &commit_retention::CommitMessageColdIndex,
    height: u64,
) -> String {
    cold_index
        .by_height
        .get(&height)
        .expect("cold entry")
        .content_hash()
        .to_string()
}

#[test]
fn next_local_record_position_rejects_sequence_and_writer_epoch_overflows() {
    for (label, guard, writer_state, expected) in [
        (
            "existing-writer-sequence-overflow",
            SingleWriterReplicationGuard {
                writer_id: Some("node-a".to_string()),
                writer_epoch: 7,
                last_sequence: u64::MAX,
            },
            LocalWriterState {
                writer_epoch: 7,
                last_sequence: u64::MAX,
                last_replicated_height: 0,
            },
            "sequence overflow",
        ),
        (
            "writer-switch-epoch-overflow",
            SingleWriterReplicationGuard {
                writer_id: Some("node-b".to_string()),
                writer_epoch: u64::MAX,
                last_sequence: 8,
            },
            LocalWriterState {
                writer_epoch: u64::MAX,
                last_sequence: 12,
                last_replicated_height: 0,
            },
            "writer_epoch overflow",
        ),
        (
            "no-guard-sequence-overflow",
            SingleWriterReplicationGuard {
                writer_id: None,
                writer_epoch: DEFAULT_WRITER_EPOCH,
                last_sequence: 0,
            },
            LocalWriterState {
                writer_epoch: 19,
                last_sequence: u64::MAX,
                last_replicated_height: 0,
            },
            "sequence overflow",
        ),
    ] {
        let dir = temp_dir(label);
        let config = NodeReplicationConfig::new(&dir).expect("config");
        let mut runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");
        runtime.guard = guard;
        runtime.writer_state = writer_state;
        let err = runtime
            .next_local_record_position("node-a")
            .expect_err("overflow should fail");
        assert!(matches!(err, NodeError::Replication { reason } if reason.contains(expected)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn validate_remote_message_for_observe_rejects_writer_outside_allowlist() {
    let dir = temp_dir("allowlist-reject");
    let (local_private_hex, local_public_hex) = deterministic_keypair_hex(21);
    let (_, allowed_public_hex) = deterministic_keypair_hex(22);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_signing_keypair(local_private_hex, local_public_hex)
        .expect("signing keypair")
        .with_remote_writer_allowlist(vec![allowed_public_hex])
        .expect("allowlist");
    let runtime = ReplicationRuntime::new(&config, "node-b").expect("runtime");
    let unauthorized_message = signed_remote_message(23, "world-allowlist", "node-a", 1);

    let err = runtime
        .validate_remote_message_for_observe("node-b", "world-allowlist", &unauthorized_message)
        .expect_err("unauthorized writer should fail");
    assert!(matches!(err, NodeError::Replication { reason } if reason.contains("not authorized")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_remote_message_for_observe_accepts_writer_in_allowlist() {
    let dir = temp_dir("allowlist-accept");
    let (local_private_hex, local_public_hex) = deterministic_keypair_hex(31);
    let (_, allowed_public_hex) = deterministic_keypair_hex(32);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_signing_keypair(local_private_hex, local_public_hex)
        .expect("signing keypair")
        .with_remote_writer_allowlist(vec![allowed_public_hex])
        .expect("allowlist");
    let runtime = ReplicationRuntime::new(&config, "node-b").expect("runtime");
    let allowed_message = signed_remote_message(32, "world-allowlist", "node-a", 1);

    let accepted = runtime
        .validate_remote_message_for_observe("node-b", "world-allowlist", &allowed_message)
        .expect("authorized writer should pass");
    assert!(accepted);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_remote_message_for_apply_rejects_non_monotonic_record_without_mutating_guard() {
    let dir = temp_dir("apply-guard-preflight-reject");
    let (_, allowed_public_hex) = deterministic_keypair_hex(52);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_remote_writer_allowlist(vec![allowed_public_hex.clone()])
        .expect("allowlist");
    let mut runtime = ReplicationRuntime::new(&config, "node-b").expect("runtime");
    runtime.guard = SingleWriterReplicationGuard {
        writer_id: Some(allowed_public_hex),
        writer_epoch: 1,
        last_sequence: 3,
    };
    let stale_message = signed_remote_message(52, "world-apply-guard-preflight", "node-a", 3);

    let accepted = runtime
        .validate_remote_message_for_apply("node-b", "world-apply-guard-preflight", &stale_message)
        .expect("stale record should be skipped");
    assert!(!accepted);
    assert_eq!(runtime.guard.last_sequence, 3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_remote_message_for_apply_accepts_next_record_without_mutating_guard() {
    let dir = temp_dir("apply-guard-preflight-accept");
    let (_, allowed_public_hex) = deterministic_keypair_hex(62);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_remote_writer_allowlist(vec![allowed_public_hex.clone()])
        .expect("allowlist");
    let mut runtime = ReplicationRuntime::new(&config, "node-b").expect("runtime");
    runtime.guard = SingleWriterReplicationGuard {
        writer_id: Some(allowed_public_hex),
        writer_epoch: 1,
        last_sequence: 1,
    };
    let next_message = signed_remote_message(62, "world-apply-guard-preflight", "node-a", 2);

    let accepted = runtime
        .validate_remote_message_for_apply("node-b", "world-apply-guard-preflight", &next_message)
        .expect("next record should pass");
    assert!(accepted);
    assert_eq!(runtime.guard.last_sequence, 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn seeded_writer_epoch_from_millis_distinguishes_writers() {
    let epoch_a = seeded_writer_epoch_from_millis(1_777_990_618_174, Some("writer-a"));
    let epoch_b = seeded_writer_epoch_from_millis(1_777_990_618_174, Some("writer-b"));
    let epoch_none = seeded_writer_epoch_from_millis(1_777_990_618_174, None);

    assert_ne!(epoch_a, epoch_b);
    assert_ne!(epoch_a, epoch_none);
    assert_ne!(epoch_b, epoch_none);
    assert!(epoch_a > 1_777_990_618_174);
    assert!(epoch_b > 1_777_990_618_174);
}

#[test]
fn build_fetch_commit_request_signs_with_runtime_signer() {
    let dir = temp_dir("fetch-commit-sign");
    let (local_private_hex, local_public_hex) = deterministic_keypair_hex(41);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_signing_keypair(local_private_hex, local_public_hex.clone())
        .expect("signing keypair")
        .with_fetch_requester_allowlist(vec![local_public_hex.clone()])
        .expect("fetch allowlist");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    let request = runtime
        .build_fetch_commit_request("world-fetch-sign", 7)
        .expect("build request");
    assert_eq!(
        request.requester_public_key_hex.as_deref(),
        Some(local_public_hex.as_str())
    );
    assert!(request.requester_signature_hex.is_some());
    config
        .authorize_fetch_commit_request(&request)
        .expect("signed request should pass authorization");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn authorize_fetch_commit_request_rejects_missing_signature_when_required() {
    let dir = temp_dir("fetch-commit-missing-signature");
    let (local_private_hex, local_public_hex) = deterministic_keypair_hex(42);
    let (_, allowed_public_hex) = deterministic_keypair_hex(43);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_signing_keypair(local_private_hex, local_public_hex)
        .expect("signing keypair")
        .with_fetch_requester_allowlist(vec![allowed_public_hex.clone()])
        .expect("fetch allowlist");
    let request = FetchCommitRequest {
        world_id: "world-fetch-sign".to_string(),
        height: 9,
        requester_public_key_hex: Some(allowed_public_hex),
        requester_signature_hex: None,
    };

    let err = config
        .authorize_fetch_commit_request(&request)
        .expect_err("unsigned request should fail");
    assert!(matches!(
        err,
        NodeError::Replication { reason }
            if reason.contains("missing requester_signature_hex")
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn authorize_fetch_blob_request_rejects_requester_outside_allowlist() {
    let dir = temp_dir("fetch-blob-allowlist");
    let (local_private_hex, local_public_hex) = deterministic_keypair_hex(44);
    let (_, allowed_public_hex) = deterministic_keypair_hex(45);
    let (requester_private_hex, requester_public_hex) = deterministic_keypair_hex(46);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_signing_keypair(local_private_hex, local_public_hex)
        .expect("signing keypair")
        .with_fetch_requester_allowlist(vec![allowed_public_hex])
        .expect("fetch allowlist");
    let signer = ReplicationSigningKey {
        signing_key: signing_key_from_hex(requester_private_hex.as_str()).expect("signing key"),
        public_key_hex: requester_public_hex.clone(),
    };
    let mut request = FetchBlobRequest {
        content_hash: "hash-1".to_string(),
        offset_bytes: None,
        limit_bytes: None,
        requester_public_key_hex: Some(requester_public_hex),
        requester_signature_hex: None,
    };
    request.requester_signature_hex =
        Some(sign_fetch_blob_request(&request, &signer).expect("sign"));

    let err = config
        .authorize_fetch_blob_request(&request)
        .expect_err("out-of-allowlist requester should fail");
    assert!(matches!(
        err,
        NodeError::Replication { reason }
            if reason.contains("not authorized")
                && reason.contains("authorized_fetch_requester_count=1")
                && reason.contains("authorized_fetch_requester_fingerprint=")
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn signed_fetch_requester_open_policy_does_not_authorize_remote_writer() {
    let dir = temp_dir("signed-fetch-open-policy");
    let (local_private_hex, local_public_hex) = deterministic_keypair_hex(146);
    let (requester_private_hex, requester_public_hex) = deterministic_keypair_hex(147);
    let (_, writer_public_hex) = deterministic_keypair_hex(148);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_signing_keypair(local_private_hex, local_public_hex)
        .expect("signing keypair")
        .with_remote_writer_allowlist(vec![writer_public_hex])
        .expect("writer allowlist")
        .with_any_signed_fetch_requester_allowed(true);
    let signer = ReplicationSigningKey {
        signing_key: signing_key_from_hex(requester_private_hex.as_str()).expect("signing key"),
        public_key_hex: requester_public_hex.clone(),
    };
    let mut request = FetchCommitRequest {
        world_id: "world-signed-fetch-open".to_string(),
        height: 11,
        requester_public_key_hex: Some(requester_public_hex.clone()),
        requester_signature_hex: None,
    };
    request.requester_signature_hex =
        Some(sign_fetch_commit_request(&request, &signer).expect("sign fetch"));

    config
        .authorize_fetch_commit_request(&request)
        .expect("signed fetch requester should be admitted by open read policy");

    let runtime = ReplicationRuntime::new(&config, "node-open-read").expect("runtime");
    let message = signed_remote_message(147, "world-signed-fetch-open", "node-a", 1);
    let err = runtime
        .validate_remote_message_for_observe("node-open-read", "world-signed-fetch-open", &message)
        .expect_err("open read requester must not be treated as writer");
    assert!(matches!(
        err,
        NodeError::Replication { reason }
            if reason.contains("replication remote writer is not authorized")
                && reason.contains(requester_public_hex.as_str())
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fetch_requester_allowlist_does_not_authorize_remote_writer() {
    let dir = temp_dir("fetch-requester-is-not-writer");
    let (_, fetcher_public_hex) = deterministic_keypair_hex(47);
    let (_, writer_public_hex) = deterministic_keypair_hex(48);
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_remote_writer_allowlist(vec![writer_public_hex])
        .expect("writer allowlist")
        .with_fetch_requester_allowlist(vec![fetcher_public_hex.clone()])
        .expect("fetch allowlist");
    let runtime = ReplicationRuntime::new(&config, "node-b").expect("runtime");
    let message = signed_remote_message(47, "world-fetcher-not-writer", "node-a", 1);

    let err = runtime
        .validate_remote_message_for_observe("node-b", "world-fetcher-not-writer", &message)
        .expect_err("fetch requester must not be treated as writer");
    assert!(matches!(
        err,
        NodeError::Replication { reason }
            if reason.contains("replication remote writer is not authorized")
                && reason.contains(fetcher_public_hex.as_str())
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_commit_message_by_height_reads_from_cold_index_after_hot_prune() {
    let dir = temp_dir("commit-cold-index");
    let world_id = "world-commit-cold-index";
    let config = NodeReplicationConfig::new(&dir)
        .expect("config")
        .with_max_hot_commit_messages(2)
        .expect("hot commit cap");
    let runtime = ReplicationRuntime::new(&config, "node-a").expect("runtime");

    let message_1 = signed_remote_message(61, world_id, "node-b", 1);
    let message_2 = signed_remote_message(62, world_id, "node-b", 2);
    let message_3 = signed_remote_message(63, world_id, "node-b", 3);
    runtime
        .persist_commit_message(1, &message_1)
        .expect("persist message 1");
    runtime
        .persist_commit_message(2, &message_2)
        .expect("persist message 2");
    runtime
        .persist_commit_message(3, &message_3)
        .expect("persist message 3");

    let hot_1 = config.commit_message_path(1);
    let hot_2 = config.commit_message_path(2);
    let hot_3 = config.commit_message_path(3);
    assert!(
        !hot_1.exists(),
        "oldest hot commit should be pruned after exceeding cap"
    );
    assert!(hot_2.exists(), "recent commit 2 should remain hot");
    assert!(hot_3.exists(), "recent commit 3 should remain hot");

    let cold_index = load_commit_message_cold_index_from_root(dir.as_path()).expect("cold index");
    assert!(
        cold_index.by_height.contains_key(&1),
        "cold index should contain pruned height"
    );

    let retention_plan =
        build_commit_message_retention_plan(dir.as_path(), 2).expect("retention plan");
    assert_eq!(retention_plan.hot_window.latest_height, Some(3));
    assert_eq!(retention_plan.hot_window.hot_window_start_height, Some(2));

    let loaded_1 = runtime
        .load_commit_message_by_height(world_id, 1)
        .expect("load commit height 1")
        .expect("cold commit height 1 should exist");
    assert_eq!(loaded_1.record.content_hash, message_1.record.content_hash);
    assert_eq!(loaded_1.world_id, world_id);

    let loaded_2 = runtime
        .load_commit_message_by_height(world_id, 2)
        .expect("load commit height 2")
        .expect("hot commit height 2 should exist");
    assert_eq!(loaded_2.record.content_hash, message_2.record.content_hash);

    let loaded_3 = runtime
        .load_commit_message_by_height(world_id, 3)
        .expect("load commit height 3")
        .expect("hot commit height 3 should exist");
    assert_eq!(loaded_3.record.content_hash, message_3.record.content_hash);

    let hot_bytes = std::fs::read(&hot_3).expect("read hot commit json");
    assert_eq!(
        hot_bytes.iter().filter(|byte| **byte == b'\n').count(),
        0,
        "hot commit mirror should be written without pretty-print newlines"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[path = "cold_index_retention_tests.rs"]
mod cold_index_retention_tests;

#[path = "local_commit_recovery_tests.rs"]
mod local_commit_recovery_tests;

use super::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_OUTBOX_TEST_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = NEXT_OUTBOX_TEST_DIR.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oasis7-p3-3-{tag}-{}-{nonce}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn digest_hex(byte: u8) -> String {
    hex::encode([byte; 32])
}

fn build_record(
    world_id: &str,
    receipt_id: &str,
    ordinal: u64,
    kind: &str,
    payload: &[u8],
) -> DurableEffectOutboxRecordV1 {
    DurableEffectOutboxRecordV1::from_spec(DurableEffectOutboxSpecV1 {
        world_id: world_id.to_string(),
        execution_receipt_id: receipt_id.to_string(),
        effect_ordinal: ordinal,
        effect_kind: kind.to_string(),
        descriptor_hash: digest_hex(0x10),
        pre_state_root: digest_hex(0x20),
        post_state_root: digest_hex(0x30),
        intent_hash: digest_hex(0x40),
        canonical_payload: payload.to_vec(),
    })
    .unwrap()
}

#[test]
fn sc32_verify_004_g1_status_unknown_fences_writes_and_reconciles_committed_vs_uncommitted() {
    // Scenario A: Commit actually landed in latest generation on disk, but StatusUnknown
    // occurred near the pointer switch -> fence blocks writes, reconciliation restores
    // committed receipt & outbox records without re-executing.
    let dir_committed = TempDirGuard::new("g1-committed");
    let mut world_a = World::new();
    let rec_a = build_record(
        "world-g1",
        "rcpt-g1-committed",
        0,
        "contract_lifecycle_notice.v1",
        b"{\"tx\":\"a\"}",
    );
    world_a
        .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_a))
        .unwrap();
    assert!(matches!(
        world_a
            .commit_durable_outbox_generation(&dir_committed.0, b"meta-g1-a")
            .unwrap(),
        AuthoritativeRecoveryCommitStatus::Committed(_)
    ));

    // Simulate transient StatusUnknown on a stale/uncertain handle before confirming G1.
    let mut uncertain_handle = World::new();
    uncertain_handle.fence_on_generation_status_unknown("simulated index readback timeout");
    assert!(uncertain_handle.is_status_unknown_fenced());

    // Any subsequent write on the fenced World MUST fail closed!
    let rec_blocked = build_record(
        "world-g1",
        "rcpt-blocked",
        0,
        "contract_lifecycle_notice.v1",
        b"{\"tx\":\"blocked\"}",
    );
    let fence_err = uncertain_handle
        .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_blocked))
        .expect_err("fenced world must block writes");
    assert!(format!("{fence_err:?}").contains("G1 fence active"));
    assert!(TrustedCommandStage::new(&uncertain_handle).is_err());

    // G1 reconciliation finds `rcpt-g1-committed` in the authoritative committed generation!
    let outcome_a = uncertain_handle
        .reconcile_durable_outbox_after_status_unknown(
            &dir_committed.0,
            "world-g1",
            "rcpt-g1-committed",
        )
        .unwrap();
    match outcome_a {
        DurableOutboxGenerationRecoveryOutcomeV1::RestoredCommitted {
            outbox_records,
            recovery_metadata,
            ..
        } => {
            assert_eq!(outbox_records, vec![rec_a.clone()]);
            assert_eq!(recovery_metadata, b"meta-g1-a");
        }
        other => panic!("expected RestoredCommitted, got {other:?}"),
    }
    assert!(!uncertain_handle.is_status_unknown_fenced());
    assert_eq!(
        uncertain_handle.durable_effect_outbox_record(&rec_a.key()),
        Some(&rec_a)
    );

    // Scenario B: Baseline generation G0 was committed on disk; candidate `rcpt-g1-uncommitted`
    // mutated memory but generation write hit StatusUnknown BEFORE index swap -> fence blocks
    // writes, reconciliation proves `rcpt-g1-uncommitted` is absent from G0, restores clean G0
    // snapshot, and permits fresh adjudication.
    let dir_uncommitted = TempDirGuard::new("g1-uncommitted");
    let mut baseline_world = World::new();
    let baseline_status = baseline_world
        .commit_durable_outbox_generation(&dir_uncommitted.0, b"meta-g0")
        .unwrap();
    let g0_id = match baseline_status {
        AuthoritativeRecoveryCommitStatus::Committed(c) => c.generation_id,
        other => panic!(
            "expected committed baseline, got {:?}",
            other.is_committed_test()
        ),
    };

    let rec_uncommitted = build_record(
        "world-g1",
        "rcpt-g1-uncommitted",
        0,
        "contract_lifecycle_notice.v1",
        b"{\"tx\":\"uncommitted\"}",
    );
    baseline_world
        .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_uncommitted))
        .unwrap();
    baseline_world.fence_on_generation_status_unknown("crash before generation index swap");
    assert!(baseline_world.is_status_unknown_fenced());

    let outcome_b = baseline_world
        .reconcile_durable_outbox_after_status_unknown(
            &dir_uncommitted.0,
            "world-g1",
            "rcpt-g1-uncommitted",
        )
        .unwrap();
    assert_eq!(
        outcome_b,
        DurableOutboxGenerationRecoveryOutcomeV1::ConfirmedNotCommitted {
            baseline_generation_id: Some(g0_id),
        }
    );
    assert!(!baseline_world.is_status_unknown_fenced());
    assert!(
        baseline_world
            .durable_effect_outbox_record(&rec_uncommitted.key())
            .is_none(),
        "uncommitted in-memory mutation must be rolled back to clean G0 baseline"
    );
    // Fresh re-adjudication on recovered clean baseline now succeeds cleanly.
    baseline_world
        .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec_uncommitted))
        .expect("fresh adjudication allowed after ConfirmedNotCommitted recovery");
}

#[test]
fn raw_conflict_frozen_transition_rejects_stripped_external_ack_receipt() {
    let mut world = World::new();
    let rec = build_record(
        "world-ack-freeze",
        "rcpt-ack-freeze-1",
        0,
        "contract_lifecycle_notice.v1",
        b"{\"notice\":\"settled\"}",
    );
    let key = rec.key();
    world
        .submit_durable_effect_outbox_batch(std::slice::from_ref(&rec))
        .unwrap();
    world
        .dispatch_pending_durable_outbox_records(|_| Ok(None))
        .unwrap();
    let ack = DurableEffectExternalAckReceiptV1 {
        ack_id: "ack-01".to_string(),
        acked_at_tick: 5,
        downstream_digest: digest_hex(0x77),
    };
    world
        .record_durable_outbox_external_ack(
            &key,
            &rec.descriptor_hash,
            &rec.intent_hash,
            &rec.canonical_payload_hash,
            ack,
        )
        .unwrap();

    let existing = world.durable_effect_outbox_record(&key).unwrap().clone();
    let mut forged = existing
        .freeze_with_conflict(&digest_hex(0xdd), &digest_hex(0xee), &digest_hex(0xff), 9)
        .unwrap();
    forged.external_ack_receipt = None;
    let forged_event = DurableEffectOutboxJournalEventV1::Transitioned {
        record: Box::new(forged),
    }
    .to_capability_authorization_event()
    .unwrap();
    let err = world
        .prepare_raw_durable_effect_outbox_event(&forged_event, 9)
        .expect_err("forged ConflictFrozen transition stripping external_ack_receipt must fail");
    assert!(
        format!("{err:?}").contains("invalid_outbox_transition"),
        "unexpected error: {err:?}"
    );
}

trait CommitStatusTestExt {
    fn is_committed_test(&self) -> bool;
}
impl CommitStatusTestExt for AuthoritativeRecoveryCommitStatus {
    fn is_committed_test(&self) -> bool {
        matches!(self, Self::Committed(_))
    }
}

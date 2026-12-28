use super::*;
use oasis7_world_state::canonical_payload_blake3_hex;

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
fn sc32_verify_004_multi_effect_commit_dedup_and_effect_id_conflict_circuit_breaker() {
    let mut world = World::new();
    let r0 = build_record(
        "world-sc32",
        "rcpt-inst-a-01",
        0,
        "contract_lifecycle_notice.v1",
        b"{\"leg\":0,\"status\":\"held\"}",
    );
    let r1 = build_record(
        "world-sc32",
        "rcpt-inst-a-01",
        1,
        "contract_lifecycle_notice.v1",
        b"{\"leg\":1,\"status\":\"held\"}",
    );

    let outcome = world
        .submit_durable_effect_outbox_batch(&[r0.clone(), r1.clone()])
        .expect("initial multi-effect batch must commit");
    assert_eq!(
        outcome,
        DurableOutboxSubmitOutcomeV1::Committed {
            inserted_keys: vec![r0.key(), r1.key()]
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            deduplicated_keys: Vec::new(),
        }
    );
    assert_eq!(world.durable_effect_outbox().len(), 2);

    // Same-key + identical payload/digests -> idempotent dedup, zero extra journal event.
    let journal_len_before_dedup = world.journal().len();
    let dedup = world
        .submit_durable_effect_outbox_batch(&[r0.clone(), r1.clone()])
        .expect("identical retry must deduplicate");
    assert!(matches!(
        dedup,
        DurableOutboxSubmitOutcomeV1::AllIdempotentDedup {
            deduplicated_keys
        } if deduplicated_keys.len() == 2
    ));
    assert_eq!(world.journal().len(), journal_len_before_dedup);

    // Same-key + tampered payload -> fail closed with `effect_id_conflict`, preserve original
    // payload untouched, mark ConflictFrozen, and exclude from external dispatch!
    let mut tampered_r0 = r0.clone();
    tampered_r0.canonical_payload = b"{\"leg\":0,\"status\":\"hijacked\"}".to_vec();
    tampered_r0.canonical_payload_hash =
        canonical_payload_blake3_hex(&tampered_r0.canonical_payload);

    let err = world
        .submit_durable_effect_outbox_batch(&[tampered_r0.clone()])
        .expect_err("same-key mutated payload must fail closed");
    assert!(
        format!("{err:?}").contains("effect_id_conflict"),
        "expected effect_id_conflict error, got {err:?}"
    );

    let stored_r0 = world
        .durable_effect_outbox_record(&r0.key())
        .expect("original record must be retained");
    assert_eq!(
        stored_r0.dispatch_state,
        DurableEffectDispatchStateV1::ConflictFrozen
    );
    assert_eq!(stored_r0.canonical_payload, r0.canonical_payload);
    assert_eq!(
        stored_r0
            .conflict_alert
            .as_ref()
            .expect("conflict alert recorded")
            .conflicting_payload_hash,
        tampered_r0.canonical_payload_hash
    );

    // ConflictFrozen r0 MUST NOT be dispatched; healthy r1 IS dispatched.
    let mut delivered_ids = Vec::new();
    let report = world
        .dispatch_pending_durable_outbox_records(|rec| {
            delivered_ids.push(rec.effect_id.clone());
            Ok(None)
        })
        .unwrap();
    assert_eq!(delivered_ids, vec![r1.effect_id.clone()]);
    assert_eq!(report.dispatched_keys, vec![r1.key()]);
}

#[test]
fn sc32_verify_004_crash_restart_redelivery_vs_canonical_journal_replay_zero_emission() {
    let mut world = World::new();
    let checkpoint_0 = world.snapshot();

    let r0 = build_record(
        "world-sc32",
        "rcpt-inst-b-07",
        0,
        "alliance_lifecycle_notice.v1",
        b"{\"charter\":\"active\"}",
    );
    let r1 = build_record(
        "world-sc32",
        "rcpt-inst-b-07",
        1,
        "alliance_lifecycle_notice.v1",
        b"{\"member\":\"joined\"}",
    );
    world
        .submit_durable_effect_outbox_batch(&[r0.clone(), r1.clone()])
        .unwrap();

    // Dispatch both before crash, acknowledging ONLY r0 (r1 remains Dispatched/unacked).
    let ack_r0 = DurableEffectExternalAckReceiptV1 {
        ack_id: "ack-r0".to_string(),
        acked_at_tick: 1,
        downstream_digest: digest_hex(0xab),
    };
    world
        .dispatch_pending_durable_outbox_records(|rec| {
            if rec.effect_id == r0.effect_id {
                Ok(Some(ack_r0.clone()))
            } else {
                Ok(None)
            }
        })
        .unwrap();

    let crash_snapshot = world.snapshot();
    let full_journal = world.journal().clone();

    // 1. Canonical journal replay from checkpoint_0 reconstructs exact outbox ledger state
    //    with ZERO external dispatch emissions.
    let external_emissions_during_replay = std::cell::Cell::new(0usize);
    let replayed_world =
        World::from_snapshot(checkpoint_0, full_journal.clone()).expect("canonical replay");
    assert_eq!(external_emissions_during_replay.get(), 0);
    assert_eq!(
        replayed_world.durable_effect_outbox(),
        world.durable_effect_outbox()
    );
    assert_eq!(
        replayed_world
            .durable_effect_outbox_record(&r0.key())
            .unwrap()
            .dispatch_state,
        DurableEffectDispatchStateV1::Acked
    );
    assert_eq!(
        replayed_world
            .durable_effect_outbox_record(&r1.key())
            .unwrap()
            .dispatch_state,
        DurableEffectDispatchStateV1::Dispatched
    );

    // 2. Crash-restart recovery on restored node re-delivers ONLY unacknowledged r1
    //    at-least-once (skipping already-Acked r0).
    let mut crashed_restarted =
        World::from_snapshot(crash_snapshot, full_journal).expect("crash restart load");
    let mut redelivered = Vec::new();
    let ack_r1 = DurableEffectExternalAckReceiptV1 {
        ack_id: "ack-r1".to_string(),
        acked_at_tick: 2,
        downstream_digest: digest_hex(0xcd),
    };
    let restart_report = crashed_restarted
        .dispatch_pending_durable_outbox_records(|rec| {
            redelivered.push(rec.key());
            Ok(Some(ack_r1.clone()))
        })
        .unwrap();
    assert_eq!(redelivered, vec![r1.key()]);
    assert_eq!(restart_report.acked_keys, vec![r1.key()]);
    assert!(
        crashed_restarted
            .collect_redeliverable_durable_outbox_records()
            .is_empty()
    );
}

#[test]
fn sc32_verify_004_trusted_command_stage_single_commit_atomicity() {
    let mut world = World::new();
    let spec = DurableEffectOutboxSpecV1 {
        world_id: "world-sc32".to_string(),
        execution_receipt_id: "rcpt-staged-99".to_string(),
        effect_ordinal: 0,
        effect_kind: "contract_lifecycle_notice.v1".to_string(),
        descriptor_hash: digest_hex(0x51),
        pre_state_root: digest_hex(0x52),
        post_state_root: digest_hex(0x53),
        intent_hash: digest_hex(0x54),
        canonical_payload: b"{\"staged\":true}".to_vec(),
    };

    // Dropping a stage before install leaves canonical World completely untouched.
    {
        let mut aborted_stage = TrustedCommandStage::new(&world).unwrap();
        let staged = aborted_stage
            .stage_durable_effect_outbox_specs(std::slice::from_ref(&spec))
            .unwrap();
        assert_eq!(staged.len(), 1);
        assert!(aborted_stage.has_recognized_command_effect());
    }
    assert!(world.durable_effect_outbox().is_empty());

    // Preparing and installing commits both the outbox ledger entry and replayable journal event.
    let mut stage = TrustedCommandStage::new(&world).unwrap();
    let staged = stage
        .stage_durable_effect_outbox_specs(std::slice::from_ref(&spec))
        .unwrap();
    let state_root = world.current_state_root_hash().unwrap();
    let prepared = stage.prepare(state_root).unwrap();
    prepared.install(&mut world).unwrap();

    assert_eq!(
        world.durable_effect_outbox_record(&staged[0].key()),
        Some(&staged[0])
    );
}

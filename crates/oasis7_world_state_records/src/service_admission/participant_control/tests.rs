use super::*;
use oasis7_agent_api::game::{DecimalU64, GameIdentityNamespaceV1};

fn binding() -> GameParticipantReceiptV1 {
    GameParticipantReceiptV1 {
        api_rev: 1,
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: "issuer".into(),
            environment_id: "test".into(),
            instance_epoch: DecimalU64(3),
        },
        account_id: "account".into(),
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        agent_id: "imported-agent".into(),
        owner_public_key: "11".repeat(32),
        owner_binding: "imported-player".into(),
        owner_generation: DecimalU64(9),
        client_operation_id: "registration".into(),
        business_digest: "business".into(),
        registered_tick: DecimalU64(4),
        imported: true,
    }
}

fn policy() -> ParticipantEntryPolicyV1 {
    ParticipantEntryPolicyV1 {
        api_rev: 1,
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        identity_namespace: binding().identity_namespace,
        issuer_public_key: "22".repeat(32),
        generation: 2,
        max_grant_ticks: 16,
        max_participants: 32,
        registry_complete: true,
        enabled: true,
    }
}

fn request(id: &str, generation: u64, change: ControlChangeV1) -> ControlRequestV1 {
    ControlRequestV1 {
        operation_id: id.into(),
        expected_generation: generation,
        evidence_digest: [1; 32],
        change,
    }
}

fn grant(approval: ApprovalV1) -> ControlChangeV1 {
    ControlChangeV1::Grant(ProductionGrantV1 {
        approval,
        task_id: "smelt".into(),
        max_batches: 3,
        valid_from: 5,
        valid_until: 12,
    })
}

fn handover(id: &str, generation: u64, device: u8) -> ControlRequestV1 {
    request(
        id,
        generation,
        ControlChangeV1::Handover {
            grant_id: "grant".into(),
            device: [device; 32],
        },
    )
}

fn consume(id: &str, generation: u64, device: u8, batches: u64) -> ControlRequestV1 {
    request(
        id,
        generation,
        ControlChangeV1::Consume {
            grant_id: "grant".into(),
            device: [device; 32],
            task_id: "smelt".into(),
            batches,
        },
    )
}

fn new_row(approval: ApprovalV1) -> ParticipantControlV1 {
    ParticipantControlV1::start(
        &binding(),
        &policy(),
        request("grant", 0, grant(approval)),
        4,
    )
    .unwrap()
}

fn reject(row: &mut ParticipantControlV1, req: ControlRequestV1, tick: u64, reason: &str) {
    let before = row.clone();
    assert_eq!(row.record(req, tick).unwrap_err(), reason);
    assert_eq!(*row, before);
}

#[test]
fn restored_grant_does_not_reset_spending_or_reactivate_previous_device() {
    let mut row = new_row(ApprovalV1::AuthenticatedDevice);
    assert_eq!(row.record(handover("a", 0, 2), 5).unwrap().generation, 1);
    let spend = consume("production", 1, 2, 2);
    let original = row.record(spend.clone(), 6).unwrap();
    assert_eq!(original.cumulative_batches, 2);
    let moved = row.record(handover("b", 1, 3), 7).unwrap();
    assert_eq!((moved.generation, moved.cumulative_batches), (2, 2));
    let bytes = serde_cbor::to_vec(&row).unwrap();
    let mut restored: ParticipantControlV1 = serde_cbor::from_slice(&bytes).unwrap();
    assert_eq!(row, restored);
    assert_eq!(restored.record(spend, 99).unwrap(), original);
    assert_eq!(row, restored);
    reject(
        &mut restored,
        consume("production", 1, 2, 1),
        7,
        "participant control operation conflict",
    );
    reject(
        &mut restored,
        consume("stale", 1, 2, 1),
        8,
        "participant control operation, generation or tick mismatch",
    );
    reject(
        &mut restored,
        consume("old", 2, 2, 1),
        8,
        "participant control device, task or quantity mismatch",
    );
    reject(
        &mut restored,
        consume("over", 2, 3, u64::MAX),
        8,
        "participant control quota exceeded",
    );
    reject(
        &mut restored,
        consume("over", 2, 3, 2),
        8,
        "participant control quota exceeded",
    );
    assert_eq!(
        restored
            .record(consume("last", 2, 3, 1), 8)
            .unwrap()
            .cumulative_batches,
        3
    );
    reject(
        &mut restored,
        handover("c", 2, 4),
        8,
        "invalid participant control device or exhausted grant",
    );
}

#[test]
fn only_one_competing_handover_wins_and_revocation_is_durable() {
    let mut row = new_row(ApprovalV1::AuthenticatedDevice);
    row.record(handover("a", 0, 2), 5).unwrap();
    reject(
        &mut row,
        handover("b", 0, 3),
        5,
        "participant control operation, generation or tick mismatch",
    );
    let revoke = request(
        "revoke",
        1,
        ControlChangeV1::Revoke {
            grant_id: "grant".into(),
        },
    );
    let outcome = row.record(revoke.clone(), 6).unwrap();
    assert_eq!(outcome.generation, 2);
    let mut restored: ParticipantControlV1 =
        serde_json::from_slice(&serde_json::to_vec(&row).unwrap()).unwrap();
    assert_eq!(restored.record(revoke, 7).unwrap(), outcome);
    reject(
        &mut restored,
        handover("c", 2, 3),
        7,
        "participant control grant absent or revoked",
    );
    reject(
        &mut restored,
        consume("old", 2, 2, 1),
        7,
        "participant control device, task or quantity mismatch",
    );
}

#[test]
fn single_approval_binds_device_request_and_original_generation() {
    let mut row = new_row(ApprovalV1::Single {
        device: [2; 32],
        handover_id: "a".into(),
    });
    reject(
        &mut row,
        handover("a", 0, 3),
        5,
        "single handover target or operation mismatch",
    );
    reject(
        &mut row,
        handover("b", 0, 2),
        5,
        "single handover target or operation mismatch",
    );
    let mut concurrent = row.clone();
    row.record(handover("a", 0, 2), 5).unwrap();
    reject(
        &mut row,
        handover("b", 1, 2),
        5,
        "single handover target or operation mismatch",
    );
    concurrent
        .record(
            request("other-grant", 0, grant(ApprovalV1::AuthenticatedDevice)),
            5,
        )
        .unwrap();
    concurrent
        .record(
            request(
                "other",
                0,
                ControlChangeV1::Handover {
                    grant_id: "other-grant".into(),
                    device: [4; 32],
                },
            ),
            5,
        )
        .unwrap();
    reject(
        &mut concurrent,
        handover("a", 1, 2),
        6,
        "single handover target or operation mismatch",
    );
}

#[test]
fn valid_window_scope_and_quantity_are_checked_on_use() {
    let mut row = new_row(ApprovalV1::AuthenticatedDevice);
    reject(
        &mut row,
        handover("early", 0, 2),
        4,
        "participant control grant outside validity",
    );
    row.record(handover("a", 0, 2), 5).unwrap();
    reject(
        &mut row,
        consume("zero", 1, 2, 0),
        5,
        "participant control device, task or quantity mismatch",
    );
    let mut wrong = consume("wrong", 1, 2, 1);
    if let ControlChangeV1::Consume { task_id, .. } = &mut wrong.change {
        *task_id = "other".into();
    }
    reject(
        &mut row,
        wrong,
        5,
        "participant control device, task or quantity mismatch",
    );
    row.record(consume("ok", 1, 2, 1), 12).unwrap();
    reject(
        &mut row,
        consume("late", 1, 2, 1),
        13,
        "participant control grant outside validity",
    );
    reject(
        &mut row,
        handover("late", 1, 3),
        13,
        "participant control grant outside validity",
    );
}

#[test]
fn restored_history_rejects_counter_tampering_duplicate_ids_and_rollback() {
    let mut row = new_row(ApprovalV1::AuthenticatedDevice);
    row.record(handover("a", 0, 2), 5).unwrap();
    row.record(consume("produce", 1, 2, 2), 6).unwrap();
    let value = serde_json::to_value(&row).unwrap();
    for (index, field, n) in [
        (2, "cumulative_batches", 0),
        (1, "generation", 4),
        (2, "committed_tick", 3),
    ] {
        let mut corrupt = value.clone();
        corrupt["records"][index]["outcome"][field] = n.into();
        assert!(
            serde_json::from_value::<ParticipantControlV1>(corrupt)
                .unwrap_err()
                .to_string()
                .contains("participant control")
        );
    }
    let mut copy = value;
    copy["records"][2]["request"]["operation_id"] = "a".into();
    assert!(
        serde_json::from_value::<ParticipantControlV1>(copy)
            .unwrap_err()
            .to_string()
            .contains("operation, generation or tick mismatch")
    );
}

#[test]
fn exact_migrated_binding_and_issuer_are_pinned_across_restore() {
    let row = new_row(ApprovalV1::AuthenticatedDevice);
    row.validate_binding(&binding(), &policy(), 20).unwrap();
    let invalid = |b: &GameParticipantReceiptV1, p: &ParticipantEntryPolicyV1, tick| {
        assert_eq!(
            row.validate_binding(b, p, tick).unwrap_err(),
            "participant control binding or history mismatch"
        );
    };
    let mut changed = binding();
    changed.owner_generation.0 = 10;
    invalid(&changed, &policy(), 4);
    let mut changed = binding();
    changed.agent_id = "replacement".into();
    invalid(&changed, &policy(), 4);
    let mut changed = policy();
    changed.identity_namespace.instance_epoch.0 = 4;
    invalid(&binding(), &changed, 4);
    let mut changed = policy();
    changed.issuer_public_key = "33".repeat(32);
    invalid(&binding(), &changed, 4);
    invalid(&binding(), &policy(), 3);
}

#[test]
fn grant_preflight_and_consume_agree_after_device_change_and_restore() {
    let mut row = new_row(ApprovalV1::AuthenticatedDevice);
    row.record(handover("a", 0, 2), 5).unwrap();
    row.record(consume("first", 1, 2, 2), 6).unwrap();
    row.record(handover("b", 1, 3), 7).unwrap();
    let bytes = serde_cbor::to_vec(&row).unwrap();
    let row: ParticipantControlV1 = serde_cbor::from_slice(&bytes).unwrap();
    for (generation, device, batches, tick, expected) in [
        (2, 3, 1, 7, Some(3)),
        (1, 3, 1, 7, None),
        (2, 2, 1, 7, None),
        (2, 3, 0, 7, None),
        (2, 3, 2, 7, None),
        (2, 3, u64::MAX, 7, None),
        (2, 3, 1, 6, None),
        (2, 3, 1, 12, Some(3)),
        (2, 3, 1, 13, None),
    ] {
        let projected = row.projected_production_spend(
            generation,
            [device; 32],
            "grant",
            "smelt",
            batches,
            tick,
        );
        let actual = row
            .clone()
            .record(consume("next", generation, device, batches), tick);
        assert_eq!(projected.ok(), expected);
        assert_eq!(actual.ok().map(|r| r.cumulative_batches), expected);
    }
    assert_eq!(serde_cbor::to_vec(&row).unwrap(), bytes);
}

#[test]
fn current_device_read_follows_the_committed_generation_and_remaining_budget() {
    let mut row = new_row(ApprovalV1::AuthenticatedDevice);
    assert!(row.current_production(5).is_none());
    row.record(handover("first", 0, 2), 5).unwrap();
    assert_eq!(row.current_production(5).unwrap().device, [2; 32]);
    row.record(consume("batch", 1, 2, 2), 6).unwrap();
    row.record(handover("second", 1, 3), 7).unwrap();
    let bytes = serde_cbor::to_vec(&row).unwrap();
    let restored: ParticipantControlV1 = serde_cbor::from_slice(&bytes).unwrap();
    assert_eq!(restored.generation(), 2);
    assert_eq!(restored.handover_offer(12).unwrap().remaining_batches, 1);
    assert!(restored.handover_offer(13).is_none());
    assert!(restored.current_production(6).is_none());
    assert_eq!(
        restored.current_production(12),
        Some(CurrentProduction {
            device: [3; 32],
            grant_id: "grant",
            task_id: "smelt",
            remaining_batches: 1,
            valid_until: 12,
        })
    );
    assert!(restored.current_production(13).is_none());
    assert_eq!(serde_cbor::to_vec(&restored).unwrap(), bytes);
    row.record(consume("last", 2, 3, 1), 8).unwrap();
    assert!(row.current_production(8).is_none());
    let mut revoked = restored;
    revoked
        .record(
            request(
                "stop",
                2,
                ControlChangeV1::Revoke {
                    grant_id: "grant".into(),
                },
            ),
            8,
        )
        .unwrap();
    assert_eq!(revoked.generation(), 3);
    assert!(revoked.current_production(8).is_none());
    assert!(revoked.handover_offer(8).is_none());
}

#[test]
fn single_offer_does_not_survive_a_takeover_or_reveal_an_older_preapproval() {
    let mut row = new_row(ApprovalV1::AuthenticatedDevice);
    let one = grant(ApprovalV1::Single {
        device: [9; 32],
        handover_id: "transfer1".into(),
    });
    row.record(request("new", 0, one), 5).unwrap();
    assert_eq!(row.handover_offer(5).unwrap().grant_id, "new");
    row.record(
        request(
            "transfer1",
            0,
            ControlChangeV1::Handover {
                grant_id: "new".into(),
                device: [9; 32],
            },
        ),
        6,
    )
    .unwrap();
    assert!(row.handover_offer(6).is_none());
    assert_eq!(row.current_production(6).unwrap().grant_id, "new");
}

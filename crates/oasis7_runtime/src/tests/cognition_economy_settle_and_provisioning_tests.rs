use super::*;

#[test]
fn settle_requires_positive_bounded_usage_without_mutation() {
    let mut economy = CognitionEconomyStateV1::new();
    economy
        .set_resource_balance("account-agent-a", "cognition_units", 8)
        .expect("seed balance");
    let lease = economy
        .reserve(request("usage-key", 4), 1)
        .expect("reserve");

    let before_zero = economy.clone();
    let zero = economy
        .settle(&lease.lease_id, 0, 2)
        .expect_err("zero usage must be rejected");
    assert_eq!(zero.code(), "cognition_settlement_usage_zero");
    assert_eq!(economy, before_zero);

    let before_overuse = economy.clone();
    let overuse = economy
        .settle(&lease.lease_id, 5, 2)
        .expect_err("overuse must be rejected");
    assert_eq!(
        overuse.code(),
        "cognition_settlement_usage_exceeds_reservation"
    );
    assert_eq!(economy, before_overuse);
}

#[test]
fn settlement_at_lease_deadline_is_valid() {
    let mut economy = CognitionEconomyStateV1::new();
    economy
        .set_resource_balance("account-agent-a", "cognition_units", 8)
        .expect("seed balance");
    let lease = economy
        .reserve(
            CognitionLeaseRequestV1::new(
                "deadline-boundary-key",
                "account-agent-a",
                "agent-a",
                "session-a",
                "turn-a",
                "request-a",
                "request-digest-a",
                quote("deadline-boundary-quote", "cognition_units", 4).with_valid_until_tick(3),
            ),
            1,
        )
        .expect("reserve before deadline");

    let settled = economy
        .settle(&lease.lease_id, 3, 3)
        .expect("settlement at the inclusive deadline is valid");
    assert_eq!(settled.status, CognitionLeaseStatusV1::Settled);
    assert_eq!(settled.operation, "settle");
    assert_eq!(settled.consumed_amount, 3);
    assert_eq!(settled.refunded_amount, 1);
    assert_eq!(
        economy.available_balance("account-agent-a", "cognition_units"),
        5
    );
    assert_eq!(
        economy.reserved_balance("account-agent-a", "cognition_units"),
        0
    );
    assert_eq!(
        economy.journal.last().expect("settle event").event_kind,
        "settle"
    );
    economy
        .validate()
        .expect("deadline settlement preserves invariants");
}

#[test]
fn late_settlement_atomically_expires_reserved_lease() {
    let mut economy = CognitionEconomyStateV1::new();
    economy
        .set_resource_balance("account-agent-a", "cognition_units", 8)
        .expect("seed balance");
    let lease = economy
        .reserve(
            CognitionLeaseRequestV1::new(
                "deadline-late-key",
                "account-agent-a",
                "agent-a",
                "session-a",
                "turn-a",
                "request-a",
                "request-digest-a",
                quote("deadline-late-quote", "cognition_units", 4).with_valid_until_tick(3),
            ),
            1,
        )
        .expect("reserve before deadline");

    let expired = economy
        .settle(&lease.lease_id, 3, 4)
        .expect("late settlement closes the lease through expiry");
    assert_eq!(expired.status, CognitionLeaseStatusV1::Expired);
    assert_eq!(expired.operation, "expire");
    assert_eq!(expired.consumed_amount, 0);
    assert_eq!(expired.released_amount, 4);
    assert_eq!(expired.refunded_amount, 0);
    assert_eq!(expired.reason.as_deref(), Some("quote_expired"));
    assert_eq!(
        economy.available_balance("account-agent-a", "cognition_units"),
        8
    );
    assert_eq!(
        economy.reserved_balance("account-agent-a", "cognition_units"),
        0
    );
    assert_eq!(
        economy.leases[&lease.lease_id].status,
        CognitionLeaseStatusV1::Expired
    );
    assert_eq!(
        economy.receipts.len(),
        2,
        "reserve and expiry receipts are linked"
    );
    assert_eq!(
        economy.journal.len(),
        2,
        "expiry appends one terminal event"
    );
    assert_eq!(
        economy.journal.last().expect("expiry event").event_kind,
        "expire"
    );
    economy
        .validate()
        .expect("atomic expiry preserves invariants");
    let encoded = economy.snapshot_json().expect("encode expired economy");
    let restored = CognitionEconomyStateV1::from_snapshot_json(encoded)
        .expect("decode atomically expired economy");
    assert_eq!(
        restored, economy,
        "expiry receipt and journal replay deterministically"
    );

    let after_expiry = economy.clone();
    let retry = economy
        .settle(&lease.lease_id, 3, 5)
        .expect_err("an expired lease rejects late settlement retries");
    assert_eq!(retry.code(), "cognition_lease_already_closed");
    assert_eq!(
        economy, after_expiry,
        "late retries do not append a second transition"
    );
}

#[test]
fn release_and_expire_have_distinct_terminal_receipts() {
    let mut economy = CognitionEconomyStateV1::new();
    economy
        .set_resource_balance("account-agent-a", "cognition_units", 12)
        .expect("seed balance");
    let release_lease = economy
        .reserve(
            CognitionLeaseRequestV1::new(
                "release-distinct-key",
                "account-agent-a",
                "agent-a",
                "session-a",
                "turn-a",
                "request-a",
                "request-digest-a",
                quote("release-distinct-quote", "cognition_units", 4).with_valid_until_tick(10),
            ),
            1,
        )
        .expect("reserve release lease");
    let release = economy
        .release(&release_lease.lease_id, 2)
        .expect("release reserved lease");
    assert_eq!(release.operation, "release");
    assert_eq!(release.released_amount, 4);
    assert_eq!(release.refunded_amount, 0);
    assert_eq!(release.net_amount, 0);

    let expire_lease = economy
        .reserve(
            CognitionLeaseRequestV1::new(
                "expire-distinct-key",
                "account-agent-a",
                "agent-a",
                "session-a",
                "turn-b",
                "request-b",
                "request-digest-b",
                quote("expire-distinct-quote", "cognition_units", 3).with_valid_until_tick(4),
            ),
            1,
        )
        .expect("reserve expiring lease");
    let expired = economy
        .expire(&expire_lease.lease_id, 5)
        .expect("expire expired lease");
    assert_eq!(expired.operation, "expire");
    assert_eq!(expired.status, CognitionLeaseStatusV1::Expired);
    assert_eq!(expired.released_amount, 3);
    assert_eq!(expired.refunded_amount, 0);
    assert_eq!(
        economy
            .settle(&expire_lease.lease_id, 1, 6)
            .expect_err("expired lease cannot be settled")
            .code(),
        "cognition_lease_already_closed"
    );
}

#[test]
fn reserve_journal_requires_current_linkage_but_accepts_truly_legacy_prefix() {
    let mut economy = CognitionEconomyStateV1::new();
    economy
        .set_resource_balance("account-agent-a", "cognition_units", 8)
        .expect("seed balance");
    let lease = economy
        .reserve(request("reserve-linkage-key", 4), 1)
        .expect("reserve");
    let reserve_receipt_id = lease.receipt_id.clone().expect("reserve receipt");
    let reserve_operation_key = operation_key_for_test(&lease.lease_id, "reserve");

    let mut empty_linkage = economy.clone();
    empty_linkage.journal[0].receipt_id.clear();
    refresh_event_digest_for_test(&mut empty_linkage.journal[0]);
    refresh_head_digest_for_test(&mut empty_linkage);
    let error = empty_linkage
        .validate()
        .expect_err("current reserve records require journal receipt linkage");
    assert_eq!(
        error.code(),
        "cognition_economy_journal_reserve_receipt_missing"
    );

    let mut missing_receipt = economy.clone();
    missing_receipt.receipts.remove(&reserve_receipt_id);
    assert_cognition_economy_settle_err(
        &missing_receipt.validate(),
        "reserve event cannot outlive its receipt",
    );

    let mut legacy = economy;
    legacy.receipts.remove(&reserve_receipt_id);
    legacy.operations.remove(&reserve_operation_key);
    legacy
        .leases
        .get_mut(&lease.lease_id)
        .expect("legacy lease")
        .receipt_id = None;
    legacy.journal[0].receipt_id.clear();
    refresh_event_digest_for_test(&mut legacy.journal[0]);
    refresh_head_digest_for_test(&mut legacy);
    assert!(
        legacy.validate().is_ok(),
        "legacy reserve prefix remains readable without new linkage"
    );
}

#[test]
fn settled_refund_requires_parent_receipt_reason_and_bounded_amount() {
    let mut economy = CognitionEconomyStateV1::new();
    economy
        .set_resource_balance("account-agent-a", "cognition_units", 10)
        .expect("seed balance");
    let lease = economy
        .reserve(request("compensate-key", 8), 1)
        .expect("reserve");
    let settled = economy.settle(&lease.lease_id, 5, 2).expect("settle");
    let before_invalid = economy.clone();
    let invalid = economy
        .refund_settled(
            &lease.lease_id,
            6,
            &settled.receipt_id,
            "provider_timeout",
            3,
        )
        .expect_err("refund cannot exceed parent consumed amount");
    assert_eq!(invalid.code(), "cognition_refund_amount_invalid");
    assert_eq!(economy, before_invalid);

    let refund = economy
        .refund_settled(
            &lease.lease_id,
            5,
            &settled.receipt_id,
            "provider_timeout",
            3,
        )
        .expect("Runtime-authorized compensation");
    assert_eq!(refund.operation, "refund");
    assert_eq!(
        refund.parent_receipt_id.as_deref(),
        Some(settled.receipt_id.as_str())
    );
    assert_eq!(refund.reason.as_deref(), Some("provider_timeout"));
    assert_eq!(refund.consumed_amount, 5);
    assert_eq!(refund.refunded_amount, 5);
    assert_eq!(refund.net_amount, 0);
    assert_eq!(
        economy
            .refund_settled(
                &lease.lease_id,
                5,
                &settled.receipt_id,
                "provider_timeout",
                99,
            )
            .expect("compensation replay"),
        refund
    );
}

#[test]
fn every_durable_crash_prefix_round_trips_without_scheduler_state() {
    let mut economy = CognitionEconomyStateV1::new();
    economy
        .set_resource_balance("account-agent-a", "cognition_units", 12)
        .expect("seed balance");
    let prefixes = [
        economy.clone(),
        {
            let mut prefix = economy.clone();
            prefix
                .reserve(request("prefix-key", 4), 7)
                .expect("reserve prefix");
            prefix
        },
        {
            let mut prefix = economy.clone();
            let lease = prefix
                .reserve(request("prefix-key", 4), 7)
                .expect("reserve prefix");
            prefix.settle(&lease.lease_id, 3, 8).expect("settle prefix");
            prefix
        },
    ];
    for prefix in prefixes {
        let encoded = prefix.snapshot_json().expect("encode crash prefix");
        let restored = CognitionEconomyStateV1::from_snapshot_json(encoded.clone())
            .expect("decode crash prefix");
        assert_eq!(restored, prefix);
        assert_eq!(restored.snapshot_json().expect("re-encode"), encoded);
        assert!(restored.validate().is_ok());
    }
}

#[test]
fn world_save_load_retains_typed_economy_projection_atomically() {
    let mut world = World::new();
    world
        .set_cognition_resource_balance("account-agent-a", "cognition_units", 9)
        .expect("seed world cognition balance");
    let scheduler_before = world.cognition().get("scheduler_state").cloned();
    let lease = world
        .reserve_cognition_lease(request("world-key", 6))
        .expect("world reserve");
    assert_eq!(
        world.cognition().get("scheduler_state").cloned(),
        scheduler_before
    );

    let dir = temp_dir("persist");
    world.save_to_dir(&dir).expect("save reserved world");
    let restored = World::load_from_dir(&dir).expect("load reserved world");
    assert_eq!(
        restored.cognition_economy().expect("typed economy"),
        world.cognition_economy().expect("typed economy")
    );
    assert_eq!(
        restored
            .cognition_economy()
            .expect("typed economy")
            .reserved_balance("account-agent-a", "cognition_units"),
        6
    );

    let mut restored = restored;
    restored
        .settle_cognition_lease(&lease.lease_id, 4)
        .expect("settle restored lease");
    let round_trip = temp_dir("round-trip");
    restored
        .save_to_dir(&round_trip)
        .expect("save settled world");
    let loaded = World::load_from_dir(&round_trip).expect("load settled world");
    let economy = loaded.cognition_economy().expect("typed settled economy");
    assert_eq!(
        economy.available_balance("account-agent-a", "cognition_units"),
        5
    );
    assert_eq!(
        economy.reserved_balance("account-agent-a", "cognition_units"),
        0
    );
    assert_eq!(economy.receipts.len(), 2);
    assert_eq!(
        economy.leases[&lease.lease_id].status,
        CognitionLeaseStatusV1::Settled
    );
    assert_eq!(economy.journal.len(), 2);
    assert_eq!(
        serde_json::to_value(economy).expect("json economy")["schema_version"],
        Value::String(COGNITION_ECONOMY_SCHEMA_VERSION.to_string())
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&round_trip);
}

#[test]
fn provisioning_is_owner_bound_once_and_exactly_idempotent() {
    let mut world = bound_world_with_identity("agent-a", "owner-a");
    let first = world
        .provision_cognition_for_agent("agent-a", "provision-a", "authority-a", 7)
        .expect("provision allowance");
    assert_eq!(first.request.account_id, "owner-a");
    assert_eq!(first.request.owner_binding, "owner-a");
    assert_eq!(
        first.request.resource_version,
        COGNITION_RESOURCE_VERSION_V1
    );
    assert_eq!(
        first.request.policy_revision,
        COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION
    );
    assert!(!first.request.authority_digest.is_empty());
    assert!(!first.request.provisioning_digest.is_empty());

    let before = world.cognition_economy().expect("read provisioned economy");
    assert_eq!(before.available_balance("owner-a", "cognition_units"), 7);
    assert_eq!(before.provisions.len(), 1);
    assert_eq!(before.provision_receipts.len(), 1);
    assert_eq!(before.provision_journal.len(), 1);
    assert_eq!(before.provision_head_seq, 1);

    let replay = world
        .provision_cognition_for_agent("agent-a", "provision-a", "authority-a", 7)
        .expect("exact provision replay");
    assert_eq!(replay, first);
    assert_eq!(
        world.cognition_economy().expect("read replayed economy"),
        before,
        "exact replay must not refill or append journal evidence"
    );
}

#[test]
fn provisioning_rejects_changed_allowance_authority_or_owner() {
    let mut world = bound_world_with_identity("agent-a", "owner-a");
    world
        .provision_cognition_for_agent("agent-a", "provision-a", "authority-a", 7)
        .expect("provision allowance");

    let changed_amount = world
        .provision_cognition_for_agent("agent-a", "provision-a", "authority-a", 8)
        .expect_err("changed amount must conflict");
    assert!(format!("{changed_amount:?}").contains("cognition_provisioning_idempotency_conflict"));

    let changed_authority = world
        .provision_cognition_for_agent("agent-a", "provision-a", "authority-b", 7)
        .expect_err("changed authority must conflict");
    assert!(
        format!("{changed_authority:?}").contains("cognition_provisioning_idempotency_conflict")
    );

    world
        .install_capability_agent_identity("agent-a", "owner-b", 2)
        .expect("rotate owner identity");
    let changed_owner = world
        .provision_cognition_for_agent("agent-a", "provision-a", "authority-a", 7)
        .expect_err("changed owner must conflict");
    assert!(format!("{changed_owner:?}").contains("cognition_provisioning_idempotency_conflict"));
}

#[test]
fn provisioning_persists_across_restart_without_legacy_implicit_seed() {
    let mut world = bound_world_with_identity("agent-a", "owner-a");
    world
        .provision_cognition_for_agent("agent-a", "provision-a", "authority-a", 7)
        .expect("provision allowance");
    let dir = temp_dir("provision-restart");
    world.save_to_dir(&dir).expect("save provisioned world");

    let restored = World::load_from_dir(&dir).expect("restore provisioned world");
    assert_eq!(
        restored.cognition_economy().expect("restored economy"),
        world.cognition_economy().expect("original economy")
    );
    let mut restored_economy = restored.cognition_economy().expect("restored economy");
    let before_replay = restored_economy.clone();
    let replay = restored_economy
        .provision(
            before_replay
                .provisions
                .get("provision-a")
                .expect("restored provision")
                .request
                .clone(),
            0,
        )
        .expect("replay restored provision");
    assert_eq!(
        replay.request.provisioning_digest,
        before_replay
            .provisions
            .get("provision-a")
            .expect("restored provision")
            .request
            .provisioning_digest
    );
    assert_eq!(restored_economy, before_replay);

    let legacy_dir = temp_dir("provision-legacy");
    World::new()
        .save_to_dir(&legacy_dir)
        .expect("save legacy world");
    let snapshot_path = legacy_dir.join("snapshot.json");
    let snapshot_bytes = fs::read(&snapshot_path).expect("read legacy snapshot");
    let mut snapshot: Value = serde_json::from_slice(&snapshot_bytes).expect("decode snapshot");
    snapshot
        .as_object_mut()
        .expect("snapshot object")
        .remove("cognition");
    fs::write(
        &snapshot_path,
        serde_json::to_vec_pretty(&snapshot).expect("encode legacy snapshot"),
    )
    .expect("write legacy snapshot");
    let _ = fs::remove_dir_all(legacy_dir.join(".distfs-state"));
    let _ = fs::remove_file(legacy_dir.join("snapshot.manifest.json"));
    let _ = fs::remove_file(legacy_dir.join("journal.segments.json"));
    let legacy = World::load_from_dir(&legacy_dir).expect("restore legacy world");
    let legacy_economy = legacy.cognition_economy().expect("legacy economy default");
    assert!(legacy_economy.provisions.is_empty());
    assert!(legacy_economy.provision_receipts.is_empty());
    assert!(legacy_economy.provision_journal.is_empty());

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&legacy_dir);
}

fn assert_cognition_economy_settle_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

//! Real Wasmtime verification suite for `SC-32` Peacetime Co-op Institution #1
//! (**Storm Insurance Pool**, `inst.storm_insurance_pool.v1`; `< 300` LOC so it
//! executes in `pr-fast` CI under `#[cfg(test)]`).

#![cfg(feature = "wasmtime")]

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::{
    EscrowHoldKeyV1, REASON_PILOT_ADMISSION_FROZEN, REASON_PILOT_EXCLUSIVITY_VIOLATION,
    REASON_PILOT_NOT_ACTIVATED, Sc32PilotKindV1, Snapshot,
};
use serde_json::json;

use super::institution_storm_insurance_v1_test_support::{
    STORM_INST_A, STORM_INST_B, STORM_SITE_ALPHA, StormPoolHarness,
    assert_restricted_fund_and_unbalanced_escrow_guards, assert_storm_err_has,
    assert_storm_pool_free_gate_and_receipt_guards, assert_storm_pool_provenance_and_caps,
    assert_storm_receipt_negative_guards, claim_loss_json, close_pool_json, contribute_json,
    decode_outbox_json, open_pool_json, setup_three_storm_pools_before_settlement,
    storm_wasm_sandbox,
};
use super::{InstitutionCommandOutcomeV1, World};
use crate::domains::institutions::storm_receipt_verifier::REASON_STORM_RECEIPT_ALREADY_CONSUMED;

#[test]
fn storm_pool_provenance_restricted_fund_exclusion_receipt_guards_and_global_single_claim() {
    let mut h = StormPoolHarness::bootstrap();
    let mut sb = storm_wasm_sandbox();
    assert_storm_pool_provenance_and_caps(&h.manifest);

    let open_a = open_pool_json(
        STORM_INST_A,
        "pool-a",
        Some(STORM_SITE_ALPHA),
        "Electricity",
        20,
    );
    let pre_call = h.prepare_call(
        ("alice", STORM_INST_A),
        ("open_pool", "s-pre"),
        open_a.clone(),
    );
    let (ev0, r0) = (h.world.journal().events.len(), h.full_root());
    assert_storm_err_has(
        h.world
            .execute_trusted_institution_command(pre_call, &mut sb),
        REASON_PILOT_NOT_ACTIVATED,
    );
    assert_eq!((h.world.journal().events.len(), h.full_root()), (ev0, r0));

    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let mut second = h.pilot_cert(Sc32PilotKindV1::Alliance);
    second.activation_epoch = 2;
    assert_storm_err_has(
        h.world.activate_governed_sc32_pilot(second),
        REASON_PILOT_EXCLUSIVITY_VIOLATION,
    );

    assert_storm_pool_free_gate_and_receipt_guards(&mut h, &mut sb, &open_a);

    let mut open_untrusted = open_a;
    open_untrusted["untrusted_claimed_caller"] = json!("dave");
    let (_, open_outbox) = h.exec_committed(
        &mut sb,
        ("alice", STORM_INST_A),
        ("open_pool", "s-open-a"),
        open_untrusted,
    );
    assert_eq!(
        decode_outbox_json(&open_outbox[0])["founder"].as_str(),
        Some("alice")
    );

    assert_restricted_fund_and_unbalanced_escrow_guards(&mut h, &mut sb, "pool-a");

    let gov_contrib = StormPoolHarness::to_governed(
        h.prepare_call(
            ("alice", STORM_INST_A),
            ("contribute_reserve", "s-alice-c1"),
            contribute_json(STORM_INST_A, "pool-a", 100),
        ),
        100,
    );
    assert!(matches!(
        h.world
            .execute_governed_institution_command(gov_contrib, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Committed { .. }
    ));
    let _ = h.exec_committed(
        &mut sb,
        ("bob", STORM_INST_A),
        ("contribute_reserve", "s-bob-c1"),
        contribute_json(STORM_INST_A, "pool-a", 100),
    );

    while h.world.state().time < 10 {
        h.world.step().unwrap();
    }
    assert_storm_receipt_negative_guards(&mut h, &mut sb, "pool-a");

    // Valid storm receipt claim succeeds on STORM_INST_A.
    let (_, claim_outbox) = h.exec_committed(
        &mut sb,
        ("alice", STORM_INST_A),
        ("claim_verified_storm_loss", "s-claim-a1"),
        claim_loss_json(
            STORM_INST_A,
            "pool-a",
            "req-alice-1",
            "site-beacon-fulfilled:req-alice-1",
            200,
        ),
    );
    assert_eq!(
        decode_outbox_json(&claim_outbox[0])["schema"].as_str(),
        Some("storm_claim_verified.v1")
    );

    // Global cross-instance anti-double-claim: STORM_INST_B cannot re-claim req-alice-1.
    let _ = h.exec_committed(
        &mut sb,
        ("alice", STORM_INST_B),
        ("open_pool", "s-open-b"),
        open_pool_json(
            STORM_INST_B,
            "pool-b",
            Some(STORM_SITE_ALPHA),
            "Electricity",
            20,
        ),
    );
    let _ = h.exec_committed(
        &mut sb,
        ("alice", STORM_INST_B),
        ("contribute_reserve", "s-contrib-b"),
        contribute_json(STORM_INST_B, "pool-b", 100),
    );
    let double_claim = h.prepare_call(
        ("alice", STORM_INST_B),
        ("claim_verified_storm_loss", "s-double-claim-b"),
        claim_loss_json(
            STORM_INST_B,
            "pool-b",
            "req-alice-1",
            "site-beacon-fulfilled:req-alice-1",
            100,
        ),
    );
    let r_dc = h.full_root();
    assert_storm_err_has(
        h.world
            .execute_trusted_institution_command(double_claim, &mut sb),
        REASON_STORM_RECEIPT_ALREADY_CONSUMED,
    );
    assert_eq!(h.full_root(), r_dc);
}

#[test]
fn storm_pool_oversubscribed_undersubscribed_zero_claim_freeze_drain_and_replay_parity() {
    let mut h = StormPoolHarness::bootstrap();
    let mut sb = storm_wasm_sandbox();
    let pre_act_snap = h.world.snapshot();
    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );

    setup_three_storm_pools_before_settlement(&mut h, &mut sb);
    let mid_snap = h.world.snapshot();

    // Closing before claim_deadline_tick (20) without emergency_drain is rejected.
    assert_storm_err_has(
        h.exec_trusted(
            &mut sb,
            ("alice", STORM_INST_A),
            ("close_and_refund", "ov-early-close"),
            close_pool_json(STORM_INST_A, "pool-over", false),
        ),
        "sandbox:",
    );

    while h.world.state().time < 20 {
        h.world.step().unwrap();
    }

    // 1. Over-subscribed prime pool (reserve=101, claims=300 -> payouts {alice:34, bob:34, carol:33}).
    let (_, ov_outbox) = h.exec_committed(
        &mut sb,
        ("alice", STORM_INST_A),
        ("close_and_refund", "ov-close"),
        close_pool_json(STORM_INST_A, "pool-over", false),
    );
    let ov_notice = decode_outbox_json(&ov_outbox[0]);
    assert_eq!(ov_notice["oversubscribed"].as_bool(), Some(true));
    assert_eq!(
        ov_notice["claim_payouts"],
        json!({ "alice": 34, "bob": 34, "carol": 33 })
    );
    assert_eq!(ov_notice["reserve_refunds"], json!({}));
    let ov_key = EscrowHoldKeyV1::new(STORM_INST_A, "storm_pool:pool-over").unwrap();
    assert!(h.world.escrow_hold_record(&ov_key).unwrap().is_drained());

    // 2. Under-subscribed pool (reserve=300, claim=199, unused=101 -> refunds {alice:34, bob:34, carol:33}).
    let (_, un_outbox) = h.exec_committed(
        &mut sb,
        ("bob", STORM_INST_A),
        ("close_and_refund", "un-close"),
        close_pool_json(STORM_INST_A, "pool-under", false),
    );
    let un_notice = decode_outbox_json(&un_outbox[0]);
    assert_eq!(un_notice["oversubscribed"].as_bool(), Some(false));
    assert_eq!(un_notice["claim_payouts"], json!({ "alice": 199 }));
    assert_eq!(
        un_notice["reserve_refunds"],
        json!({ "alice": 34, "bob": 34, "carol": 33 })
    );
    let un_key = EscrowHoldKeyV1::new(STORM_INST_A, "storm_pool:pool-under").unwrap();
    assert!(h.world.escrow_hold_record(&un_key).unwrap().is_drained());

    // 3. Admission-frozen zero-claim pool: new Hold blocked, emergency_drain refunds 100% + idempotent.
    h.world
        .update_governed_sc32_pilot_freeze(true, Some("storm-pool-audit".into()))
        .unwrap();
    assert_storm_err_has(
        h.exec_trusted(
            &mut sb,
            ("carol", STORM_INST_B),
            ("contribute_reserve", "fr-blocked"),
            contribute_json(STORM_INST_B, "pool-frozen", 50),
        ),
        REASON_PILOT_ADMISSION_FROZEN,
    );
    let drain_call = h.prepare_call(
        ("alice", STORM_INST_B),
        ("close_and_refund", "fr-drain"),
        close_pool_json(STORM_INST_B, "pool-frozen", true),
    );
    let (_, fr_outbox) = match h
        .world
        .execute_trusted_institution_command(drain_call.clone(), &mut sb)
        .unwrap()
    {
        InstitutionCommandOutcomeV1::Committed {
            receipt,
            outbox_records,
        } => (receipt, outbox_records),
        other => panic!("expected Committed, got {other:?}"),
    };
    let fr_notice = decode_outbox_json(&fr_outbox[0]);
    assert_eq!(fr_notice["claim_payouts"], json!({}));
    assert_eq!(
        fr_notice["reserve_refunds"],
        json!({ "alice": 250, "bob": 150 })
    );
    assert!(matches!(
        h.world
            .execute_trusted_institution_command(drain_call, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Idempotent { .. }
    ));
    let fr_key = EscrowHoldKeyV1::new(STORM_INST_B, "storm_pool:pool-frozen").unwrap();
    assert!(h.world.escrow_hold_record(&fr_key).unwrap().is_drained());

    assert_eq!(
        (
            h.bal("alice", ResourceKind::Electricity),
            h.bal("bob", ResourceKind::Electricity),
            h.bal("carol", ResourceKind::Electricity),
            h.bal("alice", ResourceKind::Data),
            h.bal("bob", ResourceKind::Data),
        ),
        (10_133, 9_934, 9_933, 10_000, 10_000)
    );
    assert_eq!(
        (
            h.total_resource(ResourceKind::Electricity),
            h.total_resource(ResourceKind::Data),
        ),
        (init_elec, init_data)
    );

    let live_root = h.full_root();
    let final_snap = Snapshot::from_json(&h.world.snapshot().to_json().unwrap()).unwrap();
    for restored in [
        World::from_snapshot(pre_act_snap, h.world.journal().clone()).unwrap(),
        World::from_snapshot(mid_snap, h.world.journal().clone()).unwrap(),
        World::from_snapshot(final_snap, h.world.journal().clone()).unwrap(),
    ] {
        assert_eq!(
            restored.institution_full_state_root_hex().unwrap(),
            live_root
        );
    }
}

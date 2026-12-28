//! Real Wasmtime verification suite for `SC-32` Peacetime Co-op Institution #2
//! (**Corridor Dividend Charter**, `inst.corridor_dividend_charter.v1`; `< 300` LOC so it
//! executes in `pr-fast` CI under `#[cfg(test)]`).

#![cfg(feature = "wasmtime")]

use std::collections::BTreeSet;

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::{
    EscrowHoldKeyV1, REASON_ESCROW_CONSERVATION_VIOLATION, REASON_PILOT_ADMISSION_FROZEN,
    REASON_PILOT_EXCLUSIVITY_VIOLATION, REASON_PILOT_NOT_ACTIVATED, Sc32PilotKindV1, Snapshot,
};
use serde_json::json;

use super::institution_corridor_dividend_v1_test_support::{
    CHARTER_INST_A, CHARTER_INST_B, CorridorCharterHarness, assert_charter_err_has,
    assert_corridor_charter_free_gate_and_fault_guards,
    assert_corridor_charter_provenance_and_free_passage, charter_wasm_sandbox, decode_outbox_json,
    distribute_json, fee_json, pledge_json, register_charter_json, retire_json,
    run_cross_h_act_legacy_drain_and_corridor_charter_coexistence,
    setup_dual_instance_charters_with_pending_fees,
};
use super::{InstitutionCommandOutcomeV1, World};

#[test]
fn corridor_charter_provenance_free_passage_abi_and_prime_pool_zero_dust_conservation() {
    let mut h = CorridorCharterHarness::bootstrap();
    let mut sb = charter_wasm_sandbox();
    assert_corridor_charter_provenance_and_free_passage(&h.manifest);

    let reg_north = register_charter_json(
        CHARTER_INST_A,
        "north",
        &[
            ("alice", 3334, "Electricity", 500),
            ("bob", 3333, "Electricity", 400),
            ("carol", 3333, "Data", 300),
        ],
    );
    let pre_call = h.prepare_call(
        ("alice", CHARTER_INST_A),
        ("register_charter", "n-pre"),
        reg_north.clone(),
    );
    let (ev0, r0) = (h.world.journal().events.len(), h.full_root());
    assert_charter_err_has(
        h.world
            .execute_trusted_institution_command(pre_call, &mut sb),
        REASON_PILOT_NOT_ACTIVATED,
    );
    assert_eq!((h.world.journal().events.len(), h.full_root()), (ev0, r0));

    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let mut second = h.pilot_cert(Sc32PilotKindV1::Alliance);
    second.activation_epoch = 2;
    assert_charter_err_has(
        h.world.activate_governed_sc32_pilot(second),
        REASON_PILOT_EXCLUSIVITY_VIOLATION,
    );

    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );
    assert_corridor_charter_free_gate_and_fault_guards(&mut h, &mut sb, &reg_north);

    let mut reg_with_untrusted = reg_north;
    reg_with_untrusted["untrusted_claimed_caller"] = json!("dave");
    let (_, reg_outbox) = h.exec_committed(
        &mut sb,
        ("alice", CHARTER_INST_A),
        ("register_charter", "n-reg"),
        reg_with_untrusted,
    );
    assert_eq!(
        decode_outbox_json(&reg_outbox[0])["founder"].as_str(),
        Some("alice")
    );
    assert_charter_err_has(
        h.exec_trusted(
            &mut sb,
            ("dave", CHARTER_INST_A),
            ("contribute_voluntary_fee", "n-early-fee"),
            fee_json(CHARTER_INST_A, "north", "Electricity", 50),
        ),
        "sandbox:",
    );
    let mut unbal_pledge = pledge_json(CHARTER_INST_A, "north");
    unbal_pledge["inject_unbalanced_delta"] = json!(1);
    assert_charter_err_has(
        h.exec_trusted(
            &mut sb,
            ("alice", CHARTER_INST_A),
            ("pledge_corridor_stock", "n-unbal"),
            unbal_pledge,
        ),
        REASON_ESCROW_CONSERVATION_VIOLATION,
    );

    for (who, nonce) in [("alice", "n-p1"), ("bob", "n-p2"), ("carol", "n-p3")] {
        let _ = h.exec_committed(
            &mut sb,
            (who, CHARTER_INST_A),
            ("pledge_corridor_stock", nonce),
            pledge_json(CHARTER_INST_A, "north"),
        );
    }

    let fee_gov = CorridorCharterHarness::to_governed(
        h.prepare_call(
            ("dave", CHARTER_INST_A),
            ("contribute_voluntary_fee", "n-fee-prime"),
            fee_json(CHARTER_INST_A, "north", "Electricity", 10_007),
        ),
        100,
    );
    assert!(matches!(
        h.world
            .execute_governed_institution_command(fee_gov, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Committed { .. }
    ));
    assert_charter_err_has(
        h.exec_trusted(
            &mut sb,
            ("dave", CHARTER_INST_A),
            ("distribute_checkpoint_dividend", "n-non-sh"),
            distribute_json(CHARTER_INST_A, "north", "Electricity"),
        ),
        "sandbox:",
    );
    let (_, dist_outbox) = h.exec_committed(
        &mut sb,
        ("alice", CHARTER_INST_A),
        ("distribute_checkpoint_dividend", "n-dist-prime"),
        distribute_json(CHARTER_INST_A, "north", "Electricity"),
    );
    assert_eq!(
        decode_outbox_json(&dist_outbox[0])["allocations"],
        json!({ "alice": 3337, "bob": 3335, "carol": 3335 })
    );
    assert_eq!(
        (
            h.bal("alice", ResourceKind::Electricity),
            h.bal("bob", ResourceKind::Electricity),
            h.bal("carol", ResourceKind::Electricity),
            h.bal("dave", ResourceKind::Electricity),
        ),
        (12_837, 12_935, 13_335, 14_993)
    );
    let slot_key = EscrowHoldKeyV1::new(CHARTER_INST_A, "charter:north").unwrap();
    let slot = h.world.escrow_hold_record(&slot_key).unwrap();
    assert_eq!(
        (
            slot.locked_resources.get(&ResourceKind::Electricity),
            slot.locked_resources.get(&ResourceKind::Data),
        ),
        (Some(&900), Some(&300))
    );
    assert_eq!(
        slot.authorized_parties,
        BTreeSet::from(["alice".into(), "bob".into(), "carol".into(), "dave".into()])
    );
    assert_eq!(
        (
            h.total_resource(ResourceKind::Electricity),
            h.total_resource(ResourceKind::Data),
        ),
        (init_elec, init_data)
    );
}

#[test]
fn corridor_charter_single_step_combined_retire_isolation_freeze_drain_and_replay_parity() {
    let mut h = CorridorCharterHarness::bootstrap();
    let mut sb = charter_wasm_sandbox();
    let pre_act_snap = h.world.snapshot();
    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );

    setup_dual_instance_charters_with_pending_fees(&mut h, &mut sb);
    let mid_snap = h.world.snapshot();

    let (_, a_outbox) = h.exec_committed(
        &mut sb,
        ("bob", CHARTER_INST_A),
        ("retire_charter", "a-ret"),
        retire_json(CHARTER_INST_A, "c-shared"),
    );
    assert_eq!(a_outbox.len(), 3);
    assert_eq!(
        (
            &decode_outbox_json(&a_outbox[0])["allocations"],
            &decode_outbox_json(&a_outbox[1])["allocations"],
            decode_outbox_json(&a_outbox[2])["schema"].as_str(),
        ),
        (
            &json!({ "alice": 2, "bob": 2, "carol": 1 }),
            &json!({ "alice": 1, "bob": 0, "carol": 0 }),
            Some("corridor_charter_retired.v1"),
        )
    );
    let key_a = EscrowHoldKeyV1::new(CHARTER_INST_A, "charter:c-shared").unwrap();
    assert!(h.world.escrow_hold_record(&key_a).unwrap().is_drained());

    h.world
        .update_governed_sc32_pilot_freeze(true, Some("corridor-audit".into()))
        .unwrap();
    assert_charter_err_has(
        h.exec_trusted(
            &mut sb,
            ("dave", CHARTER_INST_B),
            ("contribute_voluntary_fee", "b-frozen-fee"),
            fee_json(CHARTER_INST_B, "c-shared", "Data", 10),
        ),
        REASON_PILOT_ADMISSION_FROZEN,
    );
    let retire_b = h.prepare_call(
        ("erin", CHARTER_INST_B),
        ("retire_charter", "b-ret"),
        retire_json(CHARTER_INST_B, "c-shared"),
    );
    assert!(matches!(
        h.world
            .execute_trusted_institution_command(retire_b.clone(), &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Committed { .. }
    ));
    assert!(matches!(
        h.world
            .execute_trusted_institution_command(retire_b, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Idempotent { .. }
    ));
    let key_b = EscrowHoldKeyV1::new(CHARTER_INST_B, "charter:c-shared").unwrap();
    assert!(h.world.escrow_hold_record(&key_b).unwrap().is_drained());
    assert_eq!(
        (
            h.bal("alice", ResourceKind::Electricity),
            h.bal("alice", ResourceKind::Data),
            h.bal("bob", ResourceKind::Electricity),
            h.bal("bob", ResourceKind::Data),
            h.bal("carol", ResourceKind::Data),
            h.bal("erin", ResourceKind::Electricity),
            h.bal("erin", ResourceKind::Data),
        ),
        (10_001, 10_002, 10_061, 10_002, 10_001, 10_040, 10_000)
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

#[test]
fn corridor_charter_cross_h_act_freezes_native_open_while_draining_legacy_and_running_charter() {
    run_cross_h_act_legacy_drain_and_corridor_charter_coexistence();
}

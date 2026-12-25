//! `SC32-VERIFY-001` & `SC32-VERIFY-003` real Wasmtime verification suite (`< 300` LOC so it
//! executes in `pr-fast` CI under `#[cfg(test)]`).

#![cfg(feature = "wasmtime")]

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::{
    EscrowHoldKeyV1, REASON_IDEMPOTENCY_CONFLICT, REASON_PILOT_ADMISSION_FROZEN,
    REASON_PILOT_EXCLUSIVITY_VIOLATION, REASON_PILOT_NOT_ACTIVATED,
    REASON_TARGET_INSTANCE_MISMATCH, Sc32InstitutionClassV1, Sc32PilotKindV1,
};
use serde_json::json;

use super::InstitutionCommandOutcomeV1;
use super::institution_migration_v1_test_support::{
    INST_A, INST_B, MODULE_ID, Sc32TestHarness, assert_err_has, assert_free_gate_and_fault_aborts,
    deal_json, propose_json, sc32_wasm_sandbox,
};

#[test]
fn sc32_verify_001_four_class_freeze_single_pilot_exclusivity_and_dual_instance_wasm_isolation() {
    let mut h = Sc32TestHarness::bootstrap();
    let mut sb = sc32_wasm_sandbox();

    assert_eq!(
        h.world.sc32_classification_matrix(),
        BTreeMap::from([
            ("alliance".into(), "compatibility_keep".into()),
            ("economic_contract".into(), "compatibility_keep".into()),
            ("governance".into(), "kernel_keep".into()),
            ("war".into(), "defer".into()),
        ])
    );
    for c in [
        Sc32InstitutionClassV1::Governance,
        Sc32InstitutionClassV1::War,
    ] {
        assert_eq!(
            Sc32PilotKindV1::try_from_institution_class(c)
                .unwrap_err()
                .reason_code(),
            REASON_PILOT_EXCLUSIVITY_VIOLATION
        );
    }

    let p_a = propose_json((INST_A, "deal-1", "bob"), ("Electricity", 40), ("Data", 25));
    let pre_call = h.prepare_call(
        ("alice", INST_A),
        ("propose_terms", "nonce-pre"),
        p_a.clone(),
    );
    let (ev0, root0) = (h.world.journal().events.len(), h.full_root());
    assert_err_has(
        h.world
            .execute_trusted_institution_command(pre_call, &mut sb),
        REASON_PILOT_NOT_ACTIVATED,
    );
    assert_eq!(
        (h.world.journal().events.len(), h.full_root()),
        (ev0, root0)
    );

    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let matrix = h.world.sc32_classification_matrix();
    assert_eq!(
        (&matrix["economic_contract"][..], &matrix["alliance"][..]),
        ("module_candidate", "compatibility_keep")
    );

    let mut second = h.pilot_cert(Sc32PilotKindV1::Alliance);
    second.activation_epoch = 2;
    assert_err_has(
        h.world.activate_governed_sc32_pilot(second),
        REASON_PILOT_EXCLUSIVITY_VIOLATION,
    );

    let mut cross = h.prepare_call(
        ("alice", INST_A),
        ("propose_terms", "nonce-cross"),
        p_a.clone(),
    );
    cross.operation_key.instance_id = INST_B.into();
    assert_err_has(
        h.world.execute_trusted_institution_command(cross, &mut sb),
        REASON_TARGET_INSTANCE_MISMATCH,
    );
    let p_forged = propose_json((INST_B, "deal-1", "bob"), ("Electricity", 40), ("Data", 25));
    assert_err_has(
        h.exec_trusted(
            &mut sb,
            ("alice", INST_A),
            ("propose_terms", "nonce-fg"),
            p_forged,
        ),
        REASON_TARGET_INSTANCE_MISMATCH,
    );

    let mut payload_a = p_a;
    payload_a["untrusted_claimed_caller"] = json!("bob");
    let _ = h.exec_committed(
        &mut sb,
        ("alice", INST_A),
        ("propose_terms", "n-a1"),
        payload_a,
    );
    let p_b = propose_json(
        (INST_B, "deal-1", "alice"),
        ("Data", 15),
        ("Electricity", 30),
    );
    let _ = h.exec_committed(&mut sb, ("bob", INST_B), ("propose_terms", "n-b1"), p_b);

    assert!(!h.world.state().module_states.contains_key(MODULE_ID));
    assert_ne!(
        h.world.state().module_states.get(INST_A),
        h.world.state().module_states.get(INST_B)
    );
    let ka = EscrowHoldKeyV1::new(INST_A, "deal-1").unwrap();
    let kb = EscrowHoldKeyV1::new(INST_B, "deal-1").unwrap();
    let (sa, sb_rec) = (
        h.world.escrow_hold_record(&ka).unwrap(),
        h.world.escrow_hold_record(&kb).unwrap(),
    );
    assert_eq!(
        sa.locked_resources.get(&ResourceKind::Electricity),
        Some(&40)
    );
    assert_eq!(sa.authorized_parties, BTreeSet::from(["alice".into()]));
    assert_eq!(sb_rec.locked_resources.get(&ResourceKind::Data), Some(&15));
    assert_eq!(sb_rec.authorized_parties, BTreeSet::from(["bob".into()]));
}

#[test]
fn sc32_verify_003_zero_debit_free_gate_escrow_conservation_prepare_fault_and_idempotency() {
    let mut h = Sc32TestHarness::bootstrap();
    let mut sb = sc32_wasm_sandbox();
    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();

    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );
    assert_free_gate_and_fault_aborts(&mut h, &mut sb);

    let p_main = propose_json(
        (INST_A, "deal-main", "bob"),
        ("Electricity", 60),
        ("Data", 45),
    );
    let (p_rcpt, outbox_records) = h.exec_committed(
        &mut sb,
        ("alice", INST_A),
        ("propose_terms", "n-mp2"),
        p_main,
    );
    assert_eq!(outbox_records.len(), 1);
    assert_eq!(
        p_rcpt.post_state_root,
        h.world.current_state_root_hash().unwrap()
    );

    let accept_gov = Sc32TestHarness::to_governed(
        h.prepare_call(
            ("bob", INST_A),
            ("accept_terms", "n-ma"),
            deal_json(INST_A, "deal-main"),
        ),
        50,
    );
    assert!(matches!(
        h.world
            .execute_governed_institution_command(accept_gov, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Committed { .. }
    ));

    let settle_call = h.prepare_call(
        ("alice", INST_A),
        ("settle_escrow", "n-ms"),
        deal_json(INST_A, "deal-main"),
    );
    let InstitutionCommandOutcomeV1::Committed {
        receipt: s_rcpt, ..
    } = h
        .world
        .execute_trusted_institution_command(settle_call.clone(), &mut sb)
        .unwrap()
    else {
        panic!("expected Committed settle");
    };
    assert_eq!(
        (
            h.bal("alice", ResourceKind::Electricity),
            h.bal("alice", ResourceKind::Data),
            h.bal("bob", ResourceKind::Electricity),
            h.bal("bob", ResourceKind::Data),
        ),
        (440, 345, 460, 305)
    );
    let main_key = EscrowHoldKeyV1::new(INST_A, "deal-main").unwrap();
    assert!(h.world.escrow_hold_record(&main_key).unwrap().is_drained());
    assert_eq!(
        (
            h.total_resource(ResourceKind::Electricity),
            h.total_resource(ResourceKind::Data)
        ),
        (init_elec, init_data)
    );

    let r_settle = h.full_root();
    let InstitutionCommandOutcomeV1::Idempotent { receipt: idem } = h
        .world
        .execute_trusted_institution_command(settle_call.clone(), &mut sb)
        .unwrap()
    else {
        panic!("expected Idempotent");
    };
    assert_eq!(
        (
            &idem.disposition[..],
            &idem.execution_receipt_id,
            idem.budget_after,
            h.full_root()
        ),
        (
            "idempotent",
            &s_rcpt.execution_receipt_id,
            s_rcpt.budget_after,
            r_settle
        )
    );

    let mut conflict = settle_call;
    conflict.response.envelope.payload = serde_json::to_vec(&deal_json(INST_A, "forged")).unwrap();
    assert_err_has(
        h.world
            .execute_trusted_institution_command(conflict, &mut sb),
        REASON_IDEMPOTENCY_CONFLICT,
    );

    let p_drain = propose_json(
        (INST_A, "deal-drain", "bob"),
        ("Electricity", 25),
        ("Data", 10),
    );
    let _ = h.exec_committed(
        &mut sb,
        ("alice", INST_A),
        ("propose_terms", "n-do"),
        p_drain,
    );
    h.world
        .update_governed_sc32_pilot_freeze(true, Some("drill-freeze".into()))
        .unwrap();
    let p_blk = propose_json(
        (INST_A, "deal-blk", "bob"),
        ("Electricity", 10),
        ("Data", 10),
    );
    assert_err_has(
        h.exec_trusted(&mut sb, ("alice", INST_A), ("propose_terms", "n-fz"), p_blk),
        REASON_PILOT_ADMISSION_FROZEN,
    );
    let _ = h.exec_committed(
        &mut sb,
        ("alice", INST_A),
        ("cancel_or_expire", "n-dr"),
        deal_json(INST_A, "deal-drain"),
    );
    let drain_key = EscrowHoldKeyV1::new(INST_A, "deal-drain").unwrap();
    assert!(h.world.escrow_hold_record(&drain_key).unwrap().is_drained());
    let follow_call = h.prepare_call(
        ("bob", INST_A),
        ("accept_terms", "n-forged-followup"),
        deal_json(INST_B, "deal-drain"),
    );
    let r_follow = h.full_root();
    assert_err_has(
        h.world
            .execute_trusted_institution_command(follow_call, &mut sb),
        "sandbox:",
    );
    assert_eq!(h.full_root(), r_follow);
}

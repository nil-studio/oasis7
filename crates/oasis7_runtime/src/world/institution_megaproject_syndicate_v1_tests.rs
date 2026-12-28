//! Real Wasmtime verification suite for `SC-32` Peacetime Co-op Institution #3
//! (**Sector Megaproject Syndicate**, `inst.sector_megaproject_syndicate.v1`; `< 300` LOC
//! so it executes in `pr-fast` CI under `#[cfg(test)]`).

#![cfg(feature = "wasmtime")]

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::{
    EscrowHoldKeyV1, REASON_PILOT_ADMISSION_FROZEN, REASON_PILOT_EXCLUSIVITY_VIOLATION,
    REASON_PILOT_NOT_ACTIVATED, Sc32PilotKindV1, Snapshot,
};
use serde_json::json;

use super::institution_megaproject_syndicate_v1_test_support::{
    MEGA_INST_A, MEGA_INST_B, MegaprojectHarness, abort_json, assert_mega_err_has,
    assert_megaproject_free_gate_and_fault_guards, assert_megaproject_negative_funding_guards,
    assert_megaproject_provenance_and_no_monopoly_caps, commit_lot_json, decode_outbox_json,
    mega_wasm_sandbox, propose_json, setup_dual_instance_megaprojects_for_abort_and_freeze,
    verify_cut_json,
};
use super::{InstitutionCommandOutcomeV1, World};

#[test]
fn megaproject_provenance_no_monopoly_caps_staged_milestones_and_completion() {
    let mut h = MegaprojectHarness::bootstrap();
    let mut sb = mega_wasm_sandbox();
    assert_megaproject_provenance_and_no_monopoly_caps(&h.manifest);

    let prop = propose_json(
        MEGA_INST_A,
        "shield-alpha",
        "sector_shield_array",
        "sector-7",
        100,
        &[("M1", 300, 100, 20), ("M2", 200, 150, 40)],
    );
    let pre_call = h.prepare_call(
        ("alice", MEGA_INST_A),
        ("propose_megaproject", "m-pre"),
        prop.clone(),
    );
    let (ev0, r0) = (h.world.journal().events.len(), h.full_root());
    assert_mega_err_has(
        h.world
            .execute_trusted_institution_command(pre_call, &mut sb),
        REASON_PILOT_NOT_ACTIVATED,
    );
    assert_eq!((h.world.journal().events.len(), h.full_root()), (ev0, r0));

    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let mut second = h.pilot_cert(Sc32PilotKindV1::Alliance);
    second.activation_epoch = 2;
    assert_mega_err_has(
        h.world.activate_governed_sc32_pilot(second),
        REASON_PILOT_EXCLUSIVITY_VIOLATION,
    );

    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );
    assert_megaproject_free_gate_and_fault_guards(&mut h, &mut sb, &prop);

    let mut prop_untrusted = prop;
    prop_untrusted["untrusted_claimed_caller"] = json!("carol");
    let (_, prop_outbox) = h.exec_committed(
        &mut sb,
        ("alice", MEGA_INST_A),
        ("propose_megaproject", "m-prop"),
        prop_untrusted,
    );
    assert_eq!(
        decode_outbox_json(&prop_outbox[0])["public_steward_agent_id"].as_str(),
        Some("alice")
    );

    assert_megaproject_negative_funding_guards(&mut h, &mut sb, "shield-alpha");

    // Fund M1 (300 Electricity, 100 Data) and advance via verify_milestone_cut.
    let gov_lot = MegaprojectHarness::to_governed(
        h.prepare_call(
            ("alice", MEGA_INST_A),
            ("commit_milestone_lot", "m1-a"),
            commit_lot_json(MEGA_INST_A, "shield-alpha", "Electricity", 100),
        ),
        100,
    );
    assert!(matches!(
        h.world
            .execute_governed_institution_command(gov_lot, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Committed { .. }
    ));
    let _ = h.exec_committed(
        &mut sb,
        ("bob", MEGA_INST_A),
        ("commit_milestone_lot", "m1-b"),
        commit_lot_json(MEGA_INST_A, "shield-alpha", "Electricity", 200),
    );
    let _ = h.exec_committed(
        &mut sb,
        ("carol", MEGA_INST_A),
        ("commit_milestone_lot", "m1-c"),
        commit_lot_json(MEGA_INST_A, "shield-alpha", "Data", 100),
    );
    let (_, m1_outbox) = h.exec_committed(
        &mut sb,
        ("bob", MEGA_INST_A),
        ("verify_milestone_cut", "m1-cut"),
        verify_cut_json(MEGA_INST_A, "shield-alpha", "M1"),
    );
    assert_eq!(
        decode_outbox_json(&m1_outbox[0])["completed_all"].as_bool(),
        Some(false)
    );

    // Fund M2 with a new contributor (`dave`) + `carol` and complete -> read-only facility + plaques.
    for (who, kind, amt, n) in [
        ("dave", "Electricity", 200, "m2-d"),
        ("carol", "Data", 150, "m2-c"),
    ] {
        let _ = h.exec_committed(
            &mut sb,
            (who, MEGA_INST_A),
            ("commit_milestone_lot", n),
            commit_lot_json(MEGA_INST_A, "shield-alpha", kind, amt),
        );
    }
    let (_, m2_outbox) = h.exec_committed(
        &mut sb,
        ("dave", MEGA_INST_A),
        ("verify_milestone_cut", "m2-cut"),
        verify_cut_json(MEGA_INST_A, "shield-alpha", "M2"),
    );
    assert_eq!(m2_outbox.len(), 2);
    let done = decode_outbox_json(&m2_outbox[1]);
    assert_eq!(
        done["activated_public_facility_id"].as_str(),
        Some("public:sector_shield_array:sector-7:shield-alpha")
    );
    assert_eq!(done["governance_vote_amplification"].as_bool(), Some(false));
    assert_eq!(done["private_monopoly_veto"].as_bool(), Some(false));
    assert_eq!(
        done["contributor_plaques"],
        json!({
            "alice": { "electricity": 100, "data": 0 },
            "bob": { "electricity": 200, "data": 0 },
            "carol": { "electricity": 0, "data": 250 },
            "dave": { "electricity": 200, "data": 0 }
        })
    );
    let slot_key = EscrowHoldKeyV1::new(MEGA_INST_A, "megaproject:shield-alpha").unwrap();
    let slot = h.world.escrow_hold_record(&slot_key).unwrap();
    assert!(slot.is_drained());
    assert_eq!(slot.authorized_parties.len(), 4);
    assert_eq!(
        (
            h.bal("alice", ResourceKind::Electricity),
            h.bal("alice", ResourceKind::Data),
            h.bal("bob", ResourceKind::Electricity),
            h.bal("carol", ResourceKind::Data),
            h.bal("dave", ResourceKind::Electricity),
        ),
        (10_400, 10_250, 9_800, 9_750, 9_800)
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
fn megaproject_deadline_abort_preserves_m1_refunds_m2_freeze_drain_and_replay_parity() {
    let mut h = MegaprojectHarness::bootstrap();
    let mut sb = mega_wasm_sandbox();
    let pre_act_snap = h.world.snapshot();
    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );

    setup_dual_instance_megaprojects_for_abort_and_freeze(&mut h, &mut sb);
    let mid_snap = h.world.snapshot();

    // Early abort before M2 deadline (25) is rejected even when invoked by the steward.
    assert_mega_err_has(
        h.exec_trusted(
            &mut sb,
            ("alice", MEGA_INST_A),
            ("abort_and_release", "ra-early"),
            abort_json(MEGA_INST_A, "refinery-a"),
        ),
        "sandbox:",
    );

    while h.world.state().time < 25 {
        h.world.step().unwrap();
    }

    // 1. Deadline-expired abort on refinery-a: preserves completed M1, refunds 100% of M2 + bond.
    let (_, ra_outbox) = h.exec_committed(
        &mut sb,
        ("bob", MEGA_INST_A),
        ("abort_and_release", "ra-abort"),
        abort_json(MEGA_INST_A, "refinery-a"),
    );
    let ra_notice = decode_outbox_json(&ra_outbox[0]);
    assert_eq!(ra_notice["aborted_stage_id"].as_str(), Some("M2"));
    assert_eq!(ra_notice["completed_stages_preserved"].as_u64(), Some(1));
    assert_eq!(
        ra_notice["refunded_electricity"],
        json!({ "alice": 150, "bob": 100 })
    );
    assert_eq!(ra_notice["refunded_data"], json!({ "carol": 80 }));
    let key_a = EscrowHoldKeyV1::new(MEGA_INST_A, "megaproject:refinery-a").unwrap();
    assert!(h.world.escrow_hold_record(&key_a).unwrap().is_drained());

    // 2. Admission-frozen drain on refinery-b: blocks new Hold, drains 100% at deadline 30 + idempotent.
    h.world
        .update_governed_sc32_pilot_freeze(true, Some("megaproject-audit".into()))
        .unwrap();
    assert_mega_err_has(
        h.exec_trusted(
            &mut sb,
            ("bob", MEGA_INST_B),
            ("commit_milestone_lot", "rb-frozen"),
            commit_lot_json(MEGA_INST_B, "refinery-b", "Electricity", 50),
        ),
        REASON_PILOT_ADMISSION_FROZEN,
    );
    while h.world.state().time < 30 {
        h.world.step().unwrap();
    }
    let drain_call = h.prepare_call(
        ("alice", MEGA_INST_B),
        ("abort_and_release", "rb-drain"),
        abort_json(MEGA_INST_B, "refinery-b"),
    );
    let (_, rb_outbox) = match h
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
    let rb_notice = decode_outbox_json(&rb_outbox[0]);
    assert_eq!(
        rb_notice["refunded_electricity"],
        json!({ "alice": 50, "bob": 120 })
    );
    assert_eq!(rb_notice["refunded_data"], json!({ "carol": 40 }));
    assert!(matches!(
        h.world
            .execute_trusted_institution_command(drain_call, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Idempotent { .. }
    ));
    let key_b = EscrowHoldKeyV1::new(MEGA_INST_B, "megaproject:refinery-b").unwrap();
    assert!(h.world.escrow_hold_record(&key_b).unwrap().is_drained());

    assert_eq!(
        (
            h.bal("alice", ResourceKind::Electricity),
            h.bal("bob", ResourceKind::Electricity),
            h.bal("carol", ResourceKind::Data),
        ),
        (10_200, 9_800, 10_000)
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

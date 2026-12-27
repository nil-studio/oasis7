use std::collections::BTreeSet;

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    BlueprintDiscountEvalInputV1, DUO_EXPEDITION_RD_PRESET_ID_V1, DuoRdContractErrorV1,
    DuoRdWeightTemplateV1, RD_FAST_CLOSURE_DATA_HOLD, RD_FAST_CLOSURE_ELECTRICITY_HOLD,
    RD_FAST_OPERATIONAL_DATA_HOLD, RD_FAST_OPERATIONAL_ELECTRICITY_HOLD, RD_FAST_TOTAL_DATA_HOLD,
    RD_FAST_TOTAL_ELECTRICITY_HOLD, UNSUPPORTED_PAID_TRANSFER_CODE_V1,
    apply_blueprint_efficiency_discount_v1,
};

use super::{
    ActivateDuoRdCharterInputV1, CommitRdSlotTransferInputV1, DuoRdCharterPhaseV1,
    DuoRdFastTrackLedgerV1, DuoRdNeutralTailOutcomeV1, IssueBlueprintEditionInputV1,
    PayerMeteringBalanceV1, RegisterDuoRdDisputeInputV1, world_phase4_duo_rd_fast_track_rule_mode,
};
use crate::WorldState;

fn sample_activate_input(charter_id: &str, lineage_id: &str) -> ActivateDuoRdCharterInputV1 {
    let principals = vec!["owner-scout".to_string(), "owner-foundry".to_string()];
    let accepted_principals: BTreeSet<String> = principals.iter().cloned().collect();
    ActivateDuoRdCharterInputV1 {
        charter_id: charter_id.to_string(),
        lineage_id: lineage_id.to_string(),
        preset_id: DUO_EXPEDITION_RD_PRESET_ID_V1.to_string(),
        epoch: 1,
        principals,
        accepted_principals,
        weights_bps: vec![7_000, 3_000],
        work_units_cap: 4,
        work_window_ticks: 240,
        current_body_bytes: 4_096,
        terms_digest: "terms-b3-001".to_string(),
        payer_id: "owner-foundry".to_string(),
        quote_tick: 100,
        activated_at_tick: 110,
    }
}

#[test]
fn default_world_state_keeps_duo_rd_fast_track_disabled_and_holds_exact() {
    let ws = WorldState::default();
    assert!(!world_phase4_duo_rd_fast_track_rule_mode(&ws).is_active());
    assert_eq!(RD_FAST_OPERATIONAL_DATA_HOLD, 25_750);
    assert_eq!(RD_FAST_CLOSURE_DATA_HOLD, 32_960);
    assert_eq!(RD_FAST_TOTAL_DATA_HOLD, 58_710);
    assert_eq!(RD_FAST_OPERATIONAL_ELECTRICITY_HOLD, 200);
    assert_eq!(RD_FAST_CLOSURE_ELECTRICITY_HOLD, 256);
    assert_eq!(RD_FAST_TOTAL_ELECTRICITY_HOLD, 456);
}

#[test]
fn duo_rd_fast_track_conserves_58710_data_456_elec_mints_blueprint_and_blocks_paid_swap() {
    let mut ledger = DuoRdFastTrackLedgerV1::new_active();
    let init_data = 200_000u64;
    let init_elec = 2_000u64;
    ledger.payer_balances.insert(
        "owner-foundry".to_string(),
        PayerMeteringBalanceV1 {
            data: init_data,
            electricity: init_elec,
        },
    );

    let mut bad_weights = sample_activate_input("ch-bad", "lin-bad");
    bad_weights.weights_bps = vec![6_000, 4_000];
    assert_eq!(
        ledger.activate_duo_rd_charter_v1(bad_weights),
        Err(DuoRdContractErrorV1::UnsupportedWeightTemplate)
    );

    let act_input = sample_activate_input("ch-duo-1", "lin-alloy-1");
    let receipt = ledger
        .activate_duo_rd_charter_v1(act_input.clone())
        .expect("activate");
    assert_eq!(
        receipt.template,
        DuoRdWeightTemplateV1::DuoLeadSupport7000_3000
    );
    assert_eq!(
        ledger.total_accounted_metering().expect("conserved"),
        (init_data as u128, init_elec as u128)
    );

    ledger
        .begin_duo_rd_work_v1("ch-duo-1", "owner-scout", 0, 120)
        .expect("begin 0");
    ledger
        .record_duo_rd_result_v1("ch-duo-1", 0, "res-sample-0", true, 140)
        .expect("record 0");
    ledger
        .stop_principal_future_work_v1("ch-duo-1", "owner-scout")
        .expect("stop scout");
    assert_eq!(
        ledger.begin_duo_rd_work_v1("ch-duo-1", "owner-scout", 1, 145),
        Err(DuoRdContractErrorV1::InvalidPrincipalRoster)
    );
    assert_eq!(
        ledger.charters["ch-duo-1"].closure_data_hold,
        RD_FAST_CLOSURE_DATA_HOLD
    );

    let catalog = ledger
        .close_duo_rd_work_v1("ch-duo-1", 180)
        .expect("close at N=180");
    assert_eq!(
        ledger
            .cosign_uncontested_attribution_v1("ch-duo-1", "owner-scout", &catalog, 190)
            .expect("cosign 1"),
        None
    );
    let alloc = ledger
        .cosign_uncontested_attribution_v1("ch-duo-1", "owner-foundry", &catalog, 195)
        .expect("cosign 2")
        .expect("handoff_ready allocation");
    assert!(alloc.handoff_ready);
    assert!(!alloc.jury_panel_locked);
    assert_eq!(
        ledger
            .total_accounted_metering()
            .expect("conserved after refund"),
        (init_data as u128, init_elec as u128)
    );
    assert_eq!(
        ledger
            .activate_duo_rd_charter_v1(act_input)
            .expect("replay activate"),
        receipt
    );

    let edition = ledger
        .issue_blueprint_edition_v1(IssueBlueprintEditionInputV1 {
            request_id: "bp-ok-1".to_string(),
            charter_id: "ch-duo-1".to_string(),
            lineage_id: "lin-alloy-1".to_string(),
            admitted_recipe_id: "recipe-cryo-plate-v2".to_string(),
            requested_discount_bps: 750,
            profile_max_discount_bps: 1_000,
        })
        .expect("mint blueprint");
    assert_eq!(edition.edition_serial, 1);
    let discounted = apply_blueprint_efficiency_discount_v1(
        &edition,
        BlueprintDiscountEvalInputV1 {
            base_electricity_cost: 95,
            conservation_electricity_floor: 80,
            base_process_loss_qty: 20,
            conservation_process_loss_floor: 15,
            primary_input_mass_qty: 100,
            primary_output_mass_qty: 80,
        },
    )
    .expect("discount");
    assert_eq!(discounted.effective_electricity_cost, 88);
    assert_eq!(discounted.effective_process_loss_qty, 19);

    let paid_err = ledger
        .commit_rd_slot_transfer_v1(CommitRdSlotTransferInputV1 {
            request_id: "xfer-paid".to_string(),
            charter_id: "ch-duo-1".to_string(),
            slot_index: 0,
            current_holder_id: "owner-scout".to_string(),
            recipient_principal_id: "owner-investor".to_string(),
            expected_rights_revision: 1,
            consideration_oc: 1,
        })
        .expect_err("paid transfer forbidden in v1");
    assert_eq!(paid_err.wire_code(), UNSUPPORTED_PAID_TRANSFER_CODE_V1);

    let transferred = ledger
        .commit_rd_slot_transfer_v1(CommitRdSlotTransferInputV1 {
            request_id: "xfer-free".to_string(),
            charter_id: "ch-duo-1".to_string(),
            slot_index: 0,
            current_holder_id: "owner-scout".to_string(),
            recipient_principal_id: "owner-investor".to_string(),
            expected_rights_revision: 1,
            consideration_oc: 0,
        })
        .expect("unpaid transfer");
    assert_eq!(transferred.rights_revision, 2);
    assert_eq!(
        ledger.blueprint_editions["lin-alloy-1"].co_author_principals,
        vec!["owner-scout".to_string(), "owner-foundry".to_string()]
    );
}

#[test]
fn duo_rd_dispute_escalation_and_expired_notice_neutral_tail_release_unused_holds() {
    let mut ledger = DuoRdFastTrackLedgerV1::new_active();
    let init_data = 300_000u64;
    let init_elec = 3_000u64;
    ledger.payer_balances.insert(
        "owner-foundry".to_string(),
        PayerMeteringBalanceV1 {
            data: init_data,
            electricity: init_elec,
        },
    );

    ledger
        .activate_duo_rd_charter_v1(sample_activate_input("ch-tail-ok", "lin-tail-ok"))
        .expect("activate tail-ok");
    ledger
        .begin_duo_rd_work_v1("ch-tail-ok", "owner-scout", 0, 115)
        .expect("begin");
    ledger
        .record_duo_rd_result_v1("ch-tail-ok", 0, "res-tail", true, 130)
        .expect("verified result");
    let cat = ledger
        .close_duo_rd_work_v1("ch-tail-ok", 150)
        .expect("close N=150, C=270");
    ledger
        .cosign_uncontested_attribution_v1("ch-tail-ok", "owner-foundry", &cat, 160)
        .expect("1/2 cosign while scout stays offline");
    assert_eq!(
        ledger.settle_expired_notice_window_neutral_tail_v1("ch-tail-ok", 269),
        Err(DuoRdContractErrorV1::NoticeWindowClosedOrNotStarted)
    );
    let tail_out = ledger
        .settle_expired_notice_window_neutral_tail_v1("ch-tail-ok", 270)
        .expect("neutral tail at C=270");
    assert!(matches!(
        tail_out,
        DuoRdNeutralTailOutcomeV1::VerifiedBaselineHandoffReady { ref allocation }
            if allocation.handoff_ready && !allocation.jury_panel_locked
    ));
    assert_eq!(ledger.charters["ch-tail-ok"].operational_data_hold, 0);
    assert_eq!(ledger.charters["ch-tail-ok"].closure_data_hold, 0);
    assert_eq!(
        ledger
            .total_accounted_metering()
            .expect("conserved after neutral tail"),
        (init_data as u128, init_elec as u128)
    );

    ledger
        .activate_duo_rd_charter_v1(sample_activate_input("ch-tail-unver", "lin-tail-unver"))
        .expect("activate unverified");
    ledger
        .begin_duo_rd_work_v1("ch-tail-unver", "owner-scout", 0, 115)
        .expect("begin");
    ledger
        .record_duo_rd_result_v1("ch-tail-unver", 0, "res-unver", false, 130)
        .expect("unverified result");
    ledger
        .close_duo_rd_work_v1("ch-tail-unver", 150)
        .expect("close");
    let blocked_out = ledger
        .settle_expired_notice_window_neutral_tail_v1("ch-tail-unver", 275)
        .expect("neutral tail blocked");
    assert!(matches!(
        blocked_out,
        DuoRdNeutralTailOutcomeV1::ClosedHandoffBlocked { .. }
    ));
    assert_eq!(
        ledger.charters["ch-tail-unver"].phase,
        DuoRdCharterPhaseV1::ClosedHandoffBlocked
    );
    assert_eq!(ledger.charters["ch-tail-unver"].operational_data_hold, 0);
    assert_eq!(ledger.charters["ch-tail-unver"].closure_data_hold, 0);
    assert_eq!(
        ledger
            .total_accounted_metering()
            .expect("conserved after blocked tail"),
        (init_data as u128, init_elec as u128)
    );

    ledger
        .activate_duo_rd_charter_v1(sample_activate_input("ch-disp", "lin-disp"))
        .expect("activate disp");
    ledger
        .close_duo_rd_work_v1("ch-disp", 150)
        .expect("close disp");
    assert_eq!(
        ledger.register_duo_rd_dispute_case_v1(RegisterDuoRdDisputeInputV1 {
            case_id: "case-underfunded".to_string(),
            charter_id: "ch-disp".to_string(),
            challenger_principal_id: "owner-scout".to_string(),
            escalation_payer_id: "unknown-payer".to_string(),
            reason_digest: "dispute-source".to_string(),
            escalation_transitions: 80,
            registered_at_tick: 160,
        }),
        Err(DuoRdContractErrorV1::DisputeEscalationHoldInsufficient)
    );
    let case = ledger
        .register_duo_rd_dispute_case_v1(RegisterDuoRdDisputeInputV1 {
            case_id: "case-funded".to_string(),
            charter_id: "ch-disp".to_string(),
            challenger_principal_id: "owner-scout".to_string(),
            escalation_payer_id: "owner-foundry".to_string(),
            reason_digest: "dispute-source".to_string(),
            escalation_transitions: 80,
            registered_at_tick: 160,
        })
        .expect("funded dispute escalation");
    assert!(case.jury_panel_draw_pending);
    assert_eq!(
        ledger
            .total_accounted_metering()
            .expect("conserved after dispute lock"),
        (init_data as u128, init_elec as u128)
    );
}

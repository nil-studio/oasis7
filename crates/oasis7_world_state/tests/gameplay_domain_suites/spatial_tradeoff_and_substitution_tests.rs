use Phase4SpatialSubstitutionErrorV1 as E;
use oasis7_agent_api::phase4_spatial_and_substitution::{
    AuthorizedSubstitutionRuleSpecV1, ByproductCaptureDispositionKindV1, ByproductCaptureRuleV1,
    ByproductOverflowPolicyV1, ExternalityByproductErrorV1, ExternalityMitigationPostureV1,
    Phase4SpatialIndustrialRuleModeV1::ActiveV1, RecipeLifecycleCutoverStateV1,
    SAME_FAMILY_SUCCESSOR_CONTINUITY_BPS, SiteTopologyCandidateInputV1, SpatialSiteArchetypeV1,
    StandingSubstitutionPolicyV1,
};
use oasis7_world_state::FactoryProductionState;
use oasis7_world_state::spatial_tradeoff_and_substitution::*;
use serde_json::json;

fn cand(
    id: &str,
    arch: SpatialSiteArchetypeV1,
    loss: i64,
    buf: u64,
    wear: i64,
    beacon: bool,
) -> SiteTopologyCandidateInputV1 {
    SiteTopologyCandidateInputV1 {
        site_id: id.into(),
        archetype: arch,
        input_haul_loss_ppm: loss,
        output_buffer_headroom_units: buf,
        local_wear_multiplier_ppm: wear,
        mitigation_pool_available_units: 100,
        mitigation_pool_demand_units: 20,
        colocated_beacon_or_terminal_ready: beacon,
        authority_complete: true,
    }
}

fn cut_in<'a>(
    id: &'a str,
    parent: &'a str,
    succ: &'a str,
    src_st: RecipeLifecycleCutoverStateV1,
) -> ApplySameFamilySuccessorCutoverInputV1<'a> {
    ApplySameFamilySuccessorCutoverInputV1 {
        cutover_id: id,
        factory_id: "fac.smelt.1",
        source_factory_kind: "factory.smelter.mk1",
        target_factory_kind: "factory.smelter.mk1",
        parent_recipe_id: parent,
        successor_recipe_id: succ,
        source_recipe_family_id: "fam.iron_smelt",
        target_recipe_family_id: "fam.iron_smelt",
        source_terminal_purpose: "feedstock",
        target_terminal_purpose: "feedstock",
        source_lifecycle_state: src_st,
        target_lifecycle_state: RecipeLifecycleCutoverStateV1::Active,
        is_verified_direct_successor: true,
        declared_continuity_bps: SAME_FAMILY_SUCCESSOR_CONTINUITY_BPS,
        explicit_cutover_confirmed: true,
        settled_at_tick: 100,
    }
}

#[test]
fn site_tradeoff_and_externality_byproduct_capture_preserve_conservation_and_idempotency() {
    let mut ledger = Phase4SpatialSubstitutionLedgerV1::new(ActiveV1);
    let (ore, hub) = (
        SpatialSiteArchetypeV1::ProximityExtractionSite,
        SpatialSiteArchetypeV1::CorridorTerminalHubSite,
    );
    let cands = vec![
        cand("s.ore", ore, 15_000, 30, 2_500_000, false),
        cand("s.hub", hub, 90_000, 200, 1_000_000, true),
    ];
    let r1 = ledger
        .record_factory_site_tradeoff_v1("fac.1", "s.hub", &cands, 20)
        .unwrap();
    assert_eq!(r1.input_haul_loss_delta_ppm, Some(75_000));
    assert!(r1.colocated_beacon_or_terminal_ready);
    assert_eq!(
        ledger
            .record_factory_site_tradeoff_v1("fac.1", "s.hub", &cands, 20)
            .unwrap(),
        r1
    );
    assert!(matches!(
        ledger.record_factory_site_tradeoff_v1("fac.1", "s.ore", &cands, 20),
        Err(E::IdentityConflict { .. })
    ));

    ledger
        .mitigation_pools_available
        .insert("pool.alpha".into(), 50);
    ledger
        .site_byproduct_buffer_caps
        .insert("s.ore:slag_buf".into(), 12);
    let mut rule = ByproductCaptureRuleV1 {
        profile_id: "ext.smelt.v1".into(),
        captured_material_kind: "slag".into(),
        capture_numerator: 1,
        capture_denominator: 2,
        target_site_buffer_slot: "s.ore:slag_buf".into(),
        extra_electricity_cost: 4,
        short_window_mitigation_cost: 20,
        contained_mitigation_cost: 8,
        overflow_policy: ByproductOverflowPolicyV1::RejectBeforeFirstSink,
    };

    let mode = ExternalityMitigationPostureV1::ContainedWithByproductCapture;
    let cap = ledger
        .commit_externality_byproduct_disposition_v1(
            "op.1",
            "pool.alpha",
            Some(&rule),
            mode,
            16,
            10,
        )
        .unwrap();
    assert_eq!(cap.captured_qty, 8);
    assert_eq!(cap.primary_output_qty_unchanged, 16);
    assert_eq!(ledger.mitigation_pools_available["pool.alpha"], 42);
    assert_eq!(ledger.site_byproduct_buffers["s.ore:slag_buf"], 8);

    let cap_replay = ledger
        .commit_externality_byproduct_disposition_v1(
            "op.1",
            "pool.alpha",
            Some(&rule),
            mode,
            16,
            10,
        )
        .unwrap();
    assert_eq!(cap_replay, cap);
    assert_eq!(ledger.mitigation_pools_available["pool.alpha"], 42);

    let err = ledger.commit_externality_byproduct_disposition_v1(
        "op.2",
        "pool.alpha",
        Some(&rule),
        mode,
        12,
        10,
    );
    assert!(matches!(
        err,
        Err(E::ExternalityRejected {
            source: ExternalityByproductErrorV1::BufferCapacityOverflowRejected { .. }
        })
    ));
    assert_eq!(ledger.mitigation_pools_available["pool.alpha"], 42);

    rule.overflow_policy = ByproductOverflowPolicyV1::HoldPendingDisposition;
    let held = ledger
        .commit_externality_byproduct_disposition_v1(
            "op.3",
            "pool.alpha",
            Some(&rule),
            mode,
            12,
            10,
        )
        .unwrap();
    assert_eq!(
        held.disposition,
        ByproductCaptureDispositionKindV1::HeldPendingDisposition
    );
    assert_eq!(ledger.site_byproduct_buffers["s.ore:slag_buf"], 8);
    assert_eq!(ledger.held_byproduct_obligations["op.3"].held_qty, 6);
}

#[test]
fn standing_substitution_and_same_family_half_w_enforce_conservation_and_anti_wash() {
    let mut ledger = Phase4SpatialSubstitutionLedgerV1::new(ActiveV1);
    let pol: StandingSubstitutionPolicyV1 = serde_json::from_value(json!({"policy_id":"pol.sub.1","world_id":"w.1","site_or_root_id":"s.hub","owner_id":"agent-a","owner_generation":3,"policy_revision":1,"mode":"conservative_same_causal","allowed_rule_refs":["rule.copper_alt.v1"],"max_extra_loss_bps":1500,"max_extra_power_units":6,"stall_trigger_ticks":4,"expires_at_tick":200,"revoked":false})).unwrap();
    ledger.install_standing_substitution_policy_v1(pol).unwrap();
    ledger.source_lot_balances.insert("lot.src.1".into(), 30);
    ledger
        .site_residual_buffer_caps
        .insert("s.hub:residual".into(), 10);

    let rule: AuthorizedSubstitutionRuleSpecV1 = serde_json::from_value(json!({"rule_ref":"rule.copper_alt.v1","recipe_id":"recipe.wire.v1","source_material":"sulfide_concentrate","target_material":"copper_feed","ratio_numerator":2,"ratio_denominator":1,"executable_target_quantum":2,"rounding":"exact","residual_policy":"retain","source_loss_numerator":1,"source_loss_denominator":5,"extra_power_units":4,"conversion_required":true,"causal_impact_changed":false})).unwrap();

    let bad_gen = ExecuteAuthorizedSubstitutionInputV1 {
        request_id: "req.bad.gen",
        policy_id: "pol.sub.1",
        caller_owner_id: "agent-a",
        current_owner_generation: 4,
        site_or_root_id: "s.hub",
        source_lot_id: "lot.src.1",
        target_qty: 10,
        offered_source_lot_qty: 25,
        available_extra_power_units: 8,
        residual_buffer_slot: "s.hub:residual",
        observed_stall_ticks: 5,
        current_tick: 50,
        rule: &rule,
    };
    assert!(matches!(
        ledger.execute_authorized_substitution_and_start_v1(&bad_gen),
        Err(E::OwnerGenerationRotated { .. })
    ));
    assert_eq!(ledger.source_lot_balances["lot.src.1"], 30);

    let ok_in = ExecuteAuthorizedSubstitutionInputV1 {
        request_id: "req.ok.1",
        current_owner_generation: 3,
        ..bad_gen
    };
    let rec = ledger
        .execute_authorized_substitution_and_start_v1(&ok_in)
        .unwrap();
    let conv = rec.conversion_settlement.as_ref().unwrap();
    assert_eq!(
        conv.source_converted_base_qty + conv.explicit_loss_qty + conv.residual_retained_qty,
        conv.source_debited_total_qty
    );
    assert_eq!(ledger.source_lot_balances["lot.src.1"], 5);
    assert_eq!(ledger.site_residual_buffers["s.hub:residual"], 3);
    assert_eq!(ledger.target_slot_balances["s.hub:copper_feed"], 10);
    let over_offer = ExecuteAuthorizedSubstitutionInputV1 {
        request_id: "req.over",
        offered_source_lot_qty: 25,
        ..ok_in
    };
    assert!(matches!(
        ledger.execute_authorized_substitution_and_start_v1(&over_offer),
        Err(E::InsufficientSourceLot { .. })
    ));

    let mut causal_rule = rule.clone();
    causal_rule.causal_impact_changed = true;
    let causal_in = ExecuteAuthorizedSubstitutionInputV1 {
        request_id: "req.causal.reject",
        rule: &causal_rule,
        ..ok_in
    };
    assert!(matches!(
        ledger.execute_authorized_substitution_and_start_v1(&causal_in),
        Err(E::CausalChangeRejectedInConservativeMode { .. })
    ));

    for _ in 0..9 {
        ledger.record_settled_recipe_cycle_on_lineage_v1(
            "fac.smelt.1",
            "factory.smelter.mk1",
            "recipe.smelt_iron.v1",
            "fam.iron_smelt",
            "feedstock",
        );
    }
    let prod = FactoryProductionState {
        same_recipe_repeat_count: 9,
        ..FactoryProductionState::default()
    };
    let c1 = cut_in(
        "cut.1",
        "recipe.smelt_iron.v1",
        "recipe.smelt_iron.v2",
        RecipeLifecycleCutoverStateV1::Retiring,
    );
    let (prod_v2, rec1) = ledger
        .apply_same_family_successor_cutover_v1(&prod, &c1)
        .unwrap();
    assert_eq!(rec1.stability_window_after, 4);
    assert!(rec1.inherited_half_window);
    assert_eq!(prod_v2.same_recipe_repeat_count, 4);

    let c2 = cut_in(
        "cut.2",
        "recipe.smelt_iron.v2",
        "recipe.smelt_iron.v3",
        RecipeLifecycleCutoverStateV1::Active,
    );
    let (prod_v3, rec2) = ledger
        .apply_same_family_successor_cutover_v1(&prod_v2, &c2)
        .unwrap();
    assert_eq!(
        (
            rec2.stability_window_after,
            prod_v3.same_recipe_repeat_count
        ),
        (0, 0)
    );
    let (prod_retry, _) = ledger
        .apply_same_family_successor_cutover_v1(&prod_v3, &c1)
        .unwrap();
    assert_eq!(prod_retry.same_recipe_repeat_count, 0);
}

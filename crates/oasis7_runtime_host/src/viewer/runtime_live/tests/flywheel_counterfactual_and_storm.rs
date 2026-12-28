use crate::viewer::runtime_live::flywheel_cliffhanger_relief::build_async_relief_echoes;
use crate::viewer::runtime_live::flywheel_counterfactual_context::build_counterfactual_outcome_context;
use oasis7_agent_api::spatial_beacon::{
    CrisisInstanceV2, CrisisRuleModifier, EscrowBeaconSide, EscrowBeaconStatus,
    EscrowSettlementCurrency, FragmentMaterialKind, SiteBeaconFulfilledReceiptV1,
    SiteFragmentEnvironmentBindingV1, SpatialBeaconRegistryV1, SpatialCrisisAnchor,
    SpatialCrisisStatusV2,
};
use oasis7_agent_api::standing_policy::{
    PolicyHardGuardrails, StandingPolicyStatusV1, StandingPolicyStopConditionV1,
    StandingPolicyStopKindV1, StandingPolicyTargetScopeV1, StandingPolicyV1,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_world_gameplay_projection::outcome_dispatch::{
    OutcomeDispatchInputV1, derive_outcome_dispatch,
};
use oasis7_world_gameplay_projection::preflight_intent_echo::RiskPosturePresetV1;
use oasis7_world_state::{MaterialLedgerId, MaterialStack, WorldState};

const DEFAULT_GUARDRAILS: PolicyHardGuardrails = PolicyHardGuardrails {
    electricity_floor: 10,
    max_batch_per_job: 4,
    max_transit_loss_bps: 500,
    min_durability_ppm: 200_000,
};

fn make_policy(guardrails: PolicyHardGuardrails) -> StandingPolicyV1 {
    StandingPolicyV1 {
        schema_version: 1,
        world_id: "world-1".into(),
        owner_id: "player-1".into(),
        agent_id: "agent-1".into(),
        policy_id: "pol-cf-1".into(),
        revision: 1,
        bound_grant_id: "grant-1".into(),
        grant_source: "owner_direct".into(),
        bound_grant_revision: 1,
        target_scope: StandingPolicyTargetScopeV1 {
            object_id: "site-1".into(),
            allowed_action_kinds: vec!["ScheduleRecipe".into()],
            recipe_id: Some("refine_iron_ingot".into()),
        },
        stop_condition: StandingPolicyStopConditionV1 {
            kind: StandingPolicyStopKindV1::CompletedCycles,
            cap: 5,
            target_material_kind: Some("iron_ingot".into()),
        },
        guardrails,
        status: StandingPolicyStatusV1::Active,
        settled_progress: 1,
        in_flight_reserved_progress: 0,
        last_submitted_request: None,
        created_at_tick: 1,
        updated_at_tick: 1,
        last_event_seq: 1,
    }
}

#[test]
fn active_standing_policy_emits_policy_credit_and_sprint_posture_tradeoff() {
    let state = WorldState::default();
    let policy = make_policy(PolicyHardGuardrails {
        electricity_floor: 5,
        max_batch_per_job: 8,
        max_transit_loss_bps: 1_000,
        min_durability_ppm: 100_000,
    });
    let ctx = build_counterfactual_outcome_context(
        &state,
        "agent-1",
        6,
        std::slice::from_ref(&policy),
        policy.guardrails,
        DEFAULT_GUARDRAILS,
        true,
        &[],
        false,
    );
    assert_eq!(ctx.risk_posture, RiskPosturePresetV1::SprintToCap);
    assert!(ctx.unguarded_baseline.is_some());
    assert_eq!(ctx.electricity_transfer_or_build_threshold, Some(10));

    let stacks = vec![MaterialStack::new("iron_ingot", 2)];
    let refs = vec!["recipe_receipt:7".to_string()];
    let dispatch = derive_outcome_dispatch(&OutcomeDispatchInputV1 {
        receipt_id: "recipe_receipt:7",
        evaluated_at_world_revision: 10,
        net_outcome_stacks: &stacks,
        electricity_net_delta: 0,
        settled_receipt_refs: &refs,
        risk_posture: ctx.risk_posture,
        active_guardrails: policy.guardrails,
        subsurface_pocket_revealed: false,
        crisis_window_weathered: ctx.crisis_window_weathered,
        beacon_relief_fulfilled: false,
        guardrail_halted_before_collapse: true,
        output_container_full: ctx.output_container_full,
        output_buffer_held: ctx.output_buffer_held,
        durability_ppm_after: ctx.durability_ppm_after,
        durability_loss_ppm_actual: ctx.durability_loss_ppm_actual,
        electricity_after: 6,
        electricity_transfer_or_build_threshold: ctx.electricity_transfer_or_build_threshold,
        transit_loss_units_actual: 0,
        output_container_used_units: ctx.output_container_used_units,
        output_container_capacity_units: ctx.output_container_capacity_units,
        unguarded_baseline: ctx.unguarded_baseline,
    });
    let json = serde_json::to_value(&dispatch).expect("serialize dispatch");
    assert!(
        json["policy_credit"]["preserved_electricity_units"]
            .as_u64()
            .is_some_and(|v| v > 0)
    );
    assert!(json["posture_tradeoff"].is_object());
}

#[test]
fn micro_depot_site_maps_chunk_anchor_to_crisis_context_tag() {
    let mut state = WorldState::default();
    let chunk = ChunkCoord { x: 2, y: -1, z: 0 };
    let mut reg = SpatialBeaconRegistryV1::default();
    reg.site_environments.insert(
        "site.depot".into(),
        SiteFragmentEnvironmentBindingV1 {
            site_id: "site.depot".into(),
            location_id: "loc.depot".into(),
            fragment_id: None,
            material: FragmentMaterialKind::Metal,
            chunk_coord: chunk,
            is_micro_depot: true,
            manifest_version: 1,
        },
    );
    let mut crisis = CrisisInstanceV2::new_checked(
        "crisis-storm-1",
        "dust_storm",
        2,
        SpatialCrisisAnchor::Chunk(chunk),
        10,
        1,
        11,
        50,
        CrisisRuleModifier::identity(),
        10,
    )
    .expect("valid crisis");
    crisis.status = SpatialCrisisStatusV2::Active;
    reg.spatial_crises_v2
        .insert(crisis.crisis_id.clone(), crisis);
    reg.fulfill_receipts_by_request.insert(
        "req-fill-1".into(),
        SiteBeaconFulfilledReceiptV1 {
            receipt_id: "rcpt-fill-1".into(),
            request_id: "req-fill-1".into(),
            beacon_id: "beacon-1".into(),
            site_id: "site.depot".into(),
            location_id: "loc.depot".into(),
            maker_owner_id: "player-1".into(),
            taker_agent_id: "agent-other".into(),
            taker_material_ledger: MaterialLedgerId::agent("agent-other"),
            side: EscrowBeaconSide::SellMaterial,
            material_kind: "iron_ingot".into(),
            filled_qty: 3,
            settlement_currency: EscrowSettlementCurrency::Electricity,
            unit_price_electricity_or_oc: 5,
            total_payment_settled: 15,
            previous_revision: 1,
            new_revision: 2,
            remaining_qty_after: 0,
            locked_escrow_balance_after: 0,
            slot_status_after: EscrowBeaconStatus::Closed,
            conflict_exposure_enrolled: false,
            fulfilled_at_tick: 20,
        },
    );
    state.store_spatial_beacon_registry(&reg);

    let echoes = build_async_relief_echoes(&state, Some("player-1"), Some("agent-1"));
    assert_eq!(echoes.len(), 1);
    assert_eq!(echoes[0]["relief_kind"], "micro_depot_resupply_served");
    assert_eq!(echoes[0]["crisis_context_tag"], "dust_storm");
}

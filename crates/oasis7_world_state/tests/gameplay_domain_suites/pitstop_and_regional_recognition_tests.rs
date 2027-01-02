use oasis7_agent_api::MaterialStack;
use oasis7_agent_api::phase4_playability_escort::Phase4PlayabilityRuleModeV1;
use oasis7_world_state::{FactoryProductionState, FactoryProductionStatus};

use crate::state::industry_transition::factory_service::pause_factory_fields;
use crate::{FactoryProductionSnapshot, MaterialLedgerId, WorldState};
use oasis7_world_state::pitstop_and_regional_recognition::*;

fn sample_running_production(repeat_count: u32) -> FactoryProductionState {
    FactoryProductionState {
        status: FactoryProductionStatus::Running,
        active_jobs: 0,
        current_job_id: None,
        current_recipe_id: None,
        last_started_at: Some(10),
        last_completed_at: Some(18),
        last_blocked_at: None,
        last_resumed_at: Some(10),
        current_blocker_kind: Some("stale_blocker".to_string()),
        current_blocker_detail: Some("cleared on pause".to_string()),
        current_blocker_action_id: None,
        completed_jobs: 6,
        last_completed_recipe_id: Some("recipe.smelter.iron_ingot".to_string()),
        same_recipe_repeat_count: repeat_count,
        last_completed_canonical_snapshot: Some(FactoryProductionSnapshot {
            recipe_id: "recipe.smelter.iron_ingot".to_string(),
            consume: vec![MaterialStack::new("iron_ore", 4)],
            produce: vec![MaterialStack::new("iron_ingot", 3)],
            byproducts: vec![MaterialStack::new("slag", 1)],
            consume_ledger: MaterialLedgerId::Site("site-a".to_string()),
            power_required: 8,
            output_ledger: MaterialLedgerId::Site("site-a".to_string()),
            bottleneck_tags: Vec::new(),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
        }),
    }
}

fn turnaround_input<'a>(
    production_before: &'a FactoryProductionState,
    pre_pause_stability_window: Option<u32>,
    durability_before_ppm: i64,
    parts_consumed: i64,
    settled_at_tick: u64,
    mode: Phase4PlayabilityRuleModeV1,
) -> MaintenanceTurnaroundInputV1<'a> {
    MaintenanceTurnaroundInputV1 {
        factory_id: "factory.smelter.mk1",
        operator_agent_id: "agent-alpha",
        production_before,
        pre_pause_stability_window,
        durability_before_ppm,
        parts_consumed,
        settled_at_tick,
        mode,
    }
}

#[test]
fn legacy_disabled_pause_matches_existing_pause_factory_fields_byte_for_byte() {
    let mut state = WorldState::default();
    assert_eq!(
        world_phase4_playability_rule_mode(&state),
        Phase4PlayabilityRuleModeV1::LegacyDisabled
    );
    state.module_states.insert(
        M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY.to_string(),
        serde_json::to_vec(&RegionalSupplyRecognitionLedgerV1::new(
            Phase4PlayabilityRuleModeV1::ActiveV1,
        ))
        .expect("encode active ledger"),
    );
    assert_eq!(
        world_phase4_playability_rule_mode(&state),
        Phase4PlayabilityRuleModeV1::ActiveV1
    );

    let before = sample_running_production(5);
    let mut expected = before.clone();
    pause_factory_fields(&mut expected);

    let (actual, retained_bps) = pause_factory_production_with_pitstop_mode(
        &before,
        850_000,
        Phase4PlayabilityRuleModeV1::LegacyDisabled,
    );
    assert_eq!(retained_bps, 0);
    assert_eq!(actual, expected);
    assert_eq!(actual.same_recipe_repeat_count, 0);
    assert!(actual.last_completed_recipe_id.is_none());
    assert!(actual.last_completed_canonical_snapshot.is_none());
}

#[test]
fn active_v1_healthy_pitstop_retains_full_stability_window_and_emits_receipt() {
    let before = sample_running_production(5);
    let mode = Phase4PlayabilityRuleModeV1::ActiveV1;

    let (paused, pause_bps) = pause_factory_production_with_pitstop_mode(&before, 300_000, mode);
    assert_eq!(pause_bps, 10_000);
    assert_eq!(paused.status, FactoryProductionStatus::Paused);
    assert_eq!(paused.same_recipe_repeat_count, 5);
    assert_eq!(
        paused.last_completed_recipe_id.as_deref(),
        Some("recipe.smelter.iron_ingot")
    );
    assert!(paused.last_completed_canonical_snapshot.is_some());

    let (after_maintain, durability_after, receipt) = evaluate_maintenance_turnaround_v1(
        &turnaround_input(&paused, Some(5), 300_000, 4, 42, mode),
    )
    .expect("healthy turnaround");
    assert_eq!(durability_after, 400_000);
    assert_eq!(after_maintain.same_recipe_repeat_count, 5);
    assert_eq!(receipt.durability_before_ppm, 300_000);
    assert_eq!(receipt.durability_after_ppm, 400_000);
    assert_eq!(receipt.parts_consumed, 4);
    assert_eq!(receipt.stability_window_before, 5);
    assert_eq!(receipt.stability_window_after, 5);
    assert_eq!(receipt.stability_window_retained_bps, 10_000);
    assert_eq!(receipt.settled_at_tick, 42);
}

#[test]
fn active_v1_warning_and_breakdown_bands_retain_half_or_zero_once_per_pitstop() {
    let before_seven = sample_running_production(7);
    let mode = Phase4PlayabilityRuleModeV1::ActiveV1;

    let (paused_yellow, pause_yellow_bps) =
        pause_factory_production_with_pitstop_mode(&before_seven, 200_000, mode);
    assert_eq!(pause_yellow_bps, 5_000);
    assert_eq!(paused_yellow.same_recipe_repeat_count, 3);
    let (repaused_yellow, _) =
        pause_factory_production_with_pitstop_mode(&paused_yellow, 200_000, mode);
    assert_eq!(repaused_yellow.same_recipe_repeat_count, 3);

    let (after_with_origin, dur_yellow, receipt_yellow) = evaluate_maintenance_turnaround_v1(
        &turnaround_input(&paused_yellow, Some(7), 200_000, 6, 55, mode),
    )
    .expect("yellow paused turnaround with origin");
    assert_eq!(dur_yellow, 350_000);
    assert_eq!(after_with_origin.same_recipe_repeat_count, 3);
    assert!(after_with_origin.last_completed_recipe_id.is_some());
    assert_eq!(receipt_yellow.stability_window_before, 7);
    assert_eq!(receipt_yellow.stability_window_after, 3);
    assert_eq!(receipt_yellow.stability_window_retained_bps, 5_000);

    let (after_no_origin, _, receipt_no_origin) = evaluate_maintenance_turnaround_v1(
        &turnaround_input(&paused_yellow, None, 200_000, 6, 55, mode),
    )
    .expect("yellow paused turnaround without origin");
    assert_eq!(after_no_origin.same_recipe_repeat_count, 3);
    assert_eq!(receipt_no_origin.stability_window_after, 3);

    let before_one = sample_running_production(1);
    let (after_one, _, _) = evaluate_maintenance_turnaround_v1(&turnaround_input(
        &before_one,
        None,
        150_000,
        2,
        56,
        mode,
    ))
    .expect("yellow w=1 turnaround");
    assert_eq!(after_one.same_recipe_repeat_count, 0);
    assert!(after_one.last_completed_recipe_id.is_none());
    assert!(after_one.last_completed_canonical_snapshot.is_none());

    let (after_red, _, receipt_red) = evaluate_maintenance_turnaround_v1(&turnaround_input(
        &before_seven,
        None,
        149_999,
        2,
        60,
        mode,
    ))
    .expect("red turnaround");
    assert_eq!(after_red.same_recipe_repeat_count, 0);
    assert!(after_red.last_completed_recipe_id.is_none());
    assert_eq!(receipt_red.stability_window_retained_bps, 0);

    let (_, clamped_durability, _) = evaluate_maintenance_turnaround_v1(&turnaround_input(
        &before_seven,
        None,
        990_000,
        2,
        61,
        mode,
    ))
    .expect("clamped repair");
    assert_eq!(clamped_durability, 1_000_000);
}

#[test]
fn regional_supply_recognition_enforces_anti_wash_idempotency_and_privacy_redaction() {
    let mut legacy = RegionalSupplyRecognitionLedgerV1::default();
    let sample = RegionalSupplyDownstreamUseInputV1 {
        supply_delivery_id: "delivery-101",
        downstream_completion_id: "recipe-job-88",
        supplier_owner_id: "owner-supplier-a",
        consumer_owner_id: "owner-consumer-b1",
        region_id: "region-belt-1",
        site_id: "site-hub-2",
        epoch: 4,
        supplied_material: "iron_ingot",
        consumed_qty: 2,
        downstream_product_kind: "gear",
        settled_at_tick: 120,
    };
    assert_eq!(
        legacy.record_downstream_supply_use_v1(&sample),
        Err(RegionalSupplyRecognitionError::LegacyDisabled)
    );

    let mut active = RegionalSupplyRecognitionLedgerV1::new(Phase4PlayabilityRuleModeV1::ActiveV1);
    let self_deal = RegionalSupplyDownstreamUseInputV1 {
        consumer_owner_id: "owner-supplier-a",
        ..sample.clone()
    };
    assert_eq!(
        active.record_downstream_supply_use_v1(&self_deal),
        Err(RegionalSupplyRecognitionError::SelfSupplyIneligible {
            owner_id: "owner-supplier-a".to_string()
        })
    );

    let first = active
        .record_downstream_supply_use_v1(&sample)
        .expect("first supply recognition");
    assert_eq!(first.recognition_credit_awarded, 4);
    assert_eq!(first.redacted_echo.cumulative_unique_assisted_count, 1);
    assert!(!first.redacted_echo.issues_ledger_reward);

    let replayed = active
        .record_downstream_supply_use_v1(&sample)
        .expect("idempotent replay");
    assert_eq!(replayed, first);
    assert_eq!(
        active
            .recognition_credit_by_supplier
            .get("owner-supplier-a"),
        Some(&4)
    );

    let duplicate_origin = RegionalSupplyDownstreamUseInputV1 {
        downstream_completion_id: "recipe-job-89",
        ..sample.clone()
    };
    assert!(matches!(
        active.record_downstream_supply_use_v1(&duplicate_origin),
        Err(RegionalSupplyRecognitionError::DuplicateSupplyOriginConsumed { .. })
    ));

    let second_same_pair = RegionalSupplyDownstreamUseInputV1 {
        supply_delivery_id: "delivery-102",
        downstream_completion_id: "recipe-job-90",
        settled_at_tick: 135,
        ..sample.clone()
    };
    let second_receipt = active
        .record_downstream_supply_use_v1(&second_same_pair)
        .expect("second delivery same epoch pair");
    assert_eq!(second_receipt.recognition_credit_awarded, 0);
    assert_eq!(
        second_receipt
            .redacted_echo
            .cumulative_unique_assisted_count,
        1
    );

    let distinct_consumer = RegionalSupplyDownstreamUseInputV1 {
        supply_delivery_id: "delivery-103",
        downstream_completion_id: "recipe-job-95",
        consumer_owner_id: "owner-consumer-b2",
        consumed_qty: 20,
        settled_at_tick: 140,
        ..sample
    };
    let third_receipt = active
        .record_downstream_supply_use_v1(&distinct_consumer)
        .expect("second distinct counterparty");
    assert_eq!(third_receipt.recognition_credit_awarded, 24);
    assert_eq!(
        third_receipt.redacted_echo.cumulative_unique_assisted_count,
        2
    );
    assert_eq!(
        active
            .recognition_credit_by_supplier
            .get("owner-supplier-a"),
        Some(&28)
    );

    let serialized = serde_json::to_string(&active).expect("serialize ledger");
    assert!(
        !serialized.contains("owner-consumer-b1") && !serialized.contains("owner-consumer-b2"),
        "serialized recognition ledger leaked raw consumer identity: {serialized}"
    );
}

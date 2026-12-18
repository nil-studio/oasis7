use super::*;
use oasis7_agent_api::dilemma_projection::PipelineFourStateKindV1;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::gameplay_state::StarterOcClaimState;
use oasis7_world_state::{
    AgentCell, AgentState, FactoryBuildJobState, FactoryModuleSpec, MaterialStack,
    MaterialTransferReceiptV1, MaterialTransitJobState, RecipeCompletionReceiptV1, RecipeJobState,
};

fn sample_cell(agent_id: &str) -> AgentCell {
    AgentCell::new(AgentState::new(agent_id, GeoPos::new(0, 0, 0)), 0)
}

#[test]
fn starter_folding_foregrounds_materials_and_elevates_consumed_secondary_metrics() {
    let mut state = WorldState::default();
    state.starter_oc_claims.insert(
        "agent-1".into(),
        StarterOcClaimState {
            agent_id: "agent-1".into(),
            player_id: "player-1".into(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    let mut cell = sample_cell("agent-1");
    cell.state
        .resources
        .set(ResourceKind::Electricity, 34)
        .unwrap();
    cell.state.resources.set(ResourceKind::Data, 0).unwrap();
    state.agents.insert("agent-1".into(), cell);
    let mut ledger_map = BTreeMap::new();
    ledger_map.insert("iron_ore".to_string(), 12);
    ledger_map.insert("smelter_slag".to_string(), 3);
    state
        .material_ledgers
        .insert(MaterialLedgerId::agent("agent-1"), ledger_map);

    // Default starter session with no secondary-consuming candidate collapses drawer.
    let collapsed = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        state: &state,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-1"),
        controlled_agent_id: Some("agent-1"),
        is_starter_session: true,
        selected_candidate_consumes: &[],
        delegation_authorizations: &[],
        standing_policies: &[],
        retained_domain_events: &[],
        requester_transit_job_ids: &[],
    });
    assert!(collapsed.starter_folding_active);
    assert_eq!(collapsed.owner_electricity, 34);
    assert_eq!(collapsed.foreground_materials.len(), 2);
    assert!(
        collapsed
            .foreground_materials
            .iter()
            .any(|m| m.kind == "smelter_slag" && m.is_byproduct)
    );
    assert!(collapsed.secondary_drawer_default_collapsed);
    assert!(collapsed.elevated_metric_ids.is_empty());

    // Candidate consuming DataResource elevates `data_resource` and opens drawer.
    let elevated = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        state: &state,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-1"),
        controlled_agent_id: Some("agent-1"),
        is_starter_session: true,
        selected_candidate_consumes: &[SecondaryMetricKindV1::DataResource],
        delegation_authorizations: &[],
        standing_policies: &[],
        retained_domain_events: &[],
        requester_transit_job_ids: &[],
    });
    assert!(!elevated.secondary_drawer_default_collapsed);
    assert_eq!(elevated.elevated_metric_ids, vec!["data_resource"]);

    // Non-owner / spectator must not leak restricted claim deficit or agent balances.
    let unauthorized = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        state: &state,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-2"),
        controlled_agent_id: Some("agent-1"),
        is_starter_session: true,
        selected_candidate_consumes: &[],
        delegation_authorizations: &[],
        standing_policies: &[],
        retained_domain_events: &[],
        requester_transit_job_ids: &[],
    });
    assert_eq!(unauthorized.owner_electricity, 0);
    assert!(unauthorized.foreground_materials.is_empty());
    assert!(unauthorized.elevated_metric_ids.is_empty());
}

#[test]
fn pipeline_summary_projects_real_world_state_entries_and_filters_resumed_failure_dispositions() {
    let mut state = WorldState::default();
    state.starter_oc_claims.insert(
        "agent-1".into(),
        StarterOcClaimState {
            agent_id: "agent-1".into(),
            player_id: "player-1".into(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    state
        .agents
        .insert("agent-1".into(), sample_cell("agent-1"));
    let spec = FactoryModuleSpec {
        factory_id: "fac-1".into(),
        display_name: "Smelter".into(),
        tier: 1,
        tags: vec![],
        build_cost: vec![],
        build_time_ticks: 2,
        base_power_draw: 1,
        recipe_slots: 1,
        throughput_bps: 10_000,
        maintenance_per_tick: 0,
    };
    state
        .apply_domain_event(
            &DomainEvent::FactoryBuilt {
                job_id: 90,
                builder_agent_id: "agent-1".into(),
                site_id: "site-1".into(),
                spec: spec.clone(),
            },
            1,
        )
        .unwrap();
    state.pending_factory_builds.insert(
        1,
        FactoryBuildJobState {
            job_id: 1,
            builder_agent_id: "agent-1".into(),
            site_id: "site-1".into(),
            spec,
            consume_ledger: MaterialLedgerId::agent("agent-1"),
            ready_at: 10,
            contract_version: 1,
            site_authority_revision: None,
            site_location_id: None,
            location_anchor_revision: None,
            construction_power_obligation: None,
        },
    );
    state.pending_recipe_jobs.insert(
        2,
        RecipeJobState {
            industrial_root_ref: None,
            emergency_power_world_binding: None,
            committed_recipe_origin: None,
            job_id: 2,
            requester_agent_id: "agent-1".into(),
            factory_id: "fac-1".into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            accepted_batches: 1,
            consume: vec![],
            produce: vec![MaterialStack {
                kind: "iron_ingot".into(),
                amount: 2,
            }],
            byproducts: vec![],
            power_required: 4,
            power_owner_agent_id: Some("agent-1".into()),
            duration_ticks: 3,
            consume_ledger: MaterialLedgerId::agent("agent-1"),
            output_ledger: MaterialLedgerId::agent("agent-1"),
            bottleneck_tags: vec![],
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
            ready_at: 12,
        },
    );
    state.pending_material_transits.insert(
        3,
        MaterialTransitJobState {
            job_id: 3,
            requester_agent_id: "agent-1".into(),
            from_ledger: MaterialLedgerId::agent("agent-1"),
            to_ledger: MaterialLedgerId::Factory("fac-1".into()),
            kind: "iron_ore".into(),
            amount: 4,
            distance_km: 1,
            loss_bps: 0,
            priority: Default::default(),
            route_id: None,
            path_id: None,
            route_ids: vec![],
            tariff_electricity_total: 1,
            reroute_count: 0,
            ready_at: 11,
        },
    );
    state.recipe_completion_receipts.insert(
        4,
        RecipeCompletionReceiptV1 {
            committed_recipe_origin: None,
            job_id: 4,
            requester_agent_id: "agent-1".into(),
            factory_id: "fac-1".into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            accepted_batches: 1,
            produce: vec![MaterialStack {
                kind: "iron_ingot".into(),
                amount: 2,
            }],
            byproducts: vec![],
            output_ledger: MaterialLedgerId::agent("agent-1"),
            bottleneck_tags: vec![],
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        },
    );
    state.direct_material_transfer_receipts.insert(
        5,
        MaterialTransferReceiptV1 {
            transfer_id: 5,
            requester_agent_id: "agent-1".into(),
            from_ledger: MaterialLedgerId::agent("agent-1"),
            to_ledger: MaterialLedgerId::Factory("fac-1".into()),
            kind: "iron_ore".into(),
            amount: 4,
            distance_km: 0,
            priority: Default::default(),
            route_id: None,
        },
    );

    // Insert a historical failure disposition while factory has already resumed (`current_blocker_kind == None`).
    state.factory_production_failure_dispositions.insert(
        88,
        FactoryProductionFailureDispositionV1 {
            action_id: 88,
            requester_agent_id: "agent-1".into(),
            factory_id: "fac-1".into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            blocker_kind: "product_validation_rejected".into(),
            blocker_detail: "Stale historical validation failure".into(),
            disposition_kind: "sunk".into(),
            consumed_inputs: vec![],
            lost_inputs: vec![],
            consumed_power: 0,
            lost_power: 0,
            next_action: "inspect".into(),
            next_recheck: None,
        },
    );

    let view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        state: &state,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-1"),
        controlled_agent_id: Some("agent-1"),
        is_starter_session: true,
        selected_candidate_consumes: &[],
        delegation_authorizations: &[],
        standing_policies: &[],
        retained_domain_events: &[],
        requester_transit_job_ids: &[],
    });
    assert_eq!(view.pipeline_summary.total_entries, 5);
    let executing = view
        .pipeline_summary
        .stages
        .iter()
        .find(|s| s.stage == PipelineFourStateKindV1::Executing)
        .unwrap();
    assert_eq!(executing.count, 3);
    let output_ready = view
        .pipeline_summary
        .stages
        .iter()
        .find(|s| s.stage == PipelineFourStateKindV1::OutputReady)
        .unwrap();
    assert_eq!(output_ready.count, 2);
    assert!(output_ready.entries.iter().all(|e| e.receipt_id.is_some()));
    let blocked = view
        .pipeline_summary
        .stages
        .iter()
        .find(|s| s.stage == PipelineFourStateKindV1::BlockedNeedsDecision)
        .unwrap();
    assert_eq!(blocked.count, 0);
}

#[test]
fn settled_transit_attributes_to_shipment_requester_not_route_tariff_recipient() {
    use oasis7_world_state::LogisticsSettlementReceiptV1;

    let mut state = WorldState::default();
    for (aid, pid) in [("agent-1", "player-1"), ("route-owner", "player-2")] {
        state.starter_oc_claims.insert(
            aid.into(),
            StarterOcClaimState {
                agent_id: aid.into(),
                player_id: pid.into(),
                public_key: None,
                amount: 1,
                claimed_at: 0,
                source_treasury_bucket_id: None,
            },
        );
        state.agents.insert(aid.into(), sample_cell(aid));
    }
    state.settled_logistics_transit_ids.insert(77);
    let mut payouts = BTreeMap::new();
    payouts.insert("route-owner".to_string(), 3);
    state.logistics_settlement_receipts.insert(
        77,
        LogisticsSettlementReceiptV1 {
            job_id: 77,
            path_id: None,
            route_ids: vec!["route-1".into()],
            tariff_electricity_total: 3,
            owner_payouts: payouts,
            governance_tax_electricity: 0,
        },
    );
    let retained = vec![(
        14,
        DomainEvent::MaterialTransitCompleted {
            job_id: 77,
            requester_agent_id: "agent-1".into(),
            from_ledger: MaterialLedgerId::agent("agent-1"),
            to_ledger: MaterialLedgerId::Factory("fac-1".into()),
            kind: "iron_ore".into(),
            sent_amount: 6,
            received_amount: 6,
            loss_amount: 0,
            distance_km: 1,
            priority: Default::default(),
            route_id: Some("route-1".into()),
            path_id: None,
            route_ids: vec!["route-1".into()],
            tariff_electricity_total: 3,
            reroute_count: 0,
        },
    )];

    let requester_view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        state: &state,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-1"),
        controlled_agent_id: Some("agent-1"),
        is_starter_session: true,
        selected_candidate_consumes: &[],
        delegation_authorizations: &[],
        standing_policies: &[],
        retained_domain_events: &retained,
        requester_transit_job_ids: &[],
    });
    let req_ready = requester_view
        .pipeline_summary
        .stages
        .iter()
        .find(|s| s.stage == PipelineFourStateKindV1::OutputReady)
        .unwrap();
    assert_eq!(req_ready.count, 1);

    let route_owner_view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        state: &state,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-2"),
        controlled_agent_id: Some("route-owner"),
        is_starter_session: true,
        selected_candidate_consumes: &[],
        delegation_authorizations: &[],
        standing_policies: &[],
        retained_domain_events: &retained,
        requester_transit_job_ids: &[],
    });
    let owner_ready = route_owner_view
        .pipeline_summary
        .stages
        .iter()
        .find(|s| s.stage == PipelineFourStateKindV1::OutputReady)
        .unwrap();
    assert_eq!(owner_ready.count, 0);
}

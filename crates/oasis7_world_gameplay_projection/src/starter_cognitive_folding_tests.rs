use super::*;
use oasis7_agent_api::dilemma_projection::PipelineFourStateKindV1;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::LogisticsSettlementReceiptV1;
use oasis7_world_state::gameplay_state::StarterOcClaimState;
use oasis7_world_state::{
    AgentCell, AgentState, FactoryBuildJobState, FactoryModuleSpec, MaterialStack,
    MaterialTransferReceiptV1, MaterialTransitJobState, RecipeCompletionReceiptV1, RecipeJobState,
};

fn sample_cell(agent_id: &str) -> AgentCell {
    AgentCell::new(AgentState::new(agent_id, GeoPos::new(0, 0, 0)), 0)
}

fn base_folding_input<'a>(
    state: &'a WorldState,
    caller_owner_id: &'a str,
    controlled_agent_id: &'a str,
) -> StarterCognitiveFoldingInputV1<'a> {
    StarterCognitiveFoldingInputV1 {
        state,
        authoritative_live_owner_id: None,
        caller_owner_id: Some(caller_owner_id),
        controlled_agent_id: Some(controlled_agent_id),
        is_starter_session: true,
        selected_candidate_consumes: &[],
        delegation_authorizations: &[],
        standing_policies: &[],
        committed_receipts: &[],
        retained_domain_events: &[],
        requester_transit_job_ids: &[],
    }
}

fn register_starter_owner(state: &mut WorldState, agent_id: &str, player_id: &str) {
    state.starter_oc_claims.insert(
        agent_id.into(),
        StarterOcClaimState {
            agent_id: agent_id.into(),
            player_id: player_id.into(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    state.agents.insert(agent_id.into(), sample_cell(agent_id));
}

#[test]
fn starter_folding_foregrounds_materials_and_elevates_consumed_secondary_metrics() {
    let mut state = WorldState::default();
    register_starter_owner(&mut state, "agent-1", "player-1");
    let cell = state.agents.get_mut("agent-1").unwrap();
    cell.state
        .resources
        .set(ResourceKind::Electricity, 34)
        .unwrap();
    cell.state.resources.set(ResourceKind::Data, 0).unwrap();
    state.material_ledgers.insert(
        MaterialLedgerId::agent("agent-1"),
        BTreeMap::from([
            ("iron_ore".to_string(), 12),
            ("smelter_slag".to_string(), 3),
        ]),
    );
    let collapsed =
        build_starter_cognitive_folding_view(&base_folding_input(&state, "player-1", "agent-1"));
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
    let elevated = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        selected_candidate_consumes: &[SecondaryMetricKindV1::DataResource],
        ..base_folding_input(&state, "player-1", "agent-1")
    });
    assert!(!elevated.secondary_drawer_default_collapsed);
    assert_eq!(elevated.elevated_metric_ids, vec!["data_resource"]);
    let owned_claim: oasis7_world_state::AgentClaimState =
        serde_json::from_value(serde_json::json!({
            "target_agent_id": "agent-claimed-2",
            "claim_owner_id": "agent-1",
            "delinquent_since_epoch": 3
        }))
        .unwrap();
    state
        .agent_claims
        .insert("agent-claimed-2".into(), owned_claim);
    let grace_view =
        build_starter_cognitive_folding_view(&base_folding_input(&state, "player-1", "agent-1"));
    assert!(!grace_view.secondary_drawer_default_collapsed);
    assert_eq!(grace_view.elevated_metric_ids, vec!["liquid_oc"]);
    state.agent_claims.clear();
    state.time = 200;
    state.agents.get_mut("agent-1").unwrap().intent = Some(crate::dilemma_inbox::test_intent(
        "agent-1", "player-1", "fac-1", 4,
    ));
    let unrelated_only = [crate::dilemma_inbox::test_auth_for(
        "player-1",
        "agent-1",
        "g-other",
        "fac-other",
        50,
        0,
        true,
    )];
    let unrelated_view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        delegation_authorizations: &unrelated_only,
        ..base_folding_input(&state, "player-1", "agent-1")
    });
    assert!(unrelated_view.elevated_metric_ids.is_empty());
    let bound_revoked = [crate::dilemma_inbox::test_auth_for(
        "player-1", "agent-1", "g-fac1", "fac-1", 50, 0, true,
    )];
    let intent_grant_view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        delegation_authorizations: &bound_revoked,
        ..base_folding_input(&state, "player-1", "agent-1")
    });
    assert_eq!(
        intent_grant_view.elevated_metric_ids,
        vec!["capability_grant_budget"]
    );
    let unauthorized =
        build_starter_cognitive_folding_view(&base_folding_input(&state, "player-2", "agent-1"));
    assert_eq!(unauthorized.owner_electricity, 0);
    assert!(unauthorized.foreground_materials.is_empty());
    assert!(unauthorized.elevated_metric_ids.is_empty());
}

#[test]
fn pipeline_summary_projects_stages_and_excludes_consumed_outputs_and_resumed_failures() {
    let mut state = WorldState::default();
    register_starter_owner(&mut state, "agent-1", "player-1");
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
    let mk_build = |job_id: u64, factory_id: &str, ready_at: u64| FactoryBuildJobState {
        job_id,
        builder_agent_id: "agent-1".into(),
        site_id: "site-1".into(),
        spec: FactoryModuleSpec {
            factory_id: factory_id.into(),
            ..spec.clone()
        },
        consume_ledger: MaterialLedgerId::agent("agent-1"),
        ready_at,
        contract_version: 1,
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_obligation: None,
    };
    state
        .pending_factory_builds
        .insert(90, mk_build(90, "fac-1", 1));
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
    state.material_ledgers.insert(
        MaterialLedgerId::agent("agent-1"),
        BTreeMap::from([("iron_ingot".to_string(), 2)]),
    );
    state.material_ledgers.insert(
        MaterialLedgerId::Factory("fac-1".into()),
        BTreeMap::from([("iron_ore".to_string(), 4)]),
    );
    state
        .pending_factory_builds
        .insert(1, mk_build(1, "fac-2", 10));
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
            produce: vec![MaterialStack::new("iron_ingot", 2)],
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
    // Job 4 output (2 iron_ingot) is still present; job 39 output (5 copper_wire) was fully consumed.
    state.recipe_completion_receipts.insert(
        4,
        RecipeCompletionReceiptV1 {
            job_id: 4,
            requester_agent_id: "agent-1".into(),
            factory_id: "fac-1".into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            accepted_batches: 1,
            produce: vec![MaterialStack::new("iron_ingot", 2)],
            output_ledger: MaterialLedgerId::agent("agent-1"),
            ..Default::default()
        },
    );
    state.recipe_completion_receipts.insert(
        39,
        RecipeCompletionReceiptV1 {
            job_id: 39,
            requester_agent_id: "agent-1".into(),
            factory_id: "fac-1".into(),
            recipe_id: "recipe.smelter.copper_wire".into(),
            accepted_batches: 1,
            produce: vec![MaterialStack::new("copper_wire", 5)],
            output_ledger: MaterialLedgerId::agent("agent-1"),
            ..Default::default()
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
    let stage_of = |v: &StarterCognitiveFoldingViewV1, kind: PipelineFourStateKindV1| {
        v.pipeline_summary
            .stages
            .iter()
            .find(|s| s.stage == kind)
            .unwrap()
            .clone()
    };
    let view =
        build_starter_cognitive_folding_view(&base_folding_input(&state, "player-1", "agent-1"));
    assert_eq!(view.pipeline_summary.total_entries, 5);
    assert_eq!(stage_of(&view, PipelineFourStateKindV1::Executing).count, 3);
    let output_ready = stage_of(&view, PipelineFourStateKindV1::OutputReady);
    assert_eq!(output_ready.count, 2);
    assert!(
        output_ready
            .entries
            .iter()
            .all(|e| e.receipt_id.is_some() && e.entry_id != "settled_recipe:39")
    );
    assert_eq!(
        stage_of(&view, PipelineFourStateKindV1::BlockedNeedsDecision).count,
        0
    );

    register_starter_owner(&mut state, "route-owner", "player-2");
    state.material_ledgers.insert(
        MaterialLedgerId::Factory("fac-1".into()),
        BTreeMap::from([("iron_ore".into(), 10)]),
    );
    state.settled_logistics_transit_ids.insert(77);
    state.logistics_settlement_receipts.insert(
        77,
        LogisticsSettlementReceiptV1 {
            job_id: 77,
            path_id: None,
            route_ids: vec!["route-1".into()],
            tariff_electricity_total: 3,
            owner_payouts: BTreeMap::from([("route-owner".into(), 3)]),
            governance_tax_electricity: 0,
        },
    );
    let retained = [(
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
    let req_view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        retained_domain_events: &retained,
        ..base_folding_input(&state, "player-1", "agent-1")
    });
    assert_eq!(
        stage_of(&req_view, PipelineFourStateKindV1::OutputReady).count,
        3
    );
    let owner_view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
        retained_domain_events: &retained,
        ..base_folding_input(&state, "player-2", "route-owner")
    });
    assert_eq!(
        stage_of(&owner_view, PipelineFourStateKindV1::OutputReady).count,
        0
    );
}

#[test]
#[allow(clippy::needless_update)]
fn starter_folding_reads_canonical_owner_account_without_agent_id_balance_fallback() {
    let mut state = WorldState::default();
    let pk_hex = "11".repeat(32);
    let canonical_acct = format!("oc:pk:{pk_hex}");
    state.starter_oc_claims.insert(
        "agent-1".into(),
        StarterOcClaimState {
            agent_id: "agent-1".into(),
            player_id: "player-1".into(),
            public_key: Some(pk_hex),
            amount: 1_000_000_000,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    state
        .agents
        .insert("agent-1".into(), sample_cell("agent-1"));
    // Unmigrated agent_id island entry must never be dual-read when canonical owner account is absent.
    state.main_token_balances.insert(
        "agent-1".into(),
        oasis7_world_state::MainTokenAccountBalance {
            account_id: "agent-1".into(),
            liquid_balance: 999_000_000_000,
            vested_balance: 0,
            restricted_starter_claim_balance: 888_000_000_000,
            ..Default::default()
        },
    );
    let owned_delinquent: oasis7_world_state::AgentClaimState =
        serde_json::from_value(serde_json::json!({
            "target_agent_id": "agent-claimed-2",
            "claim_owner_id": "agent-1",
            "owner_account_id": canonical_acct,
            "delinquent_since_epoch": 2
        }))
        .unwrap();
    state
        .agent_claims
        .insert("agent-claimed-2".into(), owned_delinquent);

    let without_canonical_balance =
        build_starter_cognitive_folding_view(&base_folding_input(&state, "player-1", "agent-1"));
    // Because agent-1 island balance is ignored, liquid_oc_balance == 0 triggers delinquent grace elevation.
    assert_eq!(
        without_canonical_balance.elevated_metric_ids,
        vec!["liquid_oc"]
    );

    state.main_token_balances.insert(
        canonical_acct.clone(),
        oasis7_world_state::MainTokenAccountBalance {
            account_id: canonical_acct,
            liquid_balance: 25_000_000_000,
            vested_balance: 0,
            restricted_starter_claim_balance: 125_000_000_000,
            ..Default::default()
        },
    );
    let with_canonical_balance =
        build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
            selected_candidate_consumes: &[
                SecondaryMetricKindV1::LiquidOc,
                SecondaryMetricKindV1::RestrictedSlot1Claim,
            ],
            ..base_folding_input(&state, "player-1", "agent-1")
        });
    let liquid_metric = with_canonical_balance
        .secondary_metrics
        .iter()
        .find(|m| m.metric_id == "liquid_oc")
        .expect("liquid_oc metric");
    let claim_metric = with_canonical_balance
        .secondary_metrics
        .iter()
        .find(|m| m.metric_id == "restricted_slot_1_claim")
        .expect("restricted_slot_1_claim metric");
    assert_eq!(liquid_metric.current_value, 25_000_000_000);
    assert_eq!(claim_metric.current_value, 125_000_000_000);
}

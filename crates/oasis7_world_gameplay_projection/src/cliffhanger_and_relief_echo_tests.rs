use super::*;
use crate::outcome_dispatch::BANNED_ANTHROPOMORPHIC_TERMS;
use oasis7_agent_api::spatial_beacon::{
    CrisisRuleModifier, EscrowBeaconSide, EscrowBeaconStatus, EscrowSettlementCurrency,
};
use oasis7_agent_api::standing_policy::{
    PolicyHardGuardrails, STANDING_POLICY_SCHEMA_VERSION, StandingPolicyStopConditionV1,
    StandingPolicyStopKindV1, StandingPolicyTargetScopeV1,
};
use oasis7_agent_api::world_action::{GeoPos, MaterialLedgerId, ResourceKind};
use oasis7_world_state::gameplay_state::StarterOcClaimState;
use oasis7_world_state::{AgentCell, AgentState, RecipeJobState};

fn sample_state_with_owner(agent_id: &str, owner_id: &str) -> WorldState {
    let mut state = WorldState::default();
    let mut agent = AgentState::new(agent_id, GeoPos::new(0, 0, 0));
    agent
        .resources
        .set(ResourceKind::Electricity, 100)
        .expect("set electricity");
    state
        .agents
        .insert(agent_id.to_string(), AgentCell::new(agent, 0));
    state.starter_oc_claims.insert(
        agent_id.to_string(),
        StarterOcClaimState {
            agent_id: agent_id.to_string(),
            player_id: owner_id.to_string(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    state
}

fn add_recipe_job(
    state: &mut WorldState,
    job_id: u64,
    agent_id: &str,
    recipe_id: &str,
    duration_ticks: u32,
    ready_at: u64,
) {
    state.pending_recipe_jobs.insert(
        job_id,
        RecipeJobState {
            industrial_root_ref: None,
            emergency_power_world_binding: None,
            committed_recipe_origin: None,
            job_id,
            requester_agent_id: agent_id.to_string(),
            factory_id: "factory-1".to_string(),
            recipe_id: recipe_id.to_string(),
            accepted_batches: 1,
            consume: Vec::new(),
            produce: Vec::new(),
            byproducts: Vec::new(),
            power_required: 1,
            power_owner_agent_id: Some(agent_id.to_string()),
            duration_ticks,
            consume_ledger: MaterialLedgerId::agent(agent_id),
            output_ledger: MaterialLedgerId::agent(agent_id),
            bottleneck_tags: Vec::new(),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
            ready_at,
        },
    );
}

fn sample_standing_policy(
    owner_id: &str,
    agent_id: &str,
    policy_id: &str,
    status: StandingPolicyStatusV1,
    settled_progress: u64,
    cap: u64,
) -> StandingPolicyV1 {
    StandingPolicyV1 {
        schema_version: STANDING_POLICY_SCHEMA_VERSION,
        world_id: "w1".into(),
        owner_id: owner_id.into(),
        agent_id: agent_id.into(),
        policy_id: policy_id.into(),
        revision: 1,
        bound_grant_id: "grant-1".into(),
        grant_source: format!("starter_claim:{agent_id}:0"),
        bound_grant_revision: 1,
        target_scope: StandingPolicyTargetScopeV1 {
            object_id: "factory-1".into(),
            allowed_action_kinds: vec!["ScheduleRecipe".into()],
            recipe_id: Some("refine_iron_ingot".into()),
        },
        stop_condition: StandingPolicyStopConditionV1 {
            kind: StandingPolicyStopKindV1::CumulativeOutputUnits,
            cap,
            target_material_kind: Some("iron_ingot".into()),
        },
        guardrails: PolicyHardGuardrails {
            electricity_floor: 10,
            max_batch_per_job: 4,
            max_transit_loss_bps: 500,
            min_durability_ppm: 200_000,
        },
        status,
        settled_progress,
        in_flight_reserved_progress: 0,
        last_submitted_request: None,
        created_at_tick: 1,
        updated_at_tick: 5,
        last_event_seq: 10,
    }
}

fn assert_no_banned_anthropomorphic_terms(text: &LocalizedEchoTextV1) {
    for banned in BANNED_ANTHROPOMORPHIC_TERMS {
        assert!(
            !text.zh_cn.contains(banned),
            "zh_cn contains banned term `{banned}`: {}",
            text.zh_cn
        );
        assert!(
            !text.en_us.to_ascii_lowercase().contains(banned),
            "en_us contains banned term `{banned}`: {}",
            text.en_us
        );
    }
}

#[test]
fn cliffhanger_exact_progress_window_boundaries() {
    let mut state = sample_state_with_owner("agent-1", "owner-1");
    add_recipe_job(&mut state, 10, "agent-1", "refine_iron_ingot", 100, 100);

    for (tick, expected_bps) in [
        (0, None),
        (69, None),
        (70, Some(7_000)),
        (95, Some(9_500)),
        (96, None),
        (100, None),
        (120, None),
    ] {
        let view = derive_next_dispatch_cliffhanger(&NextDispatchCliffhangerInputV1 {
            state: &state,
            evaluated_at_world_revision: 42,
            current_tick: tick,
            authoritative_live_owner_id: None,
            caller_owner_id: Some("owner-1"),
            controlled_agent_id: Some("agent-1"),
            standing_policies: &[],
            configured_mining_milestones: &[],
        });
        assert_eq!(
            view.as_ref().map(|v| v.progress_bps),
            expected_bps,
            "tick={tick}"
        );
        if let Some(cliff) = view {
            assert_eq!(
                cliff.milestone_kind,
                CliffhangerMilestoneKindV1::PendingRecipeJob
            );
            assert_eq!(cliff.trigger_event_kind, "recipe_job_completed");
            assert_eq!(cliff.remaining_ticks_or_units, 100 - tick);
            assert_eq!(cliff.evaluated_at_world_revision, 42);
            assert_no_banned_anthropomorphic_terms(&cliff.milestone_summary);
            assert_no_banned_anthropomorphic_terms(&cliff.headline);
        }
    }
}

#[test]
fn cliffhanger_empty_and_unauthorized_return_none() {
    let mut state = sample_state_with_owner("agent-1", "owner-1");
    let empty_view = derive_next_dispatch_cliffhanger(&NextDispatchCliffhangerInputV1 {
        state: &state,
        evaluated_at_world_revision: 1,
        current_tick: 80,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("owner-1"),
        controlled_agent_id: Some("agent-1"),
        standing_policies: &[],
        configured_mining_milestones: &[],
    });
    assert!(empty_view.is_none());

    add_recipe_job(&mut state, 11, "agent-1", "refine_iron_ingot", 100, 100);
    let wrong_owner = derive_next_dispatch_cliffhanger(&NextDispatchCliffhangerInputV1 {
        state: &state,
        evaluated_at_world_revision: 1,
        current_tick: 80,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("intruder"),
        controlled_agent_id: Some("agent-1"),
        standing_policies: &[],
        configured_mining_milestones: &[],
    });
    assert!(wrong_owner.is_none());

    let missing_owner = derive_next_dispatch_cliffhanger(&NextDispatchCliffhangerInputV1 {
        state: &state,
        evaluated_at_world_revision: 1,
        current_tick: 80,
        authoritative_live_owner_id: Some(None),
        caller_owner_id: Some("owner-1"),
        controlled_agent_id: Some("agent-1"),
        standing_policies: &[],
        configured_mining_milestones: &[],
    });
    assert!(missing_owner.is_none());
}

#[test]
fn cliffhanger_tie_breaking_is_deterministic_across_sources() {
    let mut state = sample_state_with_owner("agent-1", "owner-1");
    // 80% progress, 20 ticks remaining
    add_recipe_job(&mut state, 20, "agent-1", "refine_iron_ingot", 100, 100);
    // 80% progress, 4 units remaining (wins tie-break over 20 remaining)
    let policy_b = sample_standing_policy(
        "owner-1",
        "agent-1",
        "policy-b",
        StandingPolicyStatusV1::Active,
        16,
        20,
    );
    // 80% progress, 4 units remaining, lexicographically earlier id "policy-a" (wins!)
    let policy_a = sample_standing_policy(
        "owner-1",
        "agent-1",
        "policy-a",
        StandingPolicyStatusV1::Active,
        16,
        20,
    );
    // Paused policy at 90% must be ignored.
    let paused = sample_standing_policy(
        "owner-1",
        "agent-1",
        "policy-paused",
        StandingPolicyStatusV1::PausedByOwner,
        18,
        20,
    );
    let policies = [policy_b, policy_a, paused];

    let view = derive_next_dispatch_cliffhanger(&NextDispatchCliffhangerInputV1 {
        state: &state,
        evaluated_at_world_revision: 7,
        current_tick: 80,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("owner-1"),
        controlled_agent_id: Some("agent-1"),
        standing_policies: &policies,
        configured_mining_milestones: &[],
    })
    .expect("should select top cliffhanger");
    assert_eq!(view.milestone_id, "policy-a");
    assert_eq!(
        view.milestone_kind,
        CliffhangerMilestoneKindV1::StandingPolicyCap
    );
    assert_eq!(view.progress_bps, 8_000);
    assert_eq!(view.remaining_ticks_or_units, 4);

    // Configured mining cycle at 90% beats 80%.
    let mining = [ConfiguredMiningMilestoneInputV1 {
        milestone_id: "mine-m1".into(),
        agent_id: "agent-1".into(),
        action_or_label_hint: "mine_ore".into(),
        completed_cycles: 9,
        target_cycles: 10,
    }];
    let higher = derive_next_dispatch_cliffhanger(&NextDispatchCliffhangerInputV1 {
        state: &state,
        evaluated_at_world_revision: 8,
        current_tick: 80,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("owner-1"),
        controlled_agent_id: Some("agent-1"),
        standing_policies: &policies,
        configured_mining_milestones: &mining,
    })
    .expect("should select 90% mining milestone");
    assert_eq!(higher.milestone_id, "mine-m1");
    assert_eq!(
        higher.milestone_kind,
        CliffhangerMilestoneKindV1::ConfiguredMiningCycle
    );
    assert_eq!(higher.progress_bps, 9_000);
    assert_eq!(higher.remaining_ticks_or_units, 1);
}

#[test]
fn async_relief_echo_strips_private_fields_and_callsigns() {
    let provider_callsign = "SECRET_PROVIDER_CALLSIGN_99";
    let taker_callsign = "SECRET_TAKER_CALLSIGN_77";
    let taker_private_id = "agent-secret-taker-xyz";
    let receipt = SiteBeaconFulfilledReceiptV1 {
        receipt_id: "rcpt-beacon-1".into(),
        request_id: "req-1".into(),
        beacon_id: "beacon-alpha".into(),
        site_id: "site-north".into(),
        location_id: "loc-north".into(),
        maker_owner_id: "owner-provider".into(),
        taker_agent_id: taker_private_id.into(),
        taker_material_ledger: MaterialLedgerId::agent(taker_private_id),
        side: EscrowBeaconSide::SellMaterial,
        material_kind: "iron_ingot".into(),
        filled_qty: 5,
        settlement_currency: EscrowSettlementCurrency::Electricity,
        unit_price_electricity_or_oc: 2,
        total_payment_settled: 10,
        previous_revision: 1,
        new_revision: 2,
        remaining_qty_after: 5,
        locked_escrow_balance_after: 5,
        slot_status_after: EscrowBeaconStatus::Active,
        conflict_exposure_enrolled: false,
        fulfilled_at_tick: 50,
    };
    let records = [AsyncReliefSettlementRecordV1::from_site_beacon_fulfilled(
        &receipt,
        AsyncReliefKindV1::EscrowBeaconFulfilled,
    )];

    let echoes = derive_async_relief_echoes(&AsyncReliefEchoInputV1 {
        provider_owner_id: "owner-provider",
        settlements: &records,
        spatial_crises: &[],
        site_anchor_labels: &BTreeMap::new(),
    });
    assert_eq!(echoes.len(), 1);
    let echo = &echoes[0];
    assert!(!echo.issues_ledger_reward);
    assert_eq!(echo.cumulative_unique_assisted_count, 1);
    assert_eq!(
        echo.counterparty_public_label.zh_cn,
        ANONYMIZED_COUNTERPARTY_ZH_CN
    );
    assert_eq!(
        echo.counterparty_public_label.en_us,
        ANONYMIZED_COUNTERPARTY_EN_US
    );
    assert_no_banned_anthropomorphic_terms(&echo.summary_line);

    let json = serialize_async_relief_echo_sanitized(echo).expect("serialize sanitized");
    let serialized = json.to_string();
    for forbidden in [
        provider_callsign,
        taker_callsign,
        taker_private_id,
        "taker_balance",
        "taker_electricity",
        "taker_route",
        "taker_intent",
        "custom_callsign",
        "taker_agent_id",
        "taker_material_ledger",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "sanitized AsyncReliefEchoV1 leaked `{forbidden}`: {serialized}"
        );
    }

    // Verify external API sanitizer physically strips forbidden keys if injected upstream.
    let contaminated = serde_json::json!({
        "settlement_id": "rcpt-beacon-1",
        "taker_balance": 999,
        "taker_electricity": 42,
        "taker_route": [1, 2, 3],
        "taker_intent": "steal_ore",
        "custom_callsign": provider_callsign,
        "taker_custom_callsign": taker_callsign,
        "nested": {
            "custom_callsign": taker_callsign,
            "ok": true
        }
    });
    let cleaned = sanitize_async_relief_echo_for_external_api(&contaminated);
    let cleaned_str = cleaned.to_string();
    assert!(!cleaned_str.contains("taker_balance"));
    assert!(!cleaned_str.contains("taker_electricity"));
    assert!(!cleaned_str.contains("taker_route"));
    assert!(!cleaned_str.contains("taker_intent"));
    assert!(!cleaned_str.contains(provider_callsign));
    assert!(!cleaned_str.contains(taker_callsign));
    assert_eq!(cleaned["nested"]["ok"], serde_json::json!(true));
}

#[test]
fn async_relief_echo_pairs_crisis_context_and_deduplicates_counterparties() {
    let crisis = CrisisInstanceV2::new_checked(
        "crisis-edge-1",
        "radiation_storm",
        3,
        SpatialCrisisAnchor::LogisticsEdge("edge-corridor-1".into()),
        40,
        5,
        50,
        100,
        CrisisRuleModifier::default(),
        40,
    )
    .expect("valid crisis");
    let mut active_crisis = crisis;
    active_crisis.status = SpatialCrisisStatusV2::Active;

    let mut anchors = BTreeMap::new();
    anchors.insert("site-depot".to_string(), "edge:edge-corridor-1".to_string());

    let settlements = vec![
        AsyncReliefSettlementRecordV1 {
            settlement_id: "s-1".into(),
            facility_or_beacon_id: "depot-1".into(),
            site_id: "site-depot".into(),
            location_id: "loc-1".into(),
            provider_owner_id: "owner-1".into(),
            taker_agent_id: "taker-a".into(),
            relief_kind: AsyncReliefKindV1::MicroDepotResupplyServed,
            delivered_stacks: vec![MaterialStack {
                kind: "iron_ingot".into(),
                amount: 3,
            }],
            settled_at_tick: 60,
        },
        // Same counterparty again -> unique count stays 1.
        AsyncReliefSettlementRecordV1 {
            settlement_id: "s-2".into(),
            facility_or_beacon_id: "depot-1".into(),
            site_id: "site-depot".into(),
            location_id: "loc-1".into(),
            provider_owner_id: "owner-1".into(),
            taker_agent_id: "taker-a".into(),
            relief_kind: AsyncReliefKindV1::MicroDepotResupplyServed,
            delivered_stacks: vec![MaterialStack {
                kind: "iron_ingot".into(),
                amount: 2,
            }],
            settled_at_tick: 70,
        },
        // Distinct counterparty -> unique count increments to 2.
        AsyncReliefSettlementRecordV1 {
            settlement_id: "s-3".into(),
            facility_or_beacon_id: "beacon-2".into(),
            site_id: "site-other".into(),
            location_id: "loc-2".into(),
            provider_owner_id: "owner-1".into(),
            taker_agent_id: "taker-b".into(),
            relief_kind: AsyncReliefKindV1::EscrowBeaconFulfilled,
            delivered_stacks: vec![MaterialStack {
                kind: "copper_ore".into(),
                amount: 4,
            }],
            settled_at_tick: 80,
        },
        // Different provider -> excluded.
        AsyncReliefSettlementRecordV1 {
            settlement_id: "s-other-owner".into(),
            facility_or_beacon_id: "beacon-x".into(),
            site_id: "site-depot".into(),
            location_id: "loc-1".into(),
            provider_owner_id: "owner-2".into(),
            taker_agent_id: "taker-c".into(),
            relief_kind: AsyncReliefKindV1::EscrowBeaconFulfilled,
            delivered_stacks: Vec::new(),
            settled_at_tick: 85,
        },
    ];

    let echoes = derive_async_relief_echoes(&AsyncReliefEchoInputV1 {
        provider_owner_id: "owner-1",
        settlements: &settlements,
        spatial_crises: &[active_crisis],
        site_anchor_labels: &anchors,
    });
    assert_eq!(echoes.len(), 3);
    assert_eq!(
        echoes[0].crisis_context_tag.as_deref(),
        Some("radiation_storm")
    );
    assert_eq!(echoes[0].cumulative_unique_assisted_count, 1);
    assert!(echoes[0].summary_line.en_us.contains("radiation_storm"));
    assert!(echoes[0].summary_line.zh_cn.contains("radiation_storm"));
    assert_eq!(echoes[1].cumulative_unique_assisted_count, 1);
    assert_eq!(echoes[2].crisis_context_tag, None);
    assert_eq!(echoes[2].cumulative_unique_assisted_count, 2);
}

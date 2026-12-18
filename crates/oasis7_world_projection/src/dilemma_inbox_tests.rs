use super::*;
use oasis7_agent_api::standing_policy::{
    PolicyHardGuardrails, STANDING_POLICY_SCHEMA_VERSION, StandingPolicyRequestDispositionV1,
    StandingPolicyStopConditionV1, StandingPolicyStopKindV1, StandingPolicySubmittedRequestV1,
    StandingPolicyTargetScopeV1,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::gameplay_state::StarterOcClaimState;
use oasis7_world_state::{AgentCell, AgentState};

fn sample_state_with_owner(agent_id: &str, owner_id: &str) -> WorldState {
    let mut state = WorldState::default();
    state.agents.insert(
        agent_id.to_string(),
        AgentCell::new(AgentState::new(agent_id, GeoPos::new(0, 0, 0)), 0),
    );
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

fn sample_policy(
    owner_id: &str,
    agent_id: &str,
    policy_id: &str,
    status: StandingPolicyStatusV1,
) -> StandingPolicyV1 {
    StandingPolicyV1 {
        schema_version: STANDING_POLICY_SCHEMA_VERSION,
        world_id: "w1".into(),
        owner_id: owner_id.into(),
        agent_id: agent_id.into(),
        policy_id: policy_id.into(),
        revision: 2,
        bound_grant_id: "grant-1".into(),
        grant_source: format!("starter_claim:{agent_id}:0"),
        bound_grant_revision: 1,
        target_scope: StandingPolicyTargetScopeV1 {
            object_id: "factory-1".into(),
            allowed_action_kinds: vec!["ScheduleRecipe".into()],
            recipe_id: Some("recipe.smelter.iron_ingot".into()),
        },
        stop_condition: StandingPolicyStopConditionV1 {
            kind: StandingPolicyStopKindV1::CumulativeOutputUnits,
            cap: 20,
            target_material_kind: Some("iron_ingot".into()),
        },
        guardrails: PolicyHardGuardrails {
            electricity_floor: 10,
            max_batch_per_job: 4,
            max_transit_loss_bps: 500,
            min_durability_ppm: 300_000,
        },
        status,
        settled_progress: 4,
        in_flight_reserved_progress: 0,
        last_submitted_request: None,
        created_at_tick: 1,
        updated_at_tick: 5,
        last_event_seq: 12,
    }
}

fn sample_esc(
    policy_id: &str,
    trigger_kind: StandingPolicyEscalationTriggerKindV1,
    observed_value: u64,
    threshold_value: u64,
    blocking_cut_seq: u64,
    blocking_request_id: Option<&str>,
) -> StandingPolicyV1 {
    sample_policy(
        "player-a",
        "agent-1",
        policy_id,
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind,
            observed_value,
            threshold_value,
            blocking_cut_seq,
            blocking_request_id: blocking_request_id.map(str::to_string),
            detail: policy_id.into(),
        }),
    )
}

fn sample_auth(
    gid: &str,
    obj: &str,
    lim: u64,
    spent: u64,
    rev: bool,
) -> AgentDelegationAuthorizationV1 {
    test_auth_for("player-a", "agent-1", gid, obj, lim, spent, rev)
}

fn base_input<'a>(state: &'a WorldState) -> DilemmaInboxProjectionInputV1<'a> {
    DilemmaInboxProjectionInputV1 {
        state,
        retained_domain_events: &[],
        journal_evicted_count: 0,
        earliest_retained_event_seq_override: Some(1),
        latest_known_event_seq_override: Some(20),
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(0),
        standing_policies: &[],
        delegation_authorizations: &[],
        committed_receipts: &[],
        receipt_refs: &[],
    }
}

fn recipe_completed_event(
    job_id: u64,
    factory_id: &str,
    recipe_id: &str,
    kind: &str,
    amount: i64,
) -> DomainEvent {
    DomainEvent::RecipeCompleted {
        committed_recipe_origin: None,
        job_id,
        requester_agent_id: "agent-1".into(),
        factory_id: factory_id.into(),
        recipe_id: recipe_id.into(),
        accepted_batches: 1,
        produce: vec![MaterialStack {
            kind: kind.into(),
            amount,
        }],
        byproducts: vec![MaterialStack {
            kind: "smelter_slag".into(),
            amount: 1,
        }],
        output_ledger: MaterialLedgerId::agent("agent-1"),
        bottleneck_tags: vec![],
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    }
}

#[test]
fn prior_outcome_unknown_exposes_sole_reconcile_option_and_ranks_first() {
    let state = sample_state_with_owner("agent-1", "player-a");
    let mut unknown_policy = sample_esc(
        "policy-unknown",
        StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
        1,
        0,
        20,
        Some("req-99"),
    );
    unknown_policy.last_submitted_request = Some(StandingPolicySubmittedRequestV1 {
        request_id: "req-99".into(),
        request_digest: "dig-99".into(),
        submitted_at_tick: 4,
        planned_delta: 2,
        disposition: StandingPolicyRequestDispositionV1::OutcomeUnknown,
    });
    let floor_policy = sample_esc(
        "policy-floor",
        StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
        6,
        10,
        10,
        None,
    );
    let grant_policy = sample_esc(
        "policy-grant",
        StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted,
        8,
        2,
        15,
        None,
    );
    let mut pending_active = sample_policy(
        "player-a",
        "agent-1",
        "policy-pending",
        StandingPolicyStatusV1::Active,
    );
    pending_active.last_submitted_request = Some(StandingPolicySubmittedRequestV1 {
        request_id: "req-pending".into(),
        request_digest: "dig-pending".into(),
        submitted_at_tick: 5,
        planned_delta: 1,
        disposition: StandingPolicyRequestDispositionV1::Pending,
    });
    let policies = vec![pending_active, floor_policy, grant_policy, unknown_policy];
    let view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        standing_policies: &policies,
        ..base_input(&state)
    });
    assert_eq!(
        view.window_completeness,
        DilemmaWindowCompletenessV1::CompleteSinceAck
    );
    assert_eq!(view.total_pending_dilemmas, 3);
    assert_eq!(view.cards.len(), 2);
    assert_eq!(
        view.cards[0].escalation_cause.priority_class,
        DilemmaPriorityClassV1::PriorOutcomeUnknown
    );
    assert_eq!(view.cards[0].verified_options.len(), 1);
    assert_eq!(
        view.cards[0].verified_options[0].kind,
        DilemmaOptionKindV1::ReconcileOriginalRequest
    );
    assert!(!view.cards[0].verified_options[0].creates_new_request_identity);
    assert_eq!(
        view.cards[1].escalation_cause.priority_class,
        DilemmaPriorityClassV1::GrantOrControlRisk
    );
}

#[test]
fn truncated_or_snapshot_only_journal_marks_gap_without_synthesizing_outputs_and_isolates_owners() {
    let mut state = sample_state_with_owner("agent-1", "player-a");
    state.time = 5_000;
    let policy = sample_esc(
        "policy-floor",
        StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
        3,
        10,
        55,
        None,
    );
    let retained = vec![(
        50,
        recipe_completed_event(7, "factory-1", "recipe.smelter.iron_ingot", "iron_ingot", 4),
    )];
    let auth = sample_auth("grant-1", "factory-1", 100, 24, false);
    let gap_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        retained_domain_events: &retained,
        journal_evicted_count: 18,
        earliest_retained_event_seq_override: None,
        latest_known_event_seq_override: Some(55),
        last_acknowledged_seq: Some(10),
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        receipt_refs: &["rcpt-7".to_string()],
        ..base_input(&state)
    });
    assert_eq!(
        gap_view.window_completeness,
        DilemmaWindowCompletenessV1::SnapshotFallbackWithGap
    );
    assert_eq!(gap_view.cards.len(), 1);
    assert!(
        gap_view.cards[0]
            .settled_progress_summary
            .settled_output_stacks
            .is_empty()
    );
    assert_eq!(
        gap_view.cards[0]
            .settled_progress_summary
            .settled_grant_spent_units,
        0
    );
    let snapshot_only_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        earliest_retained_event_seq_override: None,
        latest_known_event_seq_override: None,
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        ..base_input(&state)
    });
    assert_eq!(
        snapshot_only_view.window_completeness,
        DilemmaWindowCompletenessV1::SnapshotFallbackWithGap
    );
    let revoked_live_owner_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        retained_domain_events: &retained,
        latest_known_event_seq_override: Some(55),
        authoritative_live_owner_id: Some(None),
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        ..base_input(&state)
    });
    assert!(revoked_live_owner_view.cards.is_empty());
    let other_owner_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        retained_domain_events: &retained,
        latest_known_event_seq_override: Some(55),
        caller_owner_id: Some("player-b"),
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        ..base_input(&state)
    });
    assert!(other_owner_view.cards.is_empty());
    assert_eq!(other_owner_view.total_pending_dilemmas, 0);
}

#[test]
fn card_summary_scopes_outputs_and_grant_spend_without_double_counting_internal_transits() {
    let state = sample_state_with_owner("agent-1", "player-a");
    let policy_a = sample_esc(
        "policy-a",
        StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
        4,
        10,
        30,
        None,
    );
    let mut policy_b = sample_esc(
        "policy-b",
        StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold,
        200_000,
        300_000,
        31,
        None,
    );
    policy_b.target_scope.object_id = "factory-2".into();
    let mk_rcpt =
        |id: &str, pid: &str, tid: &str, aid: u64, cost: u64, ev: u64| DilemmaCommittedReceiptV1 {
            receipt_id: id.into(),
            applied: true,
            policy_id: Some(pid.into()),
            grant_id: Some("grant-1".into()),
            target_object_id: Some(tid.into()),
            action_id: aid,
            cost_units: cost,
            domain_event_refs: vec![ev],
            ..Default::default()
        };
    let receipts = vec![
        mk_rcpt("rcpt-pre-ack", "policy-a", "factory-1", 100, 80, 5),
        mk_rcpt("rcpt-post-a", "policy-a", "factory-1", 101, 12, 15),
        mk_rcpt("rcpt-transit-a", "policy-a", "factory-1", 103, 0, 21),
        mk_rcpt("rcpt-consume-a", "policy-a", "factory-1", 104, 0, 24),
        mk_rcpt("rcpt-post-b", "policy-b", "factory-2", 202, 19, 18),
    ];
    let retained = vec![
        (
            20,
            recipe_completed_event(
                101,
                "factory-1",
                "recipe.smelter.iron_ingot",
                "iron_ingot",
                4,
            ),
        ),
        (
            22,
            recipe_completed_event(
                202,
                "factory-2",
                "recipe.smelter.copper_wire",
                "copper_wire",
                9,
            ),
        ),
        (
            23,
            DomainEvent::MaterialTransitCompleted {
                job_id: 103,
                requester_agent_id: "agent-1".into(),
                from_ledger: MaterialLedgerId::agent("agent-1"),
                to_ledger: MaterialLedgerId::agent("agent-1"),
                kind: "iron_ingot".into(),
                sent_amount: 4,
                received_amount: 4,
                loss_amount: 0,
                distance_km: 1,
                priority: Default::default(),
                route_id: None,
                path_id: None,
                route_ids: vec![],
                tariff_electricity_total: 0,
                reroute_count: 0,
            },
        ),
        (
            24,
            DomainEvent::RecipeStarted {
                emergency_power_obligation: None,
                committed_recipe_origin: None,
                job_id: 104,
                requester_agent_id: "agent-1".into(),
                factory_id: "factory-1".into(),
                recipe_id: "recipe.smelter.iron_plate".into(),
                accepted_batches: 1,
                consume: vec![MaterialStack {
                    kind: "iron_ingot".into(),
                    amount: 3,
                }],
                produce: vec![MaterialStack {
                    kind: "iron_plate".into(),
                    amount: 1,
                }],
                byproducts: vec![],
                power_required: 2,
                power_owner_agent_id: Some("agent-1".into()),
                duration_ticks: 2,
                consume_ledger: MaterialLedgerId::agent("agent-1"),
                output_ledger: MaterialLedgerId::agent("agent-1"),
                bottleneck_tags: vec![],
                market_quotes: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
                ready_at: 26,
            },
        ),
    ];
    let auth = sample_auth("grant-1", "factory-1", 200, 111, false);
    let policies = vec![policy_a, policy_b];
    let view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        retained_domain_events: &retained,
        latest_known_event_seq_override: Some(31),
        last_acknowledged_seq: Some(10),
        standing_policies: &policies,
        delegation_authorizations: std::slice::from_ref(&auth),
        committed_receipts: &receipts,
        ..base_input(&state)
    });
    assert_eq!(view.cards.len(), 2);
    let find_pol = |pid: &str| {
        view.cards
            .iter()
            .find(|c| c.escalation_cause.policy_id.as_deref() == Some(pid))
            .unwrap()
    };
    let sum_a = &find_pol("policy-a").settled_progress_summary;
    assert_eq!(sum_a.settled_grant_spent_units, 12);
    assert_eq!(
        sum_a.settled_output_stacks,
        vec![
            MaterialStack::new("iron_ingot", 1),
            MaterialStack::new("smelter_slag", 1)
        ]
    );
    assert!(
        sum_a
            .receipt_refs
            .iter()
            .any(|r| r == "transit_receipt:103")
    );
    let sum_b = &find_pol("policy-b").settled_progress_summary;
    assert_eq!(sum_b.settled_grant_spent_units, 19);
    assert_eq!(
        sum_b.settled_output_stacks,
        vec![
            MaterialStack::new("copper_wire", 9),
            MaterialStack::new("smelter_slag", 1)
        ]
    );
}

#[test]
fn grant_risk_cards_surface_bound_revoked_grant_and_ignore_unrelated_grants() {
    let mut state = sample_state_with_owner("agent-1", "player-a");
    state.time = 200;
    state.agents.get_mut("agent-1").unwrap().intent =
        Some(test_intent("agent-1", "player-a", "factory-2", 12));
    let mut transfer_only_fac_2 = sample_auth("grant-fac-2-transfer", "factory-2", 50, 0, false);
    transfer_only_fac_2.grant.action_kinds = vec!["TransferMaterial".into()];
    let auths = vec![
        sample_auth("grant-fac-1", "factory-1", 50, 50, false),
        sample_auth("grant-fac-2", "factory-2", 50, 10, true),
        transfer_only_fac_2,
    ];
    let view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        latest_known_event_seq_override: Some(12),
        delegation_authorizations: &auths,
        ..base_input(&state)
    });
    assert_eq!(view.cards.len(), 1);
    assert_eq!(
        view.cards[0].escalation_cause.target_object_id.as_deref(),
        Some("factory-2")
    );
    assert_eq!(
        view.cards[0].escalation_cause.trigger_kind,
        "delegation_grant_revoked"
    );
}

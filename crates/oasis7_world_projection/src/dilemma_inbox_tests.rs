use super::*;
use oasis7_agent_api::standing_policy::{
    PolicyHardGuardrails, STANDING_POLICY_SCHEMA_VERSION, StandingPolicyRequestDispositionV1,
    StandingPolicyStopConditionV1, StandingPolicyStopKindV1, StandingPolicySubmittedRequestV1,
    StandingPolicyTargetScopeV1,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_quote::AgentDelegationGrantV1;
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

#[test]
fn prior_outcome_unknown_exposes_sole_reconcile_option_and_ranks_first() {
    let state = sample_state_with_owner("agent-1", "player-a");
    let mut unknown_policy = sample_policy(
        "player-a",
        "agent-1",
        "policy-unknown",
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
            observed_value: 1,
            threshold_value: 0,
            blocking_cut_seq: 20,
            blocking_request_id: Some("req-99".into()),
            detail: "Unknown outcome".into(),
        }),
    );
    unknown_policy.last_submitted_request = Some(StandingPolicySubmittedRequestV1 {
        request_id: "req-99".into(),
        request_digest: "dig-99".into(),
        submitted_at_tick: 4,
        planned_delta: 2,
        disposition: StandingPolicyRequestDispositionV1::OutcomeUnknown,
    });
    let floor_policy = sample_policy(
        "player-a",
        "agent-1",
        "policy-floor",
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
            observed_value: 6,
            threshold_value: 10,
            blocking_cut_seq: 10,
            blocking_request_id: None,
            detail: "Electricity floor breached".into(),
        }),
    );
    let grant_policy = sample_policy(
        "player-a",
        "agent-1",
        "policy-grant",
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted,
            observed_value: 8,
            threshold_value: 2,
            blocking_cut_seq: 15,
            blocking_request_id: None,
            detail: "Grant budget exhausted".into(),
        }),
    );
    let policies = vec![floor_policy, grant_policy, unknown_policy];

    let view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        state: &state,
        retained_domain_events: &[],
        journal_evicted_count: 0,
        earliest_retained_event_seq_override: Some(1),
        latest_known_event_seq_override: Some(20),
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(0),
        standing_policies: &policies,
        delegation_authorizations: &[],
        committed_receipts: &[],
        receipt_refs: &[],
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
    let policy = sample_policy(
        "player-a",
        "agent-1",
        "policy-floor",
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
            observed_value: 3,
            threshold_value: 10,
            blocking_cut_seq: 55,
            blocking_request_id: None,
            detail: "Floor hit".into(),
        }),
    );
    let retained = vec![(
        50,
        DomainEvent::RecipeCompleted {
            committed_recipe_origin: None,
            job_id: 7,
            requester_agent_id: "agent-1".into(),
            factory_id: "factory-1".into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            accepted_batches: 2,
            produce: vec![MaterialStack {
                kind: "iron_ingot".into(),
                amount: 4,
            }],
            byproducts: vec![],
            output_ledger: MaterialLedgerId::agent("agent-1"),
            bottleneck_tags: vec![],
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        },
    )];
    let auth = AgentDelegationAuthorizationV1 {
        grant: AgentDelegationGrantV1 {
            grant_id: "grant-1".into(),
            source_id: "starter_claim:agent-1:0".into(),
            issuer_id: "player-a".into(),
            owner_id: "player-a".into(),
            organization_id: None,
            agent_id: "agent-1".into(),
            object_id: "factory-1".into(),
            action_kinds: vec!["ScheduleRecipe".into()],
            revision: 1,
            period_id: "p1".into(),
            valid_from_tick: 0,
            valid_until_tick: 10_000,
            limit_units: 100,
            resource_kind: "electricity".into(),
            revoked: false,
        },
        cost_units: 0,
        spent_units: 24,
        remaining_units: 76,
    };

    let gap_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        state: &state,
        retained_domain_events: &retained,
        journal_evicted_count: 18,
        earliest_retained_event_seq_override: None,
        latest_known_event_seq_override: Some(55),
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(10),
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        committed_receipts: &[],
        receipt_refs: &["rcpt-7".to_string()],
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

    // Snapshot restore with empty journal and policy last_event_seq > ack also reports gap.
    let snapshot_only_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        state: &state,
        retained_domain_events: &[],
        journal_evicted_count: 0,
        earliest_retained_event_seq_override: None,
        latest_known_event_seq_override: None,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(0),
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        committed_receipts: &[],
        receipt_refs: &[],
    });
    assert_eq!(
        snapshot_only_view.window_completeness,
        DilemmaWindowCompletenessV1::SnapshotFallbackWithGap
    );

    // Revoked live participant authority (`Some(None)`) or non-owner receives zero cards.
    let revoked_live_owner_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        state: &state,
        retained_domain_events: &retained,
        journal_evicted_count: 0,
        earliest_retained_event_seq_override: Some(1),
        latest_known_event_seq_override: Some(55),
        authoritative_live_owner_id: Some(None),
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(0),
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        committed_receipts: &[],
        receipt_refs: &[],
    });
    assert!(revoked_live_owner_view.cards.is_empty());

    let other_owner_view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        state: &state,
        retained_domain_events: &retained,
        journal_evicted_count: 0,
        earliest_retained_event_seq_override: Some(1),
        latest_known_event_seq_override: Some(55),
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-b"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(0),
        standing_policies: std::slice::from_ref(&policy),
        delegation_authorizations: std::slice::from_ref(&auth),
        committed_receipts: &[],
        receipt_refs: &[],
    });
    assert!(other_owner_view.cards.is_empty());
    assert_eq!(other_owner_view.total_pending_dilemmas, 0);
}

#[test]
fn card_summary_scopes_outputs_and_grant_spend_to_matching_policy_within_ack_window() {
    let state = sample_state_with_owner("agent-1", "player-a");
    let policy_a = sample_policy(
        "player-a",
        "agent-1",
        "policy-a",
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
            observed_value: 4,
            threshold_value: 10,
            blocking_cut_seq: 30,
            blocking_request_id: None,
            detail: "Policy A floor hit".into(),
        }),
    );
    let mut policy_b = sample_policy(
        "player-a",
        "agent-1",
        "policy-b",
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold,
            observed_value: 200_000,
            threshold_value: 300_000,
            blocking_cut_seq: 31,
            blocking_request_id: None,
            detail: "Policy B durability floor hit".into(),
        }),
    );
    policy_b.target_scope.object_id = "factory-2".into();

    // Pre-ack receipt (seq 5, cost 80) + post-ack policy-a receipt (seq 15, job 101, cost 12)
    // + post-ack policy-b receipt (seq 18, job 202, cost 19).
    let receipts = vec![
        DilemmaCommittedReceiptV1 {
            receipt_id: "rcpt-pre-ack".into(),
            applied: true,
            policy_id: Some("policy-a".into()),
            intent_id: None,
            grant_id: Some("grant-1".into()),
            target_object_id: Some("factory-1".into()),
            action_id: 100,
            cost_units: 80,
            domain_event_refs: vec![5],
            owner_control_refs: vec![],
        },
        DilemmaCommittedReceiptV1 {
            receipt_id: "rcpt-post-a".into(),
            applied: true,
            policy_id: Some("policy-a".into()),
            intent_id: None,
            grant_id: Some("grant-1".into()),
            target_object_id: Some("factory-1".into()),
            action_id: 101,
            cost_units: 12,
            domain_event_refs: vec![15],
            owner_control_refs: vec![],
        },
        DilemmaCommittedReceiptV1 {
            receipt_id: "rcpt-post-b".into(),
            applied: true,
            policy_id: Some("policy-b".into()),
            intent_id: None,
            grant_id: Some("grant-1".into()),
            target_object_id: Some("factory-2".into()),
            action_id: 202,
            cost_units: 19,
            domain_event_refs: vec![18],
            owner_control_refs: vec![],
        },
    ];
    let retained = vec![
        (
            20,
            DomainEvent::RecipeCompleted {
                committed_recipe_origin: None,
                job_id: 101,
                requester_agent_id: "agent-1".into(),
                factory_id: "factory-1".into(),
                recipe_id: "recipe.smelter.iron_ingot".into(),
                accepted_batches: 1,
                produce: vec![MaterialStack {
                    kind: "iron_ingot".into(),
                    amount: 4,
                }],
                byproducts: vec![],
                output_ledger: MaterialLedgerId::agent("agent-1"),
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
        ),
        (
            22,
            DomainEvent::RecipeCompleted {
                committed_recipe_origin: None,
                job_id: 202,
                requester_agent_id: "agent-1".into(),
                factory_id: "factory-2".into(),
                recipe_id: "recipe.smelter.copper_wire".into(),
                accepted_batches: 1,
                produce: vec![MaterialStack {
                    kind: "copper_wire".into(),
                    amount: 9,
                }],
                byproducts: vec![],
                output_ledger: MaterialLedgerId::agent("agent-1"),
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
        ),
    ];
    let auth = AgentDelegationAuthorizationV1 {
        grant: AgentDelegationGrantV1 {
            grant_id: "grant-1".into(),
            source_id: "starter_claim:agent-1:0".into(),
            issuer_id: "player-a".into(),
            owner_id: "player-a".into(),
            organization_id: None,
            agent_id: "agent-1".into(),
            object_id: "factory-1".into(),
            action_kinds: vec!["ScheduleRecipe".into()],
            revision: 1,
            period_id: "p1".into(),
            valid_from_tick: 0,
            valid_until_tick: 10_000,
            limit_units: 200,
            resource_kind: "electricity".into(),
            revoked: false,
        },
        cost_units: 0,
        spent_units: 111, // lifetime cumulative (80 + 12 + 19) must NOT be copied verbatim
        remaining_units: 89,
    };

    let policies = vec![policy_a, policy_b];
    let view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        state: &state,
        retained_domain_events: &retained,
        journal_evicted_count: 0,
        earliest_retained_event_seq_override: Some(1),
        latest_known_event_seq_override: Some(31),
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(10),
        standing_policies: &policies,
        delegation_authorizations: std::slice::from_ref(&auth),
        committed_receipts: &receipts,
        receipt_refs: &[],
    });
    assert_eq!(view.cards.len(), 2);
    let card_a = view
        .cards
        .iter()
        .find(|c| c.escalation_cause.policy_id.as_deref() == Some("policy-a"))
        .unwrap();
    assert_eq!(
        card_a.settled_progress_summary.settled_grant_spent_units,
        12
    );
    assert_eq!(
        card_a.settled_progress_summary.settled_output_stacks,
        vec![MaterialStack {
            kind: "iron_ingot".into(),
            amount: 4,
        }]
    );

    let card_b = view
        .cards
        .iter()
        .find(|c| c.escalation_cause.policy_id.as_deref() == Some("policy-b"))
        .unwrap();
    assert_eq!(
        card_b.settled_progress_summary.settled_grant_spent_units,
        19
    );
    assert_eq!(
        card_b.settled_progress_summary.settled_output_stacks,
        vec![MaterialStack {
            kind: "copper_wire".into(),
            amount: 9,
        }]
    );
}

#[test]
fn grant_risk_cards_ignore_unrelated_grants_not_bound_to_active_intent() {
    use oasis7_world_state::agent_cell::{AGENT_INTENT_V2_SCHEMA_VERSION, AgentIntentV2};

    let mut state = sample_state_with_owner("agent-1", "player-a");
    state.time = 200;
    state.agents.get_mut("agent-1").unwrap().intent = Some(AgentIntentV2 {
        schema_version: AGENT_INTENT_V2_SCHEMA_VERSION,
        agent_id: "agent-1".into(),
        intent_id: "intent-fac-2".into(),
        kind: "gameplay_directive".into(),
        summary: "Run factory-2".into(),
        target_id: Some("factory-2".into()),
        effect_intent_id: None,
        intent_tick: Some(150),
        world_id: Some("w1".into()),
        reorg_epoch: None,
        authority_scope: None,
        status: "accepted".into(),
        source: "player".into(),
        logical_time: 150,
        event_seq: 12,
        updated_at: 150,
        receipt_ref: None,
        reason_code: None,
        reason_summary: None,
        replaced_by: None,
        actor_id: "player-a".into(),
        request_digest: "dig-1".into(),
    });

    let unrelated_exhausted = AgentDelegationAuthorizationV1 {
        grant: AgentDelegationGrantV1 {
            grant_id: "grant-fac-1".into(),
            source_id: "starter_claim:agent-1:0".into(),
            issuer_id: "player-a".into(),
            owner_id: "player-a".into(),
            organization_id: None,
            agent_id: "agent-1".into(),
            object_id: "factory-1".into(),
            action_kinds: vec!["ScheduleRecipe".into()],
            revision: 1,
            period_id: "p1".into(),
            valid_from_tick: 0,
            valid_until_tick: 500,
            limit_units: 50,
            resource_kind: "electricity".into(),
            revoked: false,
        },
        cost_units: 0,
        spent_units: 50,
        remaining_units: 0,
    };
    let bound_exhausted = AgentDelegationAuthorizationV1 {
        grant: AgentDelegationGrantV1 {
            grant_id: "grant-fac-2".into(),
            object_id: "factory-2".into(),
            ..unrelated_exhausted.grant.clone()
        },
        cost_units: 0,
        spent_units: 50,
        remaining_units: 0,
    };

    let auths = vec![unrelated_exhausted, bound_exhausted];
    let view = build_dilemma_inbox_view(&DilemmaInboxProjectionInputV1 {
        state: &state,
        retained_domain_events: &[],
        journal_evicted_count: 0,
        earliest_retained_event_seq_override: Some(1),
        latest_known_event_seq_override: Some(12),
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        last_acknowledged_seq: Some(0),
        standing_policies: &[],
        delegation_authorizations: &auths,
        committed_receipts: &[],
        receipt_refs: &[],
    });
    assert_eq!(view.cards.len(), 1);
    assert_eq!(
        view.cards[0].escalation_cause.target_object_id.as_deref(),
        Some("factory-2")
    );
}

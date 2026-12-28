use super::*;
use crate::preflight_intent_echo::EchoLocaleV1;
use oasis7_agent_api::dilemma_projection::{
    DilemmaCardV1, DilemmaEscalationCauseV1, DilemmaOptionKindV1, DilemmaOptionV1,
    DilemmaSettledProgressSummaryV1,
};

fn base_guardrails() -> PolicyHardGuardrails {
    PolicyHardGuardrails {
        electricity_floor: 20,
        max_batch_per_job: 4,
        max_transit_loss_bps: 500,
        min_durability_ppm: 200_000,
    }
}

fn base_input<'a>(stacks: &'a [MaterialStack], refs: &'a [String]) -> OutcomeDispatchInputV1<'a> {
    OutcomeDispatchInputV1 {
        receipt_id: "rcpt-001",
        evaluated_at_world_revision: 12,
        net_outcome_stacks: stacks,
        electricity_net_delta: -6,
        settled_receipt_refs: refs,
        risk_posture: RiskPosturePresetV1::Balanced,
        active_guardrails: base_guardrails(),
        subsurface_pocket_revealed: false,
        crisis_window_weathered: false,
        beacon_relief_fulfilled: false,
        guardrail_halted_before_collapse: false,
        output_container_full: false,
        output_buffer_held: false,
        durability_ppm_after: 800_000,
        durability_loss_ppm_actual: 20_000,
        electricity_after: 40,
        electricity_transfer_or_build_threshold: Some(15),
        transit_loss_units_actual: 0,
        output_container_used_units: Some(4),
        output_container_capacity_units: Some(12),
        unguarded_baseline: None,
    }
}

fn make_card(priority: DilemmaPriorityClassV1, trigger_kind: &str) -> DilemmaCardV1 {
    DilemmaCardV1 {
        card_id: format!("card-{trigger_kind}"),
        agent_id: "agent-1".into(),
        settled_progress_summary: DilemmaSettledProgressSummaryV1::default(),
        escalation_cause: DilemmaEscalationCauseV1 {
            priority_class: priority,
            trigger_kind: trigger_kind.into(),
            policy_id: None,
            intent_id: None,
            target_object_id: None,
            blocking_request_id: Some("req-99".into()),
            observed_value: None,
            threshold_value: None,
            blocking_cut_seq: Some(5),
            summary: trigger_kind.into(),
        },
        verified_options: vec![DilemmaOptionV1 {
            option_id: "opt-reconcile".into(),
            kind: DilemmaOptionKindV1::ReconcileOriginalRequest,
            label: "Reconcile".into(),
            action_ref: "reconcile".into(),
            creates_new_request_identity: false,
            allowed: true,
            estimated_cost_summary: "0".into(),
            risk_summary: "read-only".into(),
            recommended: true,
        }],
    }
}

fn assert_no_banned_emotion_terms(text: &LocalizedEchoTextV1) {
    for locale in [EchoLocaleV1::ZhCn, EchoLocaleV1::EnUs] {
        let value = text.for_locale(locale);
        let lower = value.to_ascii_lowercase();
        for banned in BANNED_ANTHROPOMORPHIC_TERMS {
            assert!(
                !value.contains(banned) && !lower.contains(banned),
                "found banned anthropomorphic term `{banned}` in `{value}`"
            );
        }
    }
}

#[test]
fn primary_causal_pivot_follows_strict_five_tier_priority_order() {
    let stacks = vec![MaterialStack::new("iron_ingot", 4)];
    let refs = vec!["rcpt-001".to_string()];

    // Tier 5: steady baseline
    let input = base_input(&stacks, &refs);
    let steady = derive_outcome_dispatch(&input);
    assert_eq!(
        steady.primary_causal_pivot,
        PrimaryCausalPivotKindV1::SteadyBatchCompleted
    );
    assert_eq!(steady.primary_causal_pivot.priority_tier(), 5);
    assert!(!steady.issues_ledger_reward);

    // Tier 4 beats Tier 5
    let mut input = base_input(&stacks, &refs);
    input.output_container_full = true;
    let bp = derive_outcome_dispatch(&input);
    assert_eq!(
        bp.primary_causal_pivot,
        PrimaryCausalPivotKindV1::BackpressureOrDurabilityPivot
    );
    assert_eq!(bp.primary_causal_pivot.priority_tier(), 4);

    // Tier 3 beats Tier 4
    input.guardrail_halted_before_collapse = true;
    let guard = derive_outcome_dispatch(&input);
    assert_eq!(
        guard.primary_causal_pivot,
        PrimaryCausalPivotKindV1::GuardrailSavedAsset
    );
    assert_eq!(guard.primary_causal_pivot.priority_tier(), 3);

    // Tier 2 (BeaconReliefFulfilled & CrisisWindowWeathered) beats Tier 3
    input.beacon_relief_fulfilled = true;
    let beacon = derive_outcome_dispatch(&input);
    assert_eq!(
        beacon.primary_causal_pivot,
        PrimaryCausalPivotKindV1::BeaconReliefFulfilled
    );
    assert_eq!(beacon.primary_causal_pivot.priority_tier(), 2);

    input.crisis_window_weathered = true;
    let crisis = derive_outcome_dispatch(&input);
    assert_eq!(
        crisis.primary_causal_pivot,
        PrimaryCausalPivotKindV1::CrisisWindowWeathered
    );
    assert_eq!(crisis.primary_causal_pivot.priority_tier(), 2);

    // Tier 1 beats Tier 2
    input.subsurface_pocket_revealed = true;
    let pocket = derive_outcome_dispatch(&input);
    assert_eq!(
        pocket.primary_causal_pivot,
        PrimaryCausalPivotKindV1::SubsurfacePocketRevealed
    );
    assert_eq!(pocket.primary_causal_pivot.priority_tier(), 1);
}

#[test]
fn policy_credit_requires_strictly_positive_counterfactual_delta() {
    let stacks = vec![MaterialStack::new("iron_ingot", 2)];
    let refs = vec!["rcpt-credit".to_string()];

    // Identical unguarded baseline -> None (never fabricate credit)
    let mut input = base_input(&stacks, &refs);
    input.unguarded_baseline = Some(CounterfactualBaselineV1 {
        electricity_after: input.electricity_after,
        durability_loss_ppm: input.durability_loss_ppm_actual,
        transit_loss_units: input.transit_loss_units_actual,
    });
    assert!(derive_outcome_dispatch(&input).policy_credit.is_none());

    // Worse unguarded baseline -> Some positive delta
    input.unguarded_baseline = Some(CounterfactualBaselineV1 {
        electricity_after: 25,
        durability_loss_ppm: 120_000,
        transit_loss_units: 3,
    });
    let dispatch = derive_outcome_dispatch(&input);
    let credit = dispatch.policy_credit.expect("expected policy credit");
    assert!(credit.has_positive_delta());
    assert_eq!(credit.preserved_electricity_units, 15);
    assert_eq!(credit.avoided_durability_loss_ppm, 100_000);
    assert_eq!(credit.avoided_transit_loss_units, 3);
    assert_no_banned_emotion_terms(&credit.summary);
}

#[test]
fn posture_tradeoff_emits_for_sprint_to_cap_and_stays_none_for_halt_on_risk() {
    let stacks = vec![MaterialStack::new("iron_ingot", 8)];
    let refs = vec!["rcpt-posture".to_string()];

    // Electricity drawdown under SprintToCap
    let mut input = base_input(&stacks, &refs);
    input.risk_posture = RiskPosturePresetV1::SprintToCap;
    input.electricity_after = 10;
    input.electricity_transfer_or_build_threshold = Some(15);
    let sprint_elec = derive_outcome_dispatch(&input);
    let tradeoff = sprint_elec
        .posture_tradeoff
        .expect("expected electricity tradeoff under SprintToCap");
    assert_eq!(tradeoff.posture, RiskPosturePresetV1::SprintToCap);
    assert_eq!(
        tradeoff.tradeoff_kind,
        PostureTradeoffKindV1::ElectricityDrawdownNearFloor
    );
    assert_eq!(tradeoff.observed_value, Some(10));
    assert_eq!(tradeoff.reference_threshold, Some(15));
    assert_no_banned_emotion_terms(&tradeoff.summary);

    // Output container backpressure under SprintToCap with explicit counts
    input.electricity_after = 50;
    input.output_buffer_held = true;
    input.output_container_used_units = Some(12);
    input.output_container_capacity_units = Some(12);
    let sprint_bp = derive_outcome_dispatch(&input);
    let bp_tradeoff = sprint_bp
        .posture_tradeoff
        .expect("expected backpressure tradeoff under SprintToCap");
    assert_eq!(
        bp_tradeoff.tradeoff_kind,
        PostureTradeoffKindV1::OutputContainerBackpressureReached
    );
    assert_eq!(bp_tradeoff.observed_value, Some(12));
    assert_eq!(bp_tradeoff.reference_threshold, Some(12));
    assert_no_banned_emotion_terms(&bp_tradeoff.summary);

    // HaltOnRisk never emits SprintToCap tradeoff
    input.risk_posture = RiskPosturePresetV1::HaltOnRisk;
    input.electricity_after = 10;
    let halt = derive_outcome_dispatch(&input);
    assert!(halt.posture_tradeoff.is_none());
}

#[test]
fn low_balances_without_guardrail_halt_do_not_claim_guardrail_saved_asset() {
    let stacks = vec![MaterialStack::new("iron_ingot", 8)];
    let refs = vec!["rcpt-no-halt".to_string()];

    let mut input = base_input(&stacks, &refs);
    input.risk_posture = RiskPosturePresetV1::SprintToCap;
    input.electricity_after = 10; // below active_guardrails.electricity_floor (20)
    input.durability_ppm_after = 100_000; // below CRITICAL_DURABILITY_FLOOR_PPM (200_000)
    input.electricity_transfer_or_build_threshold = Some(15);
    input.guardrail_halted_before_collapse = false;

    let dispatch = derive_outcome_dispatch(&input);
    assert_ne!(
        dispatch.primary_causal_pivot,
        PrimaryCausalPivotKindV1::GuardrailSavedAsset
    );
    assert_eq!(
        dispatch.primary_causal_pivot,
        PrimaryCausalPivotKindV1::SteadyBatchCompleted
    );
    assert!(dispatch.posture_tradeoff.is_some());

    // Real backpressure pivot must not be masked when no guardrail halt occurred.
    input.output_container_full = true;
    let bp_dispatch = derive_outcome_dispatch(&input);
    assert_eq!(
        bp_dispatch.primary_causal_pivot,
        PrimaryCausalPivotKindV1::BackpressureOrDurabilityPivot
    );
}

#[test]
fn backpressure_tradeoff_omits_fabricated_counts_when_occupancy_unknown() {
    let stacks = vec![MaterialStack::new("slag", 2)];
    let refs = vec!["rcpt-bp-unknown".to_string()];

    let mut input = base_input(&stacks, &refs);
    input.risk_posture = RiskPosturePresetV1::SprintToCap;
    input.electricity_after = 50;
    input.output_container_full = true;
    input.output_container_used_units = None;
    input.output_container_capacity_units = None;

    let dispatch = derive_outcome_dispatch(&input);
    let tradeoff = dispatch
        .posture_tradeoff
        .expect("expected backpressure tradeoff");
    assert_eq!(
        tradeoff.tradeoff_kind,
        PostureTradeoffKindV1::OutputContainerBackpressureReached
    );
    assert_eq!(tradeoff.observed_value, None);
    assert_eq!(tradeoff.reference_threshold, None);
    assert!(!tradeoff.summary.zh_cn.contains("1/1"));
    assert!(!tradeoff.summary.en_us.contains("1/1"));
    assert_no_banned_emotion_terms(&tradeoff.summary);
}

#[test]
fn harvest_unpack_header_enforces_cold_cursor_and_gap_guards() {
    let stacks = vec![
        MaterialStack::new("iron_ingot", 5),
        MaterialStack::new("iron_ingot", 3),
    ];
    let refs = vec![
        "rcpt-b".to_string(),
        "rcpt-a".to_string(),
        "rcpt-a".to_string(),
    ];
    let mut input = base_input(&stacks, &refs);
    input.subsurface_pocket_revealed = true;
    input.unguarded_baseline = Some(CounterfactualBaselineV1 {
        electricity_after: 30,
        durability_loss_ppm: 50_000,
        transit_loss_units: 1,
    });
    let dispatch = derive_outcome_dispatch(&input);
    let inbox = DilemmaInboxView::default();

    // Cold cursor (None) must strictly return None
    let cold = derive_harvest_unpack_header(&HarvestUnpackHeaderInputV1 {
        inbox: &inbox,
        caller_is_authorized_owner: true,
        last_acknowledged_seq: None,
        dispatches_since_ack: std::slice::from_ref(&dispatch),
        relief_beacon_ack_count: 1,
    });
    assert!(cold.is_none());

    // Gap window with zero verified receipts must return None (zero virtual yields)
    let gap_inbox = DilemmaInboxView {
        window_completeness: DilemmaWindowCompletenessV1::SnapshotFallbackWithGap,
        total_pending_dilemmas: 0,
        cards: vec![],
    };
    let gap_empty = derive_harvest_unpack_header(&HarvestUnpackHeaderInputV1 {
        inbox: &gap_inbox,
        caller_is_authorized_owner: true,
        last_acknowledged_seq: Some(10),
        dispatches_since_ack: &[],
        relief_beacon_ack_count: 2,
    });
    assert!(gap_empty.is_none());

    // Complete window returns TopHarvestFirst with aggregated net stacks & zero double-grant
    let complete = derive_harvest_unpack_header(&HarvestUnpackHeaderInputV1 {
        inbox: &inbox,
        caller_is_authorized_owner: true,
        last_acknowledged_seq: Some(10),
        dispatches_since_ack: std::slice::from_ref(&dispatch),
        relief_beacon_ack_count: 2,
    })
    .expect("expected harvest header");
    assert_eq!(
        complete.display_priority,
        HarvestHeaderPriorityV1::TopHarvestFirst
    );
    assert!(!complete.yielded_to_safety_reconciliation);
    assert!(!complete.issues_ledger_reward);
    assert_eq!(complete.last_acknowledged_seq, 10);
    assert_eq!(complete.revealed_subsurface_count, 1);
    assert_eq!(complete.relief_beacon_ack_count, 2);
    assert_eq!(
        complete.net_outcome_stacks,
        vec![MaterialStack::new("iron_ingot", 8)]
    );
    assert_eq!(complete.settled_receipt_refs, vec!["rcpt-a", "rcpt-b"]);
    assert_eq!(complete.total_preserved_electricity_units, 10);
    assert_eq!(complete.total_avoided_durability_loss_ppm, 30_000);
    assert_eq!(complete.total_avoided_transit_loss_units, 1);
    assert_no_banned_emotion_terms(&complete.headline);
}

#[test]
fn harvest_unpack_header_yields_to_prior_outcome_unknown_and_control_loss() {
    let stacks = vec![MaterialStack::new("iron_ingot", 4)];
    let refs = vec!["rcpt-safe".to_string()];
    let dispatch = derive_outcome_dispatch(&base_input(&stacks, &refs));

    // PriorOutcomeUnknown forces deferral
    let unknown_inbox = DilemmaInboxView::from_candidates(
        DilemmaWindowCompletenessV1::CompleteSinceAck,
        vec![make_card(
            DilemmaPriorityClassV1::PriorOutcomeUnknown,
            "prior_outcome_unknown",
        )],
    );
    let deferred_unknown = derive_harvest_unpack_header(&HarvestUnpackHeaderInputV1 {
        inbox: &unknown_inbox,
        caller_is_authorized_owner: true,
        last_acknowledged_seq: Some(3),
        dispatches_since_ack: std::slice::from_ref(&dispatch),
        relief_beacon_ack_count: 0,
    })
    .expect("expected deferred harvest header");
    assert!(deferred_unknown.yielded_to_safety_reconciliation);
    assert_eq!(
        deferred_unknown.display_priority,
        HarvestHeaderPriorityV1::DeferredBehindSafetyReconciliation
    );
    assert!(!deferred_unknown.issues_ledger_reward);
    assert_no_banned_emotion_terms(&deferred_unknown.headline);

    // GrantOrControlRisk forces deferral
    let grant_inbox = DilemmaInboxView::from_candidates(
        DilemmaWindowCompletenessV1::CompleteSinceAck,
        vec![make_card(
            DilemmaPriorityClassV1::GrantOrControlRisk,
            "control_lost",
        )],
    );
    let deferred_grant = derive_harvest_unpack_header(&HarvestUnpackHeaderInputV1 {
        inbox: &grant_inbox,
        caller_is_authorized_owner: true,
        last_acknowledged_seq: Some(3),
        dispatches_since_ack: std::slice::from_ref(&dispatch),
        relief_beacon_ack_count: 0,
    })
    .expect("expected deferred harvest header");
    assert!(deferred_grant.yielded_to_safety_reconciliation);
    assert_eq!(
        deferred_grant.display_priority,
        HarvestHeaderPriorityV1::DeferredBehindSafetyReconciliation
    );

    // Unauthorized caller forces deferral even with empty inbox
    let empty_inbox = DilemmaInboxView::default();
    let deferred_unauth = derive_harvest_unpack_header(&HarvestUnpackHeaderInputV1 {
        inbox: &empty_inbox,
        caller_is_authorized_owner: false,
        last_acknowledged_seq: Some(3),
        dispatches_since_ack: std::slice::from_ref(&dispatch),
        relief_beacon_ack_count: 0,
    })
    .expect("expected deferred harvest header for unauthorized caller");
    assert!(deferred_unauth.yielded_to_safety_reconciliation);
    assert_eq!(
        deferred_unauth.display_priority,
        HarvestHeaderPriorityV1::DeferredBehindSafetyReconciliation
    );
}

#[test]
fn bilingual_templates_avoid_banned_terms_and_sanitize_raw_action_codes() {
    let cases = [
        ("Queue build_factory_smelter_mk1", "Smelter Mk1"),
        ("m4_factory_miner_mk1", "Miner Mk1"),
        ("refine_iron_ingot", "Iron Ingot"),
        ("ClearByproductToSink", "Byproduct"),
        ("BackfillSlagSubgrade", "Slag Subgrade"),
    ];
    for (raw, expected_en_substring) in cases {
        let label = format_readable_agency_action_label(raw);
        assert!(
            label.en_us.contains(expected_en_substring),
            "expected `{expected_en_substring}` in `{}`",
            label.en_us
        );
        assert!(!label.zh_cn.contains(raw));
        assert!(!label.en_us.contains(raw));
        assert_no_banned_emotion_terms(&label);
    }

    let stacks = vec![MaterialStack::new("iron_ingot", 4)];
    let refs = vec!["rcpt-copy".to_string()];
    let mut input = base_input(&stacks, &refs);
    input.risk_posture = RiskPosturePresetV1::SprintToCap;
    input.electricity_after = 5;
    input.unguarded_baseline = Some(CounterfactualBaselineV1 {
        electricity_after: 1,
        durability_loss_ppm: 50_000,
        transit_loss_units: 2,
    });
    let dispatch = derive_outcome_dispatch(&input);
    assert_no_banned_emotion_terms(&dispatch.headline);
    assert_no_banned_emotion_terms(&dispatch.causal_pivot_line);
}

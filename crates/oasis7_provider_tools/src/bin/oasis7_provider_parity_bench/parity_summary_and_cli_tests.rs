use super::*;

#[test]
fn recovery_ledger_happy_path_records_ordered_host_resolution() {
    let assessment = recovery_ledger_with_error_and_resolution(1).assess();
    assert_eq!(assessment.trace_validity.as_str(), "valid");
    assert_eq!(assessment.metric.numerator, 1);
    assert_eq!(assessment.metric.denominator, 1);
    assert_eq!(assessment.metric.value, Some(1.0));
    assert_eq!(assessment.metric.gate_status, "evaluable");
    assert_eq!(assessment.recovery_events.len(), 2);
    assert_eq!(assessment.recovery_events[0].event_seq, 1);
    assert_eq!(assessment.recovery_events[1].event_seq, 2);
    assert_eq!(
        assessment.recovery_events[0].request_digest.as_deref(),
        Some(ORIGIN_DIGEST)
    );
    assert_eq!(
        assessment.recovery_events[1].authority.as_deref(),
        Some("runtime_or_fixture_host")
    );
    assert_eq!(
        assessment.recovery_events[1].origin_turn_id.as_deref(),
        Some("turn-1")
    );
    assert_eq!(
        assessment.recovery_events[1]
            .origin_request_digest
            .as_deref(),
        Some(ORIGIN_DIGEST)
    );
    assert_eq!(
        assessment.recovery_events[1].sample_id.as_deref(),
        Some("sample-recovery")
    );
    assert_eq!(
        assessment.recovery_events[1].decision_request_id.as_deref(),
        Some("request-2")
    );
    assert_eq!(
        assessment.recovery_events[1].request_digest.as_deref(),
        Some(RECOVERY_DIGEST)
    );
    assert_eq!(assessment.recovery_events[1].retry_seq, Some(2));
}

#[test]
fn recovery_ledger_rejects_resolution_before_semantic_retry() {
    let mut ledger = RecoveryLedger::new("sample-retry");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin.clone()));
    let mut evidence = recovery_action(origin, "turn-2", "request-2", RECOVERY_DIGEST, 1);
    evidence.retry_seq = 1;
    assert!(ledger.record_action_committed(evidence).is_none());
    assert_eq!(ledger.assess().recovery_events.len(), 1);

    let mut events = recovery_ledger_with_error_and_resolution(1)
        .assess()
        .recovery_events;
    events[1].retry_seq = Some(1);
    let assessment = assess_recovery_events(events);
    assert_eq!(assessment.trace_validity.as_str(), "blocked");
    assert_eq!(assessment.metric.value, None);
    assert!(assessment.errors.iter().any(|error| {
        error.contains("recovery_resolved") && error.contains("retry_seq must be at least 2")
    }));
}

fn sample_recovery_event_pair() -> (RecoveryEvent, RecoveryEvent) {
    let error = RecoveryEvent {
        event_kind: "recoverable_error".to_string(),
        event_seq: 1,
        error_id: "error-1".to_string(),
        error_code: Some("timeout".to_string()),
        sample_id: Some("sample-recovery".to_string()),
        agent_id: "agent-1".to_string(),
        agent_session_id: "session-1".to_string(),
        recovery_chain_id: "chain-1".to_string(),
        agent_turn_id: "turn-1".to_string(),
        decision_request_id: Some("request-1".to_string()),
        request_digest: Some(ORIGIN_DIGEST.to_string()),
        retry_seq: Some(1),
        origin_turn_id: None,
        origin_request_digest: None,
        authority: None,
        runtime_outcome: None,
        authority_ref: None,
    };
    let resolved = RecoveryEvent {
        event_kind: "recovery_resolved".to_string(),
        event_seq: 2,
        error_id: "error-1".to_string(),
        error_code: None,
        sample_id: Some("sample-recovery".to_string()),
        agent_id: "agent-1".to_string(),
        agent_session_id: "session-1".to_string(),
        recovery_chain_id: "chain-1".to_string(),
        agent_turn_id: "turn-2".to_string(),
        decision_request_id: Some("request-2".to_string()),
        request_digest: Some(RECOVERY_DIGEST.to_string()),
        retry_seq: Some(2),
        origin_turn_id: Some("turn-1".to_string()),
        origin_request_digest: Some(ORIGIN_DIGEST.to_string()),
        authority: Some("runtime_or_fixture_host".to_string()),
        runtime_outcome: Some("action_committed".to_string()),
        authority_ref: Some("fixture-action://action-1".to_string()),
    };
    (error, resolved)
}

#[test]
fn recovery_ledger_rejects_resolved_event_without_sample_identity() {
    let (error, mut resolved) = sample_recovery_event_pair();
    resolved.sample_id = None;
    let assessment = assess_recovery_events(vec![error, resolved]);
    assert_eq!(assessment.trace_validity.as_str(), "blocked");
    assert!(
        assessment
            .errors
            .iter()
            .any(|error| { error.contains("recovery_resolved") && error.contains("sample_id") })
    );
}

#[test]
fn recovery_ledger_timeout_only_is_unresolved() {
    let assessment = recovery_ledger_with_error_and_resolution(0).assess();
    assert_eq!(assessment.metric.numerator, 0);
    assert_eq!(assessment.metric.denominator, 1);
    assert_eq!(assessment.metric.value, Some(0.0));
    assert_eq!(assessment.metric.gate_status, "evaluable");
}

#[test]
fn p0_005_goal_flag_cannot_replace_recovery_resolution() {
    let mut actions = BTreeMap::new();
    actions.insert("wait".to_string(), 1);
    let assessment = recovery_ledger_with_error_and_resolution(0).assess();
    let mut errors = BTreeMap::new();
    errors.insert("timeout".to_string(), 1);
    assert!(!scenario_goal_completed(
        "P0-005",
        &actions,
        &errors,
        0,
        &assessment.metric,
    ));
}

#[test]
fn recovery_ledger_partial_resolution_counts_occurrences() {
    let mut ledger = RecoveryLedger::new("sample-partial");
    let origin_one = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    let origin_two = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-2",
        "turn-2",
        "request-2",
        SECOND_ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin_one.clone()));
    ledger.record_recoverable_error(recovery_error(origin_two));
    let _ = ledger.record_action_committed(recovery_action(
        origin_one,
        "turn-3",
        "request-3",
        RECOVERY_DIGEST,
        1,
    ));
    let assessment = ledger.assess();
    assert_eq!(assessment.metric.numerator, 1);
    assert_eq!(assessment.metric.denominator, 2);
    assert_eq!(assessment.metric.value, Some(0.5));
}

#[test]
fn recovery_ledger_unrelated_success_does_not_resolve_pending_error() {
    let mut ledger = RecoveryLedger::new("sample-unrelated");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin.clone()));
    let unrelated_origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-unrelated",
        "request-unrelated",
        SECOND_ORIGIN_DIGEST,
    );
    assert!(
        ledger
            .record_action_committed(recovery_action(
                unrelated_origin,
                "turn-2",
                "request-2",
                RECOVERY_DIGEST,
                1,
            ))
            .is_none()
    );
    let assessment = ledger.assess();
    assert_eq!(assessment.metric.numerator, 0);
    assert_eq!(assessment.metric.denominator, 1);
}

#[test]
fn recovery_ledger_wrong_chain_does_not_resolve_pending_error() {
    let mut ledger = RecoveryLedger::new("sample-wrong-chain");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin));
    let wrong_chain = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-2",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    assert!(
        ledger
            .record_action_committed(recovery_action(
                wrong_chain,
                "turn-2",
                "request-2",
                RECOVERY_DIGEST,
                1,
            ))
            .is_none()
    );
    assert_eq!(ledger.assess().metric.numerator, 0);
}

#[test]
fn recovery_ledger_cross_agent_success_does_not_resolve_pending_error() {
    let mut ledger = RecoveryLedger::new("sample-cross-agent");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin));
    let other_agent = recovery_lineage(
        "agent-2",
        "session-2",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    assert!(
        ledger
            .record_action_committed(recovery_action(
                other_agent,
                "turn-2",
                "request-2",
                RECOVERY_DIGEST,
                1,
            ))
            .is_none()
    );
    assert_eq!(ledger.assess().metric.numerator, 0);
}

#[test]
fn recovery_ledger_missing_chain_evidence_stays_unresolved() {
    let mut ledger = RecoveryLedger::new("sample-missing-chain");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin));
    let missing_chain = recovery_lineage(
        "agent-1",
        "session-1",
        "",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    assert!(
        ledger
            .record_action_committed(recovery_action(
                missing_chain.clone(),
                "turn-2",
                "request-2",
                RECOVERY_DIGEST,
                1,
            ))
            .is_none()
    );
    assert!(missing_chain.recovery_chain_id.is_empty());
    assert_eq!(ledger.assess().metric.numerator, 0);
}

#[test]
fn recovery_ledger_duplicate_resolution_is_counted_once() {
    let mut ledger = RecoveryLedger::new("sample-duplicate");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin.clone()));
    let evidence = recovery_action(origin, "turn-2", "request-2", RECOVERY_DIGEST, 1);
    assert!(ledger.record_action_committed(evidence.clone()).is_some());
    assert!(ledger.record_action_committed(evidence).is_none());
    let assessment = ledger.assess();
    assert_eq!(assessment.metric.numerator, 1);
    assert_eq!(assessment.metric.denominator, 1);
    assert_eq!(assessment.recovery_events.len(), 2);
}

#[test]
fn recovery_ledger_action_authority_must_bind_to_action_id() {
    let mut ledger = RecoveryLedger::new("sample-authority-binding");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin.clone()));
    let mut mismatched = recovery_action(origin.clone(), "turn-2", "request-2", RECOVERY_DIGEST, 7);
    mismatched.authority_ref = "fixture-action://action-8".to_string();
    assert!(ledger.record_action_committed(mismatched).is_none());
    assert_eq!(ledger.assess().metric.numerator, 0);
    assert!(
        ledger
            .record_action_committed(recovery_action(
                origin,
                "turn-2",
                "request-2",
                RECOVERY_DIGEST,
                7,
            ))
            .is_some()
    );
    assert_eq!(ledger.assess().metric.numerator, 1);
}

#[test]
fn recovery_ledger_zero_case_is_not_evaluable() {
    let assessment = RecoveryLedger::new("sample-zero").assess();
    assert_eq!(assessment.metric.numerator, 0);
    assert_eq!(assessment.metric.denominator, 0);
    assert_eq!(assessment.metric.value, None);
    assert_eq!(
        assessment.metric.zero_case.as_deref(),
        Some("not_applicable")
    );
    assert_eq!(assessment.metric.gate_status, "not_evaluable");
}

#[test]
fn recovery_ledger_malformed_or_out_of_order_is_blocked() {
    let malformed = RecoveryEvent {
        event_kind: "recovery_resolved".to_string(),
        event_seq: 1,
        error_id: "error-1".to_string(),
        error_code: None,
        sample_id: None,
        agent_id: "agent-1".to_string(),
        agent_session_id: "session-1".to_string(),
        recovery_chain_id: "chain-1".to_string(),
        agent_turn_id: "turn-1".to_string(),
        decision_request_id: None,
        request_digest: None,
        retry_seq: None,
        origin_turn_id: Some("turn-0".to_string()),
        origin_request_digest: Some("blake3:origin".to_string()),
        authority: Some("runtime_or_fixture_host".to_string()),
        runtime_outcome: Some("action_committed".to_string()),
        authority_ref: None,
    };
    let error = RecoveryEvent {
        event_kind: "recoverable_error".to_string(),
        event_seq: 2,
        error_id: "error-1".to_string(),
        error_code: Some("timeout".to_string()),
        sample_id: Some("sample-recovery".to_string()),
        agent_id: "agent-1".to_string(),
        agent_session_id: "session-1".to_string(),
        recovery_chain_id: "chain-1".to_string(),
        agent_turn_id: "turn-0".to_string(),
        decision_request_id: Some("request-1".to_string()),
        request_digest: Some(ORIGIN_DIGEST.to_string()),
        retry_seq: Some(1),
        origin_turn_id: None,
        origin_request_digest: None,
        authority: None,
        runtime_outcome: None,
        authority_ref: None,
    };
    let assessment = assess_recovery_events(vec![malformed, error]);
    assert_eq!(assessment.trace_validity.as_str(), "blocked");
    assert_eq!(assessment.metric.gate_status, "blocked");
    assert_eq!(assessment.metric.value, None);
    assert_eq!(assessment.metric.denominator, 1);
    assert_eq!(
        RECOVERY_METRIC_SCHEMA_VERSION,
        "recoverable_error_resolution_rate.v1"
    );
}

#[test]
fn recovery_ledger_binds_resolved_origin_digest_to_original_error() {
    let (error, mut resolved) = sample_recovery_event_pair();
    resolved.origin_request_digest = Some(SECOND_ORIGIN_DIGEST.to_string());
    let assessment = assess_recovery_events(vec![error, resolved]);
    assert_eq!(assessment.trace_validity.as_str(), "blocked");
    assert_eq!(assessment.metric.gate_status, "blocked");
    assert_eq!(assessment.metric.value, None);
    assert!(assessment.errors.iter().any(|error| {
        error.contains("origin_request_digest") && error.contains("does not match")
    }));
}

#[test]
fn recovery_ledger_rejects_malformed_origin_request_digest() {
    let (error, mut resolved) = sample_recovery_event_pair();
    resolved.origin_request_digest = Some("blake3:origin".to_string());
    let assessment = assess_recovery_events(vec![error, resolved]);
    assert_eq!(assessment.trace_validity.as_str(), "blocked");
    assert_eq!(assessment.metric.gate_status, "blocked");
    assert!(
        assessment.errors.iter().any(|error| {
            error.contains("origin_request_digest") && error.contains("canonical")
        })
    );
}

#[test]
fn classify_trace_error_detects_timeout() {
    let trace = AgentDecisionTrace {
        agent_id: "agent-1".to_string(),
        time: 1,
        decision: AgentDecision::Wait,
        llm_input: None,
        llm_output: None,
        llm_error: Some("timeout: provider request timed out".to_string()),
        parse_error: None,
        llm_diagnostics: None,
        llm_effect_intents: Vec::new(),
        llm_effect_receipts: Vec::new(),
        llm_step_trace: Vec::new(),
        llm_prompt_section_trace: Vec::new(),
        llm_chat_messages: Vec::new(),
    };
    assert_eq!(
        classify_trace_error(Some(&trace), None).as_deref(),
        Some("timeout")
    );
}

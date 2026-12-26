//! Settled-progress lineage summarization, window completeness, and policy option builders.

use super::*;

pub(super) fn receipt_matches_card_scope(
    receipt: &DilemmaCommittedReceiptV1,
    scope: CardLineageScope<'_>,
) -> bool {
    match scope {
        CardLineageScope::Policy(policy) => {
            receipt.policy_id.as_deref() == Some(policy.policy_id.as_str())
                || receipt.owner_control_refs.iter().any(|r| {
                    r == &policy.policy_id || r == &format!("standing_policy:{}", policy.policy_id)
                })
        }
        CardLineageScope::GrantIntent {
            grant_id,
            intent_id,
            ..
        } => {
            if let Some(rid_intent) = receipt.intent_id.as_deref() {
                rid_intent == intent_id
                    && receipt
                        .grant_id
                        .as_deref()
                        .is_none_or(|gid| gid == grant_id)
            } else {
                receipt.grant_id.as_deref() == Some(grant_id)
            }
        }
        CardLineageScope::Factory {
            factory_id,
            intent_id,
        } => {
            receipt.target_object_id.as_deref() == Some(factory_id)
                || (intent_id.is_some()
                    && receipt.intent_id.as_deref() == intent_id
                    && receipt.target_object_id.is_none())
        }
    }
}

pub(super) fn domain_event_matches_fallback_scope(
    agent_id: &str,
    event: &DomainEvent,
    scope: CardLineageScope<'_>,
) -> bool {
    match event {
        DomainEvent::RecipeStarted {
            requester_agent_id,
            factory_id,
            recipe_id,
            ..
        }
        | DomainEvent::RecipeCompleted {
            requester_agent_id,
            factory_id,
            recipe_id,
            ..
        } => {
            requester_agent_id == agent_id
                && match scope {
                    CardLineageScope::Policy(p) => {
                        factory_id == &p.target_scope.object_id
                            && p.target_scope
                                .recipe_id
                                .as_deref()
                                .is_none_or(|e| e == recipe_id)
                    }
                    CardLineageScope::GrantIntent { object_id, .. } => factory_id == object_id,
                    CardLineageScope::Factory {
                        factory_id: fid, ..
                    } => factory_id == fid,
                }
        }
        DomainEvent::MaterialTransitStarted {
            requester_agent_id,
            from_ledger,
            to_ledger,
            ..
        }
        | DomainEvent::MaterialTransitCompleted {
            requester_agent_id,
            from_ledger,
            to_ledger,
            ..
        }
        | DomainEvent::MaterialTransferred {
            requester_agent_id,
            from_ledger,
            to_ledger,
            ..
        } => {
            requester_agent_id == agent_id
                && match scope {
                    CardLineageScope::Policy(p) => {
                        let allows = p.target_scope.allowed_action_kinds.is_empty()
                            || p.target_scope.allowed_action_kinds.iter().any(|k| {
                                matches!(k.as_str(), "TransferMaterial" | "transfer_material" | "*")
                            });
                        allows
                            && (ledger_matches_object(from_ledger, &p.target_scope.object_id)
                                || ledger_matches_object(to_ledger, &p.target_scope.object_id))
                    }
                    CardLineageScope::GrantIntent { object_id, .. } => {
                        ledger_matches_object(from_ledger, object_id)
                            || ledger_matches_object(to_ledger, object_id)
                    }
                    CardLineageScope::Factory { factory_id, .. } => {
                        ledger_matches_object(from_ledger, factory_id)
                            || ledger_matches_object(to_ledger, factory_id)
                    }
                }
        }
        _ => false,
    }
}

pub(super) fn build_scoped_settled_progress_summary(
    input: &DilemmaInboxProjectionInputV1<'_>,
    agent_id: &str,
    window_completeness: DilemmaWindowCompletenessV1,
    earliest_retained_event_seq: Option<u64>,
    current_balances: &BTreeMap<String, u64>,
    scope: CardLineageScope<'_>,
) -> DilemmaSettledProgressSummaryV1 {
    let ack_floor = input.last_acknowledged_seq.unwrap_or(0);
    let scoped_receipts: Vec<&DilemmaCommittedReceiptV1> = input
        .committed_receipts
        .iter()
        .filter(|receipt| receipt_matches_card_scope(receipt, scope))
        .collect();
    let applied_action_ids: BTreeSet<u64> = scoped_receipts
        .iter()
        .filter(|receipt| receipt.applied)
        .map(|receipt| receipt.action_id)
        .collect();
    let applied_event_seqs: BTreeSet<u64> = scoped_receipts
        .iter()
        .filter(|receipt| receipt.applied)
        .flat_map(|receipt| receipt.domain_event_refs.iter().copied())
        .collect();
    let mut settled_grant_spent_units = 0_u64;
    let mut receipt_set = BTreeSet::new();
    let mut settled_output_stacks = Vec::new();
    if window_completeness == DilemmaWindowCompletenessV1::CompleteSinceAck {
        for receipt in &scoped_receipts {
            if receipt
                .commit_event_seq()
                .is_some_and(|seq| seq > ack_floor)
            {
                receipt_set.insert(receipt.receipt_id.clone());
                let grant_matches_policy = match scope {
                    CardLineageScope::Policy(policy) => receipt
                        .grant_id
                        .as_deref()
                        .is_none_or(|gid| gid == policy.bound_grant_id),
                    CardLineageScope::GrantIntent { grant_id, .. } => receipt
                        .grant_id
                        .as_deref()
                        .is_none_or(|gid| gid == grant_id),
                    CardLineageScope::Factory { .. } => true,
                };
                if receipt.applied && grant_matches_policy {
                    settled_grant_spent_units =
                        settled_grant_spent_units.saturating_add(receipt.cost_units);
                }
            }
        }
        let mut totals: BTreeMap<String, i64> = BTreeMap::new();
        let has_causal_ledger = !input.committed_receipts.is_empty();
        for (seq, event) in input.retained_domain_events {
            if *seq <= ack_floor {
                continue;
            }
            let event_job_id = match event {
                DomainEvent::RecipeStarted { job_id, .. }
                | DomainEvent::RecipeCompleted { job_id, .. }
                | DomainEvent::MaterialTransitStarted { job_id, .. }
                | DomainEvent::MaterialTransitCompleted { job_id, .. } => Some(*job_id),
                DomainEvent::MaterialTransferred { transfer_id, .. } => *transfer_id,
                _ => None,
            };
            let matches_card = if has_causal_ledger {
                match scope {
                    CardLineageScope::Policy(_) | CardLineageScope::GrantIntent { .. } => {
                        applied_event_seqs.contains(seq)
                            || event_job_id.is_some_and(|jid| applied_action_ids.contains(&jid))
                    }
                    CardLineageScope::Factory { .. } => {
                        applied_event_seqs.contains(seq)
                            || event_job_id.is_some_and(|jid| applied_action_ids.contains(&jid))
                            || domain_event_matches_fallback_scope(agent_id, event, scope)
                    }
                }
            } else {
                domain_event_matches_fallback_scope(agent_id, event, scope)
            };
            if !matches_card {
                continue;
            }
            let mut add_tot = |k: &str, d: i64| {
                if d != 0 {
                    let e = totals.entry(k.to_string()).or_insert(0);
                    *e = e.saturating_add(d);
                }
            };
            match event {
                DomainEvent::RecipeStarted {
                    requester_agent_id,
                    consume,
                    consume_ledger,
                    ..
                } if requester_agent_id == agent_id
                    && (ledger_owned_by_agent(input.state, consume_ledger, agent_id)
                        || matches!(consume_ledger, MaterialLedgerId::Factory(fid) if !input.state.factories.contains_key(fid))) =>
                {
                    for s in consume.iter().filter(|s| s.amount > 0) {
                        add_tot(&s.kind, -s.amount);
                    }
                }
                DomainEvent::RecipeCompleted {
                    requester_agent_id,
                    job_id,
                    produce,
                    byproducts,
                    ..
                } if requester_agent_id == agent_id => {
                    receipt_set.insert(format!("recipe_receipt:{job_id}"));
                    for s in produce
                        .iter()
                        .chain(byproducts.iter())
                        .filter(|s| s.amount > 0)
                    {
                        add_tot(&s.kind, s.amount);
                    }
                }
                DomainEvent::MaterialTransitStarted {
                    requester_agent_id,
                    from_ledger,
                    to_ledger,
                    kind,
                    amount,
                    ..
                } if requester_agent_id == agent_id
                    && *amount > 0
                    && ledger_owned_by_agent(input.state, from_ledger, agent_id)
                    && !ledger_owned_by_agent(input.state, to_ledger, agent_id) =>
                {
                    add_tot(kind, -*amount);
                }
                DomainEvent::MaterialTransitCompleted {
                    requester_agent_id,
                    job_id,
                    from_ledger,
                    to_ledger,
                    kind,
                    received_amount,
                    loss_amount,
                    ..
                } if requester_agent_id == agent_id => {
                    receipt_set.insert(format!("transit_receipt:{job_id}"));
                    match (
                        ledger_owned_by_agent(input.state, from_ledger, agent_id),
                        ledger_owned_by_agent(input.state, to_ledger, agent_id),
                    ) {
                        (false, true) if *received_amount > 0 => add_tot(kind, *received_amount),
                        (true, true) if *loss_amount > 0 => add_tot(kind, -*loss_amount),
                        _ => {}
                    }
                }
                DomainEvent::MaterialTransferred {
                    requester_agent_id,
                    transfer_id,
                    from_ledger,
                    to_ledger,
                    kind,
                    amount,
                    ..
                } if requester_agent_id == agent_id && *amount > 0 => {
                    if let Some(tid) = transfer_id {
                        receipt_set.insert(format!("direct_transfer_receipt:{tid}"));
                    }
                    match (
                        ledger_owned_by_agent(input.state, from_ledger, agent_id),
                        ledger_owned_by_agent(input.state, to_ledger, agent_id),
                    ) {
                        (false, true) => add_tot(kind, *amount),
                        (true, false) => add_tot(kind, -*amount),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        settled_output_stacks = totals
            .into_iter()
            .filter(|(_, amount)| *amount > 0)
            .map(|(kind, amount)| MaterialStack { kind, amount })
            .collect();
        if receipt_set.is_empty() && !has_causal_ledger {
            for r in input.receipt_refs {
                receipt_set.insert(r.clone());
            }
        }
    }
    DilemmaSettledProgressSummaryV1 {
        window_completeness,
        last_acknowledged_seq: input.last_acknowledged_seq,
        earliest_retained_event_seq,
        settled_output_stacks,
        settled_grant_spent_units,
        current_authoritative_balances: current_balances.clone(),
        receipt_refs: receipt_set.into_iter().collect(),
    }
}

pub(super) fn compute_window_completeness(
    input: &DilemmaInboxProjectionInputV1<'_>,
    agent_id: &str,
) -> (DilemmaWindowCompletenessV1, Option<u64>) {
    let earliest = input
        .earliest_retained_event_seq_override
        .or_else(|| input.retained_domain_events.first().map(|(seq, _)| *seq));
    let ack = input.last_acknowledged_seq.unwrap_or(0);
    let pol_max = input
        .standing_policies
        .iter()
        .filter(|p| p.agent_id == agent_id)
        .map(|p| {
            let esc = match &p.status {
                StandingPolicyStatusV1::Escalated(r) => r.blocking_cut_seq,
                _ => 0,
            };
            p.last_event_seq.max(esc)
        })
        .max()
        .unwrap_or(0);
    let latest_known = input
        .latest_known_event_seq_override
        .unwrap_or(0)
        .max(input.retained_domain_events.last().map_or(0, |(s, _)| *s))
        .max(pol_max)
        .max(
            input
                .state
                .agents
                .get(agent_id)
                .and_then(|c| c.intent.as_ref())
                .map_or(0, |i| i.event_seq),
        )
        .max(
            input
                .committed_receipts
                .iter()
                .filter_map(DilemmaCommittedReceiptV1::commit_event_seq)
                .max()
                .unwrap_or(0),
        );
    let has_gap = match earliest {
        Some(e) => (input.journal_evicted_count > 0 || e > 1) && e > ack.saturating_add(1),
        None => input.journal_evicted_count > 0 || latest_known > ack,
    };
    let mode = if has_gap {
        DilemmaWindowCompletenessV1::SnapshotFallbackWithGap
    } else {
        DilemmaWindowCompletenessV1::CompleteSinceAck
    };
    (mode, earliest)
}

pub(super) fn classify_policy_escalation_priority(
    trigger: StandingPolicyEscalationTriggerKindV1,
) -> DilemmaPriorityClassV1 {
    match trigger {
        StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown => {
            DilemmaPriorityClassV1::PriorOutcomeUnknown
        }
        StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted
        | StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked => {
            DilemmaPriorityClassV1::GrantOrControlRisk
        }
        StandingPolicyEscalationTriggerKindV1::RemainingCapBelowMinQuantum
        | StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached
        | StandingPolicyEscalationTriggerKindV1::BatchPerJobExceeded
        | StandingPolicyEscalationTriggerKindV1::TransitLossExceeded
        | StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold
        | StandingPolicyEscalationTriggerKindV1::InputBelowMinBatch => {
            DilemmaPriorityClassV1::GuardrailEscalated
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn mk_opt(
    option_id: String,
    kind: DilemmaOptionKindV1,
    label: &str,
    action_ref: String,
    creates_new_request_identity: bool,
    allowed: bool,
    cost: impl Into<String>,
    risk: &str,
    recommended: bool,
) -> DilemmaOptionV1 {
    DilemmaOptionV1 {
        option_id,
        kind,
        label: label.to_string(),
        action_ref,
        creates_new_request_identity,
        allowed,
        estimated_cost_summary: cost.into(),
        risk_summary: risk.to_string(),
        recommended,
    }
}

pub(super) fn build_policy_dilemma_options(
    state: &WorldState,
    agent_id: &str,
    policy: &StandingPolicyV1,
    record: &StandingPolicyEscalationRecordV1,
    authorizations: &[AgentDelegationAuthorizationV1],
) -> Vec<DilemmaOptionV1> {
    if record.trigger_kind == StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown {
        let req_id = record
            .blocking_request_id
            .clone()
            .or_else(|| {
                policy
                    .last_submitted_request
                    .as_ref()
                    .map(|r| r.request_id.clone())
            })
            .unwrap_or_else(|| "unknown_request".to_string());
        return vec![mk_opt(
            format!("reconcile:{}:{req_id}", policy.policy_id),
            DilemmaOptionKindV1::ReconcileOriginalRequest,
            "Reconcile original request outcome",
            format!("standing_policy:reconcile:{}:{req_id}", policy.policy_id),
            false,
            true,
            "0 electricity (read-only reconciliation)",
            "Verifies authoritative commit receipt without creating a duplicate job",
            true,
        )];
    }
    let electricity = state
        .agents
        .get(agent_id)
        .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
        .unwrap_or(0);
    let active_grant = authorizations.iter().find(|auth| {
        auth.grant.grant_id == policy.bound_grant_id
            && !auth.grant.revoked
            && state.time >= auth.grant.valid_from_tick
            && state.time <= auth.grant.valid_until_tick
    });
    let grant_has_budget = active_grant.is_some_and(|auth| auth.remaining_units > 0);
    let pid = &policy.policy_id;
    let agent_present = state.agents.contains_key(agent_id);
    match record.trigger_kind {
        StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted
        | StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked => vec![
            mk_opt(
                format!("renew_grant:{pid}"),
                DilemmaOptionKindV1::RenewOrExpandGrant,
                "Renew or expand delegation grant & resume policy",
                format!("standing_policy:renew_grant:{pid}"),
                true,
                agent_present,
                "0 upfront electricity; updates owner grant ceiling",
                "Re-enables policy submissions within hard guardrails",
                electricity > 0,
            ),
            mk_opt(
                format!("hold:{pid}"),
                DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                "Keep policy paused and retain settled output",
                format!("standing_policy:pause:{pid}"),
                false,
                true,
                "0 electricity",
                "Zero new spend; all settled outputs remain intact",
                electricity <= 0,
            ),
        ],
        _ => {
            let can_adjust = electricity > 0 && grant_has_budget;
            let adjust_risk = if can_adjust {
                "Lowers guardrail reserve margin for subsequent policy batches"
            } else {
                "Unavailable until electricity > 0 and bound grant has remaining budget"
            };
            vec![
                mk_opt(
                    format!("adjust_guardrail:{pid}"),
                    DilemmaOptionKindV1::AdjustGuardrailOnce,
                    "Adjust guardrail threshold and resume policy",
                    format!("standing_policy:resume:{pid}"),
                    true,
                    can_adjust,
                    format!(
                        "Available electricity: {}; active grant remaining: {}",
                        electricity.max(0),
                        active_grant.map_or(0, |a| a.remaining_units)
                    ),
                    adjust_risk,
                    can_adjust,
                ),
                mk_opt(
                    format!("prep_power_or_maint:{pid}"),
                    DilemmaOptionKindV1::SwitchToPowerOrMaintenancePrep,
                    "Switch to power recovery or maintenance preparation",
                    format!(
                        "gameplay:prepare_recovery:{}",
                        policy.target_scope.object_id
                    ),
                    true,
                    agent_present,
                    "Uses direct owner recovery/maintenance quote",
                    "Restores electricity/durability margin before resuming policy",
                    !can_adjust,
                ),
                mk_opt(
                    format!("hold:{pid}"),
                    DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                    "Hold line and preserve settled output",
                    format!("standing_policy:pause:{pid}"),
                    false,
                    true,
                    "0 electricity",
                    "No new dispatches; preserves remaining electricity and outputs",
                    false,
                ),
            ]
        }
    }
}

//! Shared deterministic `DilemmaInboxView` read-model builder (`DES-WR-IA-014`, `DES-ADOPT-008`).
//!
//! Derives `<= 2` prioritized `DilemmaCardV1` cards from authoritative `WorldState`,
//! bounded retained domain events, and current owner audience without mutating state
//! or synthesizing offline yields.
// dark: #9838

use oasis7_agent_api::dilemma_projection::{
    DilemmaCardV1, DilemmaEscalationCauseV1, DilemmaInboxView, DilemmaOptionKindV1,
    DilemmaOptionV1, DilemmaPriorityClassV1, DilemmaSettledProgressSummaryV1,
    DilemmaWindowCompletenessV1,
};
use oasis7_agent_api::standing_policy::{
    StandingPolicyEscalationRecordV1, StandingPolicyEscalationTriggerKindV1,
    StandingPolicyStatusV1, StandingPolicyV1,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;
use oasis7_world_state::{
    DomainEvent, FactoryProductionStatus, MaterialLedgerId, MaterialStack, WorldState,
};
use std::collections::BTreeMap;

/// Critical factory durability threshold (`20%` = `200_000 ppm`) requiring player decision.
// dark: #9838
pub const CRITICAL_FACTORY_DURABILITY_PPM: i64 = 200_000;

// dark: #9838
#[derive(Debug, Clone)]
pub struct DilemmaInboxProjectionInputV1<'a> {
    pub state: &'a WorldState,
    /// Retained `(event_seq, DomainEvent)` window in ascending sequence order.
    pub retained_domain_events: &'a [(u64, DomainEvent)],
    pub journal_evicted_count: u64,
    /// Earliest retained `WorldEvent` sequence id across all journal event bodies.
    pub earliest_retained_event_seq_override: Option<u64>,
    /// Latest committed `WorldEvent` sequence id observed by the host journal/snapshot.
    pub latest_known_event_seq_override: Option<u64>,
    /// Optional authoritative live owner resolution from `World::current_agent_owner`:
    /// `Some(Some(owner))` uses `owner`, `Some(None)` denies access even if `WorldState`
    /// retains a starter row (e.g. revoked participant session), and `None` resolves via
    /// `WorldState::resolved_agent_owner`.
    pub authoritative_live_owner_id: Option<Option<&'a str>>,
    pub caller_owner_id: Option<&'a str>,
    pub controlled_agent_id: Option<&'a str>,
    pub last_acknowledged_seq: Option<u64>,
    pub standing_policies: &'a [StandingPolicyV1],
    pub delegation_authorizations: &'a [AgentDelegationAuthorizationV1],
    pub receipt_refs: &'a [String],
}

fn resolve_live_owner_id(
    state: &WorldState,
    agent_id: &str,
    authoritative_live_owner_id: Option<Option<&str>>,
) -> Option<String> {
    match authoritative_live_owner_id {
        Some(Some(owner)) if !owner.is_empty() => Some(owner.to_string()),
        Some(_) => None,
        None => state
            .resolved_agent_owner(agent_id)
            .map(|resolved| resolved.player_id),
    }
}

fn authoritative_balances_for_agent(state: &WorldState, agent_id: &str) -> BTreeMap<String, u64> {
    let mut balances = BTreeMap::new();
    let electricity = state
        .agents
        .get(agent_id)
        .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
        .unwrap_or(0);
    balances.insert(
        "electricity".to_string(),
        u64::try_from(electricity.max(0)).unwrap_or(0),
    );
    let data = state
        .agents
        .get(agent_id)
        .map(|cell| cell.state.resources.get(ResourceKind::Data))
        .unwrap_or(0);
    if data > 0 {
        balances.insert("data".to_string(), u64::try_from(data).unwrap_or(0));
    }

    let mut owned_ledgers = vec![MaterialLedgerId::agent(agent_id)];
    for factory in state.factories.values() {
        if factory.builder_agent_id == agent_id {
            if !owned_ledgers.contains(&factory.input_ledger) {
                owned_ledgers.push(factory.input_ledger.clone());
            }
            if !owned_ledgers.contains(&factory.output_ledger) {
                owned_ledgers.push(factory.output_ledger.clone());
            }
        }
    }
    for site_auth in state.factory_site_authorities.values() {
        if site_auth.owner_agent_id == agent_id {
            let site_ledger = MaterialLedgerId::Site(site_auth.site_id.clone());
            if !owned_ledgers.contains(&site_ledger) {
                owned_ledgers.push(site_ledger);
            }
        }
    }

    for ledger in &owned_ledgers {
        if let Some(ledger_map) = state.material_ledgers.get(ledger) {
            for (kind, amount) in ledger_map {
                if *amount > 0 {
                    let entry = balances.entry(format!("material:{kind}")).or_insert(0);
                    *entry = entry.saturating_add(u64::try_from(*amount).unwrap_or(0));
                }
            }
        }
    }
    balances
}

fn aggregate_settled_outputs_since_ack(
    agent_id: &str,
    retained_domain_events: &[(u64, DomainEvent)],
    ack_floor: u64,
) -> Vec<MaterialStack> {
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for (seq, event) in retained_domain_events {
        if *seq <= ack_floor {
            continue;
        }
        match event {
            DomainEvent::RecipeCompleted {
                requester_agent_id,
                produce,
                ..
            } if requester_agent_id == agent_id => {
                for stack in produce {
                    if stack.amount > 0 {
                        let entry = totals.entry(stack.kind.clone()).or_insert(0);
                        *entry = entry.saturating_add(stack.amount);
                    }
                }
            }
            DomainEvent::MaterialTransitCompleted {
                requester_agent_id,
                kind,
                received_amount,
                ..
            } if requester_agent_id == agent_id && *received_amount > 0 => {
                let entry = totals.entry(kind.clone()).or_insert(0);
                *entry = entry.saturating_add(*received_amount);
            }
            _ => {}
        }
    }
    totals
        .into_iter()
        .map(|(kind, amount)| MaterialStack { kind, amount })
        .collect()
}

fn max_known_event_seq(input: &DilemmaInboxProjectionInputV1<'_>, agent_id: &str) -> u64 {
    let from_override = input.latest_known_event_seq_override.unwrap_or(0);
    let from_events = input
        .retained_domain_events
        .last()
        .map_or(0, |(seq, _)| *seq);
    let from_policies = input
        .standing_policies
        .iter()
        .filter(|p| p.agent_id == agent_id)
        .map(|p| {
            let esc_seq = match &p.status {
                StandingPolicyStatusV1::Escalated(rec) => rec.blocking_cut_seq,
                _ => 0,
            };
            p.last_event_seq.max(esc_seq)
        })
        .max()
        .unwrap_or(0);
    let from_intent = input
        .state
        .agents
        .get(agent_id)
        .and_then(|cell| cell.intent.as_ref())
        .map_or(0, |intent| intent.event_seq);
    from_override
        .max(from_events)
        .max(from_policies)
        .max(from_intent)
}

fn compute_window_completeness(
    input: &DilemmaInboxProjectionInputV1<'_>,
    agent_id: &str,
) -> (DilemmaWindowCompletenessV1, Option<u64>) {
    let earliest_retained = input
        .earliest_retained_event_seq_override
        .or_else(|| input.retained_domain_events.first().map(|(seq, _)| *seq));
    let ack = input.last_acknowledged_seq.unwrap_or(0);
    let latest_known = max_known_event_seq(input, agent_id);

    if input.journal_evicted_count > 0 {
        match earliest_retained {
            Some(earliest) if earliest > ack.saturating_add(1) => {
                return (
                    DilemmaWindowCompletenessV1::SnapshotFallbackWithGap,
                    Some(earliest),
                );
            }
            None if latest_known > ack => {
                return (DilemmaWindowCompletenessV1::SnapshotFallbackWithGap, None);
            }
            None => {
                return (DilemmaWindowCompletenessV1::SnapshotFallbackWithGap, None);
            }
            _ => {}
        }
    }
    match earliest_retained {
        Some(earliest) if earliest > 1 && earliest > ack.saturating_add(1) => {
            return (
                DilemmaWindowCompletenessV1::SnapshotFallbackWithGap,
                Some(earliest),
            );
        }
        None if latest_known > ack => {
            return (DilemmaWindowCompletenessV1::SnapshotFallbackWithGap, None);
        }
        _ => {}
    }
    (
        DilemmaWindowCompletenessV1::CompleteSinceAck,
        earliest_retained,
    )
}

fn classify_policy_escalation_priority(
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

fn build_policy_dilemma_options(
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
        return vec![DilemmaOptionV1 {
            option_id: format!("reconcile:{}:{req_id}", policy.policy_id),
            kind: DilemmaOptionKindV1::ReconcileOriginalRequest,
            label: "Reconcile original request outcome".to_string(),
            action_ref: format!("standing_policy:reconcile:{}:{req_id}", policy.policy_id),
            creates_new_request_identity: false,
            allowed: true,
            estimated_cost_summary: "0 electricity (read-only reconciliation)".to_string(),
            risk_summary: "Verifies authoritative commit receipt without creating a duplicate job"
                .to_string(),
            recommended: true,
        }];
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

    match record.trigger_kind {
        StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted
        | StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked => vec![
            DilemmaOptionV1 {
                option_id: format!("renew_grant:{}", policy.policy_id),
                kind: DilemmaOptionKindV1::RenewOrExpandGrant,
                label: "Renew or expand delegation grant & resume policy".to_string(),
                action_ref: format!("standing_policy:renew_grant:{}", policy.policy_id),
                creates_new_request_identity: true,
                allowed: state.agents.contains_key(agent_id),
                estimated_cost_summary: "0 upfront electricity; updates owner grant ceiling"
                    .to_string(),
                risk_summary: "Re-enables policy submissions within hard guardrails".to_string(),
                recommended: electricity > 0,
            },
            DilemmaOptionV1 {
                option_id: format!("hold:{}", policy.policy_id),
                kind: DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                label: "Keep policy paused and retain settled output".to_string(),
                action_ref: format!("standing_policy:pause:{}", policy.policy_id),
                creates_new_request_identity: false,
                allowed: true,
                estimated_cost_summary: "0 electricity".to_string(),
                risk_summary: "Zero new spend; all settled outputs remain intact".to_string(),
                recommended: electricity <= 0,
            },
        ],
        _ => {
            let can_adjust = electricity > 0 && grant_has_budget;
            vec![
                DilemmaOptionV1 {
                    option_id: format!("adjust_guardrail:{}", policy.policy_id),
                    kind: DilemmaOptionKindV1::AdjustGuardrailOnce,
                    label: "Adjust guardrail threshold and resume policy".to_string(),
                    action_ref: format!("standing_policy:resume:{}", policy.policy_id),
                    creates_new_request_identity: true,
                    allowed: can_adjust,
                    estimated_cost_summary: format!(
                        "Available electricity: {}; active grant remaining: {}",
                        electricity.max(0),
                        active_grant.map_or(0, |a| a.remaining_units)
                    ),
                    risk_summary: if can_adjust {
                        "Lowers guardrail reserve margin for subsequent policy batches".to_string()
                    } else {
                        "Unavailable until electricity > 0 and bound grant has remaining budget"
                            .to_string()
                    },
                    recommended: can_adjust,
                },
                DilemmaOptionV1 {
                    option_id: format!("prep_power_or_maint:{}", policy.policy_id),
                    kind: DilemmaOptionKindV1::SwitchToPowerOrMaintenancePrep,
                    label: "Switch to power recovery or maintenance preparation".to_string(),
                    action_ref: format!(
                        "gameplay:prepare_recovery:{}",
                        policy.target_scope.object_id
                    ),
                    creates_new_request_identity: true,
                    allowed: state.agents.contains_key(agent_id),
                    estimated_cost_summary: "Uses direct owner recovery/maintenance quote"
                        .to_string(),
                    risk_summary: "Restores electricity/durability margin before resuming policy"
                        .to_string(),
                    recommended: !can_adjust,
                },
                DilemmaOptionV1 {
                    option_id: format!("hold:{}", policy.policy_id),
                    kind: DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                    label: "Hold line and preserve settled output".to_string(),
                    action_ref: format!("standing_policy:pause:{}", policy.policy_id),
                    creates_new_request_identity: false,
                    allowed: true,
                    estimated_cost_summary: "0 electricity".to_string(),
                    risk_summary: "No new dispatches; preserves remaining electricity and outputs"
                        .to_string(),
                    recommended: false,
                },
            ]
        }
    }
}

/// Builds a deterministic, owner-scoped `DilemmaInboxView` (`<= 2` cards) from
/// authoritative `WorldState` and standing-policy escalations (`DES-WR-IA-014`).
// dark: #9838
pub fn build_dilemma_inbox_view(input: &DilemmaInboxProjectionInputV1<'_>) -> DilemmaInboxView {
    let (Some(caller_owner_id), Some(agent_id)) =
        (input.caller_owner_id, input.controlled_agent_id)
    else {
        return DilemmaInboxView::default();
    };
    let Some(live_owner_id) =
        resolve_live_owner_id(input.state, agent_id, input.authoritative_live_owner_id)
    else {
        return DilemmaInboxView::default();
    };
    // Strict audience isolation: spectators and former owners never receive cards.
    if live_owner_id != caller_owner_id {
        return DilemmaInboxView::default();
    }

    let (window_completeness, earliest_retained_event_seq) =
        compute_window_completeness(input, agent_id);
    let current_balances = authoritative_balances_for_agent(input.state, agent_id);
    let settled_output_stacks = match window_completeness {
        DilemmaWindowCompletenessV1::CompleteSinceAck => aggregate_settled_outputs_since_ack(
            agent_id,
            input.retained_domain_events,
            input.last_acknowledged_seq.unwrap_or(0),
        ),
        // Contract red line: never synthesize offline output stacks across a journal gap.
        DilemmaWindowCompletenessV1::SnapshotFallbackWithGap => Vec::new(),
    };

    let owner_authorizations: Vec<_> = input
        .delegation_authorizations
        .iter()
        .filter(|auth| auth.grant.owner_id == live_owner_id && auth.grant.agent_id == agent_id)
        .cloned()
        .collect();
    let total_grant_spent: u64 = owner_authorizations
        .iter()
        .fold(0_u64, |acc, auth| acc.saturating_add(auth.spent_units));

    let base_progress_summary = DilemmaSettledProgressSummaryV1 {
        window_completeness,
        last_acknowledged_seq: input.last_acknowledged_seq,
        earliest_retained_event_seq,
        settled_output_stacks,
        settled_grant_spent_units: total_grant_spent,
        current_authoritative_balances: current_balances,
        receipt_refs: input.receipt_refs.to_vec(),
    };

    let mut candidates = Vec::new();

    // 1. StandingPolicyV1 escalations & unresolved OutcomeUnknown requests (filtered to live owner).
    for policy in input.standing_policies {
        if policy.owner_id != live_owner_id || policy.agent_id != agent_id {
            continue;
        }
        let derived_unknown_record = match (&policy.status, &policy.last_submitted_request) {
            (StandingPolicyStatusV1::Escalated(rec), _) => Some(rec.clone()),
            (_, Some(req)) if req.disposition.blocks_new_submission() => {
                Some(StandingPolicyEscalationRecordV1 {
                    trigger_kind: StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
                    observed_value: 1,
                    threshold_value: 0,
                    blocking_cut_seq: policy.last_event_seq,
                    blocking_request_id: Some(req.request_id.clone()),
                    detail: format!(
                        "Original request {} outcome is unresolved; reconcile before continuing.",
                        req.request_id
                    ),
                })
            }
            _ => None,
        };
        let Some(record) = derived_unknown_record else {
            continue;
        };
        let priority_class = classify_policy_escalation_priority(record.trigger_kind);
        let verified_options = build_policy_dilemma_options(
            input.state,
            agent_id,
            policy,
            &record,
            &owner_authorizations,
        );
        let mut policy_progress = base_progress_summary.clone();
        if let Some(auth) = owner_authorizations
            .iter()
            .find(|a| a.grant.grant_id == policy.bound_grant_id)
        {
            policy_progress.settled_grant_spent_units = auth.spent_units;
        }
        let card = DilemmaCardV1 {
            card_id: format!(
                "dilemma:policy:{}:{}",
                policy.policy_id,
                record.trigger_kind.as_str()
            ),
            agent_id: agent_id.to_string(),
            settled_progress_summary: policy_progress,
            escalation_cause: DilemmaEscalationCauseV1 {
                priority_class,
                trigger_kind: record.trigger_kind.as_str().to_string(),
                policy_id: Some(policy.policy_id.clone()),
                intent_id: None,
                target_object_id: Some(policy.target_scope.object_id.clone()),
                blocking_request_id: record.blocking_request_id.clone(),
                observed_value: Some(record.observed_value),
                threshold_value: Some(record.threshold_value),
                blocking_cut_seq: Some(record.blocking_cut_seq),
                summary: record.detail.clone(),
            },
            verified_options,
        };
        if card.validate_contract().is_ok() {
            candidates.push(card);
        }
    }

    // 2. GrantOrControlRisk from expired/exhausted delegation grant bound to an active intent.
    let active_intent = input
        .state
        .agents
        .get(agent_id)
        .and_then(|cell| cell.intent.as_ref())
        .filter(|intent| {
            intent.actor_id == live_owner_id
                && matches!(intent.status.as_str(), "accepted" | "blocked")
        });
    if let Some(intent) = active_intent {
        for auth in &owner_authorizations {
            let expired = input.state.time > auth.grant.valid_until_tick;
            let exhausted = auth.remaining_units == 0;
            if !auth.grant.revoked && (expired || exhausted) {
                let already_covered = candidates.iter().any(|c| {
                    c.escalation_cause.priority_class == DilemmaPriorityClassV1::GrantOrControlRisk
                        && c.escalation_cause.target_object_id.as_deref()
                            == Some(auth.grant.object_id.as_str())
                });
                if already_covered {
                    continue;
                }
                let trigger_kind = if expired {
                    "delegation_grant_expired"
                } else {
                    "delegation_grant_budget_exhausted"
                };
                let card = DilemmaCardV1 {
                    card_id: format!("dilemma:grant:{}:{trigger_kind}", auth.grant.grant_id),
                    agent_id: agent_id.to_string(),
                    settled_progress_summary: base_progress_summary.clone(),
                    escalation_cause: DilemmaEscalationCauseV1 {
                        priority_class: DilemmaPriorityClassV1::GrantOrControlRisk,
                        trigger_kind: trigger_kind.to_string(),
                        policy_id: None,
                        intent_id: Some(intent.intent_id.clone()),
                        target_object_id: Some(auth.grant.object_id.clone()),
                        blocking_request_id: None,
                        observed_value: Some(auth.remaining_units),
                        threshold_value: Some(auth.grant.limit_units),
                        blocking_cut_seq: Some(intent.event_seq),
                        summary: format!(
                            "Delegation grant {} for {} cannot fund further actions ({trigger_kind}).",
                            auth.grant.grant_id, auth.grant.object_id
                        ),
                    },
                    verified_options: vec![
                        DilemmaOptionV1 {
                            option_id: format!("renew_grant:{}", auth.grant.grant_id),
                            kind: DilemmaOptionKindV1::RenewOrExpandGrant,
                            label: "Issue a renewed delegation grant".to_string(),
                            action_ref: format!(
                                "agency_control:install_delegation:{}",
                                auth.grant.object_id
                            ),
                            creates_new_request_identity: true,
                            allowed: true,
                            estimated_cost_summary: "0 upfront electricity; refreshes grant limit"
                                .to_string(),
                            risk_summary: "Authorizes bounded continuation on target scope"
                                .to_string(),
                            recommended: true,
                        },
                        DilemmaOptionV1 {
                            option_id: format!("hold_grant:{}", auth.grant.grant_id),
                            kind: DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                            label: "Hold current state and retain settled outputs".to_string(),
                            action_ref: format!(
                                "agency_control:interrupt_intent:{}",
                                intent.intent_id
                            ),
                            creates_new_request_identity: false,
                            allowed: true,
                            estimated_cost_summary: "0 electricity".to_string(),
                            risk_summary: "Stops pending intent with zero additional spend"
                                .to_string(),
                            recommended: false,
                        },
                    ],
                };
                if card.validate_contract().is_ok() {
                    candidates.push(card);
                }
            }
        }
    }

    // 3. Domain OutputContainerFull / DurabilityExhausted / FactoryProductionStatus::Blocked.
    for factory in input.state.factories.values() {
        if factory.builder_agent_id != agent_id {
            continue;
        }
        let is_blocked = factory.production.status == FactoryProductionStatus::Blocked;
        let critical_durability = factory.durability_ppm <= CRITICAL_FACTORY_DURABILITY_PPM;
        if !is_blocked && !critical_durability {
            continue;
        }
        let trigger_kind = if let Some(kind) = &factory.production.current_blocker_kind {
            kind.clone()
        } else if critical_durability {
            "durability_exhausted".to_string()
        } else {
            "factory_production_blocked".to_string()
        };
        let card = DilemmaCardV1 {
            card_id: format!("dilemma:factory:{}:{trigger_kind}", factory.factory_id),
            agent_id: agent_id.to_string(),
            settled_progress_summary: base_progress_summary.clone(),
            escalation_cause: DilemmaEscalationCauseV1 {
                priority_class: DilemmaPriorityClassV1::OutputContainerOrDurabilityBlocked,
                trigger_kind: trigger_kind.clone(),
                policy_id: None,
                intent_id: active_intent.map(|i| i.intent_id.clone()),
                target_object_id: Some(factory.factory_id.clone()),
                blocking_request_id: None,
                observed_value: Some(u64::try_from(factory.durability_ppm.max(0)).unwrap_or(0)),
                threshold_value: Some(CRITICAL_FACTORY_DURABILITY_PPM as u64),
                blocking_cut_seq: factory.production.current_blocker_action_id,
                summary: factory
                    .production
                    .current_blocker_detail
                    .clone()
                    .unwrap_or_else(|| {
                        format!(
                            "Factory {} requires output clearance or maintenance ({trigger_kind}).",
                            factory.factory_id
                        )
                    }),
            },
            verified_options: vec![
                DilemmaOptionV1 {
                    option_id: format!("clear_or_repair:{}", factory.factory_id),
                    kind: DilemmaOptionKindV1::ClearOutputOrRepairFactory,
                    label: "Transfer output or maintain factory durability".to_string(),
                    action_ref: format!("gameplay:clear_or_repair:{}", factory.factory_id),
                    creates_new_request_identity: true,
                    allowed: input.state.agents.contains_key(agent_id),
                    estimated_cost_summary: "Quoted transfer or maintenance parts cost".to_string(),
                    risk_summary: "Unblocks factory slot for next production batch".to_string(),
                    recommended: true,
                },
                DilemmaOptionV1 {
                    option_id: format!("hold_factory:{}", factory.factory_id),
                    kind: DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                    label: "Hold factory idle and keep settled stock".to_string(),
                    action_ref: format!("gameplay:hold_factory:{}", factory.factory_id),
                    creates_new_request_identity: false,
                    allowed: true,
                    estimated_cost_summary: "0 electricity".to_string(),
                    risk_summary: "Leaves settled outputs untouched in output ledger".to_string(),
                    recommended: false,
                },
            ],
        };
        if card.validate_contract().is_ok() {
            candidates.push(card);
        }
    }

    DilemmaInboxView::from_candidates(window_completeness, candidates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::standing_policy::{
        PolicyHardGuardrails, STANDING_POLICY_SCHEMA_VERSION, StandingPolicyRequestDispositionV1,
        StandingPolicyStopConditionV1, StandingPolicyStopKindV1, StandingPolicySubmittedRequestV1,
        StandingPolicyTargetScopeV1,
    };
    use oasis7_agent_api::world_quote::AgentDelegationGrantV1;
    use oasis7_world_state::AgentCell;
    use oasis7_world_state::gameplay_state::StarterOcClaimState;

    fn sample_state_with_owner(agent_id: &str, owner_id: &str) -> WorldState {
        let mut state = WorldState::default();
        state
            .agents
            .insert(agent_id.to_string(), AgentCell::new(agent_id));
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
    fn truncated_or_snapshot_only_journal_marks_gap_without_synthesizing_outputs_and_isolates_owners()
     {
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
            receipt_refs: &[],
        });
        assert!(other_owner_view.cards.is_empty());
        assert_eq!(other_owner_view.total_pending_dilemmas, 0);
    }
}

//! Shared deterministic `DilemmaInboxView` read-model builder (`DES-WR-IA-014`, `DES-ADOPT-008`).
//!
//! Derives `<= 2` prioritized `DilemmaCardV1` cards from authoritative `WorldState`,
//! bounded retained domain events, committed causal receipt lineage, and current owner
//! audience without mutating state or synthesizing offline yields.
// dark: #9838

use oasis7_agent_api::dilemma_projection::{
    DilemmaCardV1, DilemmaEscalationCauseV1, DilemmaInboxView, DilemmaOptionKindV1,
    DilemmaOptionV1, DilemmaPriorityClassV1, DilemmaSettledProgressSummaryV1,
    DilemmaWindowCompletenessV1,
};
use oasis7_agent_api::standing_policy::{
    StandingPolicyEscalationRecordV1, StandingPolicyEscalationTriggerKindV1,
    StandingPolicyRequestDispositionV1, StandingPolicyStatusV1, StandingPolicyV1,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;
use oasis7_world_state::{
    DomainEvent, FactoryProductionStatus, MaterialLedgerId, MaterialStack, WorldState,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Critical factory durability threshold (`20%` = `200_000 ppm`) requiring player decision.
// dark: #9838
pub const CRITICAL_FACTORY_DURABILITY_PPM: i64 = 200_000;

/// Committed causal receipt lineage fact used to attribute return-window outputs
/// and grant spending strictly to the matching policy, intent, or target scope.
// dark: #9838
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DilemmaCommittedReceiptV1 {
    pub receipt_id: String,
    pub applied: bool,
    pub policy_id: Option<String>,
    pub intent_id: Option<String>,
    pub grant_id: Option<String>,
    pub target_object_id: Option<String>,
    pub action_id: u64,
    pub cost_units: u64,
    pub domain_event_refs: Vec<u64>,
    pub owner_control_refs: Vec<String>,
}

impl DilemmaCommittedReceiptV1 {
    fn commit_event_seq(&self) -> Option<u64> {
        self.domain_event_refs.iter().copied().max()
    }
}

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
    pub committed_receipts: &'a [DilemmaCommittedReceiptV1],
    pub receipt_refs: &'a [String],
}

#[derive(Clone, Copy)]
enum CardLineageScope<'a> {
    Policy(&'a StandingPolicyV1),
    GrantIntent {
        grant_id: &'a str,
        intent_id: &'a str,
        object_id: &'a str,
    },
    Factory {
        factory_id: &'a str,
        intent_id: Option<&'a str>,
    },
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

fn ledger_owned_by_agent(state: &WorldState, ledger: &MaterialLedgerId, agent_id: &str) -> bool {
    match ledger {
        MaterialLedgerId::Agent(owner) => owner == agent_id,
        MaterialLedgerId::Factory(fid) => state
            .factories
            .get(fid)
            .is_some_and(|factory| factory.builder_agent_id == agent_id),
        MaterialLedgerId::Site(sid) => state
            .factory_site_authorities
            .get(sid)
            .is_some_and(|auth| auth.owner_agent_id == agent_id),
        MaterialLedgerId::World => false,
    }
}

fn ledger_matches_object(ledger: &MaterialLedgerId, object_id: &str) -> bool {
    match ledger {
        MaterialLedgerId::Factory(fid) => fid == object_id,
        MaterialLedgerId::Site(sid) => sid == object_id,
        _ => ledger.to_string() == object_id,
    }
}

fn receipt_matches_card_scope(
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

fn domain_event_matches_fallback_scope(
    agent_id: &str,
    event: &DomainEvent,
    scope: CardLineageScope<'_>,
) -> bool {
    match (scope, event) {
        (
            CardLineageScope::Policy(policy),
            DomainEvent::RecipeCompleted {
                requester_agent_id,
                factory_id,
                recipe_id,
                ..
            },
        ) => {
            requester_agent_id == agent_id
                && factory_id == &policy.target_scope.object_id
                && policy
                    .target_scope
                    .recipe_id
                    .as_deref()
                    .is_none_or(|expected| expected == recipe_id)
        }
        (
            CardLineageScope::Policy(policy),
            DomainEvent::MaterialTransitCompleted {
                requester_agent_id,
                from_ledger,
                to_ledger,
                ..
            },
        ) => {
            let allows_transfer = policy.target_scope.allowed_action_kinds.is_empty()
                || policy.target_scope.allowed_action_kinds.iter().any(|kind| {
                    matches!(
                        kind.as_str(),
                        "TransferMaterial" | "transfer_material" | "*"
                    )
                });
            requester_agent_id == agent_id
                && allows_transfer
                && (ledger_matches_object(from_ledger, &policy.target_scope.object_id)
                    || ledger_matches_object(to_ledger, &policy.target_scope.object_id))
        }
        (
            CardLineageScope::GrantIntent { object_id, .. },
            DomainEvent::RecipeCompleted {
                requester_agent_id,
                factory_id,
                ..
            },
        ) => requester_agent_id == agent_id && factory_id == object_id,
        (
            CardLineageScope::GrantIntent { object_id, .. },
            DomainEvent::MaterialTransitCompleted {
                requester_agent_id,
                from_ledger,
                to_ledger,
                ..
            },
        ) => {
            requester_agent_id == agent_id
                && (ledger_matches_object(from_ledger, object_id)
                    || ledger_matches_object(to_ledger, object_id))
        }
        (
            CardLineageScope::Factory { factory_id, .. },
            DomainEvent::RecipeCompleted {
                requester_agent_id,
                factory_id: event_factory_id,
                ..
            },
        ) => requester_agent_id == agent_id && event_factory_id == factory_id,
        (
            CardLineageScope::Factory { factory_id, .. },
            DomainEvent::MaterialTransitCompleted {
                requester_agent_id,
                to_ledger,
                ..
            },
        ) => requester_agent_id == agent_id && ledger_matches_object(to_ledger, factory_id),
        _ => false,
    }
}

fn build_scoped_settled_progress_summary(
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
                DomainEvent::RecipeCompleted { job_id, .. }
                | DomainEvent::MaterialTransitCompleted { job_id, .. } => Some(*job_id),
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
            match event {
                DomainEvent::RecipeCompleted {
                    requester_agent_id,
                    job_id,
                    produce,
                    byproducts,
                    ..
                } if requester_agent_id == agent_id => {
                    receipt_set.insert(format!("recipe_receipt:{job_id}"));
                    for stack in produce.iter().chain(byproducts.iter()) {
                        if stack.amount > 0 {
                            let entry = totals.entry(stack.kind.clone()).or_insert(0);
                            *entry = entry.saturating_add(stack.amount);
                        }
                    }
                }
                DomainEvent::MaterialTransitCompleted {
                    requester_agent_id,
                    job_id,
                    from_ledger,
                    to_ledger,
                    kind,
                    received_amount,
                    ..
                } if requester_agent_id == agent_id && *received_amount > 0 => {
                    receipt_set.insert(format!("transit_receipt:{job_id}"));
                    if !ledger_owned_by_agent(input.state, from_ledger, agent_id)
                        && ledger_owned_by_agent(input.state, to_ledger, agent_id)
                    {
                        let entry = totals.entry(kind.clone()).or_insert(0);
                        *entry = entry.saturating_add(*received_amount);
                    }
                }
                _ => {}
            }
        }
        settled_output_stacks = totals
            .into_iter()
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
    let from_receipts = input
        .committed_receipts
        .iter()
        .filter_map(DilemmaCommittedReceiptV1::commit_event_seq)
        .max()
        .unwrap_or(0);
    from_override
        .max(from_events)
        .max(from_policies)
        .max(from_intent)
        .max(from_receipts)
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

    let owner_authorizations: Vec<_> = input
        .delegation_authorizations
        .iter()
        .filter(|auth| auth.grant.owner_id == live_owner_id && auth.grant.agent_id == agent_id)
        .cloned()
        .collect();

    let mut candidates = Vec::new();

    // 1. StandingPolicyV1 escalations & unresolved OutcomeUnknown requests (filtered to live owner).
    for policy in input.standing_policies {
        if policy.owner_id != live_owner_id || policy.agent_id != agent_id {
            continue;
        }
        let derived_unknown_record = match (&policy.status, &policy.last_submitted_request) {
            (StandingPolicyStatusV1::Escalated(rec), _) => Some(rec.clone()),
            (StandingPolicyStatusV1::Active | StandingPolicyStatusV1::PausedByOwner, Some(req))
                if matches!(
                    req.disposition,
                    StandingPolicyRequestDispositionV1::OutcomeUnknown
                ) =>
            {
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
        let policy_progress = build_scoped_settled_progress_summary(
            input,
            agent_id,
            window_completeness,
            earliest_retained_event_seq,
            &current_balances,
            CardLineageScope::Policy(policy),
        );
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
        let intent_has_receipts = input
            .committed_receipts
            .iter()
            .any(|r| r.intent_id.as_deref() == Some(intent.intent_id.as_str()));
        for auth in &owner_authorizations {
            let bound_to_intent = if intent_has_receipts {
                input.committed_receipts.iter().any(|r| {
                    r.intent_id.as_deref() == Some(intent.intent_id.as_str())
                        && r.grant_id.as_deref() == Some(auth.grant.grant_id.as_str())
                })
            } else {
                intent
                    .target_id
                    .as_deref()
                    .is_some_and(|target| target == auth.grant.object_id)
                    && auth.grant.valid_until_tick >= intent.logical_time
            };
            let has_funded_active_grant_for_object = owner_authorizations.iter().any(|other| {
                let covers_actions = other.grant.action_kinds.iter().any(|k| k == "*")
                    || (!auth.grant.action_kinds.is_empty()
                        && auth
                            .grant
                            .action_kinds
                            .iter()
                            .all(|req| other.grant.action_kinds.contains(req)));
                other.grant.grant_id != auth.grant.grant_id
                    && other.grant.object_id == auth.grant.object_id
                    && other.grant.resource_kind == auth.grant.resource_kind
                    && other.grant.organization_id == auth.grant.organization_id
                    && covers_actions
                    && !other.grant.revoked
                    && input.state.time >= other.grant.valid_from_tick
                    && input.state.time <= other.grant.valid_until_tick
                    && other.remaining_units > 0
            });
            if !bound_to_intent || has_funded_active_grant_for_object {
                continue;
            }
            let revoked = auth.grant.revoked;
            let expired = input.state.time > auth.grant.valid_until_tick;
            let exhausted = auth.remaining_units == 0;
            if revoked || expired || exhausted {
                let already_covered = candidates.iter().any(|c| {
                    c.escalation_cause.priority_class == DilemmaPriorityClassV1::GrantOrControlRisk
                        && c.escalation_cause.target_object_id.as_deref()
                            == Some(auth.grant.object_id.as_str())
                });
                if already_covered {
                    continue;
                }
                let trigger_kind = if revoked {
                    "delegation_grant_revoked"
                } else if expired {
                    "delegation_grant_expired"
                } else {
                    "delegation_grant_budget_exhausted"
                };
                let grant_progress = build_scoped_settled_progress_summary(
                    input,
                    agent_id,
                    window_completeness,
                    earliest_retained_event_seq,
                    &current_balances,
                    CardLineageScope::GrantIntent {
                        grant_id: &auth.grant.grant_id,
                        intent_id: &intent.intent_id,
                        object_id: &auth.grant.object_id,
                    },
                );
                let card = DilemmaCardV1 {
                    card_id: format!("dilemma:grant:{}:{trigger_kind}", auth.grant.grant_id),
                    agent_id: agent_id.to_string(),
                    settled_progress_summary: grant_progress,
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
        let factory_progress = build_scoped_settled_progress_summary(
            input,
            agent_id,
            window_completeness,
            earliest_retained_event_seq,
            &current_balances,
            CardLineageScope::Factory {
                factory_id: &factory.factory_id,
                intent_id: active_intent.map(|i| i.intent_id.as_str()),
            },
        );
        let card = DilemmaCardV1 {
            card_id: format!("dilemma:factory:{}:{trigger_kind}", factory.factory_id),
            agent_id: agent_id.to_string(),
            settled_progress_summary: factory_progress,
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
#[path = "dilemma_inbox_tests.rs"]
mod tests;

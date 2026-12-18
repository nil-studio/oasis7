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

// dark: #9838
pub const CRITICAL_FACTORY_DURABILITY_PPM: i64 = 200_000;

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
    pub retained_domain_events: &'a [(u64, DomainEvent)],
    pub journal_evicted_count: u64,
    pub earliest_retained_event_seq_override: Option<u64>,
    pub latest_known_event_seq_override: Option<u64>,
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

pub(crate) fn resolve_live_owner_id(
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

pub(crate) fn owned_material_ledgers(state: &WorldState, agent_id: &str) -> Vec<MaterialLedgerId> {
    let mut ledgers = vec![MaterialLedgerId::agent(agent_id)];
    for f in state
        .factories
        .values()
        .filter(|f| f.builder_agent_id == agent_id)
    {
        for l in [&f.input_ledger, &f.output_ledger] {
            if !ledgers.contains(l) {
                ledgers.push(l.clone());
            }
        }
    }
    for s in state
        .factory_site_authorities
        .values()
        .filter(|s| s.owner_agent_id == agent_id)
    {
        let sl = MaterialLedgerId::Site(s.site_id.clone());
        if !ledgers.contains(&sl) {
            ledgers.push(sl);
        }
    }
    ledgers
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
    let owned_ledgers = owned_material_ledgers(state, agent_id);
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

pub(crate) fn ledger_owned_by_agent(
    state: &WorldState,
    ledger: &MaterialLedgerId,
    agent_id: &str,
) -> bool {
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

fn compute_window_completeness(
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

#[allow(clippy::too_many_arguments)]
fn mk_opt(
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

pub(crate) fn active_intent_unreplaced_bound_grants<'a>(
    state: &'a WorldState,
    agent_id: &str,
    live_owner_id: &str,
    all_authorizations: &'a [AgentDelegationAuthorizationV1],
    committed_receipts: &[DilemmaCommittedReceiptV1],
) -> Vec<(
    &'a oasis7_world_state::AgentIntentV2,
    &'a AgentDelegationAuthorizationV1,
)> {
    let Some(intent) = state
        .agents
        .get(agent_id)
        .and_then(|cell| cell.intent.as_ref())
        .filter(|intent| {
            intent.actor_id == live_owner_id
                && matches!(intent.status.as_str(), "accepted" | "blocked")
        })
    else {
        return Vec::new();
    };
    let intent_has_receipts = committed_receipts
        .iter()
        .any(|r| r.intent_id.as_deref() == Some(intent.intent_id.as_str()));
    let scoped: Vec<&'a AgentDelegationAuthorizationV1> = all_authorizations
        .iter()
        .filter(|a| a.grant.owner_id == live_owner_id && a.grant.agent_id == agent_id)
        .collect();
    scoped
        .iter()
        .copied()
        .filter(|auth| {
            let bound = if intent_has_receipts {
                committed_receipts.iter().any(|r| {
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
            let replaced = scoped.iter().any(|other| {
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
                    && state.time >= other.grant.valid_from_tick
                    && state.time <= other.grant.valid_until_tick
                    && other.remaining_units > 0
            });
            bound && !replaced
        })
        .map(|auth| (intent, auth))
        .collect()
}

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
    let active_intent = input
        .state
        .agents
        .get(agent_id)
        .and_then(|cell| cell.intent.as_ref())
        .filter(|intent| {
            intent.actor_id == live_owner_id
                && matches!(intent.status.as_str(), "accepted" | "blocked")
        });
    for (intent, auth) in active_intent_unreplaced_bound_grants(
        input.state,
        agent_id,
        &live_owner_id,
        input.delegation_authorizations,
        input.committed_receipts,
    ) {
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
                    mk_opt(
                        format!("renew_grant:{}", auth.grant.grant_id),
                        DilemmaOptionKindV1::RenewOrExpandGrant,
                        "Issue a renewed delegation grant",
                        format!("agency_control:install_delegation:{}", auth.grant.object_id),
                        true,
                        true,
                        "0 upfront electricity; refreshes grant limit",
                        "Authorizes bounded continuation on target scope",
                        true,
                    ),
                    mk_opt(
                        format!("hold_grant:{}", auth.grant.grant_id),
                        DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                        "Hold current state and retain settled outputs",
                        format!("agency_control:interrupt_intent:{}", intent.intent_id),
                        false,
                        true,
                        "0 electricity",
                        "Stops pending intent with zero additional spend",
                        false,
                    ),
                ],
            };
            if card.validate_contract().is_ok() {
                candidates.push(card);
            }
        }
    }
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
                mk_opt(
                    format!("clear_or_repair:{}", factory.factory_id),
                    DilemmaOptionKindV1::ClearOutputOrRepairFactory,
                    "Transfer output or maintain factory durability",
                    format!("gameplay:clear_or_repair:{}", factory.factory_id),
                    true,
                    input.state.agents.contains_key(agent_id),
                    "Quoted transfer or maintenance parts cost",
                    "Unblocks factory slot for next production batch",
                    true,
                ),
                mk_opt(
                    format!("hold_factory:{}", factory.factory_id),
                    DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                    "Hold factory idle and keep settled stock",
                    format!("gameplay:hold_factory:{}", factory.factory_id),
                    false,
                    true,
                    "0 electricity",
                    "Leaves settled outputs untouched in output ledger",
                    false,
                ),
            ],
        };
        if card.validate_contract().is_ok() {
            candidates.push(card);
        }
    }
    DilemmaInboxView::from_candidates(window_completeness, candidates)
}

#[cfg(test)]
pub(crate) fn test_intent(
    agent_id: &str,
    actor_id: &str,
    target_id: &str,
    seq: u64,
) -> oasis7_world_state::AgentIntentV2 {
    oasis7_world_state::AgentIntentV2 {
        schema_version: oasis7_world_state::agent_cell::AGENT_INTENT_V2_SCHEMA_VERSION,
        agent_id: agent_id.into(),
        intent_id: format!("intent-{target_id}"),
        kind: "gameplay_directive".into(),
        summary: format!("Run {target_id}"),
        target_id: Some(target_id.into()),
        effect_intent_id: None,
        intent_tick: Some(150),
        world_id: Some("w1".into()),
        reorg_epoch: None,
        authority_scope: None,
        status: "accepted".into(),
        source: "player".into(),
        logical_time: 150,
        event_seq: seq,
        updated_at: 150,
        receipt_ref: None,
        reason_code: None,
        reason_summary: None,
        replaced_by: None,
        actor_id: actor_id.into(),
        request_digest: "dig-1".into(),
    }
}

#[cfg(test)]
pub(crate) fn test_auth_for(
    owner_id: &str,
    agent_id: &str,
    grant_id: &str,
    object_id: &str,
    limit_units: u64,
    spent_units: u64,
    revoked: bool,
) -> AgentDelegationAuthorizationV1 {
    AgentDelegationAuthorizationV1 {
        grant: oasis7_agent_api::world_quote::AgentDelegationGrantV1 {
            grant_id: grant_id.into(),
            source_id: format!("starter_claim:{agent_id}:0"),
            issuer_id: owner_id.into(),
            owner_id: owner_id.into(),
            organization_id: None,
            agent_id: agent_id.into(),
            object_id: object_id.into(),
            action_kinds: vec!["ScheduleRecipe".into()],
            revision: 1,
            period_id: "p1".into(),
            valid_from_tick: 0,
            valid_until_tick: 10_000,
            limit_units,
            resource_kind: "electricity".into(),
            revoked,
        },
        cost_units: 0,
        spent_units,
        remaining_units: limit_units.saturating_sub(spent_units),
    }
}

#[cfg(test)]
#[path = "dilemma_inbox_tests.rs"]
mod tests;

//! Shared deterministic `DilemmaInboxView` read-model builder (`DES-WR-IA-014`, `DES-ADOPT-008`).
//!
//! Derives `<= 2` prioritized `DilemmaCardV1` cards from authoritative `WorldState`,
//! bounded retained domain events, committed causal receipt lineage, and current owner
//! audience without mutating state or synthesizing offline yields.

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

pub const CRITICAL_FACTORY_DURABILITY_PPM: i64 = 200_000;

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

#[path = "dilemma_inbox_progress.rs"]
mod progress;
use progress::*;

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

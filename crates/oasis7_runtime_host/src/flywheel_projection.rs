//! Host-level bridge extracting standing policy, causal receipt, and journal
//! retention inputs from a live `oasis7_runtime::World` for `DilemmaInboxView`
//! and starter cognitive folding read models (`DES-WR-IA-013`, `DES-WR-IA-014`).
// dark: #9838

use oasis7_agent_api::dilemma_projection::SecondaryMetricKindV1;
use oasis7_agent_api::standing_policy::{StandingPolicyLifecycleEventV1, StandingPolicyV1};
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;
use oasis7_runtime::{AgentCausalReceiptV1, DomainEvent, World, WorldEventBody};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Host-extracted committed causal receipt lineage fact for per-card output and
/// acknowledged-window grant spending attribution.
// dark: #9838
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HostCausalReceiptFactV1 {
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

/// Host-extracted authoritative runtime facts for a player's controlled agent,
/// ready to feed directly into `oasis7_world_projection`'s shared builders.
// dark: #9838
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HostAgentFlywheelFactsV1 {
    pub live_owner_resolved: bool,
    pub live_owner_id: Option<String>,
    pub standing_policies: Vec<StandingPolicyV1>,
    pub standing_policy_events: Vec<StandingPolicyLifecycleEventV1>,
    pub delegation_authorizations: Vec<AgentDelegationAuthorizationV1>,
    pub committed_receipts: Vec<HostCausalReceiptFactV1>,
    pub receipt_refs: Vec<String>,
    pub retained_domain_events: Vec<(u64, DomainEvent)>,
    pub earliest_retained_event_seq: Option<u64>,
    pub latest_retained_event_seq: Option<u64>,
    pub journal_evicted_count: u64,
}

impl HostAgentFlywheelFactsV1 {
    /// Returns `Some(live_owner_id.as_deref())` when collected from a live `World`,
    /// or `None` for default/uncollected fixtures.
    // dark: #9838
    pub fn authoritative_live_owner_override(&self) -> Option<Option<&str>> {
        self.live_owner_resolved
            .then_some(self.live_owner_id.as_deref())
    }
}

fn map_causal_receipt_fact(row: AgentCausalReceiptV1) -> HostCausalReceiptFactV1 {
    let grant_id = row
        .authorization
        .as_ref()
        .map(|auth| auth.grant.grant_id.clone());
    let target_object_id = row
        .authorization
        .as_ref()
        .map(|auth| auth.grant.object_id.clone());
    let cost_units = row.authorization.as_ref().map_or(0, |auth| auth.cost_units);
    HostCausalReceiptFactV1 {
        receipt_id: row.receipt_id,
        applied: row.disposition == "applied",
        policy_id: row.policy_id,
        intent_id: row.intent_id,
        grant_id,
        target_object_id,
        action_id: row.action_id,
        cost_units,
        domain_event_refs: row.domain_event_refs,
        owner_control_refs: row.owner_control_refs,
    }
}

fn extract_agent_causal_receipts(world: &World, agent_id: &str) -> Vec<HostCausalReceiptFactV1> {
    if let Ok(rows) = world.agent_causal_receipts(agent_id) {
        return rows.into_iter().map(map_causal_receipt_fact).collect();
    }
    let Some(receipts_obj) = world
        .cognition()
        .get("agent_delegation")
        .and_then(|ledger| ledger.get("receipts"))
        .and_then(|value| value.as_object())
    else {
        return Vec::new();
    };
    let mut rows: Vec<AgentCausalReceiptV1> = receipts_obj
        .values()
        .filter_map(|entry| serde_json::from_value::<AgentCausalReceiptV1>(entry.clone()).ok())
        .filter(|row| row.agent_id == agent_id)
        .collect();
    rows.sort_by_key(|row| row.action_id);
    rows.into_iter().map(map_causal_receipt_fact).collect()
}

// dark: #9838
pub fn collect_host_agent_flywheel_facts(
    world: &World,
    controlled_agent_id: Option<&str>,
) -> HostAgentFlywheelFactsV1 {
    let Some(agent_id) = controlled_agent_id else {
        return HostAgentFlywheelFactsV1::default();
    };
    let live_owner_id = world.current_agent_owner(agent_id).map(|o| o.player_id);
    let standing_policies = world.agent_standing_policies(agent_id).unwrap_or_default();
    let standing_policy_events = world
        .agent_standing_policy_events(agent_id)
        .unwrap_or_default();
    let delegation_authorizations = world
        .agent_delegation_authorizations(agent_id)
        .unwrap_or_default();
    let committed_receipts = extract_agent_causal_receipts(world, agent_id);

    let mut receipt_set = BTreeSet::new();
    for row in &committed_receipts {
        receipt_set.insert(row.receipt_id.clone());
    }
    for receipt in world.state().recipe_completion_receipts.values() {
        if receipt.requester_agent_id == agent_id {
            receipt_set.insert(format!("recipe_receipt:{}", receipt.job_id));
        }
    }
    for receipt in world.state().direct_material_transfer_receipts.values() {
        if receipt.requester_agent_id == agent_id {
            receipt_set.insert(format!("direct_transfer_receipt:{}", receipt.transfer_id));
        }
    }
    let receipt_refs: Vec<String> = receipt_set.into_iter().collect();

    let journal_events = &world.journal().events;
    let earliest_retained_event_seq = journal_events.first().map(|e| e.id);
    let latest_retained_event_seq = journal_events.last().map(|e| e.id);
    let retained_domain_events = journal_events
        .iter()
        .filter_map(|event| match &event.body {
            WorldEventBody::Domain(domain) => Some((event.id, domain.clone())),
            _ => None,
        })
        .collect();
    let journal_evicted_count = world.runtime_backpressure_stats().journal_events_evicted;

    HostAgentFlywheelFactsV1 {
        live_owner_resolved: true,
        live_owner_id,
        standing_policies,
        standing_policy_events,
        delegation_authorizations,
        committed_receipts,
        receipt_refs,
        retained_domain_events,
        earliest_retained_event_seq,
        latest_retained_event_seq,
        journal_evicted_count,
    }
}

/// Infers which folded secondary metrics an active or highlighted gameplay
/// action consumes so `attention_elevation` stays consistent across Viewer and CLI.
// dark: #9838
pub fn infer_consumed_secondary_metrics_for_action(
    action_id: Option<&str>,
    has_active_delegation: bool,
) -> Vec<SecondaryMetricKindV1> {
    let mut metrics = Vec::new();
    if let Some(id) = action_id {
        let lower = id.to_ascii_lowercase();
        if lower.contains("claim_first_agent") || lower.contains("starter_claim") {
            metrics.push(SecondaryMetricKindV1::RestrictedSlot1Claim);
        }
        if lower.contains("micro_depot") || lower.contains("intel") || lower.contains("data") {
            metrics.push(SecondaryMetricKindV1::DataResource);
        }
        if lower.contains("claim_slot") || lower.contains("upkeep") || lower.contains("bond") {
            metrics.push(SecondaryMetricKindV1::LiquidOc);
        }
    }
    if has_active_delegation && !metrics.contains(&SecondaryMetricKindV1::CapabilityGrantBudget) {
        metrics.push(SecondaryMetricKindV1::CapabilityGrantBudget);
    }
    metrics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_secondary_metrics_detects_micro_depot_and_claim_actions() {
        let depot = infer_consumed_secondary_metrics_for_action(Some("deploy_micro_depot"), false);
        assert_eq!(depot, vec![SecondaryMetricKindV1::DataResource]);

        let claim = infer_consumed_secondary_metrics_for_action(Some("claim_first_agent"), true);
        assert_eq!(
            claim,
            vec![
                SecondaryMetricKindV1::RestrictedSlot1Claim,
                SecondaryMetricKindV1::CapabilityGrantBudget,
            ]
        );
    }

    #[test]
    fn collect_host_agent_flywheel_facts_tracks_live_owner_resolution() {
        let world = crate::world::new();
        let facts = collect_host_agent_flywheel_facts(&world, Some("missing-agent"));
        assert!(facts.live_owner_resolved);
        assert_eq!(facts.authoritative_live_owner_override(), Some(None));
        assert!(facts.standing_policies.is_empty());
        assert!(facts.committed_receipts.is_empty());
    }
}

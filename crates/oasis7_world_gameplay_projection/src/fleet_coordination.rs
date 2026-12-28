//! Slot-derived fleet role projection, multi-agent fleet dilemma inbox digest,
//! and committed lineage-backed `RelayChainCreditV1` assembly.

use oasis7_agent_api::dilemma_projection::{
    DilemmaCardV1, DilemmaPriorityClassV1, DilemmaWindowCompletenessV1, MAX_DILEMMA_INBOX_CARDS,
};
use oasis7_agent_api::standing_policy::{DerivedFleetRoleV1, FleetRoleProjectionV1};
use oasis7_agent_api::world_action::capability_backpressure::{
    CapabilityHostTarget, CapabilityItemKind, MountedCapabilitySlot,
};
use oasis7_world_state::DomainEvent;
use oasis7_world_state::subsurface_discovery::SubsurfacePocketRevealedV1;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const FLEET_IDLE_RECLAIM_WARNING_EPOCHS: u32 = 7;

fn finite_remaining_service_units(raw: u32) -> Option<u32> {
    if raw == u32::MAX { None } else { Some(raw) }
}

/// Derive a player-readable fleet role strictly from active mounted capability slots.
///
/// Precedence: `SensorPack (Scout) > LogisticsDrone (Hauler) > stationed ModuleRack (Operator) > Command`.
/// Infinite durability (`u32::MAX`) maps to `remaining_service_units: None`.
pub fn derive_fleet_role_from_slots(
    agent_id: &str,
    stationed_factory_id: Option<&str>,
    mounted_slots: &[MountedCapabilitySlot],
) -> FleetRoleProjectionV1 {
    let mut scout: Option<&MountedCapabilitySlot> = None;
    let mut hauler: Option<&MountedCapabilitySlot> = None;
    let mut operator: Option<&MountedCapabilitySlot> = None;

    for slot in mounted_slots.iter().filter(|s| s.is_active()) {
        match (&slot.host_target, slot.kind) {
            (CapabilityHostTarget::Agent { agent_id: host }, CapabilityItemKind::SensorPack)
                if host == agent_id && scout.is_none() =>
            {
                scout = Some(slot);
            }
            (
                CapabilityHostTarget::Agent { agent_id: host },
                CapabilityItemKind::LogisticsDrone,
            ) if host == agent_id && hauler.is_none() => {
                hauler = Some(slot);
            }
            (
                CapabilityHostTarget::Factory { factory_id: host },
                CapabilityItemKind::ModuleRack,
            ) if stationed_factory_id == Some(host.as_str()) && operator.is_none() => {
                operator = Some(slot);
            }
            _ => {}
        }
    }

    if let Some(slot) = scout {
        return FleetRoleProjectionV1 {
            agent_id: agent_id.to_string(),
            role: DerivedFleetRoleV1::Scout,
            primary_capability_kind: Some(slot.kind),
            remaining_service_units: finite_remaining_service_units(slot.remaining_service_units),
        };
    }
    if let Some(slot) = hauler {
        return FleetRoleProjectionV1 {
            agent_id: agent_id.to_string(),
            role: DerivedFleetRoleV1::Hauler,
            primary_capability_kind: Some(slot.kind),
            remaining_service_units: finite_remaining_service_units(slot.remaining_service_units),
        };
    }
    if let Some(slot) = operator {
        return FleetRoleProjectionV1 {
            agent_id: agent_id.to_string(),
            role: DerivedFleetRoleV1::Operator,
            primary_capability_kind: Some(slot.kind),
            remaining_service_units: finite_remaining_service_units(slot.remaining_service_units),
        };
    }

    FleetRoleProjectionV1 {
        agent_id: agent_id.to_string(),
        role: DerivedFleetRoleV1::Command,
        primary_capability_kind: None,
        remaining_service_units: None,
    }
}

/// Candidate fleet dilemma card paired with its display label and idle-reclaim clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetDilemmaCandidateV1 {
    pub card: DilemmaCardV1,
    pub display_callsign_or_id: String,
    pub idle_epochs_elapsed: u32,
}

/// Compact digest entry summarizing suppressed off-screen dilemma cards (`3..N`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuppressedFleetDilemmaDigestItemV1 {
    pub agent_id: String,
    pub display_callsign_or_id: String,
    pub priority_class: DilemmaPriorityClassV1,
    pub count: usize,
    pub near_idle_reclaim: bool,
}

/// Owner-wide fleet dilemma inbox preserving the `<= 2` interactive card cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetDilemmaInboxViewV1 {
    pub owner_id: String,
    pub window_completeness: DilemmaWindowCompletenessV1,
    pub total_pending_dilemmas: usize,
    pub total_suppressed_count: usize,
    #[serde(default)]
    pub cards: Vec<DilemmaCardV1>,
    #[serde(default)]
    pub suppressed_fleet_dilemma_digest: Vec<SuppressedFleetDilemmaDigestItemV1>,
}

/// Aggregate dilemma cards across all owned agents, surfacing `PriorOutcomeUnknown`
/// and `>= 7`-epoch idle warnings first while digesting cards beyond slot 2.
pub fn build_fleet_dilemma_inbox_view(
    caller_owner_id: &str,
    owned_agent_ids: &[String],
    window_completeness: DilemmaWindowCompletenessV1,
    candidates: Vec<FleetDilemmaCandidateV1>,
) -> FleetDilemmaInboxViewV1 {
    let owned_set: BTreeSet<&str> = owned_agent_ids.iter().map(String::as_str).collect();
    let mut filtered: Vec<FleetDilemmaCandidateV1> = candidates
        .into_iter()
        .filter(|candidate| owned_set.contains(candidate.card.agent_id.as_str()))
        .collect();

    filtered.sort_by(|left, right| {
        let left_in_warning = left.idle_epochs_elapsed >= FLEET_IDLE_RECLAIM_WARNING_EPOCHS;
        let right_in_warning = right.idle_epochs_elapsed >= FLEET_IDLE_RECLAIM_WARNING_EPOCHS;
        let left_urgency = u8::from(!left_in_warning);
        let right_urgency = u8::from(!right_in_warning);
        let left_warning_epochs = if left_in_warning {
            left.idle_epochs_elapsed
        } else {
            0
        };
        let right_warning_epochs = if right_in_warning {
            right.idle_epochs_elapsed
        } else {
            0
        };
        left.card
            .escalation_cause
            .priority_class
            .cmp(&right.card.escalation_cause.priority_class)
            .then_with(|| left_urgency.cmp(&right_urgency))
            .then_with(|| right_warning_epochs.cmp(&left_warning_epochs))
            .then_with(|| {
                left.card
                    .escalation_cause
                    .blocking_cut_seq
                    .unwrap_or(u64::MAX)
                    .cmp(
                        &right
                            .card
                            .escalation_cause
                            .blocking_cut_seq
                            .unwrap_or(u64::MAX),
                    )
            })
            .then_with(|| left.card.card_id.cmp(&right.card.card_id))
    });

    let total_pending_dilemmas = filtered.len();
    let split_at = filtered.len().min(MAX_DILEMMA_INBOX_CARDS);
    let suppressed = filtered.split_off(split_at);
    let total_suppressed_count = suppressed.len();
    let cards = filtered.into_iter().map(|entry| entry.card).collect();

    let mut digest_map: BTreeMap<(String, String, DilemmaPriorityClassV1), (usize, bool)> =
        BTreeMap::new();
    for item in suppressed {
        let key = (
            item.card.agent_id,
            item.display_callsign_or_id,
            item.card.escalation_cause.priority_class,
        );
        let near_idle = item.idle_epochs_elapsed >= FLEET_IDLE_RECLAIM_WARNING_EPOCHS;
        let entry = digest_map.entry(key).or_insert((0, false));
        entry.0 += 1;
        entry.1 |= near_idle;
    }

    let suppressed_fleet_dilemma_digest = digest_map
        .into_iter()
        .map(
            |((agent_id, display_callsign_or_id, priority_class), (count, near_idle_reclaim))| {
                SuppressedFleetDilemmaDigestItemV1 {
                    agent_id,
                    display_callsign_or_id,
                    priority_class,
                    count,
                    near_idle_reclaim,
                }
            },
        )
        .collect();

    FleetDilemmaInboxViewV1 {
        owner_id: caller_owner_id.to_string(),
        window_completeness,
        total_pending_dilemmas,
        total_suppressed_count,
        cards,
        suppressed_fleet_dilemma_digest,
    }
}

/// Lineage-derived credit attribution across scout -> hauler -> operator relay hops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayChainCreditV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_scout_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transit_hauler_agent_id: Option<String>,
    pub downstream_operator_agent_id: String,
    pub material_kind: String,
    pub settled_units: u64,
    pub electricity_net_delta: i64,
    pub transit_loss_units_actual: u64,
}

/// Inputs drawn solely from committed runtime receipts and domain events.
#[derive(Debug, Clone)]
pub struct RelayChainLineageInputV1<'a> {
    pub upstream_scout_agent_id: Option<&'a str>,
    pub scout_pocket_reveal: Option<&'a SubsurfacePocketRevealedV1>,
    pub transit_events: &'a [DomainEvent],
    pub recipe_completed_event: &'a DomainEvent,
    pub material_kind: &'a str,
    pub gross_dispatched_units: u64,
    pub electricity_net_delta: i64,
}

/// Assemble [`RelayChainCreditV1`] purely from committed lineage events.
/// Returns `None` if `recipe_completed_event` is not `DomainEvent::RecipeCompleted`.
pub fn derive_relay_chain_credit_v1(
    input: RelayChainLineageInputV1<'_>,
) -> Option<RelayChainCreditV1> {
    let DomainEvent::RecipeCompleted {
        requester_agent_id,
        produce,
        ..
    } = input.recipe_completed_event
    else {
        return None;
    };

    let settled_units: u64 = produce
        .iter()
        .filter(|stack| stack.kind == input.material_kind)
        .map(|stack| u64::try_from(stack.amount.max(0)).unwrap_or(0))
        .fold(0u64, u64::saturating_add);

    let mut transit_hauler_agent_id: Option<String> = None;
    let mut received_units: u64 = 0;
    for event in input.transit_events {
        if let DomainEvent::MaterialTransferred {
            requester_agent_id: hauler_id,
            kind,
            amount,
            ..
        } = event
            && kind == input.material_kind
        {
            if transit_hauler_agent_id.is_none() {
                transit_hauler_agent_id = Some(hauler_id.clone());
            }
            received_units =
                received_units.saturating_add(u64::try_from((*amount).max(0)).unwrap_or(0));
        }
    }

    let upstream_scout_agent_id = match (input.scout_pocket_reveal, input.upstream_scout_agent_id) {
        (Some(_), Some(scout_id)) if !scout_id.trim().is_empty() => Some(scout_id.to_string()),
        _ => None,
    };

    Some(RelayChainCreditV1 {
        upstream_scout_agent_id,
        transit_hauler_agent_id,
        downstream_operator_agent_id: requester_agent_id.clone(),
        material_kind: input.material_kind.to_string(),
        settled_units,
        electricity_net_delta: input.electricity_net_delta,
        transit_loss_units_actual: input.gross_dispatched_units.saturating_sub(received_units),
    })
}

#[cfg(test)]
#[path = "fleet_coordination_tests.rs"]
mod tests;

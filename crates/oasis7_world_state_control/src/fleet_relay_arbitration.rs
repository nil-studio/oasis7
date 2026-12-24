//! Deterministic relay-edge grant/guardrail validation, shared-pool electricity
//! priority arbitration, and contextual agent-acquisition reputation admission.

use oasis7_agent_api::standing_policy::{StandingPolicyRelayEdgeV1, validate_fleet_priority_tier};
use serde::{Deserialize, Serialize};

pub const SLOT_2_MIN_CONTEXTUAL_REPUTATION: i64 = 10;
pub const SLOT_3_MIN_CONTEXTUAL_REPUTATION: i64 = 25;

/// Minimal snapshot of the acting agent's bound delegation grant for relay-edge checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayActorGrantSnapshotV1 {
    pub grant_owner_id: String,
    pub grant_actor_agent_id: String,
    pub allowed_action_kinds: Vec<String>,
    pub remaining_transfer_budget: u64,
    pub active: bool,
}

/// Deterministic decision returned by [`evaluate_relay_edge_grant_and_guardrails`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum RelayEdgeDecisionV1 {
    Allow {
        destination_site_id: String,
        material_kind: String,
        batch_units: u64,
        predicted_transit_loss_bps: u32,
    },
    /// Bounded hold when output stock has not yet reached `edge.min_batch`.
    BelowRelayThreshold {
        available_output: u64,
        min_batch: u64,
    },
    CrossAgentGrantForbidden {
        policy_owner_id: String,
        policy_agent_id: String,
        grant_owner_id: String,
        grant_actor_agent_id: String,
    },
    GrantInactiveOrRevoked,
    MissingTransferMaterialScope,
    GrantBudgetExhausted {
        required: u64,
        remaining: u64,
    },
    RelayTransitLossExceeded {
        predicted_loss_bps: u32,
        max_transit_loss_bps: u32,
    },
}

impl RelayEdgeDecisionV1 {
    pub const fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    pub const fn is_bounded_hold(&self) -> bool {
        matches!(self, Self::BelowRelayThreshold { .. })
    }
}

/// Validate that a relay edge never borrows another agent's grant, stays within
/// `TransferMaterial` scope and budget, holds cleanly below `min_batch`, and
/// escalates when predicted transit loss exceeds `max_transit_loss_bps`.
pub fn evaluate_relay_edge_grant_and_guardrails(
    owner_id: &str,
    policy_agent_id: &str,
    edge: &StandingPolicyRelayEdgeV1,
    available_output: u64,
    predicted_transit_loss_bps: u32,
    grant: &RelayActorGrantSnapshotV1,
) -> Result<RelayEdgeDecisionV1, &'static str> {
    edge.validate()?;
    if grant.grant_owner_id != owner_id || grant.grant_actor_agent_id != policy_agent_id {
        return Ok(RelayEdgeDecisionV1::CrossAgentGrantForbidden {
            policy_owner_id: owner_id.to_string(),
            policy_agent_id: policy_agent_id.to_string(),
            grant_owner_id: grant.grant_owner_id.clone(),
            grant_actor_agent_id: grant.grant_actor_agent_id.clone(),
        });
    }
    if !grant.active {
        return Ok(RelayEdgeDecisionV1::GrantInactiveOrRevoked);
    }
    if !grant
        .allowed_action_kinds
        .iter()
        .any(|kind| kind == "TransferMaterial")
    {
        return Ok(RelayEdgeDecisionV1::MissingTransferMaterialScope);
    }
    if available_output < edge.min_batch {
        return Ok(RelayEdgeDecisionV1::BelowRelayThreshold {
            available_output,
            min_batch: edge.min_batch,
        });
    }
    if grant.remaining_transfer_budget < edge.min_batch {
        return Ok(RelayEdgeDecisionV1::GrantBudgetExhausted {
            required: edge.min_batch,
            remaining: grant.remaining_transfer_budget,
        });
    }
    if predicted_transit_loss_bps > edge.max_transit_loss_bps {
        return Ok(RelayEdgeDecisionV1::RelayTransitLossExceeded {
            predicted_loss_bps: predicted_transit_loss_bps,
            max_transit_loss_bps: edge.max_transit_loss_bps,
        });
    }
    let batch_units = available_output.min(grant.remaining_transfer_budget);
    Ok(RelayEdgeDecisionV1::Allow {
        destination_site_id: edge.destination_site_id.clone(),
        material_kind: edge.material_kind.clone(),
        batch_units,
        predicted_transit_loss_bps,
    })
}

/// Candidate fleet policy submission competing for a shared owner electricity pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetElectricitySubmissionV1 {
    pub policy_id: String,
    pub agent_id: String,
    pub fleet_priority_tier: u8,
    pub electricity_cost: u64,
    pub electricity_floor: u64,
}

/// Arbitration outcome for a single fleet policy electricity submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FleetElectricityDispositionV1 {
    Admitted {
        reserved_electricity: u64,
        remaining_pool_after: u64,
    },
    YieldedToHigherFleetPriority {
        blocker_policy_id: String,
        blocker_tier: u8,
        required_floor: u64,
        pool_if_executed: u64,
    },
    ElectricityFloorBreached {
        required_floor: u64,
        pool_if_executed: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetElectricityArbitrationOutcomeV1 {
    pub policy_id: String,
    pub agent_id: String,
    pub fleet_priority_tier: u8,
    pub disposition: FleetElectricityDispositionV1,
}

/// Deterministically arbitrate shared owner electricity by `fleet_priority_tier`
/// (`0` > `1` > `2`, tie-breaking by `policy_id`).
///
/// Lower-priority submissions yield whenever executing them would drop the shared
/// pool below an active higher-priority submission's `electricity_floor` reserve.
pub fn arbitrate_shared_electricity_by_fleet_priority(
    shared_owner_electricity: u64,
    submissions: &[FleetElectricitySubmissionV1],
) -> Result<Vec<FleetElectricityArbitrationOutcomeV1>, &'static str> {
    let mut ordered: Vec<&FleetElectricitySubmissionV1> = submissions.iter().collect();
    for submission in &ordered {
        if !validate_fleet_priority_tier(submission.fleet_priority_tier) {
            return Err("fleet_priority_tier must be 0, 1, or 2");
        }
    }
    ordered.sort_by(|left, right| {
        left.fleet_priority_tier
            .cmp(&right.fleet_priority_tier)
            .then_with(|| left.policy_id.cmp(&right.policy_id))
    });

    let mut remaining_pool = shared_owner_electricity;
    let mut admitted_reserves: Vec<&FleetElectricitySubmissionV1> = Vec::new();
    let mut outcomes = Vec::with_capacity(ordered.len());

    for candidate in ordered {
        let pool_if_executed = remaining_pool.saturating_sub(candidate.electricity_cost);
        let floor_after_cost = remaining_pool >= candidate.electricity_cost
            && pool_if_executed >= candidate.electricity_floor;

        if !floor_after_cost {
            outcomes.push(FleetElectricityArbitrationOutcomeV1 {
                policy_id: candidate.policy_id.clone(),
                agent_id: candidate.agent_id.clone(),
                fleet_priority_tier: candidate.fleet_priority_tier,
                disposition: FleetElectricityDispositionV1::ElectricityFloorBreached {
                    required_floor: candidate.electricity_floor,
                    pool_if_executed,
                },
            });
            continue;
        }

        if let Some(blocker) = admitted_reserves.iter().find(|active| {
            active.fleet_priority_tier < candidate.fleet_priority_tier
                && pool_if_executed < active.electricity_floor
        }) {
            outcomes.push(FleetElectricityArbitrationOutcomeV1 {
                policy_id: candidate.policy_id.clone(),
                agent_id: candidate.agent_id.clone(),
                fleet_priority_tier: candidate.fleet_priority_tier,
                disposition: FleetElectricityDispositionV1::YieldedToHigherFleetPriority {
                    blocker_policy_id: blocker.policy_id.clone(),
                    blocker_tier: blocker.fleet_priority_tier,
                    required_floor: blocker.electricity_floor,
                    pool_if_executed,
                },
            });
            continue;
        }

        remaining_pool = pool_if_executed;
        admitted_reserves.push(candidate);
        outcomes.push(FleetElectricityArbitrationOutcomeV1 {
            policy_id: candidate.policy_id.clone(),
            agent_id: candidate.agent_id.clone(),
            fleet_priority_tier: candidate.fleet_priority_tier,
            disposition: FleetElectricityDispositionV1::Admitted {
                reserved_electricity: candidate.electricity_cost,
                remaining_pool_after: remaining_pool,
            },
        });
    }

    Ok(outcomes)
}

/// Admission verdict for acquiring fleet slot 1/2/3 using contextual reputation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum AgentAcquisitionReputationDecisionV1 {
    Slot1Exempt,
    Eligible {
        slot_index: u32,
        score: i64,
        required: i64,
    },
    MissingContextualEvidence {
        slot_index: u32,
        required: i64,
    },
    BelowTierThreshold {
        slot_index: u32,
        current: i64,
        required: i64,
    },
}

/// Evaluate contextual reputation admission without collapsing `None` evidence into `0`.
pub fn evaluate_contextual_agent_acquisition_reputation(
    slot_index: u32,
    contextual_score: Option<i64>,
) -> AgentAcquisitionReputationDecisionV1 {
    let required = match slot_index {
        0 | 1 => return AgentAcquisitionReputationDecisionV1::Slot1Exempt,
        2 => SLOT_2_MIN_CONTEXTUAL_REPUTATION,
        _ => SLOT_3_MIN_CONTEXTUAL_REPUTATION,
    };
    match contextual_score {
        None => AgentAcquisitionReputationDecisionV1::MissingContextualEvidence {
            slot_index,
            required,
        },
        Some(score) if score < required => {
            AgentAcquisitionReputationDecisionV1::BelowTierThreshold {
                slot_index,
                current: score,
                required,
            }
        }
        Some(score) => AgentAcquisitionReputationDecisionV1::Eligible {
            slot_index,
            score,
            required,
        },
    }
}

#[cfg(test)]
#[path = "fleet_relay_arbitration_tests.rs"]
mod tests;

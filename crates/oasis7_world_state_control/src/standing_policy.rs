//! Pure deterministic `StandingPolicyV1` lifecycle reducer and atomic
//! submission boundary hard-guardrail state machine (`DES-WR-IA-013`).

use crate::types::{WorldEventId, WorldTime};
pub use oasis7_agent_api::dilemma_projection::*;
pub use oasis7_agent_api::standing_policy::*;
use oasis7_agent_api::world_quote::AgentDelegationGrantV1;
use serde::{Deserialize, Serialize};

/// Local/pure-API signed owner control frame carrying a `StandingPolicyControlOperationV1`.
/// Uses the same `agency_control_request` signing envelope as `AgencyControlRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyAgencyControlRequestV1 {
    #[serde(rename = "type")]
    pub frame_type: String,
    pub request_id: String,
    pub player_id: String,
    pub public_key: String,
    pub agent_id: String,
    pub world_id: String,
    pub reorg_epoch: u64,
    pub command: StandingPolicyControlOperationV1,
    pub auth: Option<oasis7_proto::viewer::PlayerAuthProof>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StandingPolicyRejectionV1 {
    PolicyNotActive {
        status: String,
    },
    AuthorityMismatch {
        reason: String,
    },
    OutOfTargetScope {
        detail: String,
    },
    ExceedsRemainingStopCap {
        remaining_cap: u64,
        planned_delta: u64,
        min_quantum_delta: u64,
    },
    TransitionedToCompleted {
        committed_progress: u64,
        stop_cap: u64,
    },
    Escalated {
        record: StandingPolicyEscalationRecordV1,
    },
}

/// Result of atomic standing policy admission evaluation before any world or grant debit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandingPolicyAdmissionOutcomeV1 {
    Admitted {
        updated_policy: Box<StandingPolicyV1>,
    },
    BlockedZeroDebit {
        updated_policy: Option<Box<StandingPolicyV1>>,
        lifecycle_event: Option<StandingPolicyLifecycleEventV1>,
        rejection: StandingPolicyRejectionV1,
    },
}

impl StandingPolicyAdmissionOutcomeV1 {
    pub(crate) fn blocked(rejection: StandingPolicyRejectionV1) -> Self {
        Self::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StandingPolicyAdmissionInputV1<'a> {
    pub current_world_id: &'a str,
    pub current_owner_id: &'a str,
    pub current_owner_source_id: &'a str,
    pub actor_agent_id: &'a str,
    pub current_tick: WorldTime,
    pub blocking_cut_seq: WorldEventId,
    pub request_id: &'a str,
    pub request_digest: &'a str,
    pub action_kind: &'a str,
    pub action_object_id: &'a str,
    pub recipe_id: Option<&'a str>,
    pub grant: Option<&'a AgentDelegationGrantV1>,
    pub grant_spent_units: u64,
    pub quoted_grant_units: u64,
    pub planned_delta: u64,
    pub min_quantum_delta: u64,
    pub input_sufficient_for_min_batch: bool,
    pub electricity_before: u64,
    pub electricity_cost: u64,
    pub batches: u32,
    pub transit_loss_bps: u32,
    pub durability_ppm: u32,
}

fn escalate_from_input(
    policy: &StandingPolicyV1,
    input: &StandingPolicyAdmissionInputV1<'_>,
    trigger_kind: StandingPolicyEscalationTriggerKindV1,
    observed_value: u64,
    threshold_value: u64,
    blocking_request_id: Option<String>,
    detail: String,
) -> StandingPolicyAdmissionOutcomeV1 {
    let record = StandingPolicyEscalationRecordV1 {
        trigger_kind,
        observed_value,
        threshold_value,
        blocking_cut_seq: input.blocking_cut_seq,
        blocking_request_id: blocking_request_id.clone(),
        detail,
    };
    let mut next = policy.clone();
    next.revision = next.revision.saturating_add(1);
    next.status = StandingPolicyStatusV1::Escalated(record.clone());
    next.updated_at_tick = input.current_tick;
    next.last_event_seq = input.blocking_cut_seq;
    let event = StandingPolicyLifecycleEventV1::StandingPolicyEscalated {
        policy_id: next.policy_id.clone(),
        revision: next.revision,
        trigger_kind,
        observed_value,
        threshold_value,
        blocking_cut_seq: input.blocking_cut_seq,
        blocking_request_id,
        tick: input.current_tick,
    };
    StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
        updated_policy: Some(Box::new(next)),
        lifecycle_event: Some(event),
        rejection: StandingPolicyRejectionV1::Escalated { record },
    }
}

struct BoundGrantCheck<'a> {
    current_owner_id: &'a str,
    current_owner_source_id: &'a str,
    agent_id: &'a str,
    current_tick: WorldTime,
    expected_grant_id: &'a str,
    expected_grant_revision: u64,
    target_scope: &'a StandingPolicyTargetScopeV1,
    grant: Option<&'a AgentDelegationGrantV1>,
}

fn validate_bound_grant_for_policy(check: &BoundGrantCheck<'_>) -> Result<(), &'static str> {
    let Some(grant) = check.grant else {
        return Err("bound_grant_missing");
    };
    if grant.grant_id != check.expected_grant_id {
        return Err("bound_grant_id_mismatch");
    }
    if grant.organization_id.is_some() {
        return Err("organization_grant_unsupported");
    }
    if grant.revoked {
        return Err("bound_grant_revoked");
    }
    if grant.owner_id != check.current_owner_id
        || grant.issuer_id != check.current_owner_id
        || grant.source_id != check.current_owner_source_id
    {
        return Err("bound_grant_owner_changed");
    }
    if grant.agent_id != check.agent_id {
        return Err("bound_grant_agent_mismatch");
    }
    if grant.revision != check.expected_grant_revision {
        return Err("bound_grant_revision_stale");
    }
    if check.current_tick < grant.valid_from_tick || check.current_tick > grant.valid_until_tick {
        return Err("bound_grant_expired");
    }
    if grant.resource_kind != "electricity" || grant.limit_units == 0 {
        return Err("bound_grant_budget_invalid");
    }
    if !check.target_scope.is_subset_of_grant(grant) {
        return Err("target_scope_exceeds_bound_grant");
    }
    Ok(())
}

/// Atomically evaluates `StandingPolicyV1` admission checks (`DES-WR-IA-013`).
/// Never mutates external balances; returns either `Admitted` or `BlockedZeroDebit`.
pub fn evaluate_standing_policy_submission(
    policy: &StandingPolicyV1,
    input: &StandingPolicyAdmissionInputV1<'_>,
) -> StandingPolicyAdmissionOutcomeV1 {
    // 1. Require exact world/owner/agent binding and `status == Active`.
    if policy.world_id != input.current_world_id
        || policy.owner_id != input.current_owner_id
        || policy.agent_id != input.actor_agent_id
    {
        return StandingPolicyAdmissionOutcomeV1::blocked(
            StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "policy_world_owner_or_agent_mismatch".into(),
            },
        );
    }
    if !policy.status.is_active() {
        return StandingPolicyAdmissionOutcomeV1::blocked(
            StandingPolicyRejectionV1::PolicyNotActive {
                status: policy.status.code().into(),
            },
        );
    }
    if !is_valid_standing_policy_identifier(input.request_id)
        || !is_valid_standing_policy_identifier(input.request_digest)
    {
        return StandingPolicyAdmissionOutcomeV1::blocked(
            StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "invalid_request_identity".into(),
            },
        );
    }

    // 2. Recheck bound grant validity, owner match, revision, and target_scope subset.
    if let Err(reason) = validate_bound_grant_for_policy(&BoundGrantCheck {
        current_owner_id: input.current_owner_id,
        current_owner_source_id: input.current_owner_source_id,
        agent_id: &policy.agent_id,
        current_tick: input.current_tick,
        expected_grant_id: &policy.bound_grant_id,
        expected_grant_revision: policy.bound_grant_revision,
        target_scope: &policy.target_scope,
        grant: input.grant,
    }) {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked,
            0,
            policy.bound_grant_revision,
            None,
            format!("Bound grant validation failed: {reason}"),
        );
    }
    if policy.grant_source != input.current_owner_source_id {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked,
            0,
            policy.bound_grant_revision,
            None,
            "Bound grant owner source changed since policy creation".into(),
        );
    }
    if !policy.target_scope.admits_action(
        input.action_kind,
        input.action_object_id,
        input.recipe_id,
    ) {
        return StandingPolicyAdmissionOutcomeV1::blocked(
            StandingPolicyRejectionV1::OutOfTargetScope {
                detail: format!(
                    "action {}:{} is outside policy target_scope {}",
                    input.action_kind, input.action_object_id, policy.target_scope.object_id
                ),
            },
        );
    }

    // 3. Block immediately if `last_submitted_request` is still Pending / OutcomeUnknown.
    if let Some(last_req) = &policy.last_submitted_request
        && last_req.disposition.blocks_new_submission()
    {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
            1,
            0,
            Some(last_req.request_id.clone()),
            format!(
                "Prior request {} outcome is unresolved; reconcile original request before submitting new actions",
                last_req.request_id
            ),
        );
    }

    // 4. Cumulative `stop_condition` pre-check (`committed_progress + planned_delta <= cap`).
    let Some(committed_progress) = policy.committed_progress() else {
        return StandingPolicyAdmissionOutcomeV1::blocked(
            StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "committed_progress_overflow".into(),
            },
        );
    };
    let stop_cap = policy.stop_condition.cap;
    if committed_progress >= stop_cap {
        let mut completed = policy.clone();
        completed.revision = completed.revision.saturating_add(1);
        completed.status = StandingPolicyStatusV1::Completed;
        completed.updated_at_tick = input.current_tick;
        completed.last_event_seq = input.blocking_cut_seq;
        let event = StandingPolicyLifecycleEventV1::StandingPolicyCompleted {
            policy_id: completed.policy_id.clone(),
            revision: completed.revision,
            committed_progress,
            stop_cap,
            event_seq: input.blocking_cut_seq,
            tick: input.current_tick,
        };
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: Some(Box::new(completed)),
            lifecycle_event: Some(event),
            rejection: StandingPolicyRejectionV1::TransitionedToCompleted {
                committed_progress,
                stop_cap,
            },
        };
    }
    let remaining_cap = stop_cap - committed_progress;
    let effective_min_quantum = input.min_quantum_delta.max(1);
    if input.planned_delta > remaining_cap {
        if effective_min_quantum > remaining_cap {
            return escalate_from_input(
                policy,
                input,
                StandingPolicyEscalationTriggerKindV1::RemainingCapBelowMinQuantum,
                effective_min_quantum,
                remaining_cap,
                None,
                format!(
                    "Minimum 1-batch output ({effective_min_quantum}) exceeds remaining stop_condition cap ({remaining_cap})"
                ),
            );
        }
        return StandingPolicyAdmissionOutcomeV1::blocked(
            StandingPolicyRejectionV1::ExceedsRemainingStopCap {
                remaining_cap,
                planned_delta: input.planned_delta,
                min_quantum_delta: effective_min_quantum,
            },
        );
    }

    // 5. Grant cumulative remaining allowance + input minimum + 4 hard guardrails.
    if !input.input_sufficient_for_min_batch {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::InputBelowMinBatch,
            0,
            1,
            None,
            "Available input materials are below 1 legal batch".into(),
        );
    }

    let grant = input.grant.expect("validated above");
    let grant_remaining = grant.limit_units.saturating_sub(input.grant_spent_units);
    if input.grant_spent_units > grant.limit_units || input.quoted_grant_units > grant_remaining {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted,
            input.quoted_grant_units,
            grant_remaining,
            None,
            format!(
                "Quoted grant cost ({}) exceeds remaining grant budget ({grant_remaining})",
                input.quoted_grant_units
            ),
        );
    }

    if input.batches > policy.guardrails.max_batch_per_job {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::BatchPerJobExceeded,
            u64::from(input.batches),
            u64::from(policy.guardrails.max_batch_per_job),
            None,
            format!(
                "Requested batches ({}) exceeds max_batch_per_job ({})",
                input.batches, policy.guardrails.max_batch_per_job
            ),
        );
    }

    let Some(electricity_after) = input.electricity_before.checked_sub(input.electricity_cost)
    else {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
            0,
            policy.guardrails.electricity_floor,
            None,
            format!(
                "Electricity before ({}) cannot cover action cost ({}) above floor ({})",
                input.electricity_before,
                input.electricity_cost,
                policy.guardrails.electricity_floor
            ),
        );
    };
    if electricity_after < policy.guardrails.electricity_floor {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
            electricity_after,
            policy.guardrails.electricity_floor,
            None,
            format!(
                "Post-action electricity ({electricity_after}) would breach electricity_floor ({})",
                policy.guardrails.electricity_floor
            ),
        );
    }

    if input.transit_loss_bps > policy.guardrails.max_transit_loss_bps {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::TransitLossExceeded,
            u64::from(input.transit_loss_bps),
            u64::from(policy.guardrails.max_transit_loss_bps),
            None,
            format!(
                "Route transit_loss_bps ({}) exceeds max_transit_loss_bps ({})",
                input.transit_loss_bps, policy.guardrails.max_transit_loss_bps
            ),
        );
    }

    if input.durability_ppm < policy.guardrails.min_durability_ppm {
        return escalate_from_input(
            policy,
            input,
            StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold,
            u64::from(input.durability_ppm),
            u64::from(policy.guardrails.min_durability_ppm),
            None,
            format!(
                "Factory durability_ppm ({}) is below min_durability_ppm ({})",
                input.durability_ppm, policy.guardrails.min_durability_ppm
            ),
        );
    }

    let Some(next_reserved) = policy
        .in_flight_reserved_progress
        .checked_add(input.planned_delta)
    else {
        return StandingPolicyAdmissionOutcomeV1::blocked(
            StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "in_flight_reserved_progress_overflow".into(),
            },
        );
    };

    let mut admitted = policy.clone();
    admitted.revision = admitted.revision.saturating_add(1);
    admitted.in_flight_reserved_progress = next_reserved;
    admitted.last_submitted_request = Some(StandingPolicySubmittedRequestV1 {
        request_id: input.request_id.to_string(),
        request_digest: input.request_digest.to_string(),
        submitted_at_tick: input.current_tick,
        planned_delta: input.planned_delta,
        disposition: StandingPolicyRequestDispositionV1::Pending,
    });
    admitted.updated_at_tick = input.current_tick;
    admitted.last_event_seq = input.blocking_cut_seq;
    StandingPolicyAdmissionOutcomeV1::Admitted {
        updated_policy: Box::new(admitted),
    }
}

#[path = "standing_policy_lifecycle.rs"]
mod standing_policy_lifecycle;
pub use standing_policy_lifecycle::*;

#[cfg(test)]
#[path = "standing_policy_tests.rs"]
mod tests;

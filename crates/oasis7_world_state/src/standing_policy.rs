//! Pure deterministic `StandingPolicyV1` lifecycle reducer and atomic
//! submission boundary hard-guardrail state machine (`DES-WR-IA-013`).
// dark: #9838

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

struct EscalationSpec {
    trigger_kind: StandingPolicyEscalationTriggerKindV1,
    observed_value: u64,
    threshold_value: u64,
    blocking_cut_seq: WorldEventId,
    blocking_request_id: Option<String>,
    detail: String,
    tick: WorldTime,
}

fn escalate_policy(
    policy: &StandingPolicyV1,
    spec: EscalationSpec,
) -> StandingPolicyAdmissionOutcomeV1 {
    let record = StandingPolicyEscalationRecordV1 {
        trigger_kind: spec.trigger_kind,
        observed_value: spec.observed_value,
        threshold_value: spec.threshold_value,
        blocking_cut_seq: spec.blocking_cut_seq,
        blocking_request_id: spec.blocking_request_id.clone(),
        detail: spec.detail,
    };
    let mut next = policy.clone();
    next.revision = next.revision.saturating_add(1);
    next.status = StandingPolicyStatusV1::Escalated(record.clone());
    next.updated_at_tick = spec.tick;
    next.last_event_seq = spec.blocking_cut_seq;
    let event = StandingPolicyLifecycleEventV1::StandingPolicyEscalated {
        policy_id: next.policy_id.clone(),
        revision: next.revision,
        trigger_kind: spec.trigger_kind,
        observed_value: spec.observed_value,
        threshold_value: spec.threshold_value,
        blocking_cut_seq: spec.blocking_cut_seq,
        blocking_request_id: spec.blocking_request_id,
        tick: spec.tick,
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
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "policy_world_owner_or_agent_mismatch".into(),
            },
        };
    }
    if !policy.status.is_active() {
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::PolicyNotActive {
                status: policy.status.code().into(),
            },
        };
    }
    if !is_valid_standing_policy_identifier(input.request_id)
        || !is_valid_standing_policy_identifier(input.request_digest)
    {
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "invalid_request_identity".into(),
            },
        };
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
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked,
                observed_value: 0,
                threshold_value: policy.bound_grant_revision,
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: format!("Bound grant validation failed: {reason}"),
                tick: input.current_tick,
            },
        );
    }
    if policy.grant_source != input.current_owner_source_id {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked,
                observed_value: 0,
                threshold_value: policy.bound_grant_revision,
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: "Bound grant owner source changed since policy creation".into(),
                tick: input.current_tick,
            },
        );
    }
    if !policy.target_scope.admits_action(
        input.action_kind,
        input.action_object_id,
        input.recipe_id,
    ) {
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::OutOfTargetScope {
                detail: format!(
                    "action {}:{} is outside policy target_scope {}",
                    input.action_kind, input.action_object_id, policy.target_scope.object_id
                ),
            },
        };
    }

    // 3. Block immediately if `last_submitted_request` is still Pending / OutcomeUnknown.
    if let Some(last_req) = &policy.last_submitted_request
        && last_req.disposition.blocks_new_submission()
    {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
                observed_value: 1,
                threshold_value: 0,
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: Some(last_req.request_id.clone()),
                detail: format!(
                    "Prior request {} outcome is unresolved; reconcile original request before submitting new actions",
                    last_req.request_id
                ),
                tick: input.current_tick,
            },
        );
    }

    // 4. Cumulative `stop_condition` pre-check (`committed_progress + planned_delta <= cap`).
    let Some(committed_progress) = policy.committed_progress() else {
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "committed_progress_overflow".into(),
            },
        };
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
            return escalate_policy(
                policy,
                EscalationSpec {
                    trigger_kind:
                        StandingPolicyEscalationTriggerKindV1::RemainingCapBelowMinQuantum,
                    observed_value: effective_min_quantum,
                    threshold_value: remaining_cap,
                    blocking_cut_seq: input.blocking_cut_seq,
                    blocking_request_id: None,
                    detail: format!(
                        "Minimum 1-batch output ({effective_min_quantum}) exceeds remaining stop_condition cap ({remaining_cap})"
                    ),
                    tick: input.current_tick,
                },
            );
        }
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::ExceedsRemainingStopCap {
                remaining_cap,
                planned_delta: input.planned_delta,
                min_quantum_delta: effective_min_quantum,
            },
        };
    }

    // 5. Grant cumulative remaining allowance + input minimum + 4 hard guardrails.
    if !input.input_sufficient_for_min_batch {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::InputBelowMinBatch,
                observed_value: 0,
                threshold_value: 1,
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: "Available input materials are below 1 legal batch".into(),
                tick: input.current_tick,
            },
        );
    }

    let grant = input.grant.expect("validated above");
    let grant_remaining = grant.limit_units.saturating_sub(input.grant_spent_units);
    if input.grant_spent_units > grant.limit_units || input.quoted_grant_units > grant_remaining {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted,
                observed_value: input.quoted_grant_units,
                threshold_value: grant_remaining,
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: format!(
                    "Quoted grant cost ({}) exceeds remaining grant budget ({grant_remaining})",
                    input.quoted_grant_units
                ),
                tick: input.current_tick,
            },
        );
    }

    if input.batches > policy.guardrails.max_batch_per_job {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::BatchPerJobExceeded,
                observed_value: u64::from(input.batches),
                threshold_value: u64::from(policy.guardrails.max_batch_per_job),
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: format!(
                    "Requested batches ({}) exceeds max_batch_per_job ({})",
                    input.batches, policy.guardrails.max_batch_per_job
                ),
                tick: input.current_tick,
            },
        );
    }

    let Some(electricity_after) = input.electricity_before.checked_sub(input.electricity_cost)
    else {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
                observed_value: 0,
                threshold_value: policy.guardrails.electricity_floor,
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: format!(
                    "Electricity before ({}) cannot cover action cost ({}) above floor ({})",
                    input.electricity_before,
                    input.electricity_cost,
                    policy.guardrails.electricity_floor
                ),
                tick: input.current_tick,
            },
        );
    };
    if electricity_after < policy.guardrails.electricity_floor {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
                observed_value: electricity_after,
                threshold_value: policy.guardrails.electricity_floor,
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: format!(
                    "Post-action electricity ({electricity_after}) would breach electricity_floor ({})",
                    policy.guardrails.electricity_floor
                ),
                tick: input.current_tick,
            },
        );
    }

    if input.transit_loss_bps > policy.guardrails.max_transit_loss_bps {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::TransitLossExceeded,
                observed_value: u64::from(input.transit_loss_bps),
                threshold_value: u64::from(policy.guardrails.max_transit_loss_bps),
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: format!(
                    "Route transit_loss_bps ({}) exceeds max_transit_loss_bps ({})",
                    input.transit_loss_bps, policy.guardrails.max_transit_loss_bps
                ),
                tick: input.current_tick,
            },
        );
    }

    if input.durability_ppm < policy.guardrails.min_durability_ppm {
        return escalate_policy(
            policy,
            EscalationSpec {
                trigger_kind: StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold,
                observed_value: u64::from(input.durability_ppm),
                threshold_value: u64::from(policy.guardrails.min_durability_ppm),
                blocking_cut_seq: input.blocking_cut_seq,
                blocking_request_id: None,
                detail: format!(
                    "Factory durability_ppm ({}) is below min_durability_ppm ({})",
                    input.durability_ppm, policy.guardrails.min_durability_ppm
                ),
                tick: input.current_tick,
            },
        );
    }

    let Some(next_reserved) = policy
        .in_flight_reserved_progress
        .checked_add(input.planned_delta)
    else {
        return StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::AuthorityMismatch {
                reason: "in_flight_reserved_progress_overflow".into(),
            },
        };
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandingPolicySettlementOutcomeV1 {
    Applied {
        receipt_id: String,
        settled_delta: u64,
    },
    RejectedNoEffect {
        reason: String,
    },
    MarkOutcomeUnknown,
}

/// Settles or marks `OutcomeUnknown` for the policy's `last_submitted_request`.
pub fn settle_standing_policy_request(
    policy: &StandingPolicyV1,
    request_id: &str,
    outcome: StandingPolicySettlementOutcomeV1,
    tick: WorldTime,
    event_seq: WorldEventId,
) -> Result<(StandingPolicyV1, Option<StandingPolicyLifecycleEventV1>), String> {
    let Some(last_req) = &policy.last_submitted_request else {
        return Err("standing policy has no last_submitted_request".into());
    };
    if last_req.request_id != request_id {
        return Err("standing policy request_id mismatch".into());
    }
    let mut next = policy.clone();
    next.revision = next.revision.saturating_add(1);
    next.updated_at_tick = tick;
    next.last_event_seq = event_seq;
    let mut emitted_event = None;

    match outcome {
        StandingPolicySettlementOutcomeV1::Applied {
            receipt_id,
            settled_delta,
        } => {
            if matches!(
                last_req.disposition,
                StandingPolicyRequestDispositionV1::Pending
                    | StandingPolicyRequestDispositionV1::OutcomeUnknown
            ) {
                next.in_flight_reserved_progress = next
                    .in_flight_reserved_progress
                    .saturating_sub(last_req.planned_delta);
                next.settled_progress = next.settled_progress.saturating_add(settled_delta);
            }
            if let Some(req) = next.last_submitted_request.as_mut() {
                req.disposition = StandingPolicyRequestDispositionV1::Applied { receipt_id };
            }
            if matches!(next.status, StandingPolicyStatusV1::Active)
                && next.settled_progress >= next.stop_condition.cap
                && next.in_flight_reserved_progress == 0
            {
                next.status = StandingPolicyStatusV1::Completed;
                emitted_event = Some(StandingPolicyLifecycleEventV1::StandingPolicyCompleted {
                    policy_id: next.policy_id.clone(),
                    revision: next.revision,
                    committed_progress: next.settled_progress,
                    stop_cap: next.stop_condition.cap,
                    event_seq,
                    tick,
                });
            }
        }
        StandingPolicySettlementOutcomeV1::RejectedNoEffect { reason } => {
            if matches!(
                last_req.disposition,
                StandingPolicyRequestDispositionV1::Pending
                    | StandingPolicyRequestDispositionV1::OutcomeUnknown
            ) {
                next.in_flight_reserved_progress = next
                    .in_flight_reserved_progress
                    .saturating_sub(last_req.planned_delta);
            }
            if let Some(req) = next.last_submitted_request.as_mut() {
                req.disposition = StandingPolicyRequestDispositionV1::RejectedNoEffect { reason };
            }
        }
        StandingPolicySettlementOutcomeV1::MarkOutcomeUnknown => {
            if let Some(req) = next.last_submitted_request.as_mut() {
                req.disposition = StandingPolicyRequestDispositionV1::OutcomeUnknown;
            }
            if matches!(next.status, StandingPolicyStatusV1::Active) {
                let record = StandingPolicyEscalationRecordV1 {
                    trigger_kind: StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
                    observed_value: 1,
                    threshold_value: 0,
                    blocking_cut_seq: event_seq,
                    blocking_request_id: Some(request_id.to_string()),
                    detail: format!(
                        "Original request {request_id} outcome is unknown; reconcile before continuing"
                    ),
                };
                next.status = StandingPolicyStatusV1::Escalated(record);
                emitted_event = Some(StandingPolicyLifecycleEventV1::StandingPolicyEscalated {
                    policy_id: next.policy_id.clone(),
                    revision: next.revision,
                    trigger_kind: StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
                    observed_value: 1,
                    threshold_value: 0,
                    blocking_cut_seq: event_seq,
                    blocking_request_id: Some(request_id.to_string()),
                    tick,
                });
            }
        }
    }
    Ok((next, emitted_event))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingPolicyReconciliationReportV1 {
    pub policy_id: String,
    pub request_id: String,
    pub policy_status: StandingPolicyStatusV1,
    pub disposition: Option<StandingPolicyRequestDispositionV1>,
    pub committed_progress: u64,
    pub settled_progress: u64,
    pub in_flight_reserved_progress: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoritative_receipt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoritative_disposition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandingPolicyControlOutcomeV1 {
    Mutated {
        policy: Box<StandingPolicyV1>,
        event: Box<StandingPolicyLifecycleEventV1>,
    },
    Reconciled(Box<StandingPolicyReconciliationReportV1>),
}

#[derive(Debug, Clone, Copy)]
pub struct StandingPolicyControlContextV1<'a> {
    pub world_id: &'a str,
    pub owner_id: &'a str,
    pub owner_source_id: &'a str,
    pub agent_id: &'a str,
    pub current_tick: WorldTime,
    pub event_seq: WorldEventId,
    pub grant_lookup: Option<&'a AgentDelegationGrantV1>,
}

/// Applies an authenticated owner control command or read-only request reconciliation.
pub fn apply_standing_policy_owner_operation(
    existing: Option<&StandingPolicyV1>,
    ctx: &StandingPolicyControlContextV1<'_>,
    operation: &StandingPolicyControlOperationV1,
) -> Result<StandingPolicyControlOutcomeV1, String> {
    operation.validate().map_err(str::to_string)?;
    match operation {
        StandingPolicyControlOperationV1::CreateStandingPolicy {
            policy_id,
            bound_grant_id,
            expected_grant_revision,
            target_scope,
            stop_condition,
            guardrails,
        } => {
            if existing.is_some() {
                return Err("standing_policy_already_exists".into());
            }
            let key = StandingPolicyKeyV1::new(
                ctx.world_id,
                ctx.owner_id,
                ctx.agent_id,
                policy_id.clone(),
            );
            key.validate().map_err(str::to_string)?;
            validate_bound_grant_for_policy(&BoundGrantCheck {
                current_owner_id: ctx.owner_id,
                current_owner_source_id: ctx.owner_source_id,
                agent_id: ctx.agent_id,
                current_tick: ctx.current_tick,
                expected_grant_id: bound_grant_id,
                expected_grant_revision: *expected_grant_revision,
                target_scope,
                grant: ctx.grant_lookup,
            })
            .map_err(str::to_string)?;
            let policy = StandingPolicyV1 {
                schema_version: STANDING_POLICY_SCHEMA_VERSION,
                world_id: ctx.world_id.to_string(),
                owner_id: ctx.owner_id.to_string(),
                agent_id: ctx.agent_id.to_string(),
                policy_id: policy_id.clone(),
                revision: 1,
                bound_grant_id: bound_grant_id.clone(),
                grant_source: ctx.owner_source_id.to_string(),
                bound_grant_revision: *expected_grant_revision,
                target_scope: target_scope.clone(),
                stop_condition: stop_condition.clone(),
                guardrails: *guardrails,
                status: StandingPolicyStatusV1::Active,
                settled_progress: 0,
                in_flight_reserved_progress: 0,
                last_submitted_request: None,
                created_at_tick: ctx.current_tick,
                updated_at_tick: ctx.current_tick,
                last_event_seq: ctx.event_seq,
            };
            let event = StandingPolicyLifecycleEventV1::StandingPolicyCreated {
                policy_id: policy.policy_id.clone(),
                agent_id: policy.agent_id.clone(),
                owner_id: policy.owner_id.clone(),
                bound_grant_id: policy.bound_grant_id.clone(),
                revision: policy.revision,
                event_seq: ctx.event_seq,
                tick: ctx.current_tick,
            };
            Ok(StandingPolicyControlOutcomeV1::Mutated {
                policy: Box::new(policy),
                event: Box::new(event),
            })
        }
        StandingPolicyControlOperationV1::PauseStandingPolicy {
            policy_id,
            expected_policy_revision,
        } => {
            let current = existing.ok_or_else(|| "standing_policy_not_found".to_string())?;
            if current.policy_id != *policy_id
                || current.world_id != ctx.world_id
                || current.owner_id != ctx.owner_id
                || current.agent_id != ctx.agent_id
            {
                return Err("standing_policy_authority_mismatch".into());
            }
            if current.revision != *expected_policy_revision {
                return Err("standing_policy_revision_stale".into());
            }
            if matches!(
                current.status,
                StandingPolicyStatusV1::Completed | StandingPolicyStatusV1::Revoked
            ) {
                return Err("standing_policy_terminal".into());
            }
            let mut next = current.clone();
            next.revision = next.revision.saturating_add(1);
            next.status = StandingPolicyStatusV1::PausedByOwner;
            next.updated_at_tick = ctx.current_tick;
            next.last_event_seq = ctx.event_seq;
            let event = StandingPolicyLifecycleEventV1::StandingPolicyPaused {
                policy_id: next.policy_id.clone(),
                revision: next.revision,
                event_seq: ctx.event_seq,
                tick: ctx.current_tick,
            };
            Ok(StandingPolicyControlOutcomeV1::Mutated {
                policy: Box::new(next),
                event: Box::new(event),
            })
        }
        StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id,
            expected_policy_revision,
            updated_guardrails,
            updated_bound_grant_id,
            expected_grant_revision,
            ..
        } => {
            let current = existing.ok_or_else(|| "standing_policy_not_found".to_string())?;
            if current.policy_id != *policy_id
                || current.world_id != ctx.world_id
                || current.owner_id != ctx.owner_id
                || current.agent_id != ctx.agent_id
            {
                return Err("standing_policy_authority_mismatch".into());
            }
            if current.revision != *expected_policy_revision {
                return Err("standing_policy_revision_stale".into());
            }
            if !matches!(
                current.status,
                StandingPolicyStatusV1::PausedByOwner | StandingPolicyStatusV1::Escalated(_)
            ) {
                return Err("standing_policy_not_resumable".into());
            }
            if current
                .last_submitted_request
                .as_ref()
                .is_some_and(|req| req.disposition.blocks_new_submission())
            {
                return Err("standing_policy_prior_request_unresolved".into());
            }
            if current.committed_progress().unwrap_or(u64::MAX) >= current.stop_condition.cap {
                return Err("standing_policy_stop_condition_already_reached".into());
            }
            let next_grant_id = updated_bound_grant_id
                .as_deref()
                .unwrap_or(&current.bound_grant_id);
            let next_grant_revision =
                expected_grant_revision.unwrap_or(current.bound_grant_revision);
            validate_bound_grant_for_policy(&BoundGrantCheck {
                current_owner_id: ctx.owner_id,
                current_owner_source_id: ctx.owner_source_id,
                agent_id: ctx.agent_id,
                current_tick: ctx.current_tick,
                expected_grant_id: next_grant_id,
                expected_grant_revision: next_grant_revision,
                target_scope: &current.target_scope,
                grant: ctx.grant_lookup,
            })
            .map_err(str::to_string)?;
            let mut next = current.clone();
            next.revision = next.revision.saturating_add(1);
            next.bound_grant_id = next_grant_id.to_string();
            next.grant_source = ctx.owner_source_id.to_string();
            next.bound_grant_revision = next_grant_revision;
            if let Some(guardrails) = updated_guardrails {
                next.guardrails = *guardrails;
            }
            next.status = StandingPolicyStatusV1::Active;
            next.updated_at_tick = ctx.current_tick;
            next.last_event_seq = ctx.event_seq;
            let event = StandingPolicyLifecycleEventV1::StandingPolicyResumed {
                policy_id: next.policy_id.clone(),
                revision: next.revision,
                bound_grant_id: next.bound_grant_id.clone(),
                guardrails: next.guardrails,
                event_seq: ctx.event_seq,
                tick: ctx.current_tick,
            };
            Ok(StandingPolicyControlOutcomeV1::Mutated {
                policy: Box::new(next),
                event: Box::new(event),
            })
        }
        StandingPolicyControlOperationV1::RevokeStandingPolicy {
            policy_id,
            expected_policy_revision,
        } => {
            let current = existing.ok_or_else(|| "standing_policy_not_found".to_string())?;
            if current.policy_id != *policy_id
                || current.world_id != ctx.world_id
                || current.owner_id != ctx.owner_id
                || current.agent_id != ctx.agent_id
            {
                return Err("standing_policy_authority_mismatch".into());
            }
            if current.revision != *expected_policy_revision {
                return Err("standing_policy_revision_stale".into());
            }
            if matches!(current.status, StandingPolicyStatusV1::Revoked) {
                return Err("standing_policy_already_revoked".into());
            }
            let mut next = current.clone();
            next.revision = next.revision.saturating_add(1);
            next.status = StandingPolicyStatusV1::Revoked;
            next.updated_at_tick = ctx.current_tick;
            next.last_event_seq = ctx.event_seq;
            let event = StandingPolicyLifecycleEventV1::StandingPolicyRevoked {
                policy_id: next.policy_id.clone(),
                revision: next.revision,
                event_seq: ctx.event_seq,
                tick: ctx.current_tick,
            };
            Ok(StandingPolicyControlOutcomeV1::Mutated {
                policy: Box::new(next),
                event: Box::new(event),
            })
        }
        StandingPolicyControlOperationV1::ReconcileOriginalRequest {
            policy_id,
            request_id,
        } => {
            let current = existing.ok_or_else(|| "standing_policy_not_found".to_string())?;
            if current.policy_id != *policy_id
                || current.world_id != ctx.world_id
                || current.owner_id != ctx.owner_id
                || current.agent_id != ctx.agent_id
            {
                return Err("standing_policy_authority_mismatch".into());
            }
            let disposition = current
                .last_submitted_request
                .as_ref()
                .filter(|req| req.request_id == *request_id)
                .map(|req| req.disposition.clone());
            Ok(StandingPolicyControlOutcomeV1::Reconciled(Box::new(
                StandingPolicyReconciliationReportV1 {
                    policy_id: current.policy_id.clone(),
                    request_id: request_id.clone(),
                    policy_status: current.status.clone(),
                    disposition,
                    committed_progress: current.committed_progress().unwrap_or(u64::MAX),
                    settled_progress: current.settled_progress,
                    in_flight_reserved_progress: current.in_flight_reserved_progress,
                    authoritative_receipt_id: None,
                    authoritative_disposition: None,
                },
            )))
        }
    }
}

#[cfg(test)]
#[path = "standing_policy_tests.rs"]
mod tests;

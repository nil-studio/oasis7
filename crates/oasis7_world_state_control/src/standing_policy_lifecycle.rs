use super::*;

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

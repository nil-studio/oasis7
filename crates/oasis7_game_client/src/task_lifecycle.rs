//! Task lifecycle orchestration: lock-free goal snapshot reads, OS-file-locked
//! single-unsettled-slot reconciliation & bounded `RetireExpired` retirement, and
//! late write-context acquisition with observation-baseline drift detection.

use crate::device_client::{
    Client, ContextTermination, OperationDisposition, OperationObservation, OriginalKind,
};
use crate::operation_store::ClientStateKind;
use crate::{AuthorizedFeedbackRecord, WorldServiceClientError};
use oasis7_agent_api::game::{
    DecimalU64, GameTaskFenceV1, GameTaskStatusV1, TaskContextAuthorityModeV1,
};
use oasis7_client_api::world_service::task_context::{
    CapturedTaskContextV1, GoalExecutionSnapshotV1, TASK_SNAPSHOT_PATH, TaskGoalSnapshotRequestV1,
};
use oasis7_client_api::world_service::{
    CommitRef, IntentOutcome, IntentResponse, WorldServiceErrorKind,
};
use oasis7_client_api::world_service_wire::{SchedulerOperationV1, WorldServicePayloadV1};
use oasis7_client_storage::task_slot_index::{TaskSlotGuard, TaskSlotRecord, TaskSlotScope};
use serde::{Deserialize, Serialize};
use serde_json::Value;

fn error_tag(error: &WorldServiceClientError) -> String {
    match error {
        WorldServiceClientError::Configuration(_) => "configuration rejected".into(),
        WorldServiceClientError::Transport(_) => "transport unavailable".into(),
        WorldServiceClientError::Assurance(_) => "response not verified".into(),
        WorldServiceClientError::Rejected { status, .. } => format!("rejected HTTP {status}"),
        WorldServiceClientError::Cooldown { status, .. } => format!("cooldown HTTP {status}"),
    }
}

/// Verified read-only observation baseline captured before multi-step reasoning.
/// Used for late write-context acquisition drift detection (`ReplanRequired`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationBaseline {
    pub read_commit: CommitRef,
    pub goal_revision: DecimalU64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_authorization_root: Option<String>,
    pub fence: GameTaskFenceV1,
}

impl ObservationBaseline {
    pub fn from_snapshot(snapshot: &GoalExecutionSnapshotV1) -> Self {
        Self {
            read_commit: snapshot.read_commit.clone(),
            goal_revision: snapshot.control.active_goal_revision,
            native_authorization_root: snapshot
                .native_authority
                .as_ref()
                .map(|authority| authority.native_authorization_root.clone()),
            fence: GameTaskFenceV1::from_control(&snapshot.control),
        }
    }
}

/// Verified lock-free goal snapshot plus its extracted observation baseline.
/// Reading this never submits `TaskProviderPrefix` or opens a 16-tick write turn.
#[derive(Clone, Serialize)]
pub struct LockFreeGoalObservation {
    pub snapshot: GoalExecutionSnapshotV1,
    pub baseline: ObservationBaseline,
}

/// Read the verified active goal and actor observation without opening a 16-tick
/// write context or mutating local slot state.
pub fn read_lock_free_goal_snapshot(client: &Client) -> Result<LockFreeGoalObservation, String> {
    let fence = client.task_fence()?;
    let request = TaskGoalSnapshotRequestV1 {
        authority_mode: client.authority_mode,
        schema_revision: TaskContextAuthorityModeV1::schema_revision(client.authority_mode),
        fence,
    };
    let signed = client.sign(TASK_SNAPSHOT_PATH, request)?;
    let snapshot = client
        .remote
        .read_task_goal_snapshot(&signed)
        .map_err(|error| {
            format!(
                "lock-free goal snapshot unavailable ({})",
                error_tag(&error)
            )
        })?;
    let baseline = ObservationBaseline::from_snapshot(&snapshot);
    Ok(LockFreeGoalObservation { snapshot, baseline })
}

/// Reason an indexed slot was verified as turn-releasing terminal and cleared
/// without emitting `RetireExpired`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalClearReason {
    ActionCommitted,
    ContextTerminated,
    StaleBaseRejected,
    FenceSuperseded,
    LeaseExpired,
}

/// Result of reconciling the single active slot for a `(world, agent)` scope.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SlotReconciliation {
    /// No active unsettled slot exists in the local index.
    Vacant,
    /// Active slot reached a verified turn-releasing terminal state and was cleared
    /// from the index without emitting `RetireExpired`.
    ClearedTerminal {
        slot: Box<TaskSlotRecord>,
        reason: TerminalClearReason,
        observation: Box<OperationObservation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stale_rejection_feedback: Option<Box<AuthorizedFeedbackRecord>>,
    },
    /// Empty expired `ContextReady` slot was retired via `ContextTermination::RetireExpired`
    /// and cleared from the index after `ContextTerminated` was confirmed.
    RetiredExpired {
        slot: Box<TaskSlotRecord>,
        observation: Box<OperationObservation>,
    },
    /// Active slot is an unexpired `ContextReady` under the current active fence.
    ActiveContextReady {
        slot: Box<TaskSlotRecord>,
        observation: Box<OperationObservation>,
    },
    /// Active slot is unsettled or cannot be safely cleared; index is preserved fail-closed.
    RecoveryRequired {
        slot: Box<TaskSlotRecord>,
        observation: Box<OperationObservation>,
        reason: String,
    },
}

/// Returns true only when `current` is a verified active fence for the same task
/// that has monotonically moved past `old`.
fn fence_has_moved_past(old: &GameTaskFenceV1, current: &GameTaskFenceV1) -> bool {
    if current.task_status != GameTaskStatusV1::Active
        || current == old
        || current.world_id != old.world_id
        || current.genesis_digest != old.genesis_digest
        || current.agent_id != old.agent_id
        || current.task_id != old.task_id
    {
        return false;
    }
    let non_decreasing = current.owner_generation.0 >= old.owner_generation.0
        && current.task_revision.0 >= old.task_revision.0
        && current.executor_epoch.0 >= old.executor_epoch.0
        && current.active_goal_revision.0 >= old.active_goal_revision.0
        && current.reorg_epoch.0 >= old.reorg_epoch.0;
    let strictly_advanced = current.owner_generation.0 > old.owner_generation.0
        || current.task_revision.0 > old.task_revision.0
        || current.executor_epoch.0 > old.executor_epoch.0
        || current.active_goal_revision.0 > old.active_goal_revision.0
        || current.reorg_epoch.0 > old.reorg_epoch.0;
    non_decreasing && strictly_advanced
}

fn prefix_context(
    prefix: &oasis7_client_api::world_service::SubmitIntentRequest<WorldServicePayloadV1>,
) -> Result<&oasis7_agent_api::game::TaskContextIdentityV1, String> {
    let WorldServicePayloadV1::Scheduler(signed) = &prefix.signed_payload else {
        return Err("invalid original context prefix".into());
    };
    let SchedulerOperationV1::TaskProviderPrefix { context } = &signed.request.operation else {
        return Err("invalid original context prefix".into());
    };
    Ok(context)
}

/// Reconcile the single active slot under an already-held `(world, agent)` OS file lock.
///
/// Invariants:
/// - Unsettled states (`unknown`, `pending`, `received`, `history_unavailable`, or
///   non-turn-releasing rejection) fail closed and NEVER clear or overwrite the index.
/// - Verified turn-releasing terminal states (`ActionCommitted`, `ContextTerminated`,
///   verified `stale_base` `Rejected`, or verified active fence moved past the old context)
///   surface the terminal receipt and clear the index WITHOUT emitting `RetireExpired`.
/// - Only an empty-expired `ContextReady` (committed `prefix`, verified zero local+remote
///   `action` original, same active fence, verified `logical_tick > valid_until_tick`)
///   or a canonically `Rejected` action whose active lease has strictly expired
///   calls `terminate_context(..., ContextTermination::RetireExpired)` and clears the index
///   only after `ContextTerminated` is confirmed.
pub fn reconcile_active_slot(
    client: &Client,
    guard: &mut TaskSlotGuard<'_>,
) -> Result<SlotReconciliation, String> {
    let expected_scope = TaskSlotScope::new(
        &client.world.world_id,
        &client.world.genesis_digest,
        &client.agent,
    )?;
    if guard.scope() != &expected_scope {
        return Err("task slot guard scope differs from client".into());
    }
    let Some(slot) = guard.active().cloned() else {
        return Ok(SlotReconciliation::Vacant);
    };
    let obs = client.recover_operation(&slot.operation_id)?;
    match &obs.disposition {
        OperationDisposition::ActionCommitted => {
            guard.clear_verified_terminal(&slot.operation_id)?;
            Ok(SlotReconciliation::ClearedTerminal {
                slot: Box::new(slot),
                reason: TerminalClearReason::ActionCommitted,
                observation: Box::new(obs),
                stale_rejection_feedback: None,
            })
        }
        OperationDisposition::ContextTerminated { .. } => {
            guard.clear_verified_terminal(&slot.operation_id)?;
            Ok(SlotReconciliation::ClearedTerminal {
                slot: Box::new(slot),
                reason: TerminalClearReason::ContextTerminated,
                observation: Box::new(obs),
                stale_rejection_feedback: None,
            })
        }
        OperationDisposition::Rejected { .. } => {
            let has_action = obs.originals.iter().any(|o| o.kind == OriginalKind::Action);
            let has_outcome = obs
                .originals
                .iter()
                .any(|o| o.kind == OriginalKind::Outcome);
            if has_action
                && let Ok(Some(feedback)) = client.known_stale_rejection(&slot.operation_id)
            {
                guard.clear_verified_terminal(&slot.operation_id)?;
                return Ok(SlotReconciliation::ClearedTerminal {
                    slot: Box::new(slot),
                    reason: TerminalClearReason::StaleBaseRejected,
                    observation: Box::new(obs),
                    stale_rejection_feedback: Some(Box::new(feedback)),
                });
            }
            if let Some(prefix) =
                client.cached_intent(ClientStateKind::Prefix, &slot.operation_id)?
            {
                let context = prefix_context(&prefix)?;
                if let Ok(view) = client.public_view() {
                    let no_unsettled_or_committed_action = !has_outcome
                        || client
                            .ensure_no_unsettled_or_committed_action(&slot.operation_id)
                            .is_ok();
                    if no_unsettled_or_committed_action
                        && view
                            .task_fence()
                            .is_some_and(|current| fence_has_moved_past(&context.fence, current))
                    {
                        guard.clear_verified_terminal(&slot.operation_id)?;
                        return Ok(SlotReconciliation::ClearedTerminal {
                            slot: Box::new(slot),
                            reason: TerminalClearReason::FenceSuperseded,
                            observation: Box::new(obs),
                            stale_rejection_feedback: None,
                        });
                    }
                    let lease_strictly_expired = view.task_fence() == Some(&context.fence)
                        && context.fence.task_status == GameTaskStatusV1::Active
                        && view.logical_tick() > context.valid_until_tick.0;
                    if !has_outcome && has_action && lease_strictly_expired {
                        match client.terminate_context(
                            &slot.operation_id,
                            &context.fence,
                            ContextTermination::RetireExpired,
                        )? {
                            Some(term_obs)
                                if matches!(
                                    term_obs.disposition,
                                    OperationDisposition::ContextTerminated { .. }
                                ) =>
                            {
                                guard.clear_verified_terminal(&slot.operation_id)?;
                                return Ok(SlotReconciliation::RetiredExpired {
                                    slot: Box::new(slot),
                                    observation: Box::new(term_obs),
                                });
                            }
                            Some(term_obs) => {
                                return Ok(SlotReconciliation::RecoveryRequired {
                                    slot: Box::new(slot),
                                    observation: Box::new(term_obs),
                                    reason:
                                        "expired context retirement did not confirm ContextTerminated"
                                            .into(),
                                });
                            }
                            None => {}
                        }
                    } else if has_outcome
                        && no_unsettled_or_committed_action
                        && lease_strictly_expired
                    {
                        // `:outcome` is already occupied by a canonical rejection and zero
                        // unsettled/committed `:action` exists; once `logical_tick > valid_until_tick`,
                        // server `prepare_task_prefix` auto-closes the expired turn on the next prefix.
                        guard.clear_verified_terminal(&slot.operation_id)?;
                        return Ok(SlotReconciliation::ClearedTerminal {
                            slot: Box::new(slot),
                            reason: TerminalClearReason::LeaseExpired,
                            observation: Box::new(obs),
                            stale_rejection_feedback: None,
                        });
                    }
                }
            }
            let reason = if has_action && !has_outcome {
                "rejected action did not release active turn; close with outcome --reason executor_aborted or wait for lease expiry"
            } else if has_outcome {
                "rejected outcome did not release active turn; wait for lease expiry before opening a new context"
            } else {
                "rejected operation did not release active turn; recover original"
            };
            Ok(SlotReconciliation::RecoveryRequired {
                slot: Box::new(slot),
                observation: Box::new(obs),
                reason: reason.into(),
            })
        }
        OperationDisposition::ContextReady => {
            if obs.originals.iter().any(|o| o.kind != OriginalKind::Prefix)
                || client
                    .cached_intent(ClientStateKind::Action, &slot.operation_id)?
                    .is_some()
                || client
                    .cached_intent(ClientStateKind::Outcome, &slot.operation_id)?
                    .is_some()
            {
                return Ok(SlotReconciliation::RecoveryRequired {
                    slot: Box::new(slot),
                    observation: Box::new(obs),
                    reason: "context has competing local action or outcome; recover original"
                        .into(),
                });
            }
            let Some(prefix) = client.cached_intent(ClientStateKind::Prefix, &slot.operation_id)?
            else {
                return Ok(SlotReconciliation::RecoveryRequired {
                    slot: Box::new(slot),
                    observation: Box::new(obs),
                    reason: "cached prefix missing for active slot; recover original".into(),
                });
            };
            let context = prefix_context(&prefix)?;
            let view = client.public_view()?;
            if let Some(current) = view.task_fence()
                && fence_has_moved_past(&context.fence, current)
            {
                guard.clear_verified_terminal(&slot.operation_id)?;
                return Ok(SlotReconciliation::ClearedTerminal {
                    slot: Box::new(slot),
                    reason: TerminalClearReason::FenceSuperseded,
                    observation: Box::new(obs),
                    stale_rejection_feedback: None,
                });
            }
            if view.task_fence() != Some(&context.fence)
                || context.fence.task_status != GameTaskStatusV1::Active
            {
                return Ok(SlotReconciliation::RecoveryRequired {
                    slot: Box::new(slot),
                    observation: Box::new(obs),
                    reason: "task control changed or suspended before retirement; recover original"
                        .into(),
                });
            }
            if view.logical_tick() <= context.valid_until_tick.0 {
                return Ok(SlotReconciliation::ActiveContextReady {
                    slot: Box::new(slot),
                    observation: Box::new(obs),
                });
            }
            match client.terminate_context(
                &slot.operation_id,
                &context.fence,
                ContextTermination::RetireExpired,
            )? {
                Some(term_obs)
                    if matches!(
                        term_obs.disposition,
                        OperationDisposition::ContextTerminated { .. }
                    ) =>
                {
                    guard.clear_verified_terminal(&slot.operation_id)?;
                    Ok(SlotReconciliation::RetiredExpired {
                        slot: Box::new(slot),
                        observation: Box::new(term_obs),
                    })
                }
                Some(term_obs) => Ok(SlotReconciliation::RecoveryRequired {
                    slot: Box::new(slot),
                    observation: Box::new(term_obs),
                    reason: "expired context retirement did not confirm ContextTerminated".into(),
                }),
                None => Ok(SlotReconciliation::ActiveContextReady {
                    slot: Box::new(slot),
                    observation: Box::new(obs),
                }),
            }
        }
        OperationDisposition::HistoryUnavailable => {
            // Never auto-clear if any Action original exists: a compacted business
            // action must remain fail-closed so the caller never duplicates effects.
            let actionless = !obs.originals.iter().any(|o| o.kind == OriginalKind::Action)
                && client
                    .cached_intent(ClientStateKind::Action, &slot.operation_id)?
                    .is_none();
            if actionless
                && let Some(prefix) =
                    client.cached_intent(ClientStateKind::Prefix, &slot.operation_id)?
            {
                let context = prefix_context(&prefix)?;
                if let Ok(view) = client.public_view() {
                    if view
                        .task_fence()
                        .is_some_and(|current| fence_has_moved_past(&context.fence, current))
                    {
                        guard.clear_verified_terminal(&slot.operation_id)?;
                        return Ok(SlotReconciliation::ClearedTerminal {
                            slot: Box::new(slot),
                            reason: TerminalClearReason::FenceSuperseded,
                            observation: Box::new(obs),
                            stale_rejection_feedback: None,
                        });
                    }
                    if view.task_fence() == Some(&context.fence)
                        && context.fence.task_status == GameTaskStatusV1::Active
                        && view.logical_tick() > context.valid_until_tick.0
                    {
                        guard.clear_verified_terminal(&slot.operation_id)?;
                        return Ok(SlotReconciliation::ClearedTerminal {
                            slot: Box::new(slot),
                            reason: TerminalClearReason::LeaseExpired,
                            observation: Box::new(obs),
                            stale_rejection_feedback: None,
                        });
                    }
                }
            }
            Ok(SlotReconciliation::RecoveryRequired {
                slot: Box::new(slot),
                observation: Box::new(obs),
                reason: "active task slot is unsettled; recover original before opening a new slot"
                    .into(),
            })
        }
        OperationDisposition::Unknown
        | OperationDisposition::Pending
        | OperationDisposition::Received
        | OperationDisposition::Expired
        | OperationDisposition::Vacant => Ok(SlotReconciliation::RecoveryRequired {
            slot: Box::new(slot),
            observation: Box::new(obs),
            reason: "active task slot is unsettled; recover original before opening a new slot"
                .into(),
        }),
    }
}

/// Convenience wrapper acquiring the `(world_id, genesis_digest, agent_id)` OS file lock
/// and reconciling the active slot.
pub fn reconcile_agent_slot(client: &Client) -> Result<SlotReconciliation, String> {
    let scope = TaskSlotScope::new(
        &client.world.world_id,
        &client.world.genesis_digest,
        &client.agent,
    )?;
    let mut guard = client.state.lock_task_slot(scope)?;
    reconcile_active_slot(client, &mut guard)
}

/// Specific reason an observation baseline drifted before write-context acquisition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaselineDriftReason {
    GoalRevisionChanged,
    FenceChanged,
    AuthorizationRootChanged,
    TaskNotActive,
}

/// Compare a previously captured observation baseline against a fresh verified baseline.
pub fn compare_observation_baseline(
    expected: &ObservationBaseline,
    current: &ObservationBaseline,
) -> Vec<BaselineDriftReason> {
    let mut reasons = Vec::new();
    if current.fence.task_status != GameTaskStatusV1::Active {
        reasons.push(BaselineDriftReason::TaskNotActive);
    }
    if current.goal_revision != expected.goal_revision {
        reasons.push(BaselineDriftReason::GoalRevisionChanged);
    }
    if current.fence != expected.fence {
        reasons.push(BaselineDriftReason::FenceChanged);
    }
    if current.native_authorization_root != expected.native_authorization_root {
        reasons.push(BaselineDriftReason::AuthorizationRootChanged);
    }
    reasons
}

/// Distinct outcome categories for late write-context acquisition:
/// - `Acquired`: 16-tick write context captured and registered in the slot index.
/// - `ReplanRequired`: observation baseline drifted before any write was submitted.
/// - `RecoveryRequired`: existing slot or newly submitted prefix is unsettled (fail-closed).
/// - `Rejected`: authoritative service rejection of the new write-context prefix.
#[derive(Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WriteContextAcquisition {
    Acquired {
        slot: Box<TaskSlotRecord>,
        captured: Box<CapturedTaskContextV1>,
        baseline: Box<ObservationBaseline>,
        prior_reconciliation: Box<SlotReconciliation>,
    },
    ReplanRequired {
        reasons: Vec<BaselineDriftReason>,
        expected: Box<ObservationBaseline>,
        current: Box<ObservationBaseline>,
        prior_reconciliation: Box<SlotReconciliation>,
    },
    RecoveryRequired {
        operation_id: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reconciliation: Option<Box<SlotReconciliation>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response: Option<Box<IntentResponse<Value>>>,
    },
    Rejected {
        operation_id: String,
        reason: WorldServiceErrorKind,
        response: Box<IntentResponse<Value>>,
    },
}

/// Late write-context acquisition under the `(world, agent)` OS file lock:
/// 1. Reconciles any existing active slot (clearing verified terminal slots or retiring
///    empty-expired contexts; failing closed on any unsettled state).
/// 2. Reads a fresh verified goal snapshot and compares it against `expected_baseline`.
///    If `goal_revision`, `fence`, or `native_authorization_root` drifted, returns
///    `WriteContextAcquisition::ReplanRequired` without registering a slot or opening a turn.
/// 3. Registers the new slot in the locked index BEFORE network write submission.
/// 4. Prepares, submits, and captures the 16-tick write context.
pub fn acquire_write_context_checked(
    client: &Client,
    operation_id: &str,
    expected_baseline: Option<&ObservationBaseline>,
    registered_at_unix_ms: u64,
) -> Result<WriteContextAcquisition, String> {
    if operation_id.trim().is_empty()
        || operation_id.len() > 256
        || operation_id.chars().any(char::is_control)
    {
        return Err("invalid write context operation id".into());
    }
    let scope = TaskSlotScope::new(
        &client.world.world_id,
        &client.world.genesis_digest,
        &client.agent,
    )?;
    let mut guard = client.state.lock_task_slot(scope.clone())?;
    let prior = reconcile_active_slot(client, &mut guard)?;
    match &prior {
        SlotReconciliation::RecoveryRequired { slot, reason, .. } => {
            return Ok(WriteContextAcquisition::RecoveryRequired {
                operation_id: slot.operation_id.clone(),
                reason: reason.clone(),
                reconciliation: Some(Box::new(prior)),
                response: None,
            });
        }
        SlotReconciliation::ActiveContextReady { slot, .. } => {
            if slot.operation_id == operation_id {
                let captured = client.captured(operation_id)?;
                let baseline = ObservationBaseline::from_snapshot(&captured.prepared.snapshot);
                return Ok(WriteContextAcquisition::Acquired {
                    slot: slot.clone(),
                    captured: Box::new(captured),
                    baseline: Box::new(baseline),
                    prior_reconciliation: Box::new(prior),
                });
            }
            return Ok(WriteContextAcquisition::RecoveryRequired {
                operation_id: slot.operation_id.clone(),
                reason: "an unexpired write context is already active for this agent".into(),
                reconciliation: Some(Box::new(prior)),
                response: None,
            });
        }
        SlotReconciliation::Vacant
        | SlotReconciliation::ClearedTerminal { .. }
        | SlotReconciliation::RetiredExpired { .. } => {}
    }

    let fresh = read_lock_free_goal_snapshot(client)?;
    if let Some(expected) = expected_baseline {
        let reasons = compare_observation_baseline(expected, &fresh.baseline);
        if !reasons.is_empty() {
            return Ok(WriteContextAcquisition::ReplanRequired {
                reasons,
                expected: Box::new(expected.clone()),
                current: Box::new(fresh.baseline),
                prior_reconciliation: Box::new(prior),
            });
        }
    } else if fresh.baseline.fence.task_status != GameTaskStatusV1::Active {
        return Err("task is not active; cannot acquire write context".into());
    }

    let prefix = client.prefix(operation_id)?;
    let context = prefix_context(&prefix)?;
    let mut prepared_baseline = fresh.baseline.clone();
    prepared_baseline.fence = context.fence.clone();
    prepared_baseline.goal_revision = context.fence.active_goal_revision;
    prepared_baseline.native_authorization_root = context.native_authorization_root.clone();

    let mut drift = compare_observation_baseline(&fresh.baseline, &prepared_baseline);
    if let Some(expected) = expected_baseline {
        for reason in compare_observation_baseline(expected, &prepared_baseline) {
            if !drift.contains(&reason) {
                drift.push(reason);
            }
        }
    }
    if !drift.is_empty() {
        return Ok(WriteContextAcquisition::ReplanRequired {
            reasons: drift,
            expected: Box::new(expected_baseline.cloned().unwrap_or(fresh.baseline)),
            current: Box::new(prepared_baseline),
            prior_reconciliation: Box::new(prior),
        });
    }

    let slot = TaskSlotRecord::new(
        scope,
        operation_id.to_owned(),
        context.fence.clone(),
        registered_at_unix_ms,
    )?;
    guard.register_active(slot.clone())?;

    let response = client.submit_and_poll(&prefix)?;
    match &response.outcome {
        IntentOutcome::Committed { .. } => {
            let captured = client.captured(operation_id)?;
            Ok(WriteContextAcquisition::Acquired {
                slot: Box::new(slot),
                captured: Box::new(captured),
                baseline: Box::new(fresh.baseline),
                prior_reconciliation: Box::new(prior),
            })
        }
        IntentOutcome::Rejected { reason, .. } => Ok(WriteContextAcquisition::Rejected {
            operation_id: operation_id.to_owned(),
            reason: reason.clone(),
            response: Box::new(response),
        }),
        IntentOutcome::Unknown
        | IntentOutcome::Pending
        | IntentOutcome::Received { .. }
        | IntentOutcome::HistoryUnavailable
        | IntentOutcome::Expired => Ok(WriteContextAcquisition::RecoveryRequired {
            operation_id: operation_id.to_owned(),
            reason: "write context prefix outcome is unsettled; recover original".into(),
            reconciliation: Some(Box::new(prior)),
            response: Some(Box::new(response)),
        }),
    }
}

#[cfg(all(test, any(unix, windows)))]
#[path = "task_lifecycle_tests.rs"]
mod tests;

//! Dark task lifecycle orchestration: lock-free goal snapshot reads, OS-file-locked
//! single-unsettled-slot reconciliation & bounded `RetireExpired` retirement, and
//! late write-context acquisition with observation-baseline drift detection.
//! Unwired additive slice (#9423); does not alter existing CLI, Broker, or Harness paths.
// dark: #9423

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
// dark: #9423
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
// dark: #9423
#[derive(Clone, Serialize)]
pub struct LockFreeGoalObservation {
    pub snapshot: GoalExecutionSnapshotV1,
    pub baseline: ObservationBaseline,
}

/// Read the verified active goal and actor observation without opening a 16-tick
/// write context or mutating local slot state.
// dark: #9423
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
// dark: #9423
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalClearReason {
    ActionCommitted,
    ContextTerminated,
    StaleBaseRejected,
    FenceSuperseded,
}

/// Result of reconciling the single active slot for a `(world, agent)` scope.
// dark: #9423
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
///   calls `terminate_context(..., ContextTermination::RetireExpired)` and clears the index
///   only after `ContextTerminated` is confirmed.
// dark: #9423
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
            if !has_action
                && !has_outcome
                && let Ok(view) = client.public_view()
                && view
                    .task_fence()
                    .is_some_and(|current| fence_has_moved_past(&slot.fence, current))
            {
                guard.clear_verified_terminal(&slot.operation_id)?;
                return Ok(SlotReconciliation::ClearedTerminal {
                    slot: Box::new(slot),
                    reason: TerminalClearReason::FenceSuperseded,
                    observation: Box::new(obs),
                    stale_rejection_feedback: None,
                });
            }
            Ok(SlotReconciliation::RecoveryRequired {
                slot: Box::new(slot),
                observation: Box::new(obs),
                reason: "rejected operation did not release active turn; recover original".into(),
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
            let WorldServicePayloadV1::Scheduler(signed) = &prefix.signed_payload else {
                return Err("invalid original context prefix".into());
            };
            let SchedulerOperationV1::TaskProviderPrefix { context } = &signed.request.operation
            else {
                return Err("invalid original context prefix".into());
            };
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
        OperationDisposition::Unknown
        | OperationDisposition::Pending
        | OperationDisposition::Received
        | OperationDisposition::HistoryUnavailable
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
// dark: #9423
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
// dark: #9423
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaselineDriftReason {
    GoalRevisionChanged,
    FenceChanged,
    AuthorizationRootChanged,
    TaskNotActive,
}

/// Compare a previously captured observation baseline against a fresh verified baseline.
// dark: #9423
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
// dark: #9423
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
// dark: #9423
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

    let slot = TaskSlotRecord::new(
        scope,
        operation_id.to_owned(),
        fresh.baseline.fence.clone(),
        registered_at_unix_ms,
    )?;
    guard.register_active(slot.clone())?;

    let prefix = client.prefix(operation_id)?;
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
        IntentOutcome::Rejected { reason } => Ok(WriteContextAcquisition::Rejected {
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
mod tests {
    use super::*;
    use oasis7_agent_api::game::{GameTaskControlV1, TaskContextIdentityV1};
    use oasis7_agent_api::world_action::{Action, GeoPos};
    use oasis7_agent_api::world_cognition::{
        RuntimeCognitionCommitRequestV1, RuntimeCognitionResponseArtifactV1,
    };
    use oasis7_client_api::world_service as authority;
    use oasis7_client_api::world_service::{
        LOOKUP_PATH, SUBMIT_PATH, VIEW_JSON_PATH, WorldIdentity, request_digest,
        sign_service_response,
    };
    use oasis7_client_api::world_service_wire::{
        AuthenticatedLookup, CognitionIntentV1, SchedulerIntentV1,
    };
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    fn digest(ch: char) -> String {
        format!("blake3:{}", ch.to_string().repeat(64))
    }

    fn test_client(
        endpoint: String,
        signer_seed: [u8; 32],
        world: WorldIdentity,
        agent: &str,
        authority_mode: Option<TaskContextAuthorityModeV1>,
    ) -> (Client, crate::test_directory::DirectoryCleanup) {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        let root: PathBuf = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("oasis7-task-lifecycle-{}", hex::encode(nonce)));
        let cleanup = crate::test_directory::DirectoryCleanup(root.clone());
        let key_hex = hex::encode(signer_seed);
        let public_key = authority::sign_read_request("key", (), &key_hex)
            .unwrap()
            .subject_public_key;
        let mut config = crate::tests::config(endpoint);
        config.expected_world = world.clone();
        config.scope_id = format!("agent:{agent}");
        config.read_private_key_hex = key_hex.clone();
        config.max_response_bytes =
            oasis7_client_api::world_service::task_context::MAX_PRIVATE_CONTEXT_BYTES;
        config.timeout = Duration::from_secs(3);
        let client = Client {
            authority_mode,
            remote: crate::WorldServiceTaskClient::new(config).unwrap(),
            world,
            agent: agent.to_owned(),
            public_key,
            key_hex: key_hex.into(),
            state: crate::operation_store::OperationStore::open(&root, [29; 32]).unwrap(),
            #[cfg(unix)]
            gateway: None,
        };
        (client, cleanup)
    }

    fn sample_control(signer_seed: [u8; 32], task_revision: &str) -> GameTaskControlV1 {
        let public = authority::sign_read_request("key", (), &hex::encode(signer_seed))
            .unwrap()
            .subject_public_key;
        serde_json::from_value(json!({
            "schema_revision": 1,
            "task_id": "task",
            "world_id": "world",
            "genesis_digest": "genesis",
            "branch_id": "main",
            "reorg_epoch": "0",
            "agent_id": "a",
            "owner_binding": "owner",
            "owner_generation": "1",
            "owner_public_key": public,
            "task_revision": task_revision,
            "task_status": "active",
            "latest_goal_revision": "1",
            "active_goal_revision": "1",
            "active_goal_reference": {
                "goal_revision": "1",
                "goal_ref": "cd".repeat(32),
                "prepare_operation_id": "goal",
                "publish_operation_id": "publish",
                "activation_committed_height": "2"
            },
            "executor_epoch": "1",
            "executor_id": "executor",
            "executor_binding": {
                "executor_id": "executor",
                "executor_public_key": public,
                "delegation_generation": "1",
                "executor_epoch": "1"
            },
            "created_operation_id": "create"
        }))
        .unwrap()
    }

    fn sample_prefix_payload(
        control: &GameTaskControlV1,
        valid_until_tick: &str,
        key_hex: &str,
    ) -> WorldServicePayloadV1 {
        let context: TaskContextIdentityV1 = serde_json::from_value(json!({
            "schema_revision": 1,
            "fence": GameTaskFenceV1::from_control(control),
            "agent_session_id": "session",
            "agent_turn_id": "turn",
            "decision_request_id": "request",
            "retry_seq": 1,
            "transport_attempt": 1,
            "request_commitment": digest('1'),
            "context_commitment": digest('2'),
            "provider_invocation_commitment": digest('3'),
            "valid_until_tick": valid_until_tick
        }))
        .unwrap();
        let base = serde_json::from_value(json!({
            "world_id": "world",
            "branch_id": "main",
            "finality_epoch": 0,
            "finality_block_hash": null,
            "finality_status": "pending",
            "base_tick": 0,
            "base_world_hash": digest('6'),
            "reorg_epoch": 0,
            "runtime_manifest_hash": digest('7')
        }))
        .unwrap();
        WorldServicePayloadV1::Scheduler(
            authority::sign_read_request(
                "scheduler",
                SchedulerIntentV1 {
                    task_prefix_binding_revision: 0,
                    agent_id: "a".into(),
                    request_id: "request".into(),
                    delegation_generation: 1,
                    captured_base_binding: base,
                    operation: SchedulerOperationV1::TaskProviderPrefix { context },
                },
                key_hex,
            )
            .unwrap(),
        )
    }

    fn sample_action_payload(control: &GameTaskControlV1, key_hex: &str) -> WorldServicePayloadV1 {
        let request = RuntimeCognitionCommitRequestV1 {
            agent_id: "a".into(),
            agent_session_id: "session".into(),
            agent_turn_id: "turn".into(),
            decision_request_id: "request".into(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: digest('1'),
            observation_digest: digest('2'),
            context_digest: digest('3'),
            capability_snapshot_hash: digest('4'),
            authority_context_hash: digest('5'),
            captured_base_binding: serde_json::from_value(json!({
                "world_id": "world",
                "branch_id": "main",
                "finality_epoch": 0,
                "finality_block_hash": null,
                "finality_status": "pending",
                "base_tick": 0,
                "base_world_hash": digest('6'),
                "reorg_epoch": 0,
                "runtime_manifest_hash": digest('7')
            }))
            .unwrap(),
        };
        let mut response_artifact = RuntimeCognitionResponseArtifactV1 {
            schema_version: 1,
            context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
            context_version: 1,
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: request.request_digest.clone(),
            response_digest: digest('8'),
            artifact_digest: String::new(),
        };
        response_artifact.refresh_artifact_digest();
        WorldServicePayloadV1::Cognition(
            authority::sign_read_request(
                "cognition",
                CognitionIntentV1 {
                    request,
                    action: Action::MoveAgent {
                        agent_id: "a".into(),
                        to: GeoPos::new(1, 2, 3),
                    },
                    response_artifact,
                    delegation_generation: 1,
                    causal_proposal: None,
                    task_fence: Some(GameTaskFenceV1::from_control(control)),
                },
                key_hex,
            )
            .unwrap(),
        )
    }

    fn read_http(stream: &mut TcpStream) -> (String, Vec<u8>) {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut b = [0u8; 1];
            stream.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        let head_str = String::from_utf8(head).unwrap();
        let path = head_str.split_whitespace().nth(1).unwrap().to_owned();
        let len: usize = head_str
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().unwrap())
            })
            .unwrap();
        let mut body = vec![0u8; len];
        stream.read_exact(&mut body).unwrap();
        (path, body)
    }

    fn write_signed_json<T: Serialize>(
        stream: &mut TcpStream,
        path: &str,
        req: &impl Serialize,
        payload: T,
    ) {
        let digest = request_digest(path, req).unwrap();
        let signed = sign_service_response(path, digest, payload, &hex::encode([9; 32])).unwrap();
        let bytes = serde_json::to_vec(&signed).unwrap();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        )
        .unwrap();
        stream.write_all(&bytes).unwrap();
    }

    fn spawn_scripted_server(
        expected_requests: usize,
        handler: impl Fn(usize, &str, &[u8], &mut TcpStream) + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let seen_paths = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = seen_paths.clone();
        let handle = thread::spawn(move || {
            for index in 0..expected_requests {
                let (mut stream, _) = listener.accept().unwrap();
                let (path, body) = read_http(&mut stream);
                seen_clone.lock().unwrap().push(path.clone());
                handler(index, &path, &body, &mut stream);
            }
        });
        (endpoint, seen_paths, handle)
    }

    #[test]
    fn crash_after_action_committed_clears_index_without_retire_expired() {
        let control = sample_control([7; 32], "3");
        let fence = GameTaskFenceV1::from_control(&control);
        let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();

        let (endpoint, seen_paths, server) =
            spawn_scripted_server(1, move |_, path, body, stream| {
                assert_eq!(path, LOOKUP_PATH);
                let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "genesis".into(),
                    },
                    &lookup.original,
                )
                .unwrap();
                let reply = IntentResponse::<Value> {
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation,
                    outcome: IntentOutcome::Committed {
                        commit: crate::verified_task_view::tests::fixture("agent:a")
                            .1
                            .version
                            .commit,
                        result: json!({"ok": true}),
                    },
                };
                write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
            });

        let (client, _cleanup) = test_client(
            endpoint,
            [7; 32],
            WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            "a",
            None,
        );
        client
            .cache_intent(
                ClientStateKind::Prefix,
                "op-committed",
                sample_prefix_payload(&control, "16", &client.key_hex),
            )
            .unwrap();
        client
            .cache_intent(
                ClientStateKind::Action,
                "op-committed",
                sample_action_payload(&control, &client.key_hex),
            )
            .unwrap();
        {
            let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(
                    TaskSlotRecord::new(scope.clone(), "op-committed", fence, 100).unwrap(),
                )
                .unwrap();
        }

        let result = reconcile_agent_slot(&client).unwrap();
        server.join().unwrap();

        assert!(matches!(
            result,
            SlotReconciliation::ClearedTerminal {
                reason: TerminalClearReason::ActionCommitted,
                ..
            }
        ));
        assert_eq!(*seen_paths.lock().unwrap(), vec![LOOKUP_PATH.to_owned()]);
        assert!(
            client
                .cached_intent(ClientStateKind::Outcome, "op-committed")
                .unwrap()
                .is_none()
        );
        let guard = client.state.lock_task_slot(scope).unwrap();
        assert!(guard.active().is_none());
    }

    #[test]
    fn unsettled_action_fails_closed_and_preserves_index() {
        for outcome in [
            IntentOutcome::Pending,
            IntentOutcome::Unknown,
            IntentOutcome::HistoryUnavailable,
            IntentOutcome::Received {
                durability: oasis7_client_api::world_service::AdmissionDurability::Durable,
            },
        ] {
            let control = sample_control([7; 32], "3");
            let fence = GameTaskFenceV1::from_control(&control);
            let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();
            let outcome_clone = outcome.clone();

            let (endpoint, _, server) = spawn_scripted_server(1, move |_, path, body, stream| {
                assert_eq!(path, LOOKUP_PATH);
                let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "genesis".into(),
                    },
                    &lookup.original,
                )
                .unwrap();
                let reply = IntentResponse::<Value> {
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation,
                    outcome: outcome_clone.clone(),
                };
                write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
            });

            let (client, _cleanup) = test_client(
                endpoint,
                [7; 32],
                WorldIdentity {
                    world_id: "world".into(),
                    genesis_digest: "genesis".into(),
                },
                "a",
                None,
            );
            client
                .cache_intent(
                    ClientStateKind::Action,
                    "op-unsettled",
                    sample_action_payload(&control, &client.key_hex),
                )
                .unwrap();
            {
                let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
                guard
                    .register_active(
                        TaskSlotRecord::new(scope.clone(), "op-unsettled", fence, 100).unwrap(),
                    )
                    .unwrap();
            }

            let result = reconcile_agent_slot(&client).unwrap();
            server.join().unwrap();

            assert!(matches!(
                result,
                SlotReconciliation::RecoveryRequired { .. }
            ));
            let guard = client.state.lock_task_slot(scope).unwrap();
            assert_eq!(guard.active().unwrap().operation_id, "op-unsettled");
        }
    }

    #[test]
    fn empty_expired_context_ready_emits_retire_expired_and_clears_index() {
        let control = sample_control([7; 32], "3");
        let fence = GameTaskFenceV1::from_control(&control);
        let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();
        let control_clone = control.clone();

        // Expected requests:
        // 0: recover_operation -> LOOKUP_PATH (prefix Committed)
        // 1: reconcile_active_slot -> VIEW_JSON_PATH (tick 20 > 16, same fence)
        // 2: terminate_context -> LOOKUP_PATH (prefix Committed)
        // 3: terminate_context -> VIEW_JSON_PATH (tick 20 > 16, same fence)
        // 4: outcome("context_expired") -> LOOKUP_PATH (prefix Committed)
        // 5: outcome("context_expired") -> VIEW_JSON_PATH (tick 20 > 16, same fence + runtime_binding)
        // 6: outcome("context_expired") -> SUBMIT_PATH (TaskProviderFailure context_expired -> Committed)
        let (endpoint, seen_paths, server) =
            spawn_scripted_server(7, move |_, path, body, stream| match path {
                LOOKUP_PATH => {
                    let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                    let correlation =
                        oasis7_client_api::world_service_correlation::derive_correlation(
                            WorldIdentity {
                                world_id: "world".into(),
                                genesis_digest: "genesis".into(),
                            },
                            &lookup.original,
                        )
                        .unwrap();
                    let reply = IntentResponse::<Value> {
                        terminal_recovery_authority: None,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: 1,
                        correlation,
                        outcome: IntentOutcome::Committed {
                            commit: crate::verified_task_view::tests::fixture("agent:a")
                                .1
                                .version
                                .commit,
                            result: json!({"prefix": "ok"}),
                        },
                    };
                    write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
                }
                VIEW_JSON_PATH => {
                    let req: oasis7_client_api::world_service::SignedReadRequest<
                        oasis7_client_api::world_service::ReadWorldViewRequest,
                    > = serde_json::from_slice(body).unwrap();
                    let (_, mut view) = crate::verified_task_view::tests::fixture("agent:a");
                    view.logical_tick = 20;
                    view.view["state"]["time"] = json!(20);
                    view.view["game_task_control"] = serde_json::to_value(&control_clone).unwrap();
                    view.view["runtime_binding"] = json!({
                        "world_id": "world",
                        "branch_id": "main",
                        "finality_epoch": 0,
                        "finality_block_hash": null,
                        "finality_status": "pending",
                        "base_tick": 20,
                        "base_world_hash": digest('6'),
                        "reorg_epoch": 0,
                        "runtime_manifest_hash": digest('7')
                    });
                    write_signed_json(stream, VIEW_JSON_PATH, &req, view);
                }
                SUBMIT_PATH => {
                    let submit: oasis7_client_api::world_service::SubmitIntentRequest<
                        WorldServicePayloadV1,
                    > = serde_json::from_slice(body).unwrap();
                    let WorldServicePayloadV1::Scheduler(ref signed) = submit.signed_payload else {
                        panic!("expected scheduler outcome payload");
                    };
                    let SchedulerOperationV1::TaskProviderFailure { ref reason, .. } =
                        signed.request.operation
                    else {
                        panic!("expected TaskProviderFailure");
                    };
                    assert_eq!(reason, "context_expired");
                    let reply = IntentResponse::<Value> {
                        terminal_recovery_authority: None,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: 1,
                        correlation: submit.correlation.clone(),
                        outcome: IntentOutcome::Committed {
                            commit: crate::verified_task_view::tests::fixture("agent:a")
                                .1
                                .version
                                .commit,
                            result: json!({"retired": true}),
                        },
                    };
                    write_signed_json(stream, SUBMIT_PATH, &submit, reply);
                }
                other => panic!("unexpected path: {other}"),
            });

        let (client, _cleanup) = test_client(
            endpoint,
            [7; 32],
            WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            "a",
            None,
        );
        client
            .cache_intent(
                ClientStateKind::Prefix,
                "op-expired",
                sample_prefix_payload(&control, "16", &client.key_hex),
            )
            .unwrap();
        {
            let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(
                    TaskSlotRecord::new(scope.clone(), "op-expired", fence, 100).unwrap(),
                )
                .unwrap();
        }

        let result = reconcile_agent_slot(&client).unwrap();
        server.join().unwrap();

        assert!(matches!(result, SlotReconciliation::RetiredExpired { .. }));
        assert!(seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
        let guard = client.state.lock_task_slot(scope).unwrap();
        assert!(guard.active().is_none());
    }

    #[test]
    fn fence_superseded_context_ready_clears_index_without_retire_expired() {
        let old_control = sample_control([7; 32], "3");
        let new_control = sample_control([7; 32], "4");
        let old_fence = GameTaskFenceV1::from_control(&old_control);
        let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();

        let (endpoint, seen_paths, server) =
            spawn_scripted_server(2, move |_, path, body, stream| match path {
                LOOKUP_PATH => {
                    let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                    let correlation =
                        oasis7_client_api::world_service_correlation::derive_correlation(
                            WorldIdentity {
                                world_id: "world".into(),
                                genesis_digest: "genesis".into(),
                            },
                            &lookup.original,
                        )
                        .unwrap();
                    let reply = IntentResponse::<Value> {
                        terminal_recovery_authority: None,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: 1,
                        correlation,
                        outcome: IntentOutcome::Committed {
                            commit: crate::verified_task_view::tests::fixture("agent:a")
                                .1
                                .version
                                .commit,
                            result: json!({"prefix": "ok"}),
                        },
                    };
                    write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
                }
                VIEW_JSON_PATH => {
                    let req: oasis7_client_api::world_service::SignedReadRequest<
                        oasis7_client_api::world_service::ReadWorldViewRequest,
                    > = serde_json::from_slice(body).unwrap();
                    let (_, mut view) = crate::verified_task_view::tests::fixture("agent:a");
                    view.logical_tick = 20;
                    view.view["state"]["time"] = json!(20);
                    view.view["game_task_control"] = serde_json::to_value(&new_control).unwrap();
                    write_signed_json(stream, VIEW_JSON_PATH, &req, view);
                }
                other => panic!("unexpected path: {other}"),
            });

        let (client, _cleanup) = test_client(
            endpoint,
            [7; 32],
            WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            "a",
            None,
        );
        client
            .cache_intent(
                ClientStateKind::Prefix,
                "op-old-fence",
                sample_prefix_payload(&old_control, "16", &client.key_hex),
            )
            .unwrap();
        {
            let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(
                    TaskSlotRecord::new(scope.clone(), "op-old-fence", old_fence, 100).unwrap(),
                )
                .unwrap();
        }

        let result = reconcile_agent_slot(&client).unwrap();
        server.join().unwrap();

        assert!(matches!(
            result,
            SlotReconciliation::ClearedTerminal {
                reason: TerminalClearReason::FenceSuperseded,
                ..
            }
        ));
        assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
        let guard = client.state.lock_task_slot(scope).unwrap();
        assert!(guard.active().is_none());
    }

    #[test]
    fn lock_free_snapshot_and_baseline_drift_returns_replan_required_without_opening_turn() {
        let snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
            "../testdata/task-context/native-snapshot.json"
        ))
        .unwrap();
        snapshot.validate().unwrap();
        let expected_world = snapshot.read_commit.world.clone();
        let agent_id = snapshot.control.agent_id.clone();
        let scope_id = format!("agent:{agent_id}");
        let snapshot_for_server = snapshot.clone();
        let control_for_server = snapshot.control.clone();
        let world_for_server = expected_world.clone();
        let scope_for_server = scope_id.clone();

        // 2 calls for read_lock_free_goal_snapshot (VIEW + SNAPSHOT),
        // then 2 calls for acquire_write_context_checked (VIEW + SNAPSHOT) which returns ReplanRequired
        // without ever sending prepare/submit!
        let (endpoint, seen_paths, server) =
            spawn_scripted_server(4, move |_, path, body, stream| match path {
                VIEW_JSON_PATH => {
                    let req: oasis7_client_api::world_service::SignedReadRequest<
                        oasis7_client_api::world_service::ReadWorldViewRequest,
                    > = serde_json::from_slice(body).unwrap();
                    let (_, mut view) =
                        crate::verified_task_view::tests::fixture(&scope_for_server);
                    view.version.commit.world = world_for_server.clone();
                    view.version.commit.binding.provider_world_id =
                        world_for_server.world_id.clone();
                    view.version.commit.binding.branch_id = control_for_server.branch_id.clone();
                    view.version.commit.binding.reorg_generation = control_for_server.reorg_epoch.0;
                    view.continuation.commit = view.version.commit.clone();
                    view.view["game_task_control"] =
                        serde_json::to_value(&control_for_server).unwrap();
                    write_signed_json(stream, VIEW_JSON_PATH, &req, view);
                }
                TASK_SNAPSHOT_PATH => {
                    let req: oasis7_client_api::world_service::SignedReadRequest<
                        TaskGoalSnapshotRequestV1,
                    > = serde_json::from_slice(body).unwrap();
                    write_signed_json(stream, TASK_SNAPSHOT_PATH, &req, &snapshot_for_server);
                }
                other => panic!("unexpected path (must not open write context): {other}"),
            });

        let (client, _cleanup) = test_client(
            endpoint,
            [73; 32],
            expected_world.clone(),
            &agent_id,
            Some(TaskContextAuthorityModeV1::NativeExecutorV1),
        );

        let observed = read_lock_free_goal_snapshot(&client).unwrap();
        assert_eq!(
            observed.baseline.goal_revision,
            snapshot.control.active_goal_revision
        );
        assert_eq!(
            observed.baseline.native_authorization_root,
            snapshot
                .native_authority
                .as_ref()
                .map(|a| a.native_authorization_root.clone())
        );

        // Simulate baseline drift before late write-context acquisition.
        let mut drifted_baseline = observed.baseline.clone();
        drifted_baseline.goal_revision = DecimalU64(drifted_baseline.goal_revision.0 + 1);
        drifted_baseline.native_authorization_root = Some(digest('f'));

        let acquisition =
            acquire_write_context_checked(&client, "op-new", Some(&drifted_baseline), 200).unwrap();
        server.join().unwrap();

        match acquisition {
            WriteContextAcquisition::ReplanRequired { reasons, .. } => {
                assert!(reasons.contains(&BaselineDriftReason::GoalRevisionChanged));
                assert!(reasons.contains(&BaselineDriftReason::AuthorizationRootChanged));
            }
            WriteContextAcquisition::Acquired { .. } => {
                panic!("expected ReplanRequired, got Acquired")
            }
            WriteContextAcquisition::RecoveryRequired { reason, .. } => {
                panic!("expected ReplanRequired, got RecoveryRequired: {reason}")
            }
            WriteContextAcquisition::Rejected { reason, .. } => {
                panic!("expected ReplanRequired, got Rejected: {reason:?}")
            }
        }
        assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
        let scope = TaskSlotScope::new(
            &expected_world.world_id,
            &expected_world.genesis_digest,
            &agent_id,
        )
        .unwrap();
        let guard = client.state.lock_task_slot(scope).unwrap();
        assert!(
            guard.active().is_none(),
            "ReplanRequired must not register an active write slot"
        );
    }
}

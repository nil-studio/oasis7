//! Validate first executor setup against the current, authenticated Owner view.
//! The launcher and the pinned node apply the same checks. Only the node can
//! check live delegation state and enqueue the exact signed original.
use super::ParticipantOwnerControlResponseV1;
use crate::legacy_task_results::{strong_key, verify_executor_control};
use crate::world_service::private_goal::verify_owner_signature_strict;
use crate::world_service_wire::WorldServicePayloadV1;
use oasis7_agent_api::game::{
    GAME_NATIVE_DELEGATION_DOMAIN, GameExecutorOperationV1, GameNativeDelegationOperationV1,
    GameTaskFenceV1, GameTaskStatusV1, TaskContextAuthorityModeV1,
};

/// The caller must already have validated the response against its anchor,
/// account grant, reader and world. Never use fresh checks to look up a receipt.
pub fn validate_setup(
    observed: &ParticipantOwnerControlResponseV1,
    payload: &WorldServicePayloadV1<impl Sized, impl Sized>,
) -> Result<(), String> {
    let task = observed
        .view
        .game_task_control
        .as_ref()
        .ok_or("executor setup requires a task")?;
    let fence = GameTaskFenceV1::from_control(task);
    fence.validate()?;
    if fence.active_goal_reference.is_none()
        || fence.active_goal_revision != fence.latest_goal_revision
    {
        return Err("executor setup requires a current goal".into());
    }
    let first = fence.task_status == GameTaskStatusV1::Suspended
        && fence.executor_epoch.0 == 0
        && task.executor_id.is_none()
        && fence.executor_binding.is_none();
    match payload {
        WorldServicePayloadV1::Delegation(s) if first => {
            let change = &s.request;
            // Never rotate a previously installed signer through initial setup.
            if change.generation != 1
                || change.nonce == 0
                || change.revoked
                || change.agent_id != fence.agent_id
                || change.agent_identity_generation != fence.owner_generation.0
                || change.branch_id != fence.branch_id
                || change.world_id != fence.world_id
                || change.owner_binding != fence.owner_binding
                || change
                    .delegate_public_key
                    .bytes()
                    .any(|b| b.is_ascii_uppercase())
                || change.delegate_public_key == fence.owner_public_key
                || s.subject_public_key != fence.owner_public_key
            {
                return Err("initial signer does not match current owner".into());
            }
            strong_key(&change.delegate_public_key)?;
            verify_owner_signature_strict(
                "delegation",
                change,
                &s.subject_public_key,
                &s.signature_hex,
            )
        }
        WorldServicePayloadV1::GameExecutorControl(s) if first => {
            if s.request.fence != fence
                || s.subject_public_key != fence.owner_public_key
                || !matches!(&s.request.operation, GameExecutorOperationV1::Bind {
                    executor_public_key, delegation_generation, ..
                } if delegation_generation.0 == 1 && executor_public_key != &fence.owner_public_key)
            {
                return Err("expected first executor binding for this exact task".into());
            }
            verify_executor_control(s)
        }
        WorldServicePayloadV1::GameNativeDelegation(s) => {
            s.request.validate()?;
            if s.request.fence != fence
                || s.subject_public_key != fence.owner_public_key
                || fence.task_status != GameTaskStatusV1::Active
                || !fence.executor_binding.as_ref().is_some_and(|binding| {
                    binding.executor_epoch == fence.executor_epoch
                        && binding.executor_public_key != fence.owner_public_key
                        && Some(&binding.executor_id) == task.executor_id.as_ref()
                })
                || matches!(&s.request.operation, GameNativeDelegationOperationV1::Install {
                    valid_until_tick, ..
                } if valid_until_tick.0 < observed.logical_tick)
            {
                return Err("native grant requires the current active executor".into());
            }
            verify_owner_signature_strict(
                GAME_NATIVE_DELEGATION_DOMAIN,
                &s.request,
                &s.subject_public_key,
                &s.signature_hex,
            )
        }
        _ => Err("unsupported first executor operation".into()),
    }
}

use super::{
    ParticipantOwnerViewProfileV1, ParticipantOwnerViewRequestV1, formal_issuer::PublicationV1,
};
use crate::world_service::{
    ReadWorldViewRequest, SignedReadRequest, VIEW_PATH,
    task_context::{GoalExecutionSnapshotV1, TaskGoalSnapshotRequestV1, verify_snapshot_request},
};
use serde::{Deserialize, Serialize};

pub const FORMAL_GOAL_SNAPSHOT_PATH: &str = "/v1/world/formal-goal-snapshot";

/// The original executor request is signed separately. The owner's two read
/// proofs bind role and activation history to the same current publication.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FormalGoalSnapshotV1 {
    pub publication: PublicationV1,
    pub read: SignedReadRequest<ReadWorldViewRequest>,
    pub snapshot: SignedReadRequest<TaskGoalSnapshotRequestV1>,
}

impl FormalGoalSnapshotV1 {
    pub fn validate_against(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<(), String> {
        self.publication.validate()?;
        observed.validate_formal(access, &self.publication.anchor)?;
        let control = observed
            .view
            .game_task_control
            .as_ref()
            .ok_or("active task required")?;
        let fence = &self.snapshot.request.fence;
        if access.response_profile != Some(ParticipantOwnerViewProfileV1::OwnerControlV1)
            || self.read.request != access.read.request
            || self.read.subject_public_key != access.read.subject_public_key
            || self.read.request.deadline_unix_ms.is_some()
            || self.snapshot.request.authority_mode
                != Some(TaskContextAuthorityModeV1::NativeExecutorV1)
            || fence != &GameTaskFenceV1::from_control(control)
            || fence.active_goal_reference.is_none()
            || fence.owner_public_key == self.snapshot.subject_public_key
            || fence
                .executor_binding
                .as_ref()
                .is_none_or(|b| b.executor_public_key != self.snapshot.subject_public_key)
        {
            return Err("formal goal snapshot requires both current signers".into());
        }
        verify_owner_signature_strict(
            VIEW_PATH,
            &self.read.request,
            &self.read.subject_public_key,
            &self.read.signature_hex,
        )?;
        verify_snapshot_request(&self.snapshot)
    }

    pub fn check_delivery(
        &self,
        observed: &ParticipantOwnerControlResponseV1,
        output: &GoalExecutionSnapshotV1,
    ) -> Result<(), String> {
        output.validate()?;
        if output.read_commit != observed.version.commit
            || Some(&output.control) != observed.view.game_task_control.as_ref()
            || output.authority_mode()? != self.snapshot.request.authority_mode
            || output.schema_revision != self.snapshot.request.schema_revision
            || output.runtime_binding.base_tick != observed.logical_tick
        {
            return Err("snapshot differs from qualified owner view".into());
        }
        Ok(())
    }
}

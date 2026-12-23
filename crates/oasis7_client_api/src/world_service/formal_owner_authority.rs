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

use crate::world_service::task_context::{
    PreparedTaskContextV1, TaskContextPrepareV1, verify_prepare,
};

pub const FORMAL_CONTEXT_PREPARE_PATH: &str = "/v1/world/formal-context-prepare";
pub const FORMAL_CONTEXT_LOOKUP_PATH: &str = "/v1/world/formal-context-lookup";

/// Only the audience proofs are refreshed on lookup. The original signed
/// operation is immutable and cannot be rebound to a replacement executor.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FormalContextV1 {
    pub scope: FormalGoalSnapshotV1,
    pub prepare: SignedReadRequest<TaskContextPrepareV1>,
}

impl FormalContextV1 {
    pub fn validate_against(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<(), String> {
        self.scope.validate_against(access, observed)?;
        verify_prepare(&self.prepare)?;
        let p = &self.prepare.request;
        let q = &self.scope.snapshot;
        if self.prepare.subject_public_key != q.subject_public_key
            || p.fence != q.request.fence
            || p.authority_mode != q.request.authority_mode
            || p.schema_revision != q.request.schema_revision
        {
            return Err("context original differs from current executor".into());
        }
        Ok(())
    }

    /// Recovery may return an older immutable preparation within its lease.
    /// The node separately revalidates the current authority against the record.
    pub fn check_delivery(
        &self,
        observed: &ParticipantOwnerControlResponseV1,
        record: &PreparedTaskContextV1,
    ) -> Result<(), String> {
        record.validate_against(&self.prepare)?;
        let then = &record.snapshot.read_commit;
        let now = &observed.version.commit;
        if Some(&record.snapshot.control) != observed.view.game_task_control.as_ref()
            || record.snapshot.runtime_binding.base_tick > observed.logical_tick
            || observed.logical_tick > record.valid_until_tick.0
            || !now.satisfies_minimum(then).map_err(|e| e.to_string())?
        {
            return Err("prepared context outside current task lease".into());
        }
        Ok(())
    }
}

use crate::world_service::{
    task_context::{TaskContextGetV1, verify_get},
    task_factory_quote::{TaskFactoryQuoteRequestV1, verify_factory_quote_request},
    task_recipe_quote::{TaskRecipeQuoteRequestV1, verify_recipe_quote_request},
};
use crate::world_service_wire::SchedulerOperationV1;

pub const FORMAL_TASK_READ_PATH: &str = "/v1/world/formal-task-read";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FormalTaskReadV1 {
    pub scope: FormalGoalSnapshotV1,
    pub operation: TaskReadOperationV1,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum TaskReadOperationV1 {
    Industry,
    Context(Box<SignedReadRequest<TaskContextGetV1>>),
    Factory(Box<SignedReadRequest<TaskFactoryQuoteRequestV1>>),
    Recipe(Box<SignedReadRequest<TaskRecipeQuoteRequestV1>>),
}

impl FormalTaskReadV1 {
    pub fn validate_against(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<(), String> {
        self.scope.validate_against(access, observed)?;
        let proof = match &self.operation {
            TaskReadOperationV1::Industry => return Ok(()),
            TaskReadOperationV1::Context(q) => {
                verify_get(q)?;
                q.as_ref()
            }
            TaskReadOperationV1::Factory(q) => {
                verify_factory_quote_request(q)?;
                &q.request.context_proof
            }
            TaskReadOperationV1::Recipe(q) => {
                verify_recipe_quote_request(q)?;
                &q.request.context_proof
            }
        };
        let snapshot = &self.scope.snapshot;
        if proof.subject_public_key != snapshot.subject_public_key
            || proof.request.context.fence != snapshot.request.fence
            || proof.request.context.authority_mode != snapshot.request.authority_mode
        {
            return Err("executor context differs from owner scope".into());
        }
        Ok(())
    }
}

/// Authenticate the retained signer against its own fence. The current owner
/// must still authorize history reads. Only writes require a live executor.
pub fn executor_fence(payload: &WorldServicePayloadV1) -> Result<&GameTaskFenceV1, String> {
    let (fence, agent, public, generation) = match payload {
        WorldServicePayloadV1::Scheduler(s) => {
            let context = match &s.request.operation {
                SchedulerOperationV1::TaskProviderPrefix { context }
                | SchedulerOperationV1::TaskProviderFailure { context, .. } => context,
                _ => return Err("expected task prefix or outcome".into()),
            };
            if context.authority_mode != Some(TaskContextAuthorityModeV1::NativeExecutorV1) {
                return Err("native task required".into());
            }
            verify_owner_signature_strict(
                "scheduler",
                &s.request,
                &s.subject_public_key,
                &s.signature_hex,
            )?;
            (
                &context.fence,
                &s.request.agent_id,
                &s.subject_public_key,
                s.request.delegation_generation,
            )
        }
        WorldServicePayloadV1::Cognition(s) if s.request.causal_proposal.is_none() => {
            let fence = s
                .request
                .task_fence
                .as_ref()
                .ok_or("missing action fence")?;
            verify_owner_signature_strict(
                "cognition",
                &s.request,
                &s.subject_public_key,
                &s.signature_hex,
            )?;
            (
                fence,
                &s.request.request.agent_id,
                &s.subject_public_key,
                s.request.delegation_generation,
            )
        }
        _ => return Err("expected executor operation".into()),
    };
    fence.validate()?;
    if agent != &fence.agent_id
        || public == &fence.owner_public_key
        || fence.executor_binding.as_ref().is_none_or(|b| {
            &b.executor_public_key != public || b.delegation_generation.0 != generation
        })
    {
        return Err("executor original differs from its signed fence".into());
    }
    Ok(fence)
}

pub fn validate_executor_write(
    observed: &ParticipantOwnerControlResponseV1,
    payload: &WorldServicePayloadV1,
) -> Result<(), String> {
    let fence = executor_fence(payload)?;
    let task = observed
        .view
        .game_task_control
        .as_ref()
        .ok_or("missing active task")?;
    if fence.task_status != GameTaskStatusV1::Active
        || fence != &GameTaskFenceV1::from_control(task)
    {
        return Err("current executor required".into());
    }
    if let WorldServicePayloadV1::Cognition(s) = payload {
        use oasis7_agent_api::world_action::{
            Action, MaterialLedgerId, OrdinaryStarterCommandV1, WorldRuleCommandV1,
        };
        let agent = &fence.agent_id;
        let allowed = match &s.request.action {
            Action::WorldRule {
                actor_id,
                command: WorldRuleCommandV1::OrdinaryStarter { command },
                ..
            } => {
                actor_id == agent
                    && matches!(command.as_ref(), OrdinaryStarterCommandV1::Claim { .. })
            }
            Action::BuildFactory {
                builder_agent_id,
                spec,
                ..
            } => {
                builder_agent_id == agent
                    && oasis7_agent_api::world_quote::builtin_factory_spec(
                        "factory.smelter.mk1",
                        &spec.factory_id,
                    )
                    .as_ref()
                        == Some(spec)
            }
            Action::TransferMaterial {
                requester_agent_id,
                from_ledger: MaterialLedgerId::Agent(from),
                to_ledger: MaterialLedgerId::Site(_),
                amount,
                distance_km: 0,
                route_id: None,
                route_ids,
                auto_reroute: false,
                ..
            } => {
                requester_agent_id == agent && from == agent && *amount > 0 && route_ids.is_empty()
            }
            Action::ScheduleRecipe {
                requester_agent_id,
                recipe_id,
                plan,
                logistics_path_ids,
                logistics_route_ids,
                ..
            } => {
                requester_agent_id == agent
                    && recipe_id == "recipe.smelter.iron_ingot"
                    && plan.accepted_batches == 1
                    && plan.power_required == 8
                    && logistics_route_ids.is_empty()
                    && logistics_path_ids.is_empty()
            }
            _ => false,
        };
        if !allowed {
            return Err("unsupported first factory action".into());
        }
    }
    Ok(())
}

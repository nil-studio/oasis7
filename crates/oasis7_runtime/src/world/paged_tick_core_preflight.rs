//! Original Core registration preflight under the actual tick control.
//! No field installation or event publication occurs here.
use super::{TickFrame, core_actions::OwnedCoreActorBody};
use crate::world::{effect_event_stage::StageError, paged_actions::PagedActionError};
use crate::{DomainEvent, WorldError};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::state::core_policy_transition::registration_contract_rejection;
use std::mem::size_of;

/// The original registration preflight has completed before Accepted is built.
/// Only this module constructs the carrier; no event ID is allocated here.
pub(super) struct PreflightedCoreActorBody(OwnedCoreActorBody);

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Build the event owner from the actual Stage allocator after original
    /// preflight. Selection, Rule settlement and publication remain separate.
    pub(super) fn prepare_core_actor_event(
        &self,
        body: OwnedCoreActorBody,
        action_id: u64,
        maximum: usize,
    ) -> Result<oasis7_world_state::control_page_cbor::OwnedTickEvent, PagedActionError> {
        let body = self.preflight_core_actor_body_owned(body, maximum)?;
        self.wrap_preflighted_core_actor_event(body, action_id, maximum)
    }

    pub(super) fn preflight_core_actor_body_owned(
        &self,
        body: OwnedCoreActorBody,
        maximum: usize,
    ) -> Result<PreflightedCoreActorBody, PagedActionError> {
        self.preflight_core_actor_body(&body, maximum)?;
        Ok(PreflightedCoreActorBody(body))
    }

    pub(super) fn wrap_preflighted_core_actor_event(
        &self,
        body: PreflightedCoreActorBody,
        action_id: u64,
        maximum: usize,
    ) -> Result<oasis7_world_state::control_page_cbor::OwnedTickEvent, PagedActionError> {
        let Some(stage) = self.commands.stage.as_ref() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| Err(PagedActionError::Invalid("core actor Stage missing")))
                })
            });
        };
        stage.check_indexed_control(self.control)?;
        let cause = crate::CausedBy::Action(action_id);
        let meta = stage.current_event_metadata(Some(&cause));
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| ctx.contribute(|ctx| body.0.into_tick_event(meta, maximum, ctx)))
        })
    }

    pub(super) fn preflight_core_actor_body(
        &self,
        body: &OwnedCoreActorBody,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    // The only string predicate examines the fixed industrial prefix.
                    ctx.charge_work(1, 11)?;
                    let reason = match body.event() {
                        DomainEvent::AgentRegistered {
                            registration_contract_version,
                            agent_id,
                            ..
                        } => registration_contract_rejection(
                            *registration_contract_version,
                            agent_id,
                        ),
                        DomainEvent::AgentMoved { .. } | DomainEvent::ActionRejected { .. } => None,
                        _ => return Err(PagedActionError::Invalid("core actor preflight domain")),
                    };
                    let Some(reason) = reason else {
                        return Ok(());
                    };
                    let bytes = size_of::<WorldError>()
                        .checked_add(reason.len())
                        .ok_or(PagedActionError::Invalid("core actor preflight allocation"))?;
                    if bytes > maximum {
                        return Err(PagedActionError::Invalid("core actor preflight maximum"));
                    }
                    ctx.charge_work(1, reason.len() as u64)?;
                    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                    let error = WorldError::ResourceBalanceInvalid {
                        reason: reason.to_owned(),
                    };
                    Err(StageError::PaidWorld { error, _fee: fee }.into())
                })
            })
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_core_preflight_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "paged_tick_core_publication_tests.rs"]
mod publication_tests;

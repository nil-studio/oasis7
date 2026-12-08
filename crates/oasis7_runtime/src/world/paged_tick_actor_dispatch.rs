//! Journal and latest field publication for a qualified Core/Body action.
use super::{FrontData, PreparedActorBody, TickFrame, agents::AgentRows, expand_actions};
use crate::world::{effect_event_stage::StageError, paged_actions::PagedActionError};
use crate::{CausedBy, DomainEvent, WorldError};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryClass;
#[cfg(test)]
use oasis7_world_state::control_page_cbor::OwnedTickDomainEvent;
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickBodyState, TickEventMeta},
    state::core_policy_transition::{BodyScalarChange, registration_contract_rejection},
};
use std::mem::size_of;

pub(super) struct PublishedActorResult {
    pub(super) id: u64,
    pub(super) index: usize,
}

fn actor_error<T, C: FnMut() -> bool>(
    text: &str,
    error: impl FnOnce(String) -> WorldError,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T, PagedActionError> {
    let bytes = size_of::<WorldError>()
        .checked_add(text.len())
        .ok_or(PagedActionError::Invalid("actor preflight diagnostic size"))?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid(
            "actor preflight diagnostic maximum",
        ));
    }
    ctx.charge_work(1, bytes as u64)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    Err(StageError::PaidWorld {
        error: error(text.to_owned()),
        _fee: fee,
    }
    .into())
}

fn preflight_actor<C: FnMut() -> bool>(
    agents: &AgentRows<'_>,
    body: &DomainEvent,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<OwnedTickBodyState>, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(2, 11)?;
    let (agent_id, expansion) = match body {
        DomainEvent::AgentRegistered {
            agent_id,
            registration_contract_version,
            ..
        } => {
            if let Some(reason) =
                registration_contract_rejection(*registration_contract_version, agent_id)
            {
                return actor_error(
                    reason,
                    |reason| WorldError::ResourceBalanceInvalid { reason },
                    maximum,
                    ctx,
                );
            }
            return Ok(None);
        }
        DomainEvent::AgentMoved { .. } | DomainEvent::ActionRejected { .. } => return Ok(None),
        DomainEvent::BodyInterfaceExpanded { agent_id, .. } => (agent_id, true),
        DomainEvent::BodyAttributesUpdated { agent_id, .. }
        | DomainEvent::BodyAttributesRejected { agent_id, .. }
        | DomainEvent::BodyInterfaceExpandRejected { agent_id, .. } => (agent_id, false),
        _ => return Err(PagedActionError::Invalid("actor event family")),
    };
    let Some(actor) = agents.read(agent_id, ctx)? else {
        return actor_error(
            agent_id,
            |agent_id| WorldError::AgentNotFound { agent_id },
            maximum,
            ctx,
        );
    };
    if !expansion {
        return Ok(None);
    }
    match ctx.prepare_tick_body_interface_expansion(actor.body_state(), body, maximum)? {
        Ok(state) => Ok(Some(state)),
        Err(failure) => expand_actions::reject_consumption(agent_id, failure, maximum, ctx),
    }
}

fn apply_actor<C: FnMut() -> bool>(
    agents: &mut AgentRows<'_>,
    body: &DomainEvent,
    expansion: Option<OwnedTickBodyState>,
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    match body {
        DomainEvent::AgentRegistered { agent_id, pos, .. } => {
            agents.contribute_registration(agent_id, *pos, now, maximum, ctx)?;
        }
        DomainEvent::AgentMoved { agent_id, to, .. } => {
            agents.contribute_move(agent_id, *to, now, ctx)?;
        }
        DomainEvent::BodyAttributesUpdated { agent_id, view, .. } => {
            agents.contribute_body_scalars(agent_id, BodyScalarChange::Replace(view), now, ctx)?;
        }
        DomainEvent::BodyAttributesRejected { agent_id, .. }
        | DomainEvent::BodyInterfaceExpandRejected { agent_id, .. } => {
            agents.contribute_body_scalars(agent_id, BodyScalarChange::Touch, now, ctx)?;
        }
        DomainEvent::BodyInterfaceExpanded { agent_id, .. } => {
            let state = expansion.ok_or(PagedActionError::Invalid("actor expansion preflight"))?;
            agents.contribute_body_state(agent_id, state, now, ctx)?;
        }
        DomainEvent::ActionRejected { .. } => return Ok(()),
        _ => return Err(PagedActionError::Invalid("actor event family")),
    }
    agents.route_mailbox_data(body, maximum, ctx)
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[cfg(test)]
    pub(super) fn contribute_actor_fields(
        &mut self,
        prepared: PreparedActorBody,
        maximum: usize,
    ) -> Result<OwnedTickDomainEvent, PagedActionError> {
        let now = self.clock.time();
        let agents = &mut self.agents;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    if !prepared.pool.same_pool(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("actor event source pool"));
                    }
                    let expansion = preflight_actor(agents, prepared.event(), maximum, ctx)?;
                    apply_actor(agents, prepared.event(), expansion, now, maximum, ctx)
                })
            })
        })?;
        Ok(prepared.body)
    }

    /// Use the already selected final actor body and the original front identity.
    /// The caller settles the selected Rule fee before publishing the result.
    pub(super) fn publish_actor_action(
        &mut self,
        front: &FrontData,
        prepared: PreparedActorBody,
        maximum: usize,
    ) -> Result<PublishedActorResult, PagedActionError> {
        let expansion = self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            if !front.original.uses_budget(ctx.memory_budget())
                || !prepared.pool.same_pool(ctx.memory_budget())
                || prepared.action_id != front.original.id
            {
                return Err(PagedActionError::Invalid("actor outcome source"));
            }
            preflight_actor(&self.agents, prepared.event(), maximum, ctx)
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_ordinary_command_stage()?;
        let control = self.control;
        let stage = self.commands.stage.as_mut().expect("admitted actor Stage");
        let index = stage.private_event_count();
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let rejected = matches!(prepared.body.value(), DomainEvent::ActionRejected { .. });
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, prepared.body, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let id = if rejected {
            self.publish_action_outcome(front, event, maximum)?
        } else {
            let agents = &mut self.agents;
            let materials = &mut self.materials;
            let now = self.clock.time();
            stage.append_indexed_actor_action_using(control, front.original.id, event, |body| {
                let normalized = control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            let normalized = materials.prepare_normalization(maximum, ctx)?;
                            apply_actor(agents, body, expansion, now, maximum, ctx)?;
                            Ok::<_, PagedActionError>(normalized)
                        })
                    })
                })?;
                normalized.apply();
                Ok(())
            })?
        };
        Ok(PublishedActorResult { id, index })
    }
}

#[cfg(test)]
#[path = "paged_tick_actor_dispatch_tests.rs"]
mod tests;

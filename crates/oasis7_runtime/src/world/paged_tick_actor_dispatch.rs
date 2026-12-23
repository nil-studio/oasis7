//! Journal and latest field publication for a qualified Core/Body action.
use super::{FrontData, PublishedActionResult, TickFrame, agents::AgentRows, expand_actions};
use crate::world::{effect_event_stage::StageError, paged_actions::PagedActionError};
use crate::{Action, ActionEnvelope, CausedBy, DomainEvent, RejectReason, WorldError};
use oasis7_formal_protocol::{
    incremental_execution::PreparedGuard,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, OwnedTickBodyState, OwnedTickDomainEvent, OwnedTickEnvelope,
        TickEventMeta,
    },
    state::core_policy_transition::{BodyScalarChange, registration_contract_rejection},
};
use std::mem::size_of;

pub(super) struct PreparedActorBody<'front> {
    front: &'front FrontData,
    body: OwnedTickDomainEvent,
    pool: MemoryBudget,
    guard: PreparedGuard,
}

impl PreparedActorBody<'_> {
    pub(super) fn event(&self) -> &DomainEvent {
        self.body.value()
    }

    #[cfg(test)]
    pub(super) fn action_id(&self) -> u64 {
        self.front.original.id
    }

    fn matches(&self, front: &FrontData, memory: &MemoryBudget) -> bool {
        std::ptr::eq(self.front, front) && self.pool.same_pool(memory)
    }

    pub(super) fn guard(&self) -> &PreparedGuard {
        &self.guard
    }

    pub(super) fn rejection_for(
        &self,
        front: &FrontData,
        memory: &MemoryBudget,
    ) -> Option<&RejectReason> {
        if !self.matches(front, memory) {
            return None;
        }
        match self.event() {
            DomainEvent::ActionRejected { action_id, reason }
                if *action_id == front.original.id =>
            {
                Some(reason)
            }
            _ => None,
        }
    }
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
        DomainEvent::AgentMoved { .. }
        | DomainEvent::Observation { .. }
        | DomainEvent::ActionRejected { .. } => return Ok(None),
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
        // Observation changes no actor fields, but still reaches its mailbox.
        DomainEvent::Observation { .. } => {}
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
    /// Prepare only Actor bodies after common admission and optional Rule
    /// modification. The complete driver still owns eligibility and publication.
    pub(super) fn prepare_actor<'front>(
        &self,
        front: &'front FrontData,
        rewritten: Option<&OwnedTickEnvelope>,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<Option<PreparedActorBody<'front>>, PagedActionError> {
        let original = &front.original;
        let pool = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !original.uses_budget(ctx.memory_budget())
                || rewritten.is_some_and(|envelope| {
                    !envelope.uses_budget(ctx.memory_budget())
                        || envelope.envelope().id != original.id
                })
            {
                return Err(PagedActionError::Invalid("actor dispatch source"));
            }
            Ok(ctx.memory_budget().clone())
        })?;
        let envelope: &ActionEnvelope = rewritten.map_or(original, OwnedTickEnvelope::envelope);
        let guard = self.control.with_io(|tx, _, _, _| tx.guard());
        let forbidden_locations =
            self.contribute(|ctx| self.latest_forbidden_locations(forbidden_locations, ctx))?;
        if let Some(core) = self.prepare_core_actor_body(envelope, forbidden_locations, maximum)? {
            return Ok(Some(PreparedActorBody {
                front,
                guard,
                body: core.into_domain(),
                pool,
            }));
        }
        let body = match &envelope.action {
            Action::EmitBodyAttributes {
                agent_id,
                view,
                reason,
            } => {
                self.prepare_body_attributes_event(envelope.id, agent_id, view, reason, maximum)?
            }
            Action::ExpandBodyInterface {
                agent_id,
                interface_module_item_id,
            } => self.prepare_body_interface_expansion_event(
                envelope.id,
                agent_id,
                interface_module_item_id,
                maximum,
            )?,
            _ => return Ok(None),
        };
        Ok(Some(PreparedActorBody {
            front,
            guard,
            body,
            pool,
        }))
    }

    #[cfg(test)]
    pub(super) fn contribute_actor_fields(
        &mut self,
        prepared: PreparedActorBody<'_>,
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
        prepared: PreparedActorBody<'_>,
        maximum: usize,
    ) -> Result<PublishedActionResult, PagedActionError> {
        let expansion = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(2, 0)?;
                    tx.validate_exact_transaction_identity(&prepared.guard)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || !prepared.matches(front, ctx.memory_budget())
                    {
                        return Err(PagedActionError::Invalid("actor outcome source"));
                    }
                    preflight_actor(&self.agents, prepared.event(), maximum, ctx)
                })
            })
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("admitted actor Stage")
            .private_event_count();
        if matches!(prepared.event(), DomainEvent::ActionRejected { .. }) {
            let outcome = self.prepare_actor_rejected(front, &prepared, maximum)?;
            drop(prepared);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(PublishedActionResult { id, index });
        }
        let control = self.control;
        let stage = self.commands.stage.as_mut().expect("admitted actor Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, prepared.body, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let agents = &mut self.agents;
        let materials = &mut self.materials;
        let now = self.clock.time();
        let id =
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
            })?;
        Ok(PublishedActionResult { id, index })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_actor_dispatch_tests.rs"]
mod tests;

//! Actual Core/Body branch of the private ordinary dispatcher. The complete
//! driver still supplies governance/safe-alternative/economy/Rule eligibility,
//! settles the selected fee first, and performs the ordinary followup routes.
use super::{FrontData, TickFrame, core_preflight::PreflightedCoreActorBody};
use crate::world::paged_actions::PagedActionError;
use crate::{Action, CausedBy, DomainEvent};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{OwnedTickDomainEvent, OwnedTickEnvelope};

pub(super) struct PreparedActorEvent {
    action_id: u64,
    body: ActorBody,
}
enum ActorBody {
    Core(PreflightedCoreActorBody),
    Body(OwnedTickDomainEvent),
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// None continues the private dispatcher at its next real family. It does
    /// not drop an original, return Unsupported, or complete a partial tick.
    /// The policy slice is the driver's actual latest forbidden-location view.
    pub(super) fn prepare_actor_dispatch(
        &self,
        front: &FrontData,
        final_action: Option<&OwnedTickEnvelope>,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<Option<PreparedActorEvent>, PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, 0)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || final_action.is_some_and(|value| !value.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("actor dispatch source pool"));
                    }
                    if final_action.is_some_and(|value| value.envelope().id != front.original.id) {
                        return Err(PagedActionError::Invalid(
                            "actor dispatch original identity",
                        ));
                    }
                    Ok(())
                })
            })
        })?;
        let envelope = final_action.map_or(&*front.original, OwnedTickEnvelope::envelope);
        let body = if let Some(body) =
            self.prepare_core_actor_body(envelope, forbidden_locations, maximum)?
        {
            ActorBody::Core(self.preflight_core_actor_body_owned(body, maximum)?)
        } else {
            match &envelope.action {
                Action::EmitBodyAttributes {
                    agent_id,
                    view,
                    reason,
                } => ActorBody::Body(self.prepare_body_attributes_event(
                    envelope.id,
                    agent_id,
                    view,
                    reason,
                    maximum,
                )?),
                Action::ExpandBodyInterface {
                    agent_id,
                    interface_module_item_id,
                } => ActorBody::Body(self.prepare_body_interface_expansion_event(
                    envelope.id,
                    agent_id,
                    interface_module_item_id,
                    maximum,
                )?),
                _ => return Ok(None),
            }
        };
        Ok(Some(PreparedActorEvent {
            action_id: envelope.id,
            body,
        }))
    }

    /// Preserve the original Accepted source even after a cross-family Modify.
    /// Allocate the result's ID only after Accepted has actually been published.
    pub(super) fn publish_actor_dispatch(
        &mut self,
        front: &FrontData,
        prepared: PreparedActorEvent,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, 0)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || prepared.action_id != front.original.id
                    {
                        return Err(PagedActionError::Invalid(
                            "actor publication original identity",
                        ));
                    }
                    Ok(())
                })
            })
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        match prepared.body {
            ActorBody::Core(body) => {
                self.publish_preflighted_core_actor_body(body, prepared.action_id, maximum)
            }
            ActorBody::Body(body) => {
                if matches!(body.value(), DomainEvent::ActionRejected { .. }) {
                    // Missing actor is an ActionRejected, not a Body update:
                    // it must not enter the consumer that touches an actor row.
                    let stage = self
                        .commands
                        .stage
                        .as_ref()
                        .ok_or(PagedActionError::Invalid("actor publication Stage missing"))?;
                    stage.check_indexed_control(self.control)?;
                    let cause = CausedBy::Action(prepared.action_id);
                    let metadata = stage.current_event_metadata(Some(&cause));
                    let event = self.control.with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| {
                                ctx.wrap_tick_domain_event(metadata, body, maximum)
                                    .map_err(PagedActionError::from)
                            })
                        })
                    })?;
                    self.publish_action_outcome(front, event, maximum)
                } else {
                    self.publish_body_event_body(body, prepared.action_id, maximum)
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "paged_tick_actor_dispatch_tests.rs"]
mod tests;

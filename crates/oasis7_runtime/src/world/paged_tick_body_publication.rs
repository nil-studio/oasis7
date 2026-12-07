//! Private Body publication on the actual indexed Stage.
//! Complete action qualification and module routing belong to the tick driver.
use super::TickFrame;
use crate::world::paged_actions::PagedActionError;
use crate::{DomainEvent, WorldEventBody};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_world_state::control_page_cbor::OwnedTickDomainEvent;
use oasis7_world_state::state::core_policy_transition::BodyScalarChange;
use std::cell::RefCell;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Consume a post-Rule DATA body with the actual action cause and current
    /// allocator. Failure poisons the enclosing transaction and discards all
    /// Frame candidates; this method does not expose a partial Ready.
    pub(super) fn publish_body_event_body(
        &mut self,
        body: OwnedTickDomainEvent,
        action_id: u64,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        let control = self.control;
        let Some(stage) = self.commands.stage.as_ref() else {
            return control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid("body publication Stage missing"))
                    })
                })
            });
        };
        stage.check_indexed_control(control)?;
        let cause = crate::CausedBy::Action(action_id);
        let meta = stage.current_event_metadata(Some(&cause));
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    Ok::<_, PagedActionError>(ctx.wrap_tick_domain_event(meta, body, maximum)?)
                })
            })
        })?;
        let mut stage = self.commands.stage.take().expect("checked body Stage");
        let materials = &mut self.materials;
        let agents = &mut self.agents;
        let time = self.clock.time();
        let plan = RefCell::new(None);
        let result = stage.append_indexed_body_event_using(
            control,
            action_id,
            event,
            |_, event| {
                let WorldEventBody::Domain(body) = &event.body else {
                    return Err(PagedActionError::Invalid("body publication domain"));
                };
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            *plan.borrow_mut() =
                                Some(materials.prepare_body_event(body, maximum, ctx)?);
                            match body {
                                DomainEvent::BodyAttributesUpdated { agent_id, view, .. } => agents
                                    .contribute_body_scalars(
                                        agent_id,
                                        BodyScalarChange::Replace(view),
                                        time,
                                        ctx,
                                    )?,
                                DomainEvent::BodyAttributesRejected { agent_id, .. }
                                | DomainEvent::BodyInterfaceExpandRejected { agent_id, .. } => {
                                    agents.contribute_body_scalars(
                                        agent_id,
                                        BodyScalarChange::Touch,
                                        time,
                                        ctx,
                                    )?
                                }
                                DomainEvent::BodyInterfaceExpanded { agent_id, .. } => {
                                    let Some(read) = agents.read(agent_id, ctx)? else {
                                        // Returns the original funded missing-target
                                        // error before any dynamic graph preparation.
                                        agents.contribute_body_scalars(
                                            agent_id,
                                            BodyScalarChange::Touch,
                                            time,
                                            ctx,
                                        )?;
                                        return Err(PagedActionError::Invalid(
                                            "body target disappeared",
                                        ));
                                    };
                                    match ctx.prepare_tick_body_interface_expansion(
                                        read.body_state(),
                                        body,
                                        maximum,
                                    )? {
                                        Ok(state) => agents
                                            .contribute_body_state(agent_id, state, time, ctx)?,
                                        Err(reason) => super::expand_actions::reject_consumption(
                                            agent_id, reason, maximum, ctx,
                                        )?,
                                    }
                                }
                                _ => {
                                    return Err(PagedActionError::Invalid(
                                        "body publication domain",
                                    ));
                                }
                            }
                            agents.route_mailbox_data(body, maximum, ctx)?;
                            Ok(())
                        })
                    })
                })
            },
            |_, _| {
                plan.borrow_mut()
                    .take()
                    .expect("prepared body materials")
                    .apply();
                Ok(())
            },
        );
        self.commands.stage = Some(stage);
        result
    }
}

#[cfg(test)]
#[path = "paged_tick_body_publication_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "paged_tick_expand_publication_tests.rs"]
mod expansion_tests;

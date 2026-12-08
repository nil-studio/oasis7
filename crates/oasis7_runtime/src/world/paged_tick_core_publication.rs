//! Private CoreActor publication segment of the complete tick under construction.
//! Any failure aborts the enclosing Frame; no partial Ready API is provided.
use super::{TickFrame, core_actions::OwnedCoreActorBody, core_era};
use crate::world::{module_runtime::ModuleSelectionSources, paged_actions::PagedActionError};
use crate::{DomainEvent, WorldEventBody};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// The complete dispatcher supplies its actual post-Rule body. Module
    /// sources come from this same Frame; this does not establish eligibility.
    pub(super) fn publish_core_actor_body(
        &mut self,
        body: OwnedCoreActorBody,
        action_id: u64,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        let body = self.preflight_core_actor_body_owned(body, maximum)?;
        self.publish_preflighted_core_actor_body(body, action_id, maximum)
    }

    pub(super) fn publish_preflighted_core_actor_body(
        &mut self,
        body: super::core_preflight::PreflightedCoreActorBody,
        action_id: u64,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        let event = self.wrap_preflighted_core_actor_event(body, action_id, maximum)?;
        let Some(mut stage) = self.commands.stage.take() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid("core publication Stage missing"))
                    })
                })
            });
        };
        let control = self.control;
        let time = self.clock.time();
        let sources = ModuleSelectionSources {
            modules: self.modules.view(),
        };
        let agents = &mut self.agents;
        let materials = &mut self.materials;
        // These are private Frame deltas, not canonical World installation.
        // A failed precheck or later capacity admission poisons the actual
        // transaction; all these deltas must then be discarded with the Frame.
        let result = stage.append_indexed_core_actor_event_using(
            control,
            action_id,
            event,
            |stage, event| {
                core_era::precheck_m1_storage_movement_era(stage, control, event, sources)?;
                let WorldEventBody::Domain(body) = &event.body else {
                    return Err(PagedActionError::Invalid("core publication body"));
                };
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            materials.normalize_core_body(body, maximum, ctx)?;
                            match body {
                                DomainEvent::AgentRegistered { agent_id, pos, .. } => agents
                                    .contribute_registration(agent_id, *pos, time, maximum, ctx)?,
                                DomainEvent::AgentMoved { agent_id, to, .. } => {
                                    agents.contribute_move(agent_id, *to, time, ctx)?
                                }
                                DomainEvent::ActionRejected { .. } => {}
                                _ => {
                                    return Err(PagedActionError::Invalid(
                                        "core publication domain",
                                    ));
                                }
                            }
                            // The registration candidate now exists, so its own
                            // registration event is routed to the new logical cell.
                            agents.route_mailbox_data(body, maximum, ctx)?;
                            Ok(())
                        })
                    })
                })
            },
            |stage, body| {
                if let WorldEventBody::Domain(DomainEvent::AgentRegistered { agent_id, .. }) = body
                {
                    stage.invalidate_indexed_runtime_resource_patch(control, agent_id)?;
                }
                Ok(())
            },
        );
        self.commands.stage = Some(stage);
        result
    }
}

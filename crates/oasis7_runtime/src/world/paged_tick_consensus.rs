//! TickFrame TC tail using the same paid builder and original validator.
use super::*;
use crate::world::effect_event_stage::consensus;
use crate::world::paged_actions::effects::stage_error;

pub(super) use consensus::PaidTickConsensusPublication as PreparedTickConsensus;

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Called at the original TC boundary, before cognition can emit more rows.
    pub(super) fn prepare_tick_consensus(
        &self,
        maximum_projection: usize,
    ) -> Result<PreparedTickConsensus, PagedActionError> {
        let Some(stage) = self.commands.stage.as_ref() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid("tick consensus Stage missing"))
                    })
                })
            });
        };
        stage.check_indexed_control(self.control)?;
        stage.indexed_published_event_count(self.control)?;
        let world = &self.owner.state().world;
        let root = state_root::prefix_state_root(
            world,
            stage,
            state_root::TickRootRows {
                agents: &self.agents,
                materials: &self.materials,
                factories: &self.factories,
                modules: &self.modules,
                governance: &self.governance,
                maximum_projection,
            },
            self.clock,
            self.control,
        )?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !root.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("tick consensus root pool"));
                    }
                    let scan_events = stage.prefix_journal_len().map_err(|error| {
                        stage_error(crate::world::effect_event_stage::StageError::World(error))
                    })?;
                    let events = stage.retained_event_prefix().map_err(|error| {
                        stage_error(crate::world::effect_event_stage::StageError::World(error))
                    })?;
                    let memory = ctx.memory_budget().clone();
                    consensus::prepare_tick_publication(
                        world,
                        consensus::Inputs {
                            tick: self.clock.time(),
                            events: events.filter(|event| event.time == self.clock.time()),
                            scan_events,
                            state_root: root.as_str(),
                        },
                        &memory,
                        ctx,
                    )
                    .map_err(stage_error)
                })
            })
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_consensus_frame_tests.rs"]
mod tests;

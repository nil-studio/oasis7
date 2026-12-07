//! Actual ordinary tick prologue: whole body batch, whole publication, then routes.
//! This private Frame operation has no standalone execution/Ready API.
use super::event_route::{
    EventRouteFailure, EventRouteRequest, EventRouteSources, run_event_route,
};
use super::{FactoryPrologueState, TickFrame};
use crate::world::capability_authorization_command_stage::{
    RawCommandWorker, module_target::PaidModuleSources,
};
use crate::world::module_runtime::ModuleSelectionSources;
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// The complete ordinary driver calls this once immediately after clock
    /// construction and before its first front. Recovery/resume is separate.
    pub(super) fn run_factory_depreciation_prologue(
        &mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, EventRouteFailure> {
        let pending =
            matches!(self.factory_prologue, FactoryPrologueState::Pending) && !self.front_started;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !pending {
                        return Err(PagedActionError::Invalid(
                            "factory prologue already started",
                        ));
                    }
                    Ok(())
                })
            })
        })?;
        self.factory_prologue = FactoryPrologueState::Running;
        let result = self.run_factory_prologue_inner(worker, maximum);
        if result.is_ok() {
            self.factory_prologue = FactoryPrologueState::Complete;
        } else {
            let _ = self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err::<(), PagedActionError>(PagedActionError::Invalid(
                            "factory prologue aborted",
                        ))
                    })
                })
            });
        }
        result
    }

    fn run_factory_prologue_inner(
        &mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, EventRouteFailure> {
        let control = self.control;
        let Some(stage) = self.commands.stage.as_ref() else {
            return Err(PagedActionError::Invalid("factory prologue Stage missing").into());
        };
        let start = stage.indexed_published_event_count(control)?;
        let batch = self.prepare_factory_depreciation_batch(maximum)?;
        batch.consume_all(|body| {
            self.publish_factory_depreciation_body(body, maximum)
                .map(|_| ())
        })?;
        // Fix the original complete batch range before any route appends its
        // module suffix. Never follow a dynamically growing event count.
        let end = self
            .commands
            .stage
            .as_ref()
            .expect("factory publication restores Stage")
            .indexed_published_event_count(control)?;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let visits = end
                        .checked_sub(start)
                        .and_then(|n| n.checked_add(1))
                        .ok_or(PagedActionError::Invalid("factory prologue event range"))?;
                    ctx.charge_work(visits as u64, 0)?;
                    Ok::<_, PagedActionError>(())
                })
            })
        })?;
        let mut stage = self
            .commands
            .stage
            .take()
            .expect("checked factory prologue Stage");
        let agents = &self.agents;
        let world = &self.owner.state().world;
        // These immutable registry/config sources are the actual owner at the
        // clock-after/before-front prologue. No action/module installation has
        // run yet. Later whole-tick routes must use their own latest sources.
        let read_stock = |id: &str| {
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| agents.resources(id, ctx)))
        };
        let sources = EventRouteSources {
            selection: ModuleSelectionSources {
                registry: &world.module_registry,
                instances: &world.state.module_instances,
                installed_targets: &world.state.installed_module_targets,
            },
            modules: PaidModuleSources {
                registry: &world.module_registry,
                world_manifest: &world.manifest,
                artifacts: &world.module_artifact_bytes,
                artifact_owners: &world.state.module_artifact_owners,
                capabilities: world.capabilities(),
                policies: world.policies(),
                treasury: &world.state.resources,
                read_stock: &read_stock,
            },
        };
        let result = (|| {
            let mut invoked = 0usize;
            for index in start..end {
                let source = stage.clone_indexed_published_event(control, index, maximum)?;
                let count = run_event_route(
                    &mut stage,
                    control,
                    &sources,
                    EventRouteRequest {
                        source,
                        product_validation_event_id_era: None,
                        maximum,
                    },
                    worker,
                )?;
                invoked = invoked
                    .checked_add(count)
                    .ok_or(PagedActionError::Invalid("factory route count"))?;
            }
            Ok(invoked)
        })();
        self.commands.stage = Some(stage);
        result
    }
}

#[cfg(test)]
#[path = "paged_tick_factory_prologue_tests.rs"]
mod tests;

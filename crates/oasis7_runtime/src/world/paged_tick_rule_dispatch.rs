//! Actual Frame consumers of ordinary PreAction and PostAction. Admission and economy
//! resolution precede this call; final Modify, movement, fees and publication
//! remain ordered by the enclosing complete driver.
use super::rule_phase::{PaidRuleOutcome, RulePhaseFailure, RulePhaseSources, run_rule_phases};
use super::{FrontData, TickFrame};
use crate::world::capability_authorization_command_stage::{
    RawCommandWorker, module_target::PaidModuleSources,
};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::OwnedTickEnvelope;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn run_front_rule_phases(
        &mut self,
        front: &FrontData,
        economy_resolution: Option<&OwnedTickEnvelope>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<PaidRuleOutcome, RulePhaseFailure> {
        let control = self.control;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, 0)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || economy_resolution
                            .is_some_and(|value| !value.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("front Rule source pool"));
                    }
                    if economy_resolution
                        .is_some_and(|value| value.envelope().id != front.original.id)
                    {
                        return Err(PagedActionError::Invalid("front Rule original identity"));
                    }
                    Ok(())
                })
            })
        })?;
        let envelope = economy_resolution.map_or(&*front.original, OwnedTickEnvelope::envelope);
        let manifest =
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| self.governance.manifest(ctx)))?;
        let agents = &self.agents;
        let read_stock = |id: &str| {
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| agents.resources(id, ctx)))
        };
        let base = &self.owner.state().world;
        let sources = RulePhaseSources {
            modules: PaidModuleSources {
                modules: self.modules.view(),
                world_manifest: manifest,
                // These are immutable configuration on the actual owner. The
                // ordinary event reducers do not call its configuration setters.
                capabilities: &base.capabilities,
                policies: &base.policies,
                // The Stage overlays its actual accepted treasury/agent patches;
                // current registration existence and initial stock come above.
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
        };
        let Some(stage) = self.commands.stage.as_mut() else {
            return control
                .with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|_| {
                            Err::<PaidRuleOutcome, _>(PagedActionError::Invalid(
                                "front Rule Stage missing",
                            ))
                        })
                    })
                })
                .map_err(Into::into);
        };
        run_rule_phases(stage, control, &sources, envelope, worker, maximum)
    }

    /// The complete driver captures this actual published index before any
    /// followup suffix changes its logical "last event". None preserves the
    /// original runtime-module branch's lack of a PostAction result event.
    pub(super) fn run_front_post_action(
        &mut self,
        front: &FrontData,
        final_action: Option<&OwnedTickEnvelope>,
        result_index: Option<usize>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, RulePhaseFailure> {
        let control = self.control;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, 0)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || final_action.is_some_and(|value| !value.uses_budget(ctx.memory_budget()))
                        || final_action
                            .is_some_and(|value| value.envelope().id != front.original.id)
                    {
                        return Err(PagedActionError::Invalid(
                            "PostAction front source/identity",
                        ));
                    }
                    Ok(())
                })
            })
        })?;
        let Some(stage) = self.commands.stage.as_ref() else {
            return control
                .with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|_| {
                            Err::<usize, _>(PagedActionError::Invalid("PostAction Stage missing"))
                        })
                    })
                })
                .map_err(Into::into);
        };
        // End the Stage borrow with a real paid snapshot, before any route can
        // append/reallocate its suffix. The original published graph stays paid.
        let result = result_index
            .map(|index| stage.clone_indexed_published_event(control, index, maximum))
            .transpose()?;
        if result.as_ref().is_some_and(|event| {
            event.value().caused_by != Some(crate::CausedBy::Action(front.original.id))
        }) {
            return control
                .with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|_| {
                            Err::<usize, _>(PagedActionError::Invalid(
                                "PostAction result original identity",
                            ))
                        })
                    })
                })
                .map_err(Into::into);
        }
        let envelope = final_action.map_or(&*front.original, OwnedTickEnvelope::envelope);
        let manifest =
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| self.governance.manifest(ctx)))?;
        let agents = &self.agents;
        let read_stock = |id: &str| {
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| agents.resources(id, ctx)))
        };
        let base = &self.owner.state().world;
        let sources = RulePhaseSources {
            modules: PaidModuleSources {
                modules: self.modules.view(),
                world_manifest: manifest,
                capabilities: &base.capabilities,
                policies: &base.policies,
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
        };
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("checked PostAction Stage");
        super::post_action::run_post_action_action_route(
            stage,
            control,
            &sources,
            super::rule_phase::PostActionRouteRequest {
                envelope,
                result_event: result.as_ref().map(|event| event.value()),
                maximum,
            },
            worker,
        )
    }
}

#[cfg(test)]
#[path = "paged_tick_rule_dispatch_tests.rs"]
mod tests;

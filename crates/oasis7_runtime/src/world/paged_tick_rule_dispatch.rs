//! The actual Frame consumer of the ordinary Rule pass. Admission and economy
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
}

#[cfg(test)]
#[path = "paged_tick_rule_dispatch_tests.rs"]
mod tests;

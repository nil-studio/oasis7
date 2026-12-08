//! Latest original world manifest for the private ordinary-tick candidate.
//!
//! This row is DATA only. It neither admits a proposal nor authorizes applying
//! a manifest or publishing a lifecycle event.
use crate::world::{World, paged_actions::PagedActionError};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{ControlPageContext, OwnedTickWorldManifest};
use oasis7_world_state::manifest::Manifest;

pub(super) struct GovernanceRows<'a> {
    base: &'a World,
    manifest: Option<OwnedTickWorldManifest>,
    memory: MemoryBudget,
}

impl<'a> GovernanceRows<'a> {
    pub(super) fn new<C: FnMut() -> bool>(
        base: &'a World,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            Ok(Self {
                base,
                manifest: None,
                memory: ctx.memory_budget().clone(),
            })
        })
    }

    pub(super) fn projection_base_matches(&self, base: &World) -> bool {
        std::ptr::eq(self.base, base)
    }

    pub(super) fn manifest<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&Manifest, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // Pay before checking the captured pool or reading the row slot.
            ctx.charge_work(1, 0)?;
            let budget = ctx.memory_budget();
            if !self.memory.same_pool(budget) {
                return Err(PagedActionError::Invalid("tick governance source pool"));
            }
            if let Some(manifest) = &self.manifest {
                if !manifest.uses_budget(budget) {
                    return Err(PagedActionError::Invalid(
                        "tick governance manifest owner pool",
                    ));
                }
                Ok(manifest.value())
            } else {
                Ok(self.base.manifest())
            }
        })
    }

    pub(super) fn contribute_manifest<C: FnMut() -> bool>(
        &mut self,
        manifest: OwnedTickWorldManifest,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // Pay before checking pools or inspecting either owner slot.
            ctx.charge_work(1, 0)?;
            let budget = ctx.memory_budget();
            if !self.memory.same_pool(budget) {
                return Err(PagedActionError::Invalid("tick governance source pool"));
            }
            if !manifest.uses_budget(budget) {
                return Err(PagedActionError::Invalid(
                    "tick governance manifest owner pool",
                ));
            }

            if let Some(previous) = &self.manifest {
                if !previous.uses_budget(budget) {
                    return Err(PagedActionError::Invalid(
                        "tick governance previous manifest pool",
                    ));
                }
                // The old graph remains funded through this physical drop.
                ctx.visit_tick_world_manifest_drop_source(previous.value(), 0)?;
            }

            // The opaque owner declares its value before its fee, so dropping
            // the replaced owner releases the fee only after its graph dies.
            let previous = self.manifest.replace(manifest);
            drop(previous);
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_governance_rows_tests.rs"]
mod tests;

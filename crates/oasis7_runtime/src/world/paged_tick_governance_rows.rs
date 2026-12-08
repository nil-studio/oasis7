//! Latest original world manifest for the private ordinary-tick candidate.
//!
//! This row is DATA only. It neither admits a proposal nor authorizes applying
//! a manifest or publishing a lifecycle event.
use crate::world::{World, paged_actions::PagedActionError};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, OwnedTickProposal, OwnedTickWorldManifest,
};
use oasis7_world_state::manifest::Manifest;
use std::{collections::BTreeMap, mem::size_of};

pub(super) struct GovernanceRows<'a> {
    base: &'a World,
    manifest: Option<OwnedTickWorldManifest>,
    proposals: BTreeMap<crate::ProposalId, OwnedTickProposal>,
    proposal_nodes: Option<MemoryReservation>,
    next_proposal_id: crate::ProposalId,
    next_proposal_id_era: u64,
    memory: MemoryBudget,
}

impl<'a> GovernanceRows<'a> {
    pub(super) fn new<C: FnMut() -> bool>(
        base: &'a World,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(
                1,
                (size_of::<crate::ProposalId>() + size_of::<u64>()) as u64,
            )?;
            Ok(Self {
                base,
                manifest: None,
                proposals: BTreeMap::new(),
                proposal_nodes: None,
                next_proposal_id: base.next_proposal_id,
                next_proposal_id_era: base.next_proposal_id_era,
                memory: ctx.memory_budget().clone(),
            })
        })
    }

    pub(super) fn projection_base_matches(&self, base: &World) -> bool {
        std::ptr::eq(self.base, base)
    }

    fn check_proposal_pool<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(
            1,
            (size_of::<MemoryBudget>()
                + size_of::<Option<MemoryReservation>>()
                + 2 * size_of::<BTreeMap<crate::ProposalId, OwnedTickProposal>>())
                as u64,
        )?;
        if !self.memory.same_pool(ctx.memory_budget())
            || self
                .proposal_nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("tick proposal source pool"));
        }
        Ok(())
    }

    pub(super) fn proposal<C: FnMut() -> bool>(
        &self,
        id: crate::ProposalId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&crate::Proposal>, PagedActionError> {
        ctx.contribute(|ctx| {
            self.check_proposal_pool(ctx)?;
            // Both sparse and original maps have numeric keys. Pay for both
            // possible searches before either lookup; embedded IDs are DATA.
            let entries = self.proposals.len().max(self.base.proposals.len()).max(1);
            let probes = (usize::BITS - entries.leading_zeros()) as u64 * 24;
            ctx.charge_work(probes, probes * (2 * size_of::<crate::ProposalId>()) as u64)?;
            match self.proposals.get(&id) {
                Some(owner) => {
                    if !owner.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("tick proposal owner pool"));
                    }
                    Ok(Some(owner.value()))
                }
                None => Ok(self.base.proposals.get(&id)),
            }
        })
    }

    pub(super) fn proposal_allocator<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(crate::ProposalId, u64), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check_proposal_pool(ctx)?;
            ctx.charge_work(
                1,
                (size_of::<crate::ProposalId>() + size_of::<u64>()) as u64,
            )?;
            Ok((self.next_proposal_id, self.next_proposal_id_era))
        })
    }

    pub(super) fn contribute_proposal<C: FnMut() -> bool>(
        &mut self,
        id: crate::ProposalId,
        proposal: OwnedTickProposal,
        allocator: Option<crate::world::governance_proposal_transition::ProposalAllocatorUpdate>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check_proposal_pool(ctx)?;
            if !proposal.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick proposal incoming pool"));
            }
            let entries = self
                .proposals
                .len()
                .checked_add(1)
                .ok_or(PagedActionError::Invalid("tick proposal tree size"))?;
            let probes = (usize::BITS - entries.leading_zeros()) as u64 * 36;
            ctx.charge_work(probes, probes * (2 * size_of::<crate::ProposalId>()) as u64)?;
            let count = self.proposals.len() + usize::from(!self.proposals.contains_key(&id));
            let bytes = oasis7_proto::memory_budget::requested_btree_bytes::<
                crate::ProposalId,
                OwnedTickProposal,
            >(count)
            .ok_or(PagedActionError::Invalid("tick proposal tree allocation"))?;
            let retained = self
                .proposal_nodes
                .as_ref()
                .map_or(0, MemoryReservation::bytes);
            // Drop-source work is fallible and precedes every private mutation.
            if let Some(previous) = self.proposals.get(&id) {
                if !previous.uses_budget(ctx.memory_budget()) {
                    return Err(PagedActionError::Invalid("tick proposal previous pool"));
                }
                ctx.visit_tick_proposal_drop_source(previous.value(), 0)?;
            }
            if bytes > retained {
                let mut added = ctx
                    .memory_budget()
                    .reserve(bytes - retained, MemoryClass::Ordinary)?;
                if let Some(fee) = &mut self.proposal_nodes {
                    fee.merge(&mut added).map_err(PagedActionError::Invalid)?;
                } else {
                    self.proposal_nodes = Some(added);
                }
            }
            // The original reducer indexes by the event key and preserves all
            // fields of an existing value, including its embedded ID.
            drop(self.proposals.insert(id, proposal));
            if let Some(allocator) = allocator {
                self.next_proposal_id = allocator.next_proposal_id;
                self.next_proposal_id_era = allocator.next_proposal_id_era;
            }
            Ok(())
        })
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

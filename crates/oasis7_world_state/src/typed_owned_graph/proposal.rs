//! Complete paid proposal DATA; no proposal admission or governance authority.
use super::*;

/// Complete original value; graph is destroyed before its actual fee.
pub struct OwnedTickProposal {
    value: Option<crate::governance::Proposal>,
    fee: MemoryReservation,
}
impl OwnedTickProposal {
    pub fn value(&self) -> &crate::governance::Proposal {
        self.value.as_ref().expect("owned proposal")
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    /// Only an unread empty prepared slot; all checks precede the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut Option<crate::governance::Proposal>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        if slot.is_some() {
            return Err(ControlPageError::Invalid("proposal destination not empty"));
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value.take();
        Ok(())
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn clone_tick_proposal_graph(
        &mut self,
        source: &crate::governance::Proposal,
        maximum: usize,
    ) -> Result<OwnedTickProposal> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::governance::Proposal>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickProposal {
                value: Some(source.clone()),
                fee,
            })
        })
    }
    pub fn construct_tick_proposal(
        &mut self,
        parts: ProposalParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickProposal> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::governance::Proposal>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickProposal {
                value: Some(parts.build()),
                fee,
            })
        })
    }
    /// Visits actual retained storage only, never reserves an unknown source.
    pub fn visit_tick_proposal_drop_source(
        &mut self,
        source: &crate::governance::Proposal,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<true, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "proposal_tests.rs"]
mod tests;

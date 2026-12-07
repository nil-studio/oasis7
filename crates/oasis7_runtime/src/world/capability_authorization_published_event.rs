//! Metered reads of the actual indexed Stage's already published event prefix.
//! Returned event graphs are DATA, not module-selection or execution authority.
use super::{IndexedCommandControl, IndexedJournalView, TrustedCommandStage};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_world_state::control_page_cbor::OwnedTickEvent;

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn indexed_published_event_count<R, W, C>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<usize, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.check_indexed_control(control)?;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(2, 0)?;
                    if matches!(self.indexed_journal_view, IndexedJournalView::Route { .. }) {
                        return Err(PagedActionError::Invalid(
                            "published events during unfinished route",
                        ));
                    }
                    Ok(self.events.len())
                })
            })
        })
    }

    /// Clone from an actual published slot while holding its original fee.
    /// The caller ends this Stage borrow before executing a route that may
    /// append/reallocate the Stage suffix. No raw Vec or source fee escapes.
    pub(in crate::world) fn clone_indexed_published_event<R, W, C>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        index: usize,
        maximum: usize,
    ) -> Result<OwnedTickEvent, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.check_indexed_control(control)?;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(5, 0)?;
                    if matches!(self.indexed_journal_view, IndexedJournalView::Route { .. }) {
                        return Err(PagedActionError::Invalid(
                            "published events during unfinished route",
                        ));
                    }
                    if !self
                        .indexed_allocations
                        .as_ref()
                        .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                        || !self
                            .indexed_event_fee
                            .as_ref()
                            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("published event source pool"));
                    }
                    let event = self
                        .events
                        .get(index)
                        .ok_or(PagedActionError::Invalid("published event index"))?;
                    Ok(ctx.clone_tick_event_graph(event, maximum)?)
                })
            })
        })
    }
}

#[cfg(test)]
#[path = "capability_authorization_published_event_tests.rs"]
mod tests;

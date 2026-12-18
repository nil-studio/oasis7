//! Bounded snapshots of already appended private events for a later module route.
use super::{CommandControl, CommandEffectBackend, IndexedCommandControl, TrustedCommandStage};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, OwnedTickEvent};

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn private_event_count(&self) -> usize {
        self.events.len()
    }

    pub(in crate::world) fn clone_private_tick_event<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        index: usize,
        maximum: usize,
    ) -> Result<OwnedTickEvent, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.with_private_tick_event(io, index, |event, ctx| {
            Ok(ctx.clone_tick_event_graph(event, maximum)?)
        })
    }

    pub(in crate::world) fn with_private_tick_event<R, W, C, T>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        index: usize,
        consume: impl FnOnce(
            &crate::WorldEvent,
            &mut ControlPageContext<'_, C>,
        ) -> Result<T, PagedActionError>,
    ) -> Result<T, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(5, 0)?;
                    if !same
                        || !self
                            .indexed_allocations
                            .as_ref()
                            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                        || !self
                            .indexed_event_fee
                            .as_ref()
                            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("private Tick event source pool"));
                    }
                    let original = self
                        .events
                        .get(index)
                        .ok_or(PagedActionError::Invalid("private Tick event index"))?;
                    consume(original, ctx)
                })
            })
        })
    }
}

impl TrustedCommandStage<'_> {
    /// Lend all new originals, including those beyond the retained journal window.
    /// The caller cannot bring its own event collection into a paid batch.
    pub(in crate::world) fn private_batch_events<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<&[crate::WorldEvent], PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        io.with_io(|tx,_,_,ctx|tx.contribute(|_|ctx.contribute(|ctx|{
            ctx.charge_work(4,0)?;
            if !matches!(self.control,CommandControl::Indexed(actual) if std::ptr::addr_eq(actual,io as &dyn CommandEffectBackend))
                ||!self.indexed_allocations.as_ref().is_some_and(|fee|fee.uses_budget(ctx.memory_budget()))
                ||(!self.events.is_empty()&&!self.indexed_event_fee.as_ref().is_some_and(|fee|fee.uses_budget(ctx.memory_budget())))
            {return Err(PagedActionError::Invalid("private original batch source"))}
            Ok(self.events.as_slice())
        })))
    }
}

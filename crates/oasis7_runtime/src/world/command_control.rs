//! Closed Hot/indexed control storage for one trusted-command preparation.
use super::*;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, EffectAppendResult, EffectOwnerMetadata,
    append_indexed_effect, contains_indexed_effect_reference, read_effect_owner_metadata,
};
use std::cell::RefCell;
#[path = "command_links.rs"]
mod links;
mod sealed {
    pub trait Sealed {}
}
pub(in crate::world) trait CommandEffectBackend: sealed::Sealed {
    fn push_effect(&self, intent: &EffectIntent) -> Result<(), WorldError>;
    fn contains_identity(&self, reference: &str) -> Result<bool, WorldError>;
    fn charge_work_at_depth(&self, visits: u64, bytes: u64, depth: usize)
    -> Result<(), WorldError>;
    fn reserve_owned(&self, bytes: usize) -> Result<MemoryReservation, WorldError>;
    fn json_clone_allocation(&self, value: &JsonValue, depth: usize) -> Result<usize, WorldError>;
    fn retain_world_error(&self, error: WorldError, fee: MemoryReservation) -> WorldError;
    fn reject_legacy_path(&self) -> WorldError;
}
struct CommandIo<'a, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    tx: &'a mut ExecutionTransaction<'tx, R>,
    source: &'a R,
    sink: &'a mut W,
    ctx: &'a mut ControlPageContext<'ctx, C>,
}
pub(in crate::world) struct IndexedCommandControl<'a, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    io: RefCell<CommandIo<'a, 'tx, 'ctx, R, W, C>>,
    metadata: RefCell<EffectOwnerMetadata>,
    failure: RefCell<Option<ControlPageError>>,
    owned_failure: RefCell<Option<(WorldError, MemoryReservation)>>,
    maximum: usize,
    maximum_original: usize,
}
impl<'a, 'tx, 'ctx, R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    IndexedCommandControl<'a, 'tx, 'ctx, R, W, C>
{
    pub(in crate::world) fn current_effect_metadata(&self) -> EffectOwnerMetadata {
        *self.metadata.borrow()
    }
    pub(in crate::world) fn new(
        tx: &'a mut ExecutionTransaction<'tx, R>,
        source: &'a R,
        sink: &'a mut W,
        ctx: &'a mut ControlPageContext<'ctx, C>,
        maximum: usize,
        maximum_original: usize,
    ) -> Result<Self, ControlPageError> {
        let metadata = read_effect_owner_metadata(tx, source, ctx)?;
        Ok(Self {
            io: RefCell::new(CommandIo {
                tx,
                source,
                sink,
                ctx,
            }),
            metadata: RefCell::new(metadata),
            failure: RefCell::new(None),
            owned_failure: RefCell::new(None),
            maximum,
            maximum_original,
        })
    }
    /// Temporary access to this exact context/prefix; no second holder or work reset.
    pub(in crate::world) fn with_io<T>(
        &self,
        f: impl FnOnce(
            &mut ExecutionTransaction<'tx, R>,
            &R,
            &mut W,
            &mut ControlPageContext<'ctx, C>,
        ) -> T,
    ) -> T {
        let mut io = self.io.borrow_mut();
        let CommandIo {
            tx,
            source,
            sink,
            ctx,
        } = &mut *io;
        f(tx, *source, sink, ctx)
    }
    pub(in crate::world) fn with_control<T>(
        &self,
        f: impl FnOnce(
            &mut ExecutionTransaction<'tx, R>,
            &R,
            &mut W,
            &mut ControlPageContext<'ctx, C>,
        ) -> Result<T, ControlPageError>,
    ) -> Result<T, ControlPageError> {
        self.with_io(|tx, source, sink, ctx| {
            tx.contribute(|tx| ctx.contribute(|ctx| f(tx, source, sink, ctx)))
        })
    }
    pub(in crate::world) fn record<T>(
        &self,
        result: Result<T, ControlPageError>,
    ) -> Result<T, WorldError> {
        result.map_err(|error| {
            let mut failure = self.failure.borrow_mut();
            if failure.is_none() && self.owned_failure.borrow().is_none() {
                *failure = Some(error);
            }
            WorldError::JournalMismatch
        })
    }
    /// The outer contribution must prefer this cause over its no-heap marker.
    pub(in crate::world) fn has_failure(&self) -> bool {
        self.failure.borrow().is_some() || self.owned_failure.borrow().is_some()
    }
    pub(in crate::world) fn take_failure(&self) -> Option<ControlPageError> {
        self.failure.borrow_mut().take()
    }
    pub(in crate::world) fn take_owned_failure(&self) -> Option<(WorldError, MemoryReservation)> {
        self.owned_failure.borrow_mut().take()
    }
    fn store_world_error(&self, error: WorldError, fee: MemoryReservation) -> WorldError {
        if !self.with_io(|_, _, _, ctx| fee.uses_budget(ctx.memory_budget())) {
            drop(error);
            drop(fee);
            let result: Result<(), ControlPageError> = self
                .with_control(|_, _, _, _| Err(ControlPageError::Invalid("command error pool")));
            let _ = self.record(result);
            return WorldError::JournalMismatch;
        }
        if self.failure.borrow().is_none() && self.owned_failure.borrow().is_none() {
            *self.owned_failure.borrow_mut() = Some((error, fee));
        } else {
            drop(error);
            drop(fee);
        }
        let _: Result<(), ControlPageError> =
            self.with_control(|_, _, _, _| Err(ControlPageError::Invalid("paid command failed")));
        WorldError::JournalMismatch
    }
    pub(in crate::world) fn finish(
        self,
        next_id: u64,
        era: u64,
    ) -> Result<EffectOwnerMetadata, ControlPageError> {
        if self.owned_failure.borrow().is_some() {
            return Err(ControlPageError::Poisoned);
        }
        if let Some(error) = self.failure.into_inner() {
            return Err(error);
        }
        if self.io.borrow().ctx.is_poisoned() {
            return Err(ControlPageError::Poisoned);
        }
        let mut metadata = self.metadata.into_inner();
        metadata.next_id = next_id;
        metadata.era = era;
        Ok(metadata)
    }
}
impl<R: MerkleNodeReader, W, C> sealed::Sealed for IndexedCommandControl<'_, '_, '_, R, W, C> {}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    CommandEffectBackend for IndexedCommandControl<'_, '_, '_, R, W, C>
{
    fn push_effect(&self, intent: &EffectIntent) -> Result<(), WorldError> {
        let result = self.with_control(|tx, source, sink, ctx| {
            ctx.contribute(|ctx| {
                match append_indexed_effect(
                    tx,
                    source,
                    sink,
                    ctx,
                    intent,
                    self.maximum,
                    self.maximum_original,
                )? {
                    EffectAppendResult::ProtectedFull => Err(ValueTreeError::ResourceLimited(
                        "command effect queue protected",
                    )
                    .into()),
                    EffectAppendResult::Appended { evicted } => {
                        let mut metadata = self.metadata.borrow_mut();
                        metadata.pending_evicted = metadata.pending_evicted.saturating_add(evicted);
                        Ok(())
                    }
                }
            })
        });
        self.record(result)
    }
    fn contains_identity(&self, reference: &str) -> Result<bool, WorldError> {
        self.record(self.with_control(|tx, source, sink, ctx| {
            contains_indexed_effect_reference(
                tx,
                source,
                sink,
                ctx,
                reference,
                self.maximum_original,
            )
        }))
    }
    fn charge_work_at_depth(
        &self,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<(), WorldError> {
        self.record(
            self.with_control(|_, _, _, ctx| ctx.charge_work_at_depth(visits, bytes, depth)),
        )
    }
    fn reserve_owned(&self, bytes: usize) -> Result<MemoryReservation, WorldError> {
        self.record(self.with_control(|_, _, _, ctx| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                Ok::<_, ControlPageError>(
                    ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?,
                )
            })
        }))
    }
    fn json_clone_allocation(&self, value: &JsonValue, depth: usize) -> Result<usize, WorldError> {
        self.record(self.with_control(|_, _, _, ctx| {
            use crate::world::effect_event_stage::{EffectEventStage, StageError};
            EffectEventStage::json_clone_allocation(value, depth, ctx).map_err(
                |error| match error {
                    StageError::Control(error) => error,
                    StageError::Memory(error) => error.into(),
                    StageError::Invalid(reason) => ControlPageError::Invalid(reason),
                    // The concrete JSON allocator has no business-error branch.
                    // Unknown future failures cannot become an admission success.
                    other => {
                        drop(other);
                        ControlPageError::Invalid("unexpected JSON allocation failure")
                    }
                },
            )
        }))
    }
    fn retain_world_error(&self, error: WorldError, fee: MemoryReservation) -> WorldError {
        self.store_world_error(error, fee)
    }
    fn reject_legacy_path(&self) -> WorldError {
        let result: Result<(), ControlPageError> = self.with_control(|_, _, _, _| {
            Err(ControlPageError::Invalid("indexed command legacy path"))
        });
        let _ = self.record(result);
        WorldError::JournalMismatch
    }
}

pub(super) enum CommandControl<'a> {
    Hot(HotControlProjection<'a>),
    Indexed(&'a dyn CommandEffectBackend),
}
impl<'a> CommandControl<'a> {
    pub(super) fn hot(base: &'a World) -> Self {
        Self::Hot(HotControlProjection::new(base))
    }
    pub(super) fn indexed(backend: &'a dyn CommandEffectBackend) -> Self {
        Self::Indexed(backend)
    }
    pub(super) fn require_hot(&self) -> Result<(), WorldError> {
        match self {
            Self::Hot(_) => Ok(()),
            Self::Indexed(backend) => Err(backend.reject_legacy_path()),
        }
    }
    pub(super) fn is_indexed(&self) -> bool {
        matches!(self, Self::Indexed(_))
    }
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn hot_effects(&self) -> &VecDeque<EffectIntent> {
        match self {
            Self::Hot(c) => c.effects(),
            Self::Indexed(backend) => {
                let _ = backend.reject_legacy_path();
                panic!("indexed commands must query their actual prefix")
            }
        }
    }
    pub(super) fn contains(&self, reference: &str, base: &World) -> Result<bool, WorldError> {
        match self {
            Self::Hot(c) => Ok(c
                .effects()
                .iter()
                .any(|intent| intent.identity_key() == reference)
                || base.inflight_effects.contains_key(reference)),
            Self::Indexed(c) => c.contains_identity(reference),
        }
    }
    pub(super) fn push_effect(&mut self, intent: &EffectIntent) -> Result<(), WorldError> {
        match self {
            Self::Hot(c) => c.push_effect(intent.clone()),
            Self::Indexed(c) => c.push_effect(intent),
        }
    }
    pub(super) fn finish_hot(self) -> Result<PreparedControlDelta, WorldError> {
        match self {
            Self::Hot(c) => Ok(c.finish()),
            Self::Indexed(backend) => Err(backend.reject_legacy_path()),
        }
    }
}

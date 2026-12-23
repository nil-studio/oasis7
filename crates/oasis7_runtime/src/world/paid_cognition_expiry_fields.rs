//! Stage the two native continuation expiry fields in one private operation.
use super::{
    continuation_writes::{
        ContinuationRewriteWork, PreparedContinuationRewrites, contribute_continuation_rewrites,
        prepare_continuation_rewrites,
    },
    originals::PaidCognitionOriginals,
    paid::ContinuationExpiryBatch,
    scheduler_writes::{
        PreparedSchedulerExpiry,
        overlay::{SchedulerExpiryWork, contribute_scheduler_expiry},
        prepare_scheduler_expiry,
    },
};
use crate::world::{paged_actions::PagedActionError, step_staged_clock::TickClockDelta};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionTransaction, PreparedGuard, RootSetV1},
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_cognition_json_read::CognitionJsonEntryQualificationV1,
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::mem::size_of;

pub(in crate::world) struct PreparedExpiryFields<'a> {
    expiry: ReservedValue<ContinuationExpiryBatch<'a>>,
    continuations: ReservedValue<PreparedContinuationRewrites<'a>>,
    scheduler: Option<ReservedValue<PreparedSchedulerExpiry<'a>>>,
    tick: u64,
    operation: PreparedGuard,
}

pub(in crate::world) fn prepare_expiry_fields<'a, M, C>(
    original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    parent: &RootSetV1,
    transaction: &mut ExecutionTransaction<'_, M>,
    live: &ExecutionFence,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<PreparedExpiryFields<'a>>>, PagedActionError>
where
    M: MerkleNodeReader,
    C: FnMut() -> bool,
{
    transaction.contribute(|tx| {
        ctx.contribute(|ctx| {
            ctx.charge_work(5, 32)?;
            original.raw().validate_read_source(tx, live)?;
            if !tx.uses_budget(ctx.memory_budget()) || !original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(
                    "tick cognition expiry source pool",
                ));
            }
            if ctx.root_digest(parent)? != tx.parent_fence().parent_roots {
                return Err(PagedActionError::Invalid(
                    "tick cognition expiry clock parent",
                ));
            }
            let tick = TickClockDelta::ordinary_after(parent.simulation_tick).time();
            let Some(expiry) = original.prepare_expiry(tick, maximum, ctx)? else {
                return Ok(None);
            };
            let fee = ctx
                .memory_budget()
                .reserve(size_of::<PreparedExpiryFields<'_>>(), MemoryClass::Ordinary)?;
            let continuations = prepare_continuation_rewrites(original, &expiry, maximum, ctx)?;
            let scheduler = prepare_scheduler_expiry(original, &expiry, maximum, ctx)?;
            Ok(Some(fee.retain(PreparedExpiryFields {
                expiry,
                continuations,
                scheduler,
                tick,
                operation: tx.guard(),
            })))
        })
    })
}

pub(in crate::world) struct ExpiryFieldsWork {
    pub(in crate::world) continuations: ContinuationRewriteWork,
    pub(in crate::world) scheduler: SchedulerExpiryWork,
}

pub(in crate::world) struct WrittenExpiryFields<'prepared, 'source> {
    prepared: &'prepared ReservedValue<PreparedExpiryFields<'source>>,
    applied: PreparedGuard,
    continuations: ReservedValue<CognitionJsonEntryQualificationV1>,
    scheduler: Option<ReservedValue<CognitionJsonEntryQualificationV1>>,
}

impl<'prepared, 'source> WrittenExpiryFields<'prepared, 'source> {
    pub(in crate::world) fn continuations(
        &self,
    ) -> &ReservedValue<CognitionJsonEntryQualificationV1> {
        &self.continuations
    }

    pub(in crate::world) fn scheduler(
        &self,
    ) -> Option<&ReservedValue<CognitionJsonEntryQualificationV1>> {
        self.scheduler.as_ref()
    }

    /// Validate at use and lend the original exact batch only inside the
    /// current transaction and Control contribution for the Journal append.
    // dark: #8600
    pub(in crate::world) fn with_journal_source<M, C, T>(
        &self,
        transaction: &mut ExecutionTransaction<'_, M>,
        live: &ExecutionFence,
        ctx: &mut ControlPageContext<'_, C>,
        append: impl FnOnce(
            u64,
            &ReservedValue<ContinuationExpiryBatch<'source>>,
            &mut ExecutionTransaction<'_, M>,
            &mut ControlPageContext<'_, C>,
        ) -> Result<T, PagedActionError>,
    ) -> Result<T, PagedActionError>
    where
        M: MerkleNodeReader,
        C: FnMut() -> bool,
    {
        transaction.contribute(|tx| {
            ctx.contribute(|ctx| {
                ctx.charge_work(5, 0)?;
                tx.validate_read_source_guard(&self.applied, live)?;
                let memory = ctx.memory_budget();
                if !tx.uses_budget(memory)
                    || !self.prepared.uses_budget(memory)
                    || !self.continuations.uses_budget(memory)
                    || self
                        .scheduler
                        .as_ref()
                        .is_some_and(|field| !field.uses_budget(memory))
                {
                    return Err(PagedActionError::Invalid(
                        "tick cognition applied expiry pool",
                    ));
                }
                append(self.prepared.tick, &self.prepared.expiry, tx, ctx)
            })
        })
    }
}

pub(in crate::world) fn contribute_expiry_fields<'prepared, 'source, M, R, E, C, W, D>(
    prepared: &'prepared ReservedValue<PreparedExpiryFields<'source>>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    work: &mut ExpiryFieldsWork,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<WrittenExpiryFields<'prepared, 'source>, WorldFieldOverlayErrorV1>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
{
    let WorldFieldOverlayContextV1 {
        transaction,
        values,
        key_work,
        semantic_bytes,
        record_bytes,
        take_state_error,
        cancelled,
    } = context;
    transaction.contribute(|tx| {
        tx.validate_read_source_guard(&prepared.operation, live)?;
        tx.validate_guard(guard, live)?;
        if values.class != MemoryClass::Ordinary
            || !tx.uses_budget(values.memory)
            || !tx.uses_budget(write.memory)
            || !prepared.uses_budget(values.memory)
        {
            return Err(ValueTreeError::Invalid("tick cognition expiry field pool/class").into());
        }
        let mut current = WorldFieldOverlayContextV1 {
            transaction: tx,
            values: ValueReadContext {
                source: values.source,
                memory: values.memory,
                class: values.class,
                io: &mut *values.io,
            },
            key_work,
            semantic_bytes: *semantic_bytes,
            record_bytes: *record_bytes,
            take_state_error,
            cancelled,
        };
        let continuations = contribute_continuation_rewrites(
            &prepared.continuations,
            &mut current,
            write,
            &mut work.continuations,
            guard,
            live,
        )?;
        let scheduler = if let Some(scheduler) = &prepared.scheduler {
            // The adopted continuation write advances the mutation revision.
            let next = current.transaction.guard();
            Some(contribute_scheduler_expiry(
                scheduler,
                &mut current,
                write,
                &mut work.scheduler,
                &next,
                live,
            )?)
        } else {
            None
        };
        Ok(WrittenExpiryFields {
            prepared,
            applied: current.transaction.guard(),
            continuations,
            scheduler,
        })
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paid_cognition_expiry_fields_tests.rs"]
mod tests;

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
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, PreparedGuard},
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
}

impl<'a> PreparedExpiryFields<'a> {
    pub(in crate::world) fn expiry(&self) -> &ReservedValue<ContinuationExpiryBatch<'a>> {
        &self.expiry
    }
}

pub(in crate::world) fn prepare_expiry_fields<'a, C: FnMut() -> bool>(
    original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    tick: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<PreparedExpiryFields<'a>>>, PagedActionError> {
    ctx.contribute(|ctx| {
        if !original.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid(
                "tick cognition expiry source pool",
            ));
        }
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
        })))
    })
}

pub(in crate::world) struct ExpiryFieldsWork {
    pub(in crate::world) continuations: ContinuationRewriteWork,
    pub(in crate::world) scheduler: SchedulerExpiryWork,
}

pub(in crate::world) struct WrittenExpiryFields {
    pub(in crate::world) continuations: ReservedValue<CognitionJsonEntryQualificationV1>,
    pub(in crate::world) scheduler: Option<ReservedValue<CognitionJsonEntryQualificationV1>>,
}

pub(in crate::world) fn contribute_expiry_fields<M, R, E, C, W, D>(
    prepared: &ReservedValue<PreparedExpiryFields<'_>>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    work: &mut ExpiryFieldsWork,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<WrittenExpiryFields, WorldFieldOverlayErrorV1>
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
            continuations,
            scheduler,
        })
    })
}

#[cfg(test)]
#[path = "paid_cognition_expiry_fields_tests.rs"]
mod tests;

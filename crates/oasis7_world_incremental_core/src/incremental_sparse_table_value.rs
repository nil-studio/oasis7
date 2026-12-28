//! Required singleton (`FieldShape::Value`, key `&()`) extensions for [`SparseTableSchemaV1`].
//!
//! Preserves bit-for-bit identical `Metadata` + `Entry(&())` genesis emission,
//! fixed-root presence authentication, and `required_member`-backed overlay
//! read/CAS mutation semantics without duplicating record-budget or overlay
//! transaction boilerplate across scalar and cursor singleton tables.

use super::{SparseKeyV1, SparseTableSchemaV1, consume_record_budget, read_authenticated_entry_v1};
use crate::{
    incremental_field_member::{
        MemberPayloadRefV1, MemberRecordError, MemberRecordWriteContext, WorldFieldKeyV1,
        write_member_record_v1,
    },
    incremental_field_overlay::{
        WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, finish_single_overlay_record_write,
        poll_combined_cancel, read_ordinary_overlay, required_member,
        validate_ordinary_write_overlay,
    },
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordWriteContext, write_field_metadata_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionWriteV1, PreparedGuard},
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;

/// Extension of [`SparseTableSchemaV1`] for required singleton (`FieldShape::Value`,
/// key `&()`) tables whose entry record must always exist alongside `Metadata`.
pub trait RequiredSparseValueSchemaV1: SparseTableSchemaV1 {
    /// Diagnostic label returned when `Metadata` is present on a fixed root
    /// but the required `&()` entry record is absent.
    fn missing_entry_label(self) -> &'static str;
}

/// Outcome returned by a caller-supplied overlay CAS planner for a required
/// singleton value table (which may never delete its required `&()` entry).
#[derive(Clone, Copy)]
pub enum SparseRequiredOverlayMutationPlanV1<'a> {
    /// Current state already equals desired state; poll cancellation and skip write.
    NoOp,
    /// Overwrite the required `&()` entry payload.
    Write(MemberPayloadRefV1<'a>),
}

/// Emit both the authenticated `Metadata` record and the required `&()` entry
/// record for a singleton `FieldShape::Value` table during genesis.
pub fn emit_genesis_required_value_v1<
    S: SparseTableSchemaV1,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    Sink: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    schema: S,
    payload: MemberPayloadRefV1<'_>,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records_remaining: &mut u64,
    sink: &mut Sink,
) -> Result<(), MemberRecordError> {
    let descriptor = schema.descriptor()?;
    let records_limit = schema.labels().records_limit;
    consume_record_budget(context, records_remaining, records_limit)?;
    let metadata = write_field_metadata_v1(
        descriptor,
        &mut PresenceRecordWriteContext {
            sink: &mut *context.sink,
            memory: context.memory,
            io: &mut *context.io,
            key_work: &mut *context.key_work,
            limits: PresenceRecordLimitsV1 {
                semantic_bytes: context.limits.semantic_bytes,
                record_bytes: context.limits.record_bytes,
            },
            cancelled: &mut context.cancelled,
        },
    )?;
    crate::incremental_field_write::emit(metadata.field_key, metadata.value_root, context, sink)?;
    consume_record_budget(context, records_remaining, records_limit)?;
    let record = write_member_record_v1(descriptor, schema.record_kind(), &(), payload, context)?;
    crate::incremental_field_write::emit(record.field_key, record.value_root, context, sink)
}

/// Perform a metadata-authenticated required singleton read against a fixed state root.
pub fn read_authenticated_required_value_v1<
    S: RequiredSparseValueSchemaV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    T,
>(
    schema: S,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    decode: impl FnOnce(
        &[u8; 32],
        &WorldFieldKeyV1,
        u64,
        &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    ) -> Result<T, ValueTreeError>,
) -> Result<T, ValueTreeError> {
    read_authenticated_entry_v1(schema, SparseKeyV1::valid(&()), context, decode)?
        .ok_or_else(|| ValueTreeError::Invalid(schema.missing_entry_label()))
}

/// Perform a metadata-authenticated required singleton read against a transactional overlay,
/// retaining both `Metadata` and `&()` entry dependencies in the transaction read set.
pub fn read_overlay_required_value_v1<
    S: RequiredSparseValueSchemaV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    T,
>(
    schema: S,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    decode: impl FnOnce(
        &[u8; 32],
        &WorldFieldKeyV1,
        u64,
        &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<T, ValueTreeError>,
) -> Result<T, WorldFieldOverlayErrorV1> {
    let labels = schema.labels();
    read_ordinary_overlay(context, labels.overlay_pool, |tx, records, err| {
        let descriptor = schema.descriptor()?;
        let (encoded_key, root, semantic_bytes) = required_member(descriptor, tx, records, err)?;
        Ok(decode(&root, &encoded_key, semantic_bytes, records)?)
    })
}

/// Perform a bounded transactional overlay compare-and-swap mutation on a
/// required singleton value table while preserving combined cancellation checks,
/// ordinary memory-pool enforcement, and guard/fence validation.
pub fn mutate_overlay_required_value_v1<
    'a,
    S: RequiredSparseValueSchemaV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    schema: S,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    plan: impl FnOnce(
        &[u8; 32],
        &WorldFieldKeyV1,
        u64,
        &mut InventoryValueReader<'_, '_, R, &mut dyn FnMut() -> bool>,
    ) -> Result<SparseRequiredOverlayMutationPlanV1<'a>, WorldFieldOverlayErrorV1>,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    let labels = schema.labels();
    let record_kind = schema.record_kind();
    let cancelled = &mut context.cancelled;
    let error = &mut context.take_state_error;
    context.transaction.contribute(|transaction| {
        validate_ordinary_write_overlay(
            transaction,
            &context.values,
            write.memory,
            guard,
            live,
            labels.overlay_pool,
        )?;
        let descriptor = schema.descriptor()?;
        let (encoded_key, decision) = {
            let mut cancel = || (cancelled)() || (write.cancelled)();
            let mut cancel_dyn: &mut dyn FnMut() -> bool = &mut cancel;
            let mut records = InventoryValueReader {
                values: &mut context.values,
                key_work: context.key_work,
                semantic_bytes: context.semantic_bytes,
                record_bytes: context.record_bytes,
                cancelled: &mut cancel_dyn,
            };
            let (encoded_key, root, semantic_bytes) =
                required_member(descriptor, transaction, &mut records, error)?;
            let decision = plan(&root, &encoded_key, semantic_bytes, &mut records)?;
            (encoded_key, decision)
        };
        match decision {
            SparseRequiredOverlayMutationPlanV1::NoOp => {
                poll_combined_cancel(cancelled, &mut write.cancelled)?;
                Ok(false)
            }
            SparseRequiredOverlayMutationPlanV1::Write(payload) => {
                finish_single_overlay_record_write(
                    transaction,
                    (schema.namespace(), record_kind),
                    &(),
                    Some((descriptor, payload)),
                    (&encoded_key, labels.writer_key),
                    cancelled,
                    write,
                )
            }
        }
    })
}

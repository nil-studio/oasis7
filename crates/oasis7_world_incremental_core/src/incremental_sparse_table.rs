//! Generic metadata-backed sparse table primitives for incremental world state.
//!
//! Unifies descriptor lookup, record-budgeted genesis metadata/entry emission,
//! metadata-authenticated fixed-root reads, and bounded transactional overlay
//! read/CAS mutations while preserving bit-for-bit identical Merkle keys,
//! value roots, cancellation semantics, and budget accounting.

use crate::{
    incremental_field_member::{
        FieldDescriptor, FieldDestination, FieldOwner, FieldShape, MemberPayloadRefV1,
        MemberRecordError, MemberRecordWriteContext, WorldFieldKeyV1, WorldFieldRecordKindV1,
        write_member_record_v1,
    },
    incremental_field_overlay::{
        WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, finish_single_overlay_record_write,
        lookup_metadata_backed_record, poll_combined_cancel, read_ordinary_overlay,
        validate_ordinary_write_overlay,
    },
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordWriteContext, write_field_metadata_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_projection::WORLD_STATE_FIELDS,
    incremental_semantic_key::SemanticKeyV1,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionWriteV1, PreparedGuard},
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;

/// Static error-message labels for a sparse table family so generic primitives
/// preserve exact diagnostic strings without per-call allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SparseTableLabelsV1 {
    pub registration: &'static str,
    pub records_limit: &'static str,
    pub count_overflow: &'static str,
    pub missing_metadata: &'static str,
    pub overlay_pool: &'static str,
    pub writer_key: &'static str,
}

/// Declarative schema binding a typed business table family to its registered
/// `WORLD_STATE_FIELDS` (or `FieldOwner::Runtime`) descriptor and state namespace.
pub trait SparseTableSchemaV1: Copy {
    fn field_name(self) -> &'static str;
    fn field_owner(self) -> FieldOwner {
        FieldOwner::WorldState
    }
    fn field_shape(self) -> FieldShape;
    fn record_kind(self) -> WorldFieldRecordKindV1 {
        if self.field_shape() == FieldShape::ByteMap {
            WorldFieldRecordKindV1::Bytes
        } else {
            WorldFieldRecordKindV1::Entry
        }
    }
    fn namespace(self) -> StateNamespaceV1;
    fn labels(self) -> SparseTableLabelsV1;

    fn descriptor(self) -> Result<FieldDescriptor, ValueTreeError> {
        WORLD_STATE_FIELDS
            .iter()
            .copied()
            .find(|field| {
                field.name == self.field_name()
                    && field.owner == self.field_owner()
                    && field.shape == self.field_shape()
                    && field.destination == FieldDestination::State(self.namespace())
            })
            .ok_or(ValueTreeError::Invalid(self.labels().registration))
    }
}

/// Outcome returned by a caller-supplied overlay CAS planner after decoding
/// and checking the current authenticated entry.
#[derive(Clone, Copy)]
pub enum SparseOverlayMutationPlanV1<'a> {
    /// Current state already equals desired state; poll cancellation and skip write.
    NoOp,
    /// Write or delete (`None`) the entry payload for the resolved key.
    Write(Option<MemberPayloadRefV1<'a>>),
}

fn consume_record_budget<W, C: FnMut() -> bool>(
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    limit_error: &'static str,
) -> Result<(), MemberRecordError> {
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    *records = records
        .checked_sub(1)
        .ok_or(ValueTreeError::ResourceLimited(limit_error))?;
    Ok(())
}

/// Emit the authenticated field Metadata record for a sparse table during genesis.
pub fn emit_genesis_metadata_v1<
    S: SparseTableSchemaV1,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    Sink: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    schema: S,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut Sink,
) -> Result<FieldDescriptor, MemberRecordError> {
    consume_record_budget(context, records, schema.labels().records_limit)?;
    let descriptor = schema.descriptor()?;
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
    Ok(descriptor)
}

/// Record budget and emitted entry counter shared across genesis emission calls.
pub struct SparseTableGenesisCountersV1<'a> {
    pub remaining_records: &'a mut u64,
    pub emitted_entries: &'a mut u64,
}

/// Emit a single typed Entry record for a sparse table during genesis and
/// increment the caller's checked entry counter.
pub fn emit_genesis_entry_v1<
    S: SparseTableSchemaV1,
    K: SemanticKeyV1 + ?Sized,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    Sink: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    schema: S,
    descriptor: FieldDescriptor,
    key: &K,
    payload: MemberPayloadRefV1<'_>,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    counters: SparseTableGenesisCountersV1<'_>,
    sink: &mut Sink,
) -> Result<(), MemberRecordError> {
    let labels = schema.labels();
    consume_record_budget(context, counters.remaining_records, labels.records_limit)?;
    let record = write_member_record_v1(descriptor, schema.record_kind(), key, payload, context)?;
    crate::incremental_field_write::emit(record.field_key, record.value_root, context, sink)?;
    *counters.emitted_entries = counters
        .emitted_entries
        .checked_add(1)
        .ok_or(MemberRecordError::Invalid(labels.count_overflow))?;
    Ok(())
}

/// Entry key paired with an optional schema-specific validation result that is
/// checked strictly after context/overlay admission and before descriptor lookup.
pub struct SparseKeyV1<'a, K: SemanticKeyV1 + ?Sized> {
    pub key: &'a K,
    pub validation: Result<(), ValueTreeError>,
}

impl<'a, K: SemanticKeyV1 + ?Sized> SparseKeyV1<'a, K> {
    pub fn valid(key: &'a K) -> Self {
        Self {
            key,
            validation: Ok(()),
        }
    }

    pub fn checked(key: &'a K, validation: Result<(), ValueTreeError>) -> Self {
        Self { key, validation }
    }
}

/// Perform a metadata-authenticated point read against a fixed state root.
pub fn read_authenticated_entry_v1<
    S: SparseTableSchemaV1,
    K: SemanticKeyV1 + ?Sized,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    T,
>(
    schema: S,
    key: SparseKeyV1<'_, K>,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    decode: impl FnOnce(
        &[u8; 32],
        &WorldFieldKeyV1,
        u64,
        &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    ) -> Result<T, ValueTreeError>,
) -> Result<Option<T>, ValueTreeError> {
    context.check()?;
    key.validation?;
    let descriptor = schema.descriptor()?;
    let metadata = WorldFieldKeyV1::new(descriptor, WorldFieldRecordKindV1::Metadata, None)
        .map_err(ValueTreeError::Invalid)?;
    let root = context
        .lookup(&metadata)?
        .ok_or(ValueTreeError::Invalid(schema.labels().missing_metadata))?;
    context.records().presence(&root, &metadata, 0)?;
    let (encoded_key, semantic_bytes) = context.key(descriptor, schema.record_kind(), key.key)?;
    let Some(root) = context.lookup(&encoded_key)? else {
        return Ok(None);
    };
    decode(&root, &encoded_key, semantic_bytes, context).map(Some)
}

/// Perform a metadata-authenticated point read against a transactional overlay.
pub fn read_overlay_entry_v1<
    S: SparseTableSchemaV1,
    K: SemanticKeyV1 + ?Sized,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    T,
>(
    schema: S,
    key: SparseKeyV1<'_, K>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    decode: impl FnOnce(
        &[u8; 32],
        &WorldFieldKeyV1,
        u64,
        &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<T, ValueTreeError>,
) -> Result<Option<T>, WorldFieldOverlayErrorV1> {
    let labels = schema.labels();
    let record_kind = schema.record_kind();
    read_ordinary_overlay(context, labels.overlay_pool, |tx, records, err| {
        key.validation?;
        let descriptor = schema.descriptor()?;
        let (encoded_key, semantic_bytes, root) = lookup_metadata_backed_record(
            descriptor,
            record_kind,
            labels.missing_metadata,
            key.key,
            tx,
            records,
            err,
        )?;
        let value = root
            .map(|root| decode(&root, &encoded_key, semantic_bytes, records))
            .transpose()?;
        Ok(value)
    })
}

/// Perform a bounded transactional overlay compare-and-swap mutation on a
/// single sparse-table entry while preserving combined cancellation checks,
/// ordinary memory-pool enforcement, and guard/fence validation.
pub fn mutate_overlay_entry_v1<
    'a,
    S: SparseTableSchemaV1,
    K: SemanticKeyV1 + ?Sized,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    schema: S,
    key: SparseKeyV1<'_, K>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    plan: impl FnOnce(
        Option<[u8; 32]>,
        &WorldFieldKeyV1,
        u64,
        &mut InventoryValueReader<'_, '_, R, &mut dyn FnMut() -> bool>,
    ) -> Result<SparseOverlayMutationPlanV1<'a>, WorldFieldOverlayErrorV1>,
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
        key.validation?;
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
            let (encoded_key, semantic_bytes, root) = lookup_metadata_backed_record(
                descriptor,
                record_kind,
                labels.missing_metadata,
                key.key,
                transaction,
                &mut records,
                error,
            )?;
            let decision = plan(root, &encoded_key, semantic_bytes, &mut records)?;
            (encoded_key, decision)
        };
        match decision {
            SparseOverlayMutationPlanV1::NoOp => {
                poll_combined_cancel(cancelled, &mut write.cancelled)?;
                Ok(false)
            }
            SparseOverlayMutationPlanV1::Write(payload) => {
                let entry = payload.map(|payload| (descriptor, payload));
                finish_single_overlay_record_write(
                    transaction,
                    (schema.namespace(), record_kind),
                    key.key,
                    entry,
                    (&encoded_key, labels.writer_key),
                    cancelled,
                    write,
                )
            }
        }
    })
}

#[path = "incremental_sparse_table_value.rs"]
mod value;
pub use value::{
    RequiredSparseValueSchemaV1, SparseRequiredOverlayMutationPlanV1,
    emit_genesis_required_value_v1, mutate_overlay_required_value_v1,
    read_authenticated_required_value_v1, read_overlay_required_value_v1,
};

#[path = "incremental_sparse_table_grouped.rs"]
mod grouped;
pub use grouped::{
    GroupedOverlayMutationV1, GroupedSparseTableLabelsV1, GroupedSparseTableSchemaV1,
    emit_genesis_group_v1, mutate_overlay_grouped_entry_v1, read_authenticated_grouped_entry_v1,
    read_overlay_grouped_entry_v1,
};

#[cfg(test)]
#[path = "incremental_sparse_table_tests.rs"]
mod tests;

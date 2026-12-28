//! Two-tier grouped (`Metadata` + `Group(g)` + `Entry(g, m)`) extensions for [`SparseTableSchemaV1`].
//!
//! Unifies `FieldShape::NestedMap` and `FieldShape::MapSet` genesis group emission,
//! orphan-rejecting fixed-root point reads, and transactional overlay read/CAS
//! mutations (with optional group creation) while preserving bit-for-bit identical
//! `WorldFieldKeyV1` bytes, `ValueRoot` commitments, and diagnostic labels.

use super::{SparseTableGenesisCountersV1, SparseTableSchemaV1, consume_record_budget};
use crate::{
    incremental_field_member::{
        FieldDescriptor, MemberPayloadRefV1, MemberRecordError, MemberRecordWriteContext,
        WorldFieldKeyV1, WorldFieldRecordKindV1, write_member_record_v1,
    },
    incremental_field_overlay::{
        WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, lookup, poll_combined_cancel,
        read_ordinary_overlay, validate_ordinary_write_overlay,
    },
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordWriteContext, write_field_group_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_semantic_key::SemanticKeyV1,
};
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionFence, ExecutionTransaction, ExecutionWriteV1, PreparedGuard,
    },
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;

/// Additional static error-message labels specific to two-tier grouped sparse tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupedSparseTableLabelsV1 {
    pub group_count_overflow: &'static str,
    pub orphan_key: &'static str,
    pub expected_value: &'static str,
    pub missing_group: &'static str,
    pub group_writer_key: &'static str,
}

/// Extension of [`SparseTableSchemaV1`] for two-tier grouped (`FieldShape::NestedMap` /
/// `FieldShape::MapSet`) sparse tables backed by `Metadata` + `Group(g)` + `Entry(g, m)`.
pub trait GroupedSparseTableSchemaV1: SparseTableSchemaV1 {
    type Value: Copy + PartialEq;

    fn group_absent(self) -> Self::Value;
    fn member_absent(self) -> Self::Value;
    fn grouped_labels(self) -> GroupedSparseTableLabelsV1;

    fn decode_present<R: ValueNodeReader, C: FnMut() -> bool>(
        self,
        root: &[u8; 32],
        member: &WorldFieldKeyV1,
        semantic_bytes: u64,
        records: &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<Self::Value, ValueTreeError>;

    fn payload_of(self, value: Self::Value) -> Option<MemberPayloadRefV1<'static>>;
}

/// Emit a single `Group` presence record during genesis and increment the
/// caller's checked group counter.
pub fn emit_genesis_group_v1<
    S: GroupedSparseTableSchemaV1,
    K: SemanticKeyV1 + ?Sized,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    Sink: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    schema: S,
    descriptor: FieldDescriptor,
    group_key: &K,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    counters: SparseTableGenesisCountersV1<'_>,
    sink: &mut Sink,
) -> Result<(), MemberRecordError> {
    consume_record_budget(
        context,
        counters.remaining_records,
        schema.labels().records_limit,
    )?;
    let record = write_field_group_v1(
        descriptor,
        group_key,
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
    crate::incremental_field_write::emit(record.field_key, record.value_root, context, sink)?;
    *counters.emitted_entries =
        counters
            .emitted_entries
            .checked_add(1)
            .ok_or(MemberRecordError::Invalid(
                schema.grouped_labels().group_count_overflow,
            ))?;
    Ok(())
}

/// Perform a metadata- and group-authenticated point read against a fixed state root,
/// rejecting orphan entries whose parent `Group` marker is absent.
pub fn read_authenticated_grouped_entry_v1<
    S: GroupedSparseTableSchemaV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    schema: S,
    group_id: &str,
    member_id: &str,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<S::Value, ValueTreeError> {
    context.check()?;
    let field = schema.descriptor()?;
    let labels = schema.labels();
    let grouped = schema.grouped_labels();
    let metadata = WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
        .map_err(ValueTreeError::Invalid)?;
    let root = context
        .lookup(&metadata)?
        .ok_or(ValueTreeError::Invalid(labels.missing_metadata))?;
    context.records().presence(&root, &metadata, 0)?;
    let (group, group_bytes) = context.key(field, WorldFieldRecordKindV1::Group, group_id)?;
    let group_root = context.lookup(&group)?;
    if let Some(root) = group_root {
        context.records().presence(&root, &group, group_bytes)?;
    }
    let (key, key_bytes) = context.key(field, schema.record_kind(), &(group_id, member_id))?;
    let root = context.lookup(&key)?;
    if group_root.is_none() && root.is_some() {
        return Err(ValueTreeError::Invalid(grouped.orphan_key));
    }
    if let Some(root) = root {
        schema.decode_present(&root, &key, key_bytes, &mut context.records())
    } else if group_root.is_some() {
        Ok(schema.member_absent())
    } else {
        Ok(schema.group_absent())
    }
}

struct GroupedOverlayPointV1<V> {
    group: WorldFieldKeyV1,
    group_root: Option<[u8; 32]>,
    member: WorldFieldKeyV1,
    value: V,
}

fn resolve_grouped_overlay_entry_v1<S, M, R, E, C>(
    schema: S,
    group_id: &str,
    member_id: &str,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
) -> Result<GroupedOverlayPointV1<S::Value>, WorldFieldOverlayErrorV1>
where
    S: GroupedSparseTableSchemaV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    let field = schema.descriptor()?;
    let labels = schema.labels();
    let grouped = schema.grouped_labels();
    let metadata = WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
        .map_err(ValueTreeError::Invalid)?;
    let root = lookup(transaction, &metadata, records, error)?
        .ok_or(ValueTreeError::Invalid(labels.missing_metadata))?;
    records.presence(&root, &metadata, 0)?;
    let (group, bytes) = records.key(field, WorldFieldRecordKindV1::Group, group_id)?;
    let group_root = lookup(transaction, &group, records, error)?;
    if let Some(root) = group_root {
        records.presence(&root, &group, bytes)?;
    }
    let (member, bytes) = records.key(field, schema.record_kind(), &(group_id, member_id))?;
    let root = lookup(transaction, &member, records, error)?;
    if group_root.is_none() && root.is_some() {
        return Err(ValueTreeError::Invalid(grouped.orphan_key).into());
    }
    let value = if let Some(root) = root {
        schema.decode_present(&root, &member, bytes, records)?
    } else if group_root.is_some() {
        schema.member_absent()
    } else {
        schema.group_absent()
    };
    Ok(GroupedOverlayPointV1 {
        group,
        group_root,
        member,
        value,
    })
}

fn grouped_payload_equal(
    a: Option<MemberPayloadRefV1<'_>>,
    b: Option<MemberPayloadRefV1<'_>>,
) -> bool {
    match (a, b) {
        (None, None) | (Some(MemberPayloadRefV1::Unit), Some(MemberPayloadRefV1::Unit)) => true,
        (Some(MemberPayloadRefV1::Text(a)), Some(MemberPayloadRefV1::Text(b))) => a == b,
        (Some(MemberPayloadRefV1::U64(a)), Some(MemberPayloadRefV1::U64(b))) => a == b,
        (Some(MemberPayloadRefV1::I64(a)), Some(MemberPayloadRefV1::I64(b))) => a == b,
        (Some(MemberPayloadRefV1::Bool(a)), Some(MemberPayloadRefV1::Bool(b))) => a == b,
        (Some(MemberPayloadRefV1::Bytes(a)), Some(MemberPayloadRefV1::Bytes(b))) => a == b,
        _ => false,
    }
}

/// Perform a metadata- and group-authenticated point read against a transactional overlay.
pub fn read_overlay_grouped_entry_v1<S, M, R, E, C>(
    schema: S,
    group_id: &str,
    member_id: &str,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<S::Value, WorldFieldOverlayErrorV1>
where
    S: GroupedSparseTableSchemaV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    read_ordinary_overlay(context, schema.labels().overlay_pool, |tx, records, err| {
        resolve_grouped_overlay_entry_v1(schema, group_id, member_id, tx, records, err)
            .map(|point| point.value)
    })
}

/// Request arguments for [`mutate_overlay_grouped_entry_v1`].
#[derive(Clone, Copy)]
pub struct GroupedOverlayMutationV1<'a, V> {
    pub group_id: &'a str,
    pub member_id: &'a str,
    pub expected: V,
    pub after: Option<MemberPayloadRefV1<'a>>,
    pub create_group: bool,
}

/// Perform a bounded transactional overlay compare-and-swap mutation on a
/// two-tier grouped sparse table entry (optionally creating the parent `Group`
/// presence marker), returning the number of overlay writes emitted (`0`, `1`, or `2`).
pub fn mutate_overlay_grouped_entry_v1<S, M, R, E, C, W, CW>(
    schema: S,
    mutation: GroupedOverlayMutationV1<'_, S::Value>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<u8, WorldFieldOverlayErrorV1>
where
    S: GroupedSparseTableSchemaV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
{
    let GroupedOverlayMutationV1 {
        group_id,
        member_id,
        expected,
        after,
        create_group,
    } = mutation;
    let labels = schema.labels();
    let grouped = schema.grouped_labels();
    let namespace = schema.namespace();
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
        let point = {
            let mut cancel = || (cancelled)() || (write.cancelled)();
            let mut records = InventoryValueReader {
                values: &mut context.values,
                key_work: context.key_work,
                semantic_bytes: context.semantic_bytes,
                record_bytes: context.record_bytes,
                cancelled: &mut cancel,
            };
            resolve_grouped_overlay_entry_v1(
                schema,
                group_id,
                member_id,
                transaction,
                &mut records,
                error,
            )?
        };
        if point.value != expected {
            return Err(ValueTreeError::Invalid(grouped.expected_value).into());
        }
        if point.group_root.is_none() && after.is_some() && !create_group {
            return Err(ValueTreeError::Invalid(grouped.missing_group).into());
        }
        let create = point.group_root.is_none() && create_group;
        let same_payload = grouped_payload_equal(schema.payload_of(point.value), after);
        if !create && same_payload {
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            return Ok(0);
        }
        let descriptor = schema.descriptor()?;
        let mut count = 0u8;
        if create {
            let output = write_field_group_v1(
                descriptor,
                group_id,
                &mut PresenceRecordWriteContext {
                    sink: &mut *write.sink,
                    memory: write.memory,
                    io: &mut *write.io,
                    key_work: &mut *write.key_work,
                    limits: PresenceRecordLimitsV1 {
                        semantic_bytes: write.limits.semantic_bytes,
                        record_bytes: write.limits.record_bytes,
                    },
                    cancelled: || (cancelled)() || (write.cancelled)(),
                },
            )?;
            if output.field_key != point.group {
                return Err(ValueTreeError::Invalid(grouped.group_writer_key).into());
            }
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            transaction.write(namespace, point.group.as_bytes(), Some(output.value_root))?;
            count += 1;
        }
        if !same_payload {
            let root = if let Some(payload) = after {
                let output = write_member_record_v1(
                    descriptor,
                    record_kind,
                    &(group_id, member_id),
                    payload,
                    &mut MemberRecordWriteContext {
                        sink: &mut *write.sink,
                        memory: write.memory,
                        io: &mut *write.io,
                        key_work: &mut *write.key_work,
                        limits: write.limits,
                        cancelled: || (cancelled)() || (write.cancelled)(),
                    },
                )?;
                if output.field_key != point.member {
                    return Err(ValueTreeError::Invalid(labels.writer_key).into());
                }
                Some(output.value_root)
            } else {
                None
            };
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            transaction.write(namespace, point.member.as_bytes(), root)?;
            count += 1;
        }
        poll_combined_cancel(cancelled, &mut write.cancelled)?;
        Ok(count)
    })
}

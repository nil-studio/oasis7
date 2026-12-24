//! Shared exact-root WorldField record readers and two-level `(Group, Entry)` overlay engine.
use crate::{
    incremental_container_and_closed_scalars::closed_scalar_equal_v1,
    incremental_field_member::{
        MemberPayloadRefV1, MemberRecordWriteContext, write_member_record_v1,
    },
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, lookup},
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordWriteContext, write_field_group_v1,
    },
    incremental_inventory_value_read::InventoryValueReader,
    incremental_projection::FieldDescriptor,
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::MemoryClass;

#[doc(hidden)]
#[macro_export]
macro_rules! define_world_field_record_read_v1 {
    (
        domain: $domain:literal,
        lt: $lt:lifetime,
        value_ty: $ValueTy:ident,
        kind_ty: $KindTy:ident,
        key_ty: $KeyTy:ident,
        cell_ty: ($CellForLt:ty, $CellAnon:ty),
        record_cell: $record_cell:expr,
        qual_ty: $QualTy:ident,
        request_ty: $RequestTy:ident,
        inspect_fn: $inspect_fn:ident,
        read_fn: $read_fn:ident,
        cell_key_macro: $cell_key_macro:ident,
        cell_profile: |$pcell:ident| ($codec_expr:expr, $nullable_expr:expr, $int_max_expr:expr) $(,)?
    ) => {
        pub use $crate::incremental_record_value_read::RecordValueV1 as $ValueTy;
        use $crate::{
            incremental_field_read::WorldFieldReadContextV1,
            incremental_inventory_value_read::InventoryValueReader,
            incremental_record_key_read::{OriginalKeyKind, OriginalSemanticKeyProbe},
            incremental_record_value_read::{RecordReadLabelsV1, RecordReadProfileV1, read_record_value_v1},
            incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
        };
        use oasis7_formal_protocol::{
            incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1},
            incremental_state::{MerkleNodeReader, StateRootV1},
            incremental_value::{ValueNodeReader, ValueTreeError},
        };
        use oasis7_proto::memory_budget::ReservedValue;

        const LABELS: RecordReadLabelsV1 = RecordReadLabelsV1 {
            utf8: concat!($domain, " text UTF-8"),
            ledger_utf8: concat!($domain, " ledger UTF-8"),
            ledger_frame: concat!($domain, " ledger frame"),
            boolean: concat!($domain, " bool"),
            fixed: concat!($domain, " fixed codec"),
            profile: concat!($domain, " expected profile"),
            integer: concat!($domain, " integer range"),
        };

        pub(super) fn cell_key<R: ValueNodeReader, C: FnMut() -> bool>(
            kind: $KindTy, cell: $CellAnon, records: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
            if !cell.accepts(kind) { return Err(ValueTreeError::Invalid(concat!($domain, " cell owner"))); }
            $cell_key_macro!(cell, encoded => records.key(kind.descriptor()?, WorldFieldRecordKindV1::Entry, encoded))
        }

        pub(super) fn value<R: ValueNodeReader, C: FnMut() -> bool>(
            $pcell: $CellAnon, root: &[u8; 32], key: &(WorldFieldKeyV1, u64),
            records: &mut InventoryValueReader<'_, '_, R, C>, max: u64, output: &mut impl std::io::Write,
        ) -> Result<$ValueTy, ValueTreeError> {
            read_record_value_v1(root, key, records, max, output, RecordReadProfileV1 {
                codec: $codec_expr, nullable: $nullable_expr, integer_max: $int_max_expr, labels: LABELS,
            })
        }

        pub(super) fn outer_key<R: ValueNodeReader, C: FnMut() -> bool>(
            key: $KeyTy<'_>, records: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
            records.key(key.kind.descriptor()?, WorldFieldRecordKindV1::Entry, &key.id)
        }

        pub(super) fn outer<R: ValueNodeReader, C: FnMut() -> bool>(
            kind: $KindTy, key: &(WorldFieldKeyV1, u64), root: &[u8; 32], records: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<StateRootV1, ValueTreeError> {
            let _scratch = records.values.memory.reserve(8192, records.values.class)?;
            let (mut bytes, mut sink) = ([0; RECORD_ROOT_BYTES], std::io::sink());
            let mut probe = OriginalSemanticKeyProbe::new(OriginalKeyKind::Text, &mut sink);
            let lim = MemberRecordLimitsV1 {
                semantic_bytes: records.semantic_bytes, payload_bytes: RECORD_ROOT_BYTES as u64, record_bytes: records.record_bytes,
            };
            let result = read_member_record_profile_v1(
                root, &key.0, records.values,
                MemberReadProfileV1 { codec: MemberPayloadCodecV1::RecordRoot, semantic_bytes: key.1, limits: lim },
                &mut probe, &mut std::io::Cursor::new(bytes.as_mut_slice()), &mut *records.cancelled,
            );
            if let Some(reason) = probe.error() { return Err(ValueTreeError::Invalid(reason)); }
            result?;
            probe.finish()?;
            if (records.cancelled)() { return Err(ValueTreeError::Cancelled); }
            let reference = RecordRootRefV1::from_canonical_bytes(&bytes)
                .map_err(|_| ValueTreeError::Invalid(concat!($domain, " record root framing")))?;
            let binding = WorldFieldKeyV1::from_bytes(key.0.as_bytes()).map_err(ValueTreeError::Invalid)?;
            let sem = binding.semantic_key.ok_or(ValueTreeError::Invalid(concat!($domain, " outer key")))?;
            Ok(reference.validate_binding(&kind.schema(), &sem, kind.namespace())
                .map_err(|_| ValueTreeError::Invalid(concat!($domain, " record root binding")))?.clone())
        }

        /// Inspect only an integrity edge after checking the outer map's metadata and
        /// format marker. The returned root remains unqualified.
        pub fn $inspect_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
            key: $KeyTy<'_>, ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        ) -> Result<Option<ReservedValue<StateRootV1>>, ValueTreeError> {
            ctx.check()?;
            if ctx.root.namespace != key.kind.namespace() {
                return Err(ValueTreeError::Invalid(concat!($domain, " outer namespace")));
            }
            let retained = ctx.values.memory.reserve(512, ctx.values.class)?;
            let _workspace = ctx.values.memory.reserve(8192, ctx.values.class)?;
            let field = key.kind.descriptor()?;
            let meta = (WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None).map_err(ValueTreeError::Invalid)?, 0);
            let (marker, outer_key) = {
                let mut records = InventoryValueReader {
                    values: &mut ctx.values, key_work: ctx.key_work,
                    semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut ctx.cancelled,
                };
                (records.key(field, WorldFieldRecordKindV1::Entry, &(RECORD_FORMAT_KEY, ()))?, outer_key(key, &mut records)?)
            };
            let meta_root = ctx.lookup(&meta.0)?.ok_or(ValueTreeError::Invalid(concat!($domain, " metadata missing")))?;
            let marker_root = ctx.lookup(&marker.0)?.ok_or(ValueTreeError::Invalid(concat!($domain, " format missing")))?;
            let root = ctx.lookup(&outer_key.0)?;
            let mut records = InventoryValueReader {
                values: &mut ctx.values, key_work: ctx.key_work,
                semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut ctx.cancelled,
            };
            records.presence(&meta_root, &meta.0, 0)?;
            value($record_cell, &marker_root, &marker, &mut records, 0, &mut std::io::sink())?;
            let child = root.map(|r| outer(key.kind, &outer_key, &r, &mut records)).transpose()?;
            ctx.check()?;
            Ok(child.map(|root| retained.retain(root)))
        }

        pub struct $RequestTy<$lt> {
            pub key: $KeyTy<$lt>,
            pub cell: $CellForLt,
            pub qualification: &$lt ReservedValue<$QualTy>,
        }

        /// Unit is an original Option None in its fixed required column. Output is provisional
        /// until the whole call and its final cancellation check succeed.
        pub fn $read_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
            request: $RequestTy<'_>, ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
            max_payload: u64, output: &mut impl std::io::Write,
        ) -> Result<$ValueTy, ValueTreeError> {
            let kind = request.key.kind;
            if !request.cell.accepts(kind) || !request.qualification.uses_budget(ctx.values.memory) {
                return Err(ValueTreeError::Invalid(concat!($domain, " qualified read binding")));
            }
            let _workspace = ctx.values.memory.reserve(8192, ctx.values.class)?;
            let child = $inspect_fn(request.key, ctx)?.ok_or(ValueTreeError::Invalid(concat!($domain, " qualified record absent")))?;
            let mut records = InventoryValueReader {
                values: &mut ctx.values, key_work: ctx.key_work,
                semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut ctx.cancelled,
            };
            let outer = outer_key(request.key, &mut records)?;
            let digest = WorldFieldKeyV1::from_bytes(outer.0.as_bytes()).map_err(ValueTreeError::Invalid)?
                .semantic_key.ok_or(ValueTreeError::Invalid(concat!($domain, " qualified owner")))?;
            request.qualification.validate_binding(kind, &digest, &child)?;
            let key = cell_key(kind, request.cell, &mut records)?;
            let mut inner = WorldFieldReadContextV1 {
                root: &child, state: ctx.state,
                values: oasis7_formal_protocol::incremental_value::ValueReadContext {
                    source: ctx.values.source, memory: ctx.values.memory, class: ctx.values.class, io: &mut *ctx.values.io,
                },
                key_work: &mut *ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes,
                take_state_error: &mut ctx.take_state_error, cancelled: &mut ctx.cancelled,
            };
            let root = inner.lookup(&key.0)?.ok_or(ValueTreeError::Invalid(concat!($domain, " required cell missing")))?;
            let mut records = InventoryValueReader {
                values: &mut inner.values, key_work: inner.key_work,
                semantic_bytes: inner.semantic_bytes, record_bytes: inner.record_bytes, cancelled: &mut inner.cancelled,
            };
            let value = value(request.cell, &root, &key, &mut records, max_payload, output)?;
            inner.check()?;
            Ok(value)
        }
    };
}
#[doc(hidden)]
pub use crate::define_world_field_record_read_v1;

pub trait GroupEntryOverlaySpecV1: Copy {
    type Value: Copy + PartialEq;
    const MISSING_METADATA: &'static str;
    const ORPHAN_KEY: &'static str;
    const POOL_CLASS: &'static str;
    const EXPECTED_VALUE: &'static str;
    const MISSING_GROUP: &'static str;
    const GROUP_WRITER_KEY: &'static str;
    const MEMBER_WRITER_KEY: &'static str;
    const GROUP_ABSENT: Self::Value;
    const MEMBER_ABSENT: Self::Value;

    fn descriptor(self) -> Result<FieldDescriptor, ValueTreeError>;
    fn decode_present<R: ValueNodeReader, C: FnMut() -> bool>(
        self,
        root: &[u8; 32],
        member: &WorldFieldKeyV1,
        bytes: u64,
        records: &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<Self::Value, ValueTreeError>;
    fn payload_of(self, value: Self::Value) -> Option<MemberPayloadRefV1<'static>>;
}

struct GroupEntryPointV1<V> {
    group: WorldFieldKeyV1,
    group_root: Option<[u8; 32]>,
    member: WorldFieldKeyV1,
    value: V,
}

fn resolve_group_entry_v1<S, M, R, E, C>(
    spec: S,
    group_id: &str,
    member_id: &str,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
) -> Result<GroupEntryPointV1<S::Value>, WorldFieldOverlayErrorV1>
where
    S: GroupEntryOverlaySpecV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    let field = spec.descriptor()?;
    let metadata = WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
        .map_err(ValueTreeError::Invalid)?;
    let root = lookup(transaction, &metadata, records, error)?
        .ok_or(ValueTreeError::Invalid(S::MISSING_METADATA))?;
    records.presence(&root, &metadata, 0)?;
    let (group, bytes) = records.key(field, WorldFieldRecordKindV1::Group, group_id)?;
    let group_root = lookup(transaction, &group, records, error)?;
    if let Some(root) = group_root {
        records.presence(&root, &group, bytes)?;
    }
    let (member, bytes) =
        records.key(field, WorldFieldRecordKindV1::Entry, &(group_id, member_id))?;
    let root = lookup(transaction, &member, records, error)?;
    if group_root.is_none() && root.is_some() {
        return Err(ValueTreeError::Invalid(S::ORPHAN_KEY).into());
    }
    let value = if let Some(root) = root {
        spec.decode_present(&root, &member, bytes, records)?
    } else if group_root.is_some() {
        S::MEMBER_ABSENT
    } else {
        S::GROUP_ABSENT
    };
    Ok(GroupEntryPointV1 {
        group,
        group_root,
        member,
        value,
    })
}

fn write_overlay_root_v1<M: MerkleNodeReader>(
    transaction: &mut ExecutionTransaction<'_, M>,
    key: &WorldFieldKeyV1,
    root: Option<[u8; 32]>,
) -> Result<(), WorldFieldOverlayErrorV1> {
    let namespace = WorldFieldKeyV1::from_bytes(key.as_bytes())
        .map_err(ValueTreeError::Invalid)?
        .namespace;
    transaction.write(namespace, key.as_bytes(), root)?;
    Ok(())
}

pub fn read_group_entry_overlay_v1<S, M, R, E, C>(
    spec: S,
    group_id: &str,
    member_id: &str,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<S::Value, WorldFieldOverlayErrorV1>
where
    S: GroupEntryOverlaySpecV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    let mut records = InventoryValueReader {
        values: &mut context.values,
        key_work: context.key_work,
        semantic_bytes: context.semantic_bytes,
        record_bytes: context.record_bytes,
        cancelled: &mut context.cancelled,
    };
    let error = &mut context.take_state_error;
    context.transaction.contribute(|transaction| {
        if records.values.class != MemoryClass::Ordinary
            || !transaction.uses_budget(records.values.memory)
        {
            return Err(ValueTreeError::Invalid(S::POOL_CLASS).into());
        }
        resolve_group_entry_v1(spec, group_id, member_id, transaction, &mut records, error)
            .map(|point| point.value)
    })
}

#[allow(clippy::too_many_arguments)]
pub fn change_group_entry_overlay_v1<S, M, R, E, C, W, CW>(
    spec: S,
    group_id: &str,
    member_id: &str,
    expected: S::Value,
    after: Option<MemberPayloadRefV1<'_>>,
    create_group: bool,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<u8, WorldFieldOverlayErrorV1>
where
    S: GroupEntryOverlaySpecV1,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
{
    let cancelled = &mut context.cancelled;
    let error = &mut context.take_state_error;
    context.transaction.contribute(|transaction| {
        transaction.validate_guard(guard, live)?;
        if context.values.class != MemoryClass::Ordinary
            || !transaction.uses_budget(context.values.memory)
            || !transaction.uses_budget(write.memory)
        {
            return Err(ValueTreeError::Invalid(S::POOL_CLASS).into());
        }
        let point = {
            let mut cancel = || cancelled() || (write.cancelled)();
            let mut records = InventoryValueReader {
                values: &mut context.values,
                key_work: context.key_work,
                semantic_bytes: context.semantic_bytes,
                record_bytes: context.record_bytes,
                cancelled: &mut cancel,
            };
            resolve_group_entry_v1(spec, group_id, member_id, transaction, &mut records, error)?
        };
        if point.value != expected {
            return Err(ValueTreeError::Invalid(S::EXPECTED_VALUE).into());
        }
        if point.group_root.is_none() && after.is_some() && !create_group {
            return Err(ValueTreeError::Invalid(S::MISSING_GROUP).into());
        }
        let create = point.group_root.is_none() && create_group;
        let same_payload = closed_scalar_equal_v1(spec.payload_of(point.value), after);
        if !create && same_payload {
            if cancelled() || (write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            return Ok(0);
        }
        let mut count = 0;
        if create {
            let output = write_field_group_v1(
                spec.descriptor()?,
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
                    cancelled: || cancelled() || (write.cancelled)(),
                },
            )?;
            if output.field_key != point.group {
                return Err(ValueTreeError::Invalid(S::GROUP_WRITER_KEY).into());
            }
            if cancelled() || (write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            write_overlay_root_v1(transaction, &point.group, Some(output.value_root))?;
            count += 1;
        }
        if !same_payload {
            let root = if let Some(payload) = after {
                let output = write_member_record_v1(
                    spec.descriptor()?,
                    WorldFieldRecordKindV1::Entry,
                    &(group_id, member_id),
                    payload,
                    &mut MemberRecordWriteContext {
                        sink: &mut *write.sink,
                        memory: write.memory,
                        io: &mut *write.io,
                        key_work: &mut *write.key_work,
                        limits: write.limits,
                        cancelled: || cancelled() || (write.cancelled)(),
                    },
                )?;
                if output.field_key != point.member {
                    return Err(ValueTreeError::Invalid(S::MEMBER_WRITER_KEY).into());
                }
                Some(output.value_root)
            } else {
                None
            };
            if cancelled() || (write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            write_overlay_root_v1(transaction, &point.member, root)?;
            count += 1;
        }
        if cancelled() || (write.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        Ok(count)
    })
}

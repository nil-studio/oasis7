//! Shared bounded point-read orchestration for relative record trees.
use crate::{
    incremental_field_member::MemberPayloadCodecV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_record_tree::{self, RecordTreeLabelsV1},
    incremental_record_value_read::{
        RecordReadLabelsV1, RecordReadProfileV1, RecordValueV1, read_record_value_v1,
    },
    incremental_world_field_key::WorldFieldKeyV1,
};
use oasis7_formal_protocol::{
    incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1},
    incremental_state::{StateNamespaceV1, StateRootV1},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use std::{cell::RefCell, io::Write};

pub fn inner_roots_v1<const N: usize, R: ValueNodeReader, C: FnMut() -> bool>(
    root: &StateRootV1,
    keys: &[Option<(WorldFieldKeyV1, u64)>; N],
    records: &mut InventoryValueReader<'_, '_, R, C>,
    labels: RecordTreeLabelsV1,
) -> Result<[Option<[u8; 32]>; N], ValueTreeError> {
    let _scratch = records
        .values
        .memory
        .reserve(64 << 10, records.values.class)?;
    let io = RefCell::new(&mut *records.values.io);
    let cancelled = RefCell::new(&mut *records.cancelled);
    let error = RefCell::new(None);
    let source = incremental_record_tree::Source {
        source: records.values.source,
        memory: records.values.memory,
        class: records.values.class,
        io: &io,
        cancelled: &cancelled,
        error: &error,
        labels,
    };
    let mut out = [None; N];
    for (index, key) in keys.iter().enumerate() {
        if let Some((key, _)) = key {
            out[index] = source.finish(root.get(key.as_bytes(), &source))?;
        }
    }
    Ok(out)
}

pub fn outer_root_v1<R: ValueNodeReader, C: FnMut() -> bool>(
    schema: &[u8; 32],
    namespace: StateNamespaceV1,
    key: &(WorldFieldKeyV1, u64),
    root: &[u8; 32],
    records: &mut InventoryValueReader<'_, '_, R, C>,
    labels: (&'static str, &'static str, &'static str),
) -> Result<StateRootV1, ValueTreeError> {
    let _scratch = records.values.memory.reserve(8192, records.values.class)?;
    let bytes: [u8; RECORD_ROOT_BYTES] =
        records.fixed(root, &key.0, key.1, MemberPayloadCodecV1::RecordRoot)?;
    let reference = RecordRootRefV1::from_canonical_bytes(&bytes)
        .map_err(|_| ValueTreeError::Invalid(labels.0))?;
    let binding = WorldFieldKeyV1::from_bytes(key.0.as_bytes()).map_err(ValueTreeError::Invalid)?;
    Ok(reference
        .validate_binding(
            schema,
            &binding
                .semantic_key
                .ok_or(ValueTreeError::Invalid(labels.1))?,
            namespace,
        )
        .map_err(|_| ValueTreeError::Invalid(labels.2))?
        .clone())
}

pub fn read_relative_value_v1<R: ValueNodeReader, C: FnMut() -> bool>(
    profile: (MemberPayloadCodecV1, bool, u64),
    root: &[u8; 32],
    key: &(WorldFieldKeyV1, u64),
    records: &mut InventoryValueReader<'_, '_, R, C>,
    max_payload_bytes: u64,
    output: &mut impl Write,
    labels: RecordReadLabelsV1,
) -> Result<RecordValueV1, ValueTreeError> {
    read_record_value_v1(
        root,
        key,
        records,
        max_payload_bytes,
        output,
        RecordReadProfileV1 {
            codec: profile.0,
            nullable: profile.1,
            integer_max: profile.2,
            labels,
        },
    )
}

#[doc(hidden)]
#[macro_export]
macro_rules! define_relative_record_read {
    (
        prefix: $prefix:literal,
        slots: $N:literal,
        record_key: $RecordKey:ty,
        cell: $Cell:ty,
        read_enum: $ReadEnum:ident,
        read_fn: $read_fn:ident,
        with_key: $with_key:ident,
        col_index: |$ci_cell:ident| $col_index:expr,
        optional_parent_slot: $( ( $op_fn:ident, $req_fn:ident ) )? ,
        $( balance_absent: |$ba_cell:ident| $ba_match:expr, )?
        extra_keys: |$ek_cell:ident| [ $( ( $ek_idx:literal, $ek_expr:expr ) ),* $(,)? ] $(,)?
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $ReadEnum {
            RecordAbsent,
            MemberAbsent,
            Value($crate::incremental_record_value_read::RecordValueV1),
        }
        const VALUE_LABELS: $crate::incremental_record_value_read::RecordReadLabelsV1 =
            $crate::incremental_record_value_read::RecordReadLabelsV1 {
                utf8: concat!($prefix, " UTF-8"),
                ledger_utf8: concat!($prefix, " ledger UTF-8"),
                ledger_frame: concat!($prefix, " ledger frame"),
                boolean: concat!($prefix, " bool"),
                fixed: concat!($prefix, " fixed codec"),
                profile: concat!($prefix, " expected profile"),
                integer: concat!($prefix, " integer range"),
            };
        pub(super) fn key<R: ValueNodeReader, C: FnMut() -> bool>(
            record: $RecordKey,
            cell: $Cell,
            records: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
            valid_cell(record, cell)?;
            $with_key!(cell, encoded => records.key(record.descriptor()?, WorldFieldRecordKindV1::Entry, encoded))
        }
        pub(super) fn inner_roots<R: ValueNodeReader, C: FnMut() -> bool>(
            root: &StateRootV1,
            keys: &[Option<(WorldFieldKeyV1, u64)>; $N],
            records: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<[Option<[u8; 32]>; $N], ValueTreeError> {
            $crate::incremental_relative_record_read::inner_roots_v1(root, keys, records, genesis::LABELS)
        }
        pub(super) fn value<R: ValueNodeReader, C: FnMut() -> bool>(
            cell: $Cell,
            root: &[u8; 32],
            key: &(WorldFieldKeyV1, u64),
            records: &mut InventoryValueReader<'_, '_, R, C>,
            max_payload_bytes: u64,
            output: &mut impl Write,
        ) -> Result<$crate::incremental_record_value_read::RecordValueV1, ValueTreeError> {
            let (codec, nullable) = cell.profile();
            $crate::incremental_relative_record_read::read_relative_value_v1(
                (codec, nullable, cell.integer_max()),
                root,
                key,
                records,
                max_payload_bytes,
                output,
                VALUE_LABELS,
            )
        }
        pub(super) fn outer<R: ValueNodeReader, C: FnMut() -> bool>(
            record: $RecordKey,
            key: &(WorldFieldKeyV1, u64),
            root: &[u8; 32],
            records: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<StateRootV1, ValueTreeError> {
            $crate::incremental_relative_record_read::outer_root_v1(
                &record.kind.schema(),
                record.namespace(),
                key,
                root,
                records,
                (
                    concat!($prefix, " record root framing"),
                    concat!($prefix, " outer key"),
                    concat!($prefix, " record root binding"),
                ),
            )
        }
        pub(super) fn child_keys<R: ValueNodeReader, C: FnMut() -> bool>(
            record: $RecordKey,
            $ek_cell: $Cell,
            records: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<[Option<(WorldFieldKeyV1, u64)>; $N], ValueTreeError> {
            let mut out = std::array::from_fn(|_| None);
            out[0] = Some((
                WorldFieldKeyV1::new(record.descriptor()?, WorldFieldRecordKindV1::Metadata, None)
                    .map_err(ValueTreeError::Invalid)?,
                0,
            ));
            for (index, item) in [ $( ( $ek_idx, $ek_expr ) ),* ] {
                if let Some(item) = item {
                    out[index] = Some(key(record, item, records)?);
                }
            }
            Ok(out)
        }
        pub(super) fn resolved<R: ValueNodeReader, C: FnMut() -> bool>(
            cell: $Cell,
            keys: &[Option<(WorldFieldKeyV1, u64)>; $N],
            roots: &[Option<[u8; 32]>; $N],
            records: &mut InventoryValueReader<'_, '_, R, C>,
            max_payload_bytes: u64,
            output: &mut impl Write,
        ) -> Result<$ReadEnum, ValueTreeError> {
            let invalid = || ValueTreeError::Invalid(concat!($prefix, " child point relation"));
            records.presence(
                &roots[0].ok_or_else(invalid)?,
                &keys[0].as_ref().unwrap().0,
                0,
            )?;
            value(
                <$Cell>::Record,
                &roots[1].ok_or_else(invalid)?,
                keys[1].as_ref().unwrap(),
                records,
                0,
                &mut io::sink(),
            )?;
            let count = if let Some(c) = collection(cell) {
                let r = roots[3].ok_or_else(invalid)?;
                match value(
                    <$Cell>::Collection(c),
                    &r,
                    keys[3].as_ref().unwrap(),
                    records,
                    8,
                    &mut io::sink(),
                )? {
                    $crate::incremental_record_value_read::RecordValueV1::Unsigned(n) => Some(n),
                    _ => return Err(invalid()),
                }
            } else {
                None
            };
            let $ci_cell = cell;
            if let Some(n) = count
                && let Some(index) = $col_index
                && index >= n
            {
                if roots[2].is_some() {
                    return Err(invalid());
                }
                if (records.cancelled)() {
                    return Err(ValueTreeError::Cancelled);
                }
                return Ok($ReadEnum::MemberAbsent);
            }
            let Some(root) = roots[2] else {
                $(
                    let $ba_cell = cell;
                    if $ba_match {
                        if (records.cancelled)() {
                            return Err(ValueTreeError::Cancelled);
                        }
                        return Ok($ReadEnum::MemberAbsent);
                    }
                )?
                return Err(invalid());
            };
            let result = value(
                cell,
                &root,
                keys[2].as_ref().unwrap(),
                records,
                max_payload_bytes,
                output,
            )?;
            $(
                if let Some(parent) = $op_fn(cell) {
                    let root = roots[4].ok_or_else(invalid)?;
                    let present = match value(
                        <$Cell>::Column(parent),
                        &root,
                        keys[4].as_ref().unwrap(),
                        records,
                        1,
                        &mut io::sink(),
                    )? {
                        $crate::incremental_record_value_read::RecordValueV1::Bool(b) => b,
                        _ => return Err(invalid()),
                    };
                    if !present
                        && result != $crate::incremental_record_value_read::RecordValueV1::Unit
                        || present
                            && $req_fn(cell)
                            && result == $crate::incremental_record_value_read::RecordValueV1::Unit
                    {
                        return Err(invalid());
                    }
                }
            )?
            if (records.cancelled)() {
                return Err(ValueTreeError::Cancelled);
            }
            Ok($ReadEnum::Value(result))
        }
        /// Point scope authenticates only the requested dependencies, never complete raw
        /// family absence/closure. New-record authority requires a family qualification.
        pub fn $read_fn<
            M: MerkleNodeReader,
            R: ValueNodeReader,
            E: FnMut() -> Option<ValueTreeError>,
            C: FnMut() -> bool,
        >(
            record: $RecordKey,
            cell: $Cell,
            context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
            max_payload_bytes: u64,
            output: &mut impl Write,
        ) -> Result<$ReadEnum, ValueTreeError> {
            valid_cell(record, cell)?;
            if context.root.namespace != record.namespace() {
                return Err(ValueTreeError::Invalid(concat!($prefix, " point namespace")));
            }
            let field = record.descriptor()?;
            let metadata = (
                WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
                    .map_err(ValueTreeError::Invalid)?,
                0,
            );
            let marker = context.records().key(
                field,
                WorldFieldRecordKindV1::Entry,
                &(RECORD_FORMAT_KEY, ()),
            )?;
            let outer_key = context
                .records()
                .key(field, WorldFieldRecordKindV1::Entry, &record.id)?;
            let meta_root = context
                .lookup(&metadata.0)?
                .ok_or(ValueTreeError::Invalid(concat!($prefix, " metadata absent")))?;
            let marker_root = context
                .lookup(&marker.0)?
                .ok_or(ValueTreeError::Invalid(concat!($prefix, " format absent")))?;
            let outer_root = context.lookup(&outer_key.0)?;
            let mut records = context.records();
            records.presence(&meta_root, &metadata.0, 0)?;
            value(
                <$Cell>::Record,
                &marker_root,
                &marker,
                &mut records,
                0,
                &mut io::sink(),
            )?;
            let Some(root) = outer_root else {
                if (records.cancelled)() {
                    return Err(ValueTreeError::Cancelled);
                }
                return Ok($ReadEnum::RecordAbsent);
            };
            let child = outer(record, &outer_key, &root, &mut records)?;
            let keys = child_keys(record, cell, &mut records)?;
            let roots = inner_roots(&child, &keys, &mut records)?;
            resolved(cell, &keys, &roots, &mut records, max_payload_bytes, output)
        }
    };
}
#[doc(hidden)]
pub use crate::define_relative_record_read;

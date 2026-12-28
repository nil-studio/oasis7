//! Shared exact-root WorldField record readers for nested per-record column-tree families.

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

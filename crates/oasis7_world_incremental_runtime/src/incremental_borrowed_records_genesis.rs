//! Shared multi-family borrowed StateRoot genesis helpers and work-budget scaffolding.
pub use crate::{
    incremental_field_member::{
        FieldDescriptor, MemberPayloadRefV1, MemberRecordError, MemberRecordV1,
        MemberRecordWriteContext, WorldFieldRecordKindV1, write_member_record_v1,
    },
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordV1, PresenceRecordWriteContext,
        write_field_metadata_v1,
    },
    incremental_field_write::emit as emit_field_write,
    incremental_record_tree::{self, RecordTreeLabelsV1, RecordTreeWritePolicyV1},
    incremental_semantic_key::{SemanticKeyV1, hash_semantic_key_v1},
};
pub use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_record_root::RecordRootRefV1,
    incremental_state::{StatePageWriter, StateRootV1, StateScanBudget},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
pub use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
pub use oasis7_world_state::WorldState;

pub fn write_record_metadata<W: ValueNodeWriter, C: FnMut() -> bool>(
    desc: FieldDescriptor,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<PresenceRecordV1, MemberRecordError> {
    let lim = ctx.limits;
    write_field_metadata_v1(
        desc,
        &mut PresenceRecordWriteContext {
            sink: &mut *ctx.sink,
            memory: ctx.memory,
            io: &mut *ctx.io,
            key_work: &mut *ctx.key_work,
            limits: PresenceRecordLimitsV1 {
                semantic_bytes: lim.semantic_bytes,
                record_bytes: lim.record_bytes,
            },
            cancelled: &mut ctx.cancelled,
        },
    )
}

pub fn write_record_root<K: SemanticKeyV1, W: ValueNodeWriter, C: FnMut() -> bool>(
    desc: FieldDescriptor,
    schema: [u8; 32],
    key: &K,
    child: StateRootV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    msg: &'static str,
) -> Result<MemberRecordV1, MemberRecordError> {
    let _ws = ctx
        .memory
        .reserve(8192, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let sem = hash_semantic_key_v1(
        key,
        ctx.memory,
        MemoryClass::Ordinary,
        ctx.key_work,
        &mut ctx.cancelled,
    )
    .map_err(MemberRecordError::Key)?;
    let root = RecordRootRefV1::new(schema, sem.digest, child)
        .map_err(|_| MemberRecordError::Invalid(msg))?;
    write_member_record_v1(
        desc,
        WorldFieldRecordKindV1::Entry,
        key,
        MemberPayloadRefV1::RecordRoot(&root),
        ctx,
    )
}

#[doc(hidden)]
#[macro_export]
macro_rules! define_borrowed_records_genesis_v1 {
    (
        family: ($domain:literal, $WorkTy:ident, $KindTy:ident, $KeyTy:ty, $RefTy:ty, $visit_fn:path, $prepare_fn:ident),
        |$k_var:ident| $kind_expr:expr,
        |$wr_key:ident, $wr_desc:ident, $wr_schema:ident, $wr_child:ident, $wr_ctx:ident, $wr_msg:ident| $write_outer_expr:expr,
        |$source_var:ident, $emit_var:ident| $emit_records_expr:expr
        $(, format_key: $fmt_override:expr)? $(,)?
    ) => {
        mod __genesis_impl {
            use super::super::*;
            use $crate::incremental_borrowed_records_genesis::*;

            pub struct $WorkTy { pub cells_remaining: u64, pub max_pending_node_bytes: usize, pub scan: StateScanBudget }
            impl $WorkTy {
                pub(in super::super) fn cell(&mut self) -> Result<(), ValueTreeError> {
                    self.cells_remaining = self.cells_remaining.checked_sub(1).ok_or(ValueTreeError::ResourceLimited(concat!($domain, " cell work")))?;
                    Ok(())
                }
            }
            pub(in super::super) const LABELS: RecordTreeLabelsV1 = RecordTreeLabelsV1 {
                read: concat!($domain, " child state read"), pending: concat!($domain, " pending node allowance"),
                tree: concat!($domain, " child state tree"), digest: concat!($domain, " state node digest"),
                read_allowance: concat!($domain, " child read allowance"), admission: concat!($domain, " child source admission"),
                bound: concat!($domain, " child source bound"), producer_pool: concat!($domain, " child producer pool"),
                page: concat!($domain, " child page"), write_allowance: concat!($domain, " child write allowance"),
            };
            fn spend(records: &mut u64, work: &mut $WorkTy) -> Result<(), ValueTreeError> {
                work.cell()?;
                *records = records.checked_sub(1).ok_or(ValueTreeError::ResourceLimited(concat!($domain, " records")))?;
                Ok(())
            }
            pub(in super::super) fn write_root<W: ValueNodeWriter, C: FnMut() -> bool>(
                key: $KeyTy, child: StateRootV1, ctx: &mut MemberRecordWriteContext<'_, W, C>,
            ) -> Result<MemberRecordV1, MemberRecordError> {
                let kind = { let $k_var = key; $kind_expr };
                let ($wr_key, $wr_desc, $wr_schema, $wr_child, $wr_ctx, $wr_msg) = (key, kind.descriptor()?, kind.schema(), child, ctx, concat!($domain, " record root"));
                $write_outer_expr
            }
            pub(in super::super) fn body<W: StatePageWriter + ValueNodeReader, C: FnMut() -> bool>(
                key: $KeyTy, value: $RefTy, ctx: &mut MemberRecordWriteContext<'_, W, C>, records: &mut u64, work: &mut $WorkTy,
            ) -> Result<StateRootV1, MemberRecordError> {
                let kind = { let $k_var = key; $kind_expr };
                if value.kind() != kind { return Err(MemberRecordError::Invalid(concat!($domain, " record kind"))); }
                let _scratch = ctx.memory.reserve(16 << 10, MemoryClass::Ordinary).map_err(ValueTreeError::Memory)?;
                let mut root = StateRootV1::empty(kind.namespace()).map_err(|_| MemberRecordError::Invalid(concat!($domain, " child namespace")))?;
                spend(records, work)?;
                let (meta, policy) = (write_record_metadata(kind.descriptor()?, ctx)?, RecordTreeWritePolicyV1 { max_pending_node_bytes: work.max_pending_node_bytes, labels: LABELS });
                root = incremental_record_tree::append(root, &meta.field_key, meta.value_root, ctx, policy)?;
                $visit_fn(value, |cell, payload| -> Result<(), MemberRecordError> {
                    if (ctx.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                    spend(records, work)?;
                    let rec = write_cell(key, cell, payload, ctx)?;
                    root = incremental_record_tree::append(root.clone(), &rec.field_key, rec.value_root, ctx, policy)?;
                    Ok(())
                })?;
                if (ctx.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                Ok(root)
            }
            pub fn $prepare_fn<W: StatePageWriter + ValueNodeReader, C: FnMut() -> bool, S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>>(
                $source_var: &WorldState, ctx: &mut MemberRecordWriteContext<'_, W, C>, records: &mut u64, work: &mut $WorkTy, sink: &mut S,
            ) -> Result<u64, MemberRecordError> {
                let fmt_key = RECORD_FORMAT_KEY $(.or($fmt_override))?;
                for kind in $KindTy::ALL {
                    if (ctx.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                    let desc = kind.descriptor()?;
                    spend(records, work)?;
                    let meta = write_record_metadata(desc, ctx)?;
                    emit_field_write(meta.field_key, meta.value_root, ctx, sink)?;
                    spend(records, work)?;
                    let marker = write_member_record_v1(desc, WorldFieldRecordKindV1::Entry, &(fmt_key, ()), MemberPayloadRefV1::Unit, ctx)?;
                    emit_field_write(marker.field_key, marker.value_root, ctx, sink)?;
                }
                let mut count = 0u64;
                {
                    let mut $emit_var = |key: $KeyTy, value: $RefTy| -> Result<(), MemberRecordError> {
                        let child = body(key, value, ctx, records, work)?;
                        spend(records, work)?;
                        let rec = write_root(key, child, ctx)?;
                        emit_field_write(rec.field_key, rec.value_root, ctx, sink)?;
                        count = count.checked_add(1).ok_or(MemberRecordError::Invalid(concat!($domain, " record count")))?;
                        Ok(())
                    };
                    $emit_records_expr
                }
                if (ctx.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                Ok(count)
            }
        }
        pub(super) use __genesis_impl::{LABELS, body, write_root};
        pub use __genesis_impl::{$WorkTy, $prepare_fn};
    };
}
#[doc(hidden)]
pub use crate::define_borrowed_records_genesis_v1;

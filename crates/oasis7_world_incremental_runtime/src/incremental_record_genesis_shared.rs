//! Shared helpers for record-family genesis metadata, format markers, roots, and bodies.
use crate::{
    incremental_field_member::{
        FieldDescriptor, MemberPayloadRefV1, MemberRecordError, MemberRecordV1,
        MemberRecordWriteContext, WorldFieldRecordKindV1, write_member_record_v1,
    },
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordV1, PresenceRecordWriteContext,
        write_field_metadata_v1,
    },
    incremental_field_write,
    incremental_record_tree::{self, RecordTreeWritePolicyV1},
    incremental_semantic_key::{SemanticKeyV1, hash_semantic_key_v1},
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_record_root::RecordRootRefV1,
    incremental_state::{StateNamespaceV1, StatePageWriter, StateRootV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};

pub fn write_record_metadata<W: ValueNodeWriter, C: FnMut() -> bool>(
    descriptor: FieldDescriptor,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<PresenceRecordV1, MemberRecordError> {
    write_field_metadata_v1(
        descriptor,
        &mut PresenceRecordWriteContext {
            sink: &mut *ctx.sink,
            memory: ctx.memory,
            io: &mut *ctx.io,
            key_work: &mut *ctx.key_work,
            limits: PresenceRecordLimitsV1 {
                semantic_bytes: ctx.limits.semantic_bytes,
                record_bytes: ctx.limits.record_bytes,
            },
            cancelled: &mut ctx.cancelled,
        },
    )
}

pub fn emit_metadata_and_format_marker<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    descriptor: FieldDescriptor,
    format_key: &str,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    spend: &mut dyn FnMut() -> Result<(), ValueTreeError>,
    sink: &mut S,
) -> Result<(), MemberRecordError> {
    spend()?;
    let meta = write_record_metadata(descriptor, ctx)?;
    incremental_field_write::emit(meta.field_key, meta.value_root, ctx, sink)?;
    spend()?;
    let marker = write_member_record_v1(
        descriptor,
        WorldFieldRecordKindV1::Entry,
        &(format_key, ()),
        MemberPayloadRefV1::Unit,
        ctx,
    )?;
    incremental_field_write::emit(marker.field_key, marker.value_root, ctx, sink)?;
    Ok(())
}

pub fn write_record_root<K: SemanticKeyV1 + ?Sized, W: ValueNodeWriter, C: FnMut() -> bool>(
    descriptor: FieldDescriptor,
    schema: [u8; 32],
    key: &K,
    child: StateRootV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    label: &'static str,
) -> Result<MemberRecordV1, MemberRecordError> {
    let _scratch = ctx
        .memory
        .reserve(8192, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let semantic = hash_semantic_key_v1(
        key,
        ctx.memory,
        MemoryClass::Ordinary,
        ctx.key_work,
        &mut ctx.cancelled,
    )
    .map_err(MemberRecordError::Key)?;
    let reference = RecordRootRefV1::new(schema, semantic.digest, child)
        .map_err(|_| MemberRecordError::Invalid(label))?;
    write_member_record_v1(
        descriptor,
        WorldFieldRecordKindV1::Entry,
        key,
        MemberPayloadRefV1::RecordRoot(&reference),
        ctx,
    )
}

pub fn append_metadata_row<W: StatePageWriter + ValueNodeReader, C: FnMut() -> bool>(
    descriptor: FieldDescriptor,
    namespace: StateNamespaceV1,
    policy: RecordTreeWritePolicyV1,
    namespace_error: &'static str,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    spend: &mut dyn FnMut() -> Result<(), ValueTreeError>,
) -> Result<StateRootV1, MemberRecordError> {
    let root =
        StateRootV1::empty(namespace).map_err(|_| MemberRecordError::Invalid(namespace_error))?;
    spend()?;
    let meta = write_record_metadata(descriptor, ctx)?;
    Ok(incremental_record_tree::append(
        root,
        &meta.field_key,
        meta.value_root,
        ctx,
        policy,
    )?)
}

/// Shared body loop for record-family genesis builders.
/// `poll_cancel_before_spend` is parameterized so evaluation order and
/// cancellation checkpoints match each family identically.
#[doc(hidden)]
#[macro_export]
macro_rules! build_record_genesis_body_v1 {
    (
        descriptor: $descriptor:expr,
        namespace: $namespace:expr,
        namespace_error: $namespace_error:literal,
        policy: $policy:expr,
        ctx: $ctx:expr,
        spend: || $spend:expr,
        poll_cancel_before_spend: $poll:expr,
        reserve_scratch: $reserve:expr,
        visit: |$visitor:ident| $visit_expr:expr,
        write_cell: |$wc_cell:ident, $wc_payload:ident, $wc_ctx:ident| $write_cell_expr:expr
        $(, after_metadata: |$root_after_meta:ident| $after_meta:expr)?
        $(, check_leaf_count: ($expected_leaves:expr, $leaf_err:literal))?
        $(,)?
    ) => {{
        let _scratch = if $reserve {
            Some(
                $ctx.memory
                    .reserve(16 << 10, MemoryClass::Ordinary)
                    .map_err(ValueTreeError::Memory)?,
            )
        } else {
            None
        };
        let mut root = $crate::incremental_record_genesis_shared::append_metadata_row(
            $descriptor,
            $namespace,
            $policy,
            $namespace_error,
            $ctx,
            &mut || $spend,
        )?;
        $(
            let $root_after_meta = root;
            root = $after_meta?;
        )?
        {
            let mut on_cell = |cell, payload| -> Result<(), MemberRecordError> {
                if $poll && ($ctx.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                $spend?;
                let ($wc_cell, $wc_payload, $wc_ctx) = (cell, payload, &mut *$ctx);
                let row = $write_cell_expr?;
                root = incremental_record_tree::append(
                    root.clone(),
                    &row.field_key,
                    row.value_root,
                    $ctx,
                    $policy,
                )?;
                Ok(())
            };
            let $visitor = &mut on_cell;
            $visit_expr?;
        }
        if ($ctx.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        $(
            if root.leaf_count != $expected_leaves {
                return Err(MemberRecordError::Invalid($leaf_err));
            }
        )?
        Ok::<StateRootV1, MemberRecordError>(root)
    }};
}
#[doc(hidden)]
pub use crate::build_record_genesis_body_v1;

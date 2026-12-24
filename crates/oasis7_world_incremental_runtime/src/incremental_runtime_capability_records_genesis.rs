use super::*;
use crate::{
    incremental_record_genesis_shared::{
        build_record_genesis_body_v1, emit_metadata_and_format_marker, write_record_root,
    },
    incremental_record_tree::{self, RecordTreeLabelsV1, RecordTreeWritePolicyV1},
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{StatePageWriter, StateRootV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};

/// One continuous allowance across all three families, all child cells and outer rows.
pub struct RuntimeCapabilityRecordsWorkV1 {
    pub cells_remaining: u64,
    pub max_pending_node_bytes: usize,
}
impl RuntimeCapabilityRecordsWorkV1 {
    pub(super) fn spend(&mut self) -> Result<(), ValueTreeError> {
        self.cells_remaining =
            self.cells_remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited(
                    "Runtime capability execution cells",
                ))?;
        Ok(())
    }
}
pub(super) const FORMAT_KEY: &str = "runtime_capability_execution_closure_v1";
pub(super) const LABELS: RecordTreeLabelsV1 = RecordTreeLabelsV1 {
    read: "Runtime capability execution read",
    pending: "Runtime capability execution pending",
    tree: "Runtime capability execution tree",
    digest: "Runtime capability execution digest",
    read_allowance: "Runtime capability execution read allowance",
    admission: "Runtime capability execution admission",
    bound: "Runtime capability execution bound",
    producer_pool: "Runtime capability execution pool",
    page: "Runtime capability execution page",
    write_allowance: "Runtime capability execution write allowance",
};
pub(super) fn body<W: StatePageWriter + ValueNodeReader, C: FnMut() -> bool>(
    value: RuntimeCapabilityRecordRefV1<'_>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut RuntimeCapabilityRecordsWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    let kind = value.kind();
    let policy = RecordTreeWritePolicyV1 {
        max_pending_node_bytes: work.max_pending_node_bytes,
        labels: LABELS,
    };
    build_record_genesis_body_v1! {
        descriptor: kind.descriptor(),
        namespace: kind.namespace(),
        namespace_error: "Runtime capability execution namespace",
        policy: policy,
        ctx: ctx,
        spend: || work.spend(),
        poll_cancel_before_spend: true,
        reserve_scratch: true,
        visit: |on_cell| visit_runtime_capability_record_v1(value, on_cell),
        write_cell: |cell, payload, wc_ctx| write_cell(kind, cell, payload, wc_ctx),
        check_leaf_count: (kind.leaf_count(), "Runtime capability exhaustive leaf count"),
    }
}
pub(super) fn write_root<W: ValueNodeWriter, C: FnMut() -> bool>(
    key: RuntimeCapabilityRecordKeyV1<'_>,
    child: StateRootV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<MemberRecordV1, MemberRecordError> {
    write_record_root(
        key.kind.descriptor(),
        key.kind.schema(),
        &key.id,
        child,
        ctx,
        "Runtime capability execution root",
    )
}
/// Provisional output only. No activation receipt or business permission is issued.
pub fn prepare_runtime_capability_records_genesis_v1<
    W: StatePageWriter + ValueNodeReader,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &RuntimeCapabilityRecordsRefV1<'_>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut RuntimeCapabilityRecordsWorkV1,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let _operation = ctx
        .memory
        .reserve(16 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    for kind in RuntimeCapabilityRecordKindV1::ALL {
        emit_metadata_and_format_marker(
            kind.descriptor(),
            FORMAT_KEY,
            ctx,
            &mut || work.spend(),
            sink,
        )?;
    }
    let mut count = 0u64;
    let mut emit = |id, value: RuntimeCapabilityRecordRefV1<'_>| -> Result<(), MemberRecordError> {
        let kind = value.kind();
        let child = body(value, ctx, work)?;
        work.spend()?;
        let row = write_root(RuntimeCapabilityRecordKeyV1 { kind, id }, child, ctx)?;
        crate::incremental_field_write::emit(row.field_key, row.value_root, ctx, sink)?;
        count = count.checked_add(1).ok_or(MemberRecordError::Invalid(
            "Runtime capability execution count",
        ))?;
        Ok(())
    };
    for (id, value) in source.nonces {
        emit(id.as_str(), RuntimeCapabilityRecordRefV1::Nonce(value))?;
    }
    for (id, value) in source.budgets {
        emit(id.as_str(), RuntimeCapabilityRecordRefV1::Budget(value))?;
    }
    for (id, value) in source.effect_links {
        emit(id.as_str(), RuntimeCapabilityRecordRefV1::EffectLink(value))?;
    }
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(count)
}

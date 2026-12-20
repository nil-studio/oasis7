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
use oasis7_world_state::WorldState;

/// One continuous allowance across both families, all child cells and outer rows.
pub struct FactoryAuthorityWorkV1 {
    pub cells_remaining: u64,
    pub max_pending_node_bytes: usize,
}
impl FactoryAuthorityWorkV1 {
    pub(super) fn spend(&mut self) -> Result<(), ValueTreeError> {
        self.cells_remaining = self
            .cells_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("factory authority cells"))?;
        Ok(())
    }
}
pub(super) const FORMAT_KEY: &str = "factory_authority_closure_v1";
pub(super) const LABELS: RecordTreeLabelsV1 = RecordTreeLabelsV1 {
    read: "factory authority read",
    pending: "factory authority pending",
    tree: "factory authority tree",
    digest: "factory authority digest",
    read_allowance: "factory authority read allowance",
    admission: "factory authority admission",
    bound: "factory authority bound",
    producer_pool: "factory authority pool",
    page: "factory authority page",
    write_allowance: "factory authority write allowance",
};
pub(super) fn body<W: StatePageWriter + ValueNodeReader, C: FnMut() -> bool>(
    value: FactoryAuthorityRecordRefV1<'_>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut FactoryAuthorityWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    let kind = value.kind();
    let policy = RecordTreeWritePolicyV1 {
        max_pending_node_bytes: work.max_pending_node_bytes,
        labels: LABELS,
    };
    build_record_genesis_body_v1! {
        descriptor: kind.descriptor()?,
        namespace: kind.namespace(),
        namespace_error: "factory authority namespace",
        policy: policy,
        ctx: ctx,
        spend: || work.spend(),
        poll_cancel_before_spend: true,
        reserve_scratch: true,
        visit: |on_cell| visit_factory_authority_record_v1(value, on_cell),
        write_cell: |cell, payload, wc_ctx| write_cell(kind, cell, payload, wc_ctx),
    }
}
pub(super) fn write_root<W: ValueNodeWriter, C: FnMut() -> bool>(
    key: FactoryAuthorityRecordKeyV1<'_>,
    child: StateRootV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<MemberRecordV1, MemberRecordError> {
    write_record_root(
        key.kind.descriptor()?,
        key.kind.schema(),
        &key.id,
        child,
        ctx,
        "factory authority root",
    )
}
/// Provisional output only. No activation receipt or business permission is issued.
pub fn prepare_factory_authority_genesis_v1<
    W: StatePageWriter + ValueNodeReader,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut FactoryAuthorityWorkV1,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let _operation = ctx
        .memory
        .reserve(16 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    for kind in FactoryAuthorityRecordKindV1::ALL {
        emit_metadata_and_format_marker(
            kind.descriptor()?,
            FORMAT_KEY,
            ctx,
            &mut || work.spend(),
            sink,
        )?;
    }
    let mut count = 0u64;
    let mut emit = |id, value: FactoryAuthorityRecordRefV1<'_>| -> Result<(), MemberRecordError> {
        let kind = value.kind();
        let child = body(value, ctx, work)?;
        work.spend()?;
        let row = write_root(FactoryAuthorityRecordKeyV1 { kind, id }, child, ctx)?;
        crate::incremental_field_write::emit(row.field_key, row.value_root, ctx, sink)?;
        count = count
            .checked_add(1)
            .ok_or(MemberRecordError::Invalid("factory authority count"))?;
        Ok(())
    };
    for (id, value) in &source.factory_site_authorities {
        emit(id.as_str(), FactoryAuthorityRecordRefV1::Site(value))?;
    }
    for (id, value) in &source.factory_construction_power_profiles {
        emit(id.as_str(), FactoryAuthorityRecordRefV1::Power(value))?;
    }
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(count)
}

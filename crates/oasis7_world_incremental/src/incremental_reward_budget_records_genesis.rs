use super::*;
use crate::{
    incremental_field_presence::PresenceRecordV1,
    incremental_record_genesis_shared::{
        build_record_genesis_body_v1, emit_metadata_and_format_marker, write_record_metadata,
        write_record_root,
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
pub struct RewardRecordsWorkV1 {
    pub cells_remaining: u64,
    pub max_pending_node_bytes: usize,
}
impl RewardRecordsWorkV1 {
    pub(super) fn cell(&mut self) -> Result<(), ValueTreeError> {
        self.cells_remaining = self
            .cells_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("reward record cells"))?;
        Ok(())
    }
}
pub(super) const LABELS: RecordTreeLabelsV1 = RecordTreeLabelsV1 {
    read: "reward record read",
    pending: "reward record pending",
    tree: "reward record tree",
    digest: "reward record digest",
    read_allowance: "reward record read allowance",
    admission: "reward record admission",
    bound: "reward record bound",
    producer_pool: "reward record producer pool",
    page: "reward record page",
    write_allowance: "reward record write allowance",
};
pub(super) fn metadata<W: ValueNodeWriter, C: FnMut() -> bool>(
    kind: RewardRecordKindV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<PresenceRecordV1, MemberRecordError> {
    write_record_metadata(kind.descriptor()?, ctx)
}
pub(super) fn root<W: ValueNodeWriter, C: FnMut() -> bool>(
    key: RewardRecordKeyV1,
    child: StateRootV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<MemberRecordV1, MemberRecordError> {
    write_record_root(
        key.kind.descriptor()?,
        key.kind.schema(),
        &key.index,
        child,
        ctx,
        "reward record root",
    )
}
pub(super) fn body<W: ValueNodeReader + StatePageWriter, C: FnMut() -> bool>(
    key: RewardRecordKeyV1,
    source: RewardRecordRefV1<'_>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut RewardRecordsWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    if source.kind() != key.kind {
        return Err(MemberRecordError::Invalid("reward record source kind"));
    }
    let policy = RecordTreeWritePolicyV1 {
        max_pending_node_bytes: work.max_pending_node_bytes,
        labels: LABELS,
    };
    build_record_genesis_body_v1! {
        descriptor: key.kind.descriptor()?,
        namespace: key.kind.namespace(),
        namespace_error: "reward record namespace",
        policy: policy,
        ctx: ctx,
        spend: || work.cell(),
        poll_cancel_before_spend: false,
        reserve_scratch: true,
        visit: |on_cell| visit_reward_record_v1(source, on_cell),
        write_cell: |cell, payload, wc_ctx| write_cell(key, cell, payload, wc_ctx),
    }
}
/// Complete provisional GEN; Vec ordinal and original embedded epoch are independent.
pub fn prepare_reward_records_genesis_v1<
    W: ValueNodeReader + StatePageWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut RewardRecordsWorkV1,
    sink: &mut S,
) -> Result<(), MemberRecordError> {
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let _operation = ctx
        .memory
        .reserve(16 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    for kind in RewardRecordKindV1::ALL {
        emit_metadata_and_format_marker(
            kind.descriptor()?,
            FORMAT,
            ctx,
            &mut || work.cell(),
            sink,
        )?;
    }
    let length = u64::try_from(source.reward_mint_records.len())
        .map_err(|_| MemberRecordError::Invalid("reward mint length"))?;
    work.cell()?;
    let row = write_member_record_v1(
        RewardRecordKindV1::Mint.descriptor()?,
        WorldFieldRecordKindV1::Entry,
        &(FORMAT, "length"),
        MemberPayloadRefV1::U64(length),
        ctx,
    )?;
    crate::incremental_field_write::emit(row.field_key, row.value_root, ctx, sink)?;
    let mut emit = |key, value| -> Result<(), MemberRecordError> {
        let child = body(key, value, ctx, work)?;
        work.cell()?;
        let row = root(key, child, ctx)?;
        crate::incremental_field_write::emit(row.field_key, row.value_root, ctx, sink)?;
        Ok(())
    };
    for (epoch, value) in &source.system_order_pool_budgets {
        emit(
            RewardRecordKeyV1 {
                kind: RewardRecordKindV1::Pool,
                index: *epoch,
            },
            RewardRecordRefV1::Pool(value),
        )?;
    }
    for (index, value) in source.reward_mint_records.iter().enumerate() {
        emit(
            RewardRecordKeyV1 {
                kind: RewardRecordKindV1::Mint,
                index: index as u64,
            },
            RewardRecordRefV1::Mint(value),
        )?;
    }
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(())
}

use super::*;
use crate::{
    incremental_field_presence::PresenceRecordV1,
    incremental_record_genesis_shared::{
        build_record_genesis_body_v1, write_record_metadata, write_record_root,
    },
    incremental_record_tree::{self, RecordTreeLabelsV1, RecordTreeWritePolicyV1},
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{StatePageWriter, StateRootV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
pub struct FixedEconomyWorkV1 {
    pub cells_remaining: u64,
    pub max_pending_node_bytes: usize,
}
impl FixedEconomyWorkV1 {
    pub(super) fn cell(&mut self) -> Result<(), ValueTreeError> {
        self.cells_remaining = self
            .cells_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("fixed economy cells"))?;
        Ok(())
    }
}
pub(super) const LABELS: RecordTreeLabelsV1 = RecordTreeLabelsV1 {
    read: "fixed economy tree read",
    pending: "fixed economy pending",
    tree: "fixed economy tree",
    digest: "fixed economy digest",
    read_allowance: "fixed economy tree allowance",
    admission: "fixed economy page allocation",
    bound: "fixed economy page bound",
    producer_pool: "fixed economy producer pool",
    page: "fixed economy page",
    write_allowance: "fixed economy page allowance",
};
pub(super) fn metadata<W: ValueNodeWriter, C: FnMut() -> bool>(
    field: FixedEconomyFieldV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<PresenceRecordV1, MemberRecordError> {
    write_record_metadata(field.descriptor()?, ctx)
}
pub(super) fn write_root<W: ValueNodeWriter, C: FnMut() -> bool>(
    field: FixedEconomyFieldV1,
    root: StateRootV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<MemberRecordV1, MemberRecordError> {
    write_record_root(
        field.descriptor()?,
        field.schema(),
        &(),
        root,
        ctx,
        "fixed economy root",
    )
}
fn body<W: ValueNodeReader + StatePageWriter, C: FnMut() -> bool>(
    source: FixedEconomyRecordRefV1<'_>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut FixedEconomyWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    let field = source.field();
    let policy = RecordTreeWritePolicyV1 {
        max_pending_node_bytes: work.max_pending_node_bytes,
        labels: LABELS,
    };
    build_record_genesis_body_v1! {
        descriptor: field.descriptor()?,
        namespace: field.namespace(),
        namespace_error: "fixed economy namespace",
        policy: policy,
        ctx: ctx,
        spend: || work.cell(),
        poll_cancel_before_spend: false,
        reserve_scratch: false,
        visit: |on_cell| visit_fixed_economy_record_v1(source, on_cell),
        write_cell: |column, payload, wc_ctx| write_cell(field, Some(column), payload, wc_ctx),
        after_metadata: |root_after_meta| {
            work.cell()?;
            let marker = write_cell(field, None, MemberPayloadRefV1::Unit, ctx)?;
            incremental_record_tree::append(
                root_after_meta,
                &marker.field_key,
                marker.value_root,
                ctx,
                policy,
            )
        },
    }
}
/// Provisional borrowed production of all four mandatory global values.
pub fn prepare_fixed_economy_genesis_v1<
    W: ValueNodeReader + StatePageWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut FixedEconomyWorkV1,
    sink: &mut S,
) -> Result<(), MemberRecordError> {
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    // Retain bounded bookkeeping admission across returned child roots/rows.
    let _operation = ctx
        .memory
        .reserve(16 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    for value in [
        FixedEconomyRecordRefV1::Supply(&source.main_token_supply),
        FixedEconomyRecordRefV1::AssetConfig(&source.reward_asset_config),
        FixedEconomyRecordRefV1::PowerReserve(&source.protocol_power_reserve),
        FixedEconomyRecordRefV1::SignaturePolicy(&source.reward_signature_governance_policy),
    ] {
        if (ctx.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        let field = value.field();
        work.cell()?;
        let meta = metadata(field, ctx)?;
        crate::incremental_field_write::emit(meta.field_key, meta.value_root, ctx, sink)?;
        let root = body(value, ctx, work)?;
        work.cell()?;
        let reference = write_root(field, root, ctx)?;
        crate::incremental_field_write::emit(reference.field_key, reference.value_root, ctx, sink)?;
    }
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(())
}

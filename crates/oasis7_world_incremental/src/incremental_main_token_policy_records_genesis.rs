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
pub struct MainTokenPolicyWorkV1 {
    pub cells_remaining: u64,
    pub max_pending_node_bytes: usize,
}
impl MainTokenPolicyWorkV1 {
    pub(super) fn cell(&mut self) -> Result<(), ValueTreeError> {
        self.cells_remaining = self
            .cells_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("main token policy cells"))?;
        Ok(())
    }
}
pub(super) const LABELS: RecordTreeLabelsV1 = RecordTreeLabelsV1 {
    read: "main token policy read",
    pending: "main token policy pending",
    tree: "main token policy tree",
    digest: "main token policy digest",
    read_allowance: "main token policy read allowance",
    admission: "main token policy admission",
    bound: "main token policy bound",
    producer_pool: "main token policy producer pool",
    page: "main token policy page",
    write_allowance: "main token policy write allowance",
};
pub(super) fn metadata<W: ValueNodeWriter, C: FnMut() -> bool>(
    kind: MainTokenPolicyKindV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<PresenceRecordV1, MemberRecordError> {
    write_record_metadata(kind.descriptor()?, ctx)
}
pub(super) fn root<W: ValueNodeWriter, C: FnMut() -> bool>(
    key: MainTokenPolicyKeyV1<'_>,
    child: StateRootV1,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<MemberRecordV1, MemberRecordError> {
    with_policy_key!(
        key,
        original => write_record_root(
            key.kind().descriptor()?,
            key.kind().schema(),
            original,
            child,
            ctx,
            "main token policy root",
        )
    )
}
pub(super) fn body<W: ValueNodeReader + StatePageWriter, C: FnMut() -> bool>(
    key: MainTokenPolicyKeyV1<'_>,
    source: MainTokenPolicyRecordRefV1<'_>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut MainTokenPolicyWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    if source.kind() != key.kind() {
        return Err(MemberRecordError::Invalid("main token policy source kind"));
    }
    let policy = RecordTreeWritePolicyV1 {
        max_pending_node_bytes: work.max_pending_node_bytes,
        labels: LABELS,
    };
    build_record_genesis_body_v1! {
        descriptor: key.kind().descriptor()?,
        namespace: key.kind().namespace(),
        namespace_error: "main token policy namespace",
        policy: policy,
        ctx: ctx,
        spend: || work.cell(),
        poll_cancel_before_spend: false,
        reserve_scratch: true,
        visit: |on_cell| visit_main_token_policy_record_v1(source, on_cell),
        write_cell: |cell, payload, wc_ctx| write_cell(key.kind(), cell, payload, wc_ctx),
    }
}
/// Complete provisional GEN; original outer keys and embedded identities are independent.
pub fn prepare_main_token_policy_genesis_v1<
    W: ValueNodeReader + StatePageWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut MainTokenPolicyWorkV1,
    sink: &mut S,
) -> Result<(), MemberRecordError> {
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let _operation = ctx
        .memory
        .reserve(16 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    for kind in MainTokenPolicyKindV1::ALL {
        emit_metadata_and_format_marker(
            kind.descriptor()?,
            FORMAT,
            ctx,
            &mut || work.cell(),
            sink,
        )?;
    }
    let mut emit = |key, value| -> Result<(), MemberRecordError> {
        let child = body(key, value, ctx, work)?;
        work.cell()?;
        let row = root(key, child, ctx)?;
        crate::incremental_field_write::emit(row.field_key, row.value_root, ctx, sink)?;
        Ok(())
    };
    emit(
        MainTokenPolicyKeyV1::Config,
        MainTokenPolicyRecordRefV1::Config(&source.main_token_config),
    )?;
    for (id, value) in &source.main_token_genesis_buckets {
        emit(
            MainTokenPolicyKeyV1::Bucket(id),
            MainTokenPolicyRecordRefV1::Bucket(value),
        )?;
    }
    for (epoch, value) in &source.main_token_epoch_issuance_records {
        emit(
            MainTokenPolicyKeyV1::Issuance(*epoch),
            MainTokenPolicyRecordRefV1::Issuance(value),
        )?;
    }
    for (id, value) in &source.restricted_starter_claim_grants {
        emit(
            MainTokenPolicyKeyV1::Grant(id),
            MainTokenPolicyRecordRefV1::Grant(value),
        )?;
    }
    for (id, value) in &source.main_token_scheduled_policy_updates {
        emit(
            MainTokenPolicyKeyV1::Scheduled(*id),
            MainTokenPolicyRecordRefV1::Scheduled(value),
        )?;
    }
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(())
}

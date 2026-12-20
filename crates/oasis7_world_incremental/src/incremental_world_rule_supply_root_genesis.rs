use super::*;
use crate::incremental_world_rule_root_support::world_rule_genesis_body_v1;
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{StateDeltaV1, StatePageWriter, StateWriteV1},
};
use std::cell::RefCell;
fn body<W: ValueNodeReader + StatePageWriter, C: FnMut() -> bool>(
    owner: SupplyRootKeyV1<'_>,
    source: SupplyRootSourceV1<'_>,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    remaining: &mut u64,
    max_pending: usize,
) -> Result<MemberRecordV1, MemberRecordError> {
    world_rule_genesis_body_v1! {
        owner: owner,
        source: source,
        context: context,
        remaining: remaining,
        max_pending: max_pending,
        empty_label: "supply genesis empty tree",
        cells_label: "supply genesis cells",
        visit: |step| profile::visit(source, step),
        write_ref: |root| write_supply_root_reference_v1(owner, root, context),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SupplyRootGenesisCountsV1 {
    pub authorizations: u64,
    pub batches: u64,
}
pub fn prepare_supply_root_genesis_v1<
    W: ValueNodeReader + StatePageWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &oasis7_world_state::state::WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    remaining: &mut u64,
    max_pending: usize,
    sink: &mut S,
) -> Result<SupplyRootGenesisCountsV1, MemberRecordError> {
    let mut counts = SupplyRootGenesisCountsV1::default();
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    if let Some(rules) = &source.world_rules {
        for (key, value) in &rules.supply_authorizations {
            let row = body(
                SupplyRootKeyV1::Authorization(key),
                SupplyRootSourceV1::Authorization(value),
                context,
                remaining,
                max_pending,
            )?;
            *remaining = remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited(
                    "supply genesis outer cells",
                ))?;
            crate::incremental_field_write::emit(row.field_key, row.value_root, context, sink)?;
            counts.authorizations = counts
                .authorizations
                .checked_add(1)
                .ok_or(MemberRecordError::Invalid("supply authorization count"))?;
        }
        for (key, value) in &rules.supply_batches {
            let row = body(
                SupplyRootKeyV1::Batch(key),
                SupplyRootSourceV1::Batch(value),
                context,
                remaining,
                max_pending,
            )?;
            *remaining = remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited(
                    "supply genesis outer cells",
                ))?;
            crate::incremental_field_write::emit(row.field_key, row.value_root, context, sink)?;
            counts.batches = counts
                .batches
                .checked_add(1)
                .ok_or(MemberRecordError::Invalid("supply batch count"))?;
        }
    }
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(counts)
}

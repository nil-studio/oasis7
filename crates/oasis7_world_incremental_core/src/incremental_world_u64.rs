//! Closed, borrowed genesis production for required World u64 fields.
use crate::{
    incremental_field_member::{MemberPayloadRefV1, MemberRecordError, MemberRecordWriteContext},
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_field_read::WorldFieldReadContextV1,
    incremental_projection::{FieldDescriptor, FieldShape},
    incremental_sparse_table::{
        RequiredSparseValueSchemaV1, SparseRequiredOverlayMutationPlanV1, SparseTableLabelsV1,
        SparseTableSchemaV1, emit_genesis_required_value_v1, mutate_overlay_required_value_v1,
        read_authenticated_required_value_v1, read_overlay_required_value_v1,
    },
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionWriteV1, PreparedGuard},
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::state::WorldState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldU64FieldV1 {
    Time,
    NextIndustrySettlementOrder,
    NextModuleReleaseRequestId,
    NextModuleInstanceId,
    NextModuleMarketOrderId,
    NextModuleMarketSaleId,
    AgentClaimLastProcessedEpoch,
}
impl WorldU64FieldV1 {
    pub const ALL: [Self; 7] = [
        Self::Time,
        Self::NextIndustrySettlementOrder,
        Self::NextModuleReleaseRequestId,
        Self::NextModuleInstanceId,
        Self::NextModuleMarketOrderId,
        Self::NextModuleMarketSaleId,
        Self::AgentClaimLastProcessedEpoch,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::NextIndustrySettlementOrder => "next_industry_settlement_order",
            Self::NextModuleReleaseRequestId => "next_module_release_request_id",
            Self::NextModuleInstanceId => "next_module_instance_id",
            Self::NextModuleMarketOrderId => "next_module_market_order_id",
            Self::NextModuleMarketSaleId => "next_module_market_sale_id",
            Self::AgentClaimLastProcessedEpoch => "agent_claim_last_processed_epoch",
        }
    }
    pub fn namespace(self) -> StateNamespaceV1 {
        match self {
            Self::AgentClaimLastProcessedEpoch => StateNamespaceV1::Scheduler,
            _ => StateNamespaceV1::Allocator,
        }
    }
    pub fn descriptor(self) -> Result<FieldDescriptor, MemberRecordError> {
        <Self as SparseTableSchemaV1>::descriptor(self)
            .map_err(|_| MemberRecordError::Invalid("world u64 registration"))
    }
    pub fn value(self, source: &WorldState) -> u64 {
        match self {
            Self::Time => source.time,
            Self::NextIndustrySettlementOrder => source.next_industry_settlement_order,
            Self::NextModuleReleaseRequestId => source.next_module_release_request_id,
            Self::NextModuleInstanceId => source.next_module_instance_id,
            Self::NextModuleMarketOrderId => source.next_module_market_order_id,
            Self::NextModuleMarketSaleId => source.next_module_market_sale_id,
            Self::AgentClaimLastProcessedEpoch => source.agent_claim_last_processed_epoch,
        }
    }
}

impl SparseTableSchemaV1 for WorldU64FieldV1 {
    fn field_name(self) -> &'static str {
        self.name()
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Value
    }
    fn namespace(self) -> StateNamespaceV1 {
        self.namespace()
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "world u64 registration",
            records_limit: "world u64 records",
            count_overflow: "world u64 count",
            missing_metadata: "world u64 missing metadata",
            overlay_pool: "world u64 overlay pool/class",
            writer_key: "world u64 writer key",
        }
    }
}

impl RequiredSparseValueSchemaV1 for WorldU64FieldV1 {
    fn missing_entry_label(self) -> &'static str {
        "world u64 missing entry"
    }
}

/// All outputs are provisional. Caller admits its batch/index and discards the
/// entire prefix on error; success does not authorize a partial World root.
pub fn prepare_world_u64_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records_remaining: &mut u64,
    sink: &mut S,
) -> Result<(), MemberRecordError> {
    for field in WorldU64FieldV1::ALL {
        emit_genesis_required_value_v1(
            field,
            MemberPayloadRefV1::U64(field.value(source)),
            context,
            records_remaining,
            sink,
        )?;
    }
    Ok(())
}

/// Read a required scalar from its registered fixed namespace root. Absence and
/// wrong codec are errors, never an implicit zero or signed reinterpretation.
pub fn read_world_u64_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldU64FieldV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<u64, ValueTreeError> {
    read_authenticated_required_value_v1(field, context, |root, key, bytes, context| {
        context.records().unsigned(root, key, bytes)
    })
}

/// Reads the current shared overlay, retaining both required read dependencies.
/// Any error poisons the transaction via contribute; it never reads a live head.
pub fn read_world_u64_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldU64FieldV1,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<u64, WorldFieldOverlayErrorV1> {
    read_overlay_required_value_v1(field, context, |root, key, bytes, records| {
        records.unsigned(root, key, bytes)
    })
}

/// Writes an owner-decided final scalar against the current overlay. Does not
/// allocate IDs or authorize time/era changes. Every failure poisons the txn.
pub fn change_world_u64_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    field: WorldU64FieldV1,
    expected: u64,
    after: u64,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    mutate_overlay_required_value_v1(
        field,
        context,
        write,
        guard,
        live,
        |root, key, bytes, records| {
            let current = records.unsigned(root, key, bytes)?;
            if current != expected {
                return Err(ValueTreeError::Invalid("world u64 expected value").into());
            }
            if current == after {
                return Ok(SparseRequiredOverlayMutationPlanV1::NoOp);
            }
            Ok(SparseRequiredOverlayMutationPlanV1::Write(
                MemberPayloadRefV1::U64(after),
            ))
        },
    )
}

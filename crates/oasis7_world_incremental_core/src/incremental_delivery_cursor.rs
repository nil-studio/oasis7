//! Typed delivery cursor storage; business advancement remains with its owner.
use crate::{
    incremental_field_member::*,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_field_read::WorldFieldReadContextV1,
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
use oasis7_world_state::state::ProductValidationDeliveryCursor;

/// Declarative [`SparseTableSchemaV1`] binding for `WorldState.product_validation_delivery_cursor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryCursorTableV1;

impl SparseTableSchemaV1 for DeliveryCursorTableV1 {
    fn field_name(self) -> &'static str {
        "product_validation_delivery_cursor"
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Value
    }
    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Scheduler
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "delivery cursor registration",
            records_limit: "delivery cursor records",
            count_overflow: "delivery cursor count",
            missing_metadata: "delivery cursor missing metadata",
            overlay_pool: "delivery cursor overlay pool/class",
            writer_key: "delivery cursor writer key",
        }
    }
}

impl RequiredSparseValueSchemaV1 for DeliveryCursorTableV1 {
    fn missing_entry_label(self) -> &'static str {
        "delivery cursor missing entry"
    }
}

/// Both outputs remain provisional until the complete caller transaction succeeds.
pub fn prepare_delivery_cursor_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    cursor: &ProductValidationDeliveryCursor,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records_remaining: &mut u64,
    sink: &mut S,
) -> Result<(), MemberRecordError> {
    emit_genesis_required_value_v1(
        DeliveryCursorTableV1,
        MemberPayloadRefV1::DeliveryCursor(cursor),
        context,
        records_remaining,
        sink,
    )
}

pub fn read_delivery_cursor_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<ProductValidationDeliveryCursor, ValueTreeError> {
    read_authenticated_required_value_v1(
        DeliveryCursorTableV1,
        context,
        |root, key, bytes, context| {
            context
                .records()
                .fixed(root, key, bytes, MemberPayloadCodecV1::DeliveryCursor)
                .map(decode)
        },
    )
}

fn decode(payload: [u8; 16]) -> ProductValidationDeliveryCursor {
    ProductValidationDeliveryCursor {
        event_id_era: u64::from_be_bytes(payload[..8].try_into().unwrap()),
        routed_through_event_id: u64::from_be_bytes(payload[8..].try_into().unwrap()),
    }
}

pub fn read_delivery_cursor_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<ProductValidationDeliveryCursor, WorldFieldOverlayErrorV1> {
    read_overlay_required_value_v1(
        DeliveryCursorTableV1,
        context,
        |root, key, bytes, records| {
            records
                .fixed(root, key, bytes, MemberPayloadCodecV1::DeliveryCursor)
                .map(decode)
        },
    )
}

/// Saves the original owner's final cursor; does not advance or dispatch work.
pub fn change_delivery_cursor_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    expected: &ProductValidationDeliveryCursor,
    after: &ProductValidationDeliveryCursor,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    mutate_overlay_required_value_v1(
        DeliveryCursorTableV1,
        context,
        write,
        guard,
        live,
        |root, key, bytes, records| {
            let current =
                decode(records.fixed(root, key, bytes, MemberPayloadCodecV1::DeliveryCursor)?);
            if &current != expected {
                return Err(ValueTreeError::Invalid("delivery cursor expected value").into());
            }
            if &current == after {
                return Ok(SparseRequiredOverlayMutationPlanV1::NoOp);
            }
            Ok(SparseRequiredOverlayMutationPlanV1::Write(
                MemberPayloadRefV1::DeliveryCursor(after),
            ))
        },
    )
}

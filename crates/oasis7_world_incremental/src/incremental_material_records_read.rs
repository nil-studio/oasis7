//! Exact-root reads. A parsed outer edge alone is not a closure proof.
use super::*;
pub use crate::incremental_record_value_read::RecordValueV1 as MaterialValueV1;
use crate::{
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_record_value_read::{
        RecordReadLabelsV1, RecordReadProfileV1, RecordRootEdgeSpecV1, RecordRootInspectLabelsV1,
        inspect_record_root_v1, qualified_owner_digest_v1, read_record_root_edge_v1,
        read_record_value_v1,
    },
};
use oasis7_formal_protocol::{
    incremental_state::{MerkleNodeReader, StateRootV1},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
const LABELS: RecordReadLabelsV1 = RecordReadLabelsV1 {
    utf8: "material text UTF-8",
    ledger_utf8: "material ledger UTF-8",
    ledger_frame: "material ledger frame",
    boolean: "material bool",
    fixed: "material fixed codec",
    profile: "material expected profile",
    integer: "material integer range",
};
fn edge_spec(kind: MaterialRecordKindV1) -> Result<RecordRootEdgeSpecV1, ValueTreeError> {
    use crate::incremental_record_key_read::OriginalKeyKind;
    Ok(RecordRootEdgeSpecV1 {
        descriptor: kind.descriptor()?,
        namespace: kind.namespace(),
        schema: kind.schema(),
        key_kind: Some(match kind {
            MaterialRecordKindV1::Profile => OriginalKeyKind::Text,
            MaterialRecordKindV1::Transfer => OriginalKeyKind::Unsigned,
        }),
        global_key_error: "material global key",
        framing_error: "material record root framing",
        outer_key_error: "material outer key",
        binding_error: "material record root binding",
    })
}
pub(super) fn cell_key<R: ValueNodeReader, C: FnMut() -> bool>(
    kind: MaterialRecordKindV1,
    cell: MaterialCellV1,
    records: &mut InventoryValueReader<'_, '_, R, C>,
) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
    if !cell.accepts(kind) {
        return Err(ValueTreeError::Invalid("material cell owner"));
    }
    if cell == MaterialCellV1::Record {
        records.key(kind.descriptor()?, WorldFieldRecordKindV1::Entry, &())
    } else {
        records.key(
            kind.descriptor()?,
            WorldFieldRecordKindV1::Entry,
            &((), cell.name()),
        )
    }
}
pub(super) fn value<R: ValueNodeReader, C: FnMut() -> bool>(
    cell: MaterialCellV1,
    root: &[u8; 32],
    key: &(WorldFieldKeyV1, u64),
    records: &mut InventoryValueReader<'_, '_, R, C>,
    max: u64,
    output: &mut impl std::io::Write,
) -> Result<MaterialValueV1, ValueTreeError> {
    read_record_value_v1(
        root,
        key,
        records,
        max,
        output,
        RecordReadProfileV1 {
            codec: cell.codec(),
            nullable: false,
            integer_max: cell.integer_max(),
            labels: LABELS,
        },
    )
}
pub(super) fn outer_key<R: ValueNodeReader, C: FnMut() -> bool>(
    key: MaterialRecordKeyV1<'_>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
    with_material_outer_key!(key,encoded=>records.key(key.kind().descriptor()?,WorldFieldRecordKindV1::Entry,encoded))
}
pub(super) fn outer<R: ValueNodeReader, C: FnMut() -> bool>(
    kind: MaterialRecordKindV1,
    key: &(WorldFieldKeyV1, u64),
    root: &[u8; 32],
    records: &mut InventoryValueReader<'_, '_, R, C>,
) -> Result<StateRootV1, ValueTreeError> {
    let spec = edge_spec(kind)?;
    read_record_root_edge_v1(&spec, key, root, records)
}
/// Inspect only an integrity edge after checking the outer map's metadata and
/// format marker. The returned root remains unqualified.
pub fn inspect_material_record_root_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: MaterialRecordKeyV1<'_>,
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<Option<ReservedValue<StateRootV1>>, ValueTreeError> {
    let edge = edge_spec(key.kind())?;
    let labels = RecordRootInspectLabelsV1 {
        outer_namespace: "material outer namespace",
        metadata_missing: "material metadata missing",
        format_missing: "material format missing",
        format_key: RECORD_FORMAT_KEY,
        read: LABELS,
    };
    inspect_record_root_v1(&edge, &labels, ctx, |records| outer_key(key, records))
}
pub struct MaterialCellRequestV1<'a> {
    pub key: MaterialRecordKeyV1<'a>,
    pub cell: MaterialCellV1,
    pub qualification: &'a ReservedValue<MaterialRecordQualificationV1>,
}
/// `None` is solely an original absent route_id Option. Output is provisional
/// until the whole call and its final cancellation check succeed.
pub fn read_qualified_material_cell_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    request: MaterialCellRequestV1<'_>,
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    max_payload: u64,
    output: &mut impl std::io::Write,
) -> Result<Option<MaterialValueV1>, ValueTreeError> {
    let kind = request.key.kind();
    if !request.cell.accepts(kind) || !request.qualification.uses_budget(ctx.values.memory) {
        return Err(ValueTreeError::Invalid("material qualified read binding"));
    }
    let _workspace = ctx.values.memory.reserve(8192, ctx.values.class)?;
    let child = inspect_material_record_root_v1(request.key, ctx)?
        .ok_or(ValueTreeError::Invalid("material qualified record absent"))?;
    let mut records = InventoryValueReader {
        values: &mut ctx.values,
        key_work: ctx.key_work,
        semantic_bytes: ctx.semantic_bytes,
        record_bytes: ctx.record_bytes,
        cancelled: &mut ctx.cancelled,
    };
    let outer = outer_key(request.key, &mut records)?;
    let digest = qualified_owner_digest_v1(&outer, "material qualified owner")?;
    request
        .qualification
        .validate_binding(kind, &digest, &child)?;
    let key = cell_key(kind, request.cell, &mut records)?;
    let mut inner = WorldFieldReadContextV1 {
        root: &child,
        state: ctx.state,
        values: oasis7_formal_protocol::incremental_value::ValueReadContext {
            source: ctx.values.source,
            memory: ctx.values.memory,
            class: ctx.values.class,
            io: &mut *ctx.values.io,
        },
        key_work: &mut *ctx.key_work,
        semantic_bytes: ctx.semantic_bytes,
        record_bytes: ctx.record_bytes,
        take_state_error: &mut ctx.take_state_error,
        cancelled: &mut ctx.cancelled,
    };
    let root = inner.lookup(&key.0)?;
    if request.cell == MaterialCellV1::RouteId {
        let flag = {
            let mut records = InventoryValueReader {
                values: &mut inner.values,
                key_work: inner.key_work,
                semantic_bytes: inner.semantic_bytes,
                record_bytes: inner.record_bytes,
                cancelled: &mut inner.cancelled,
            };
            cell_key(kind, MaterialCellV1::RoutePresent, &mut records)?
        };
        let flag_root = inner
            .lookup(&flag.0)?
            .ok_or(ValueTreeError::Invalid("material option flag missing"))?;
        let mut records = InventoryValueReader {
            values: &mut inner.values,
            key_work: inner.key_work,
            semantic_bytes: inner.semantic_bytes,
            record_bytes: inner.record_bytes,
            cancelled: &mut inner.cancelled,
        };
        let MaterialValueV1::Bool(present) = value(
            MaterialCellV1::RoutePresent,
            &flag_root,
            &flag,
            &mut records,
            1,
            &mut std::io::sink(),
        )?
        else {
            return Err(ValueTreeError::Invalid("material option flag codec"));
        };
        if present != root.is_some() {
            return Err(ValueTreeError::Invalid("material option relationship"));
        }
        if !present {
            inner.check()?;
            return Ok(None);
        }
    }
    let root = root.ok_or(ValueTreeError::Invalid("material required cell missing"))?;
    let mut records = InventoryValueReader {
        values: &mut inner.values,
        key_work: inner.key_work,
        semantic_bytes: inner.semantic_bytes,
        record_bytes: inner.record_bytes,
        cancelled: &mut inner.cancelled,
    };
    let value = value(request.cell, &root, &key, &mut records, max_payload, output)?;
    inner.check()?;
    Ok(Some(value))
}

//! One physical column, including its exact original semantic key and child binding.
use super::*;
use crate::incremental_inventory_value_read::InventoryValueReader;
use crate::incremental_semantic_key::SemanticKeyBudget;
use oasis7_formal_protocol::incremental_state::StateEntryV1;
pub(super) struct ColumnRowV1 {
    pub key: ColumnKeyV1,
    pub cell: ColumnCellV1,
}
fn debit_key_work(work: &mut SemanticKeyBudget, bytes: u64) -> Result<(), ValueTreeError> {
    work.bytes_remaining = work
        .bytes_remaining
        .checked_sub(bytes)
        .ok_or(ValueTreeError::ResourceLimited("column semantic key work"))?;
    Ok(())
}
fn validated(
    profile: ColumnReadProfileV1,
    entry: &StateEntryV1,
) -> Result<WorldFieldKeyV1, ValueTreeError> {
    let parsed = WorldFieldKeyV1::from_bytes(&entry.key).map_err(ValueTreeError::Invalid)?;
    let key = WorldFieldKeyV1::new(profile.field, parsed.kind, parsed.semantic_key)
        .map_err(ValueTreeError::Invalid)?;
    if profile.field.destination != FieldDestination::State(entry.namespace)
        || parsed.namespace != entry.namespace
        || parsed.kind != WorldFieldRecordKindV1::Entry
        || key.as_bytes() != entry.key
    {
        return Err(invalid());
    }
    Ok(key)
}
pub(super) fn read_row_into<R: ValueNodeReader, C: FnMut() -> bool>(
    profile: ColumnReadProfileV1,
    entry: &StateEntryV1,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    left: &mut usize,
) -> Result<ColumnRowV1, ValueTreeError> {
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    let key = validated(profile, entry)?;
    let parsed = WorldFieldKeyV1::from_bytes(&entry.key).map_err(ValueTreeError::Invalid)?;
    // The header probe hashes the whole semantic key before exposing its length.
    debit_key_work(records.key_work, records.semantic_bytes)?;
    records
        .values
        .verify_closure(&entry.value, records.record_bytes, &mut *records.cancelled)?;
    let limits = MemberRecordLimitsV1 {
        semantic_bytes: records.semantic_bytes,
        payload_bytes: records.record_bytes,
        record_bytes: records.record_bytes,
    };
    let header = read_member_record_header_v1(
        &entry.value,
        &key,
        records.values,
        limits,
        &mut *records.cancelled,
    )?;
    // The full read hashes it again; keep both passes on the original allowance.
    debit_key_work(records.key_work, header.semantic_bytes)?;
    let sem = usize::try_from(header.semantic_bytes).map_err(|_| invalid())?;
    let bytes = usize::try_from(header.payload_bytes).map_err(|_| invalid())?;
    spend(
        left,
        sem.checked_add(bytes)
            .and_then(|n| n.checked_add(1024))
            .ok_or_else(invalid)?,
    )?;
    let mut semantic = vec![0; sem];
    let mut payload = vec![0; bytes];
    let info = read_member_record_v1(
        &entry.value,
        &key,
        records.values,
        limits,
        &mut std::io::Cursor::new(semantic.as_mut_slice()),
        &mut std::io::Cursor::new(payload.as_mut_slice()),
        &mut *records.cancelled,
    )?;
    let name = path(
        read_semantic_key_v1(&semantic).map_err(ValueTreeError::Invalid)?,
        0,
        left,
    )?;
    let cell = match info.codec {
        MemberPayloadCodecV1::Unit if payload.is_empty() => ColumnCellV1::Unit,
        MemberPayloadCodecV1::Bool if payload.len() == 1 && payload[0] <= 1 => {
            ColumnCellV1::Bool(payload[0] == 1)
        }
        MemberPayloadCodecV1::U64 if payload.len() == 8 => {
            ColumnCellV1::U64(u64::from_be_bytes(payload.as_slice().try_into().unwrap()))
        }
        MemberPayloadCodecV1::U128 if payload.len() == 16 => {
            ColumnCellV1::U128(u128::from_be_bytes(payload.as_slice().try_into().unwrap()))
        }
        MemberPayloadCodecV1::I64 if payload.len() == 8 => {
            ColumnCellV1::I64(i64::from_be_bytes(payload.as_slice().try_into().unwrap()))
        }
        MemberPayloadCodecV1::Text => {
            ColumnCellV1::Text(String::from_utf8(payload).map_err(|_| invalid())?)
        }
        MemberPayloadCodecV1::RecordRoot => {
            let reference =
                RecordRootRefV1::from_canonical_bytes(&payload).map_err(|_| invalid())?;
            let expected_schema = match profile.reference_schema {
                Some(resolve) => resolve(&name).ok_or_else(invalid)?,
                None => profile.schema,
            };
            ColumnCellV1::Root(
                reference
                    .validate_binding(
                        &expected_schema,
                        &parsed.semantic_key.ok_or_else(invalid)?,
                        entry.namespace,
                    )
                    .map_err(|_| invalid())?
                    .clone(),
            )
        }
        _ => return Err(invalid()),
    };

    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(ColumnRowV1 { key: name, cell })
}

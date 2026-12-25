//! Shared bounded transaction overlay access for typed field adapters.
use crate::{
    incremental_field_member::{
        MemberPayloadRefV1, MemberRecordWriteContext, write_member_record_v1,
    },
    incremental_inventory_value_read::InventoryValueReader,
    incremental_projection::FieldDescriptor,
    incremental_semantic_key::{SemanticKeyBudget, SemanticKeyV1},
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
#[derive(Debug)]
pub enum WorldFieldOverlayErrorV1 {
    Execution(ExecutionError),
    Value(ValueTreeError),
    Member(crate::incremental_field_member::MemberRecordError),
}
impl From<ExecutionError> for WorldFieldOverlayErrorV1 {
    fn from(error: ExecutionError) -> Self {
        Self::Execution(error)
    }
}
impl From<ValueTreeError> for WorldFieldOverlayErrorV1 {
    fn from(error: ValueTreeError) -> Self {
        Self::Value(error)
    }
}
impl std::fmt::Display for WorldFieldOverlayErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Execution(error) => error.fmt(f),
            Self::Value(error) => error.fmt(f),
            Self::Member(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for WorldFieldOverlayErrorV1 {}

pub struct WorldFieldOverlayContextV1<'t, 's, 'v, M, R, E, C> {
    pub transaction: &'t mut ExecutionTransaction<'s, M>,
    pub values: ValueReadContext<'v, R>,
    pub key_work: &'v mut SemanticKeyBudget,
    pub semantic_bytes: u64,
    pub record_bytes: u64,
    pub take_state_error: E,
    pub cancelled: C,
}

pub fn lookup<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    transaction: &mut ExecutionTransaction<'_, M>,
    key: &WorldFieldKeyV1,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
) -> Result<Option<[u8; 32]>, WorldFieldOverlayErrorV1> {
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let _workspace = records
        .values
        .memory
        .reserve(512 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let namespace = WorldFieldKeyV1::from_bytes(key.as_bytes())
        .map_err(ValueTreeError::Invalid)?
        .namespace;
    lookup_raw_after_admission(
        transaction,
        namespace,
        key.as_bytes(),
        records,
        take_state_error,
    )
}
/// Dedicated codecs validate their own key and namespace before calling.
pub fn lookup_raw<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    transaction: &mut ExecutionTransaction<'_, M>,
    namespace: StateNamespaceV1,
    key: &[u8],
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
) -> Result<Option<[u8; 32]>, WorldFieldOverlayErrorV1> {
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let _workspace = records
        .values
        .memory
        .reserve(512 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    lookup_raw_after_admission(transaction, namespace, key, records, take_state_error)
}
fn lookup_raw_after_admission<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    transaction: &mut ExecutionTransaction<'_, M>,
    namespace: StateNamespaceV1,
    key: &[u8],
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
) -> Result<Option<[u8; 32]>, WorldFieldOverlayErrorV1> {
    let result = transaction.read(namespace, key);
    let original = take_state_error();
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    if let Some(error) = original {
        return Err(error.into());
    }
    result.map_err(WorldFieldOverlayErrorV1::Execution)
}

impl From<crate::incremental_field_member::MemberRecordError> for WorldFieldOverlayErrorV1 {
    fn from(error: crate::incremental_field_member::MemberRecordError) -> Self {
        Self::Member(error)
    }
}

pub fn check_metadata_present<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: FieldDescriptor,
    missing_error: &'static str,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
) -> Result<(), WorldFieldOverlayErrorV1> {
    let metadata = WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
        .map_err(ValueTreeError::Invalid)?;
    let root = lookup(transaction, &metadata, records, take_state_error)?
        .ok_or(ValueTreeError::Invalid(missing_error))?;
    records.presence(&root, &metadata, 0)?;
    Ok(())
}

pub fn lookup_metadata_backed_record<
    K: SemanticKeyV1 + ?Sized,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: FieldDescriptor,
    record_kind: WorldFieldRecordKindV1,
    missing_error: &'static str,
    entry_key: &K,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
) -> Result<(WorldFieldKeyV1, u64, Option<[u8; 32]>), WorldFieldOverlayErrorV1> {
    check_metadata_present(field, missing_error, transaction, records, take_state_error)?;
    let (key, bytes) = records.key(field, record_kind, entry_key)?;
    let root = lookup(transaction, &key, records, take_state_error)?;
    Ok((key, bytes, root))
}

pub fn lookup_metadata_backed_entry<
    K: SemanticKeyV1 + ?Sized,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: FieldDescriptor,
    missing_error: &'static str,
    entry_key: &K,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
) -> Result<(WorldFieldKeyV1, u64, Option<[u8; 32]>), WorldFieldOverlayErrorV1> {
    lookup_metadata_backed_record(
        field,
        WorldFieldRecordKindV1::Entry,
        missing_error,
        entry_key,
        transaction,
        records,
        take_state_error,
    )
}

/// Both required records stay in the same transaction read dependency set.
pub fn required_member<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: FieldDescriptor,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    take_state_error: &mut E,
) -> Result<(WorldFieldKeyV1, [u8; 32], u64), WorldFieldOverlayErrorV1> {
    let (key, bytes, root) = lookup_metadata_backed_entry(
        field,
        "required field missing metadata",
        &(),
        transaction,
        records,
        take_state_error,
    )?;
    Ok((
        key,
        root.ok_or(ValueTreeError::Invalid("required field missing entry"))?,
        bytes,
    ))
}

pub fn read_ordinary_overlay<
    's,
    'v,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    T,
>(
    context: &mut WorldFieldOverlayContextV1<'_, 's, 'v, M, R, E, C>,
    pool_error: &'static str,
    f: impl FnOnce(
        &mut ExecutionTransaction<'s, M>,
        &mut InventoryValueReader<'_, 'v, R, C>,
        &mut E,
    ) -> Result<T, WorldFieldOverlayErrorV1>,
) -> Result<T, WorldFieldOverlayErrorV1> {
    let mut records = InventoryValueReader {
        values: &mut context.values,
        key_work: context.key_work,
        semantic_bytes: context.semantic_bytes,
        record_bytes: context.record_bytes,
        cancelled: &mut context.cancelled,
    };
    let error = &mut context.take_state_error;
    context.transaction.contribute(|transaction| {
        if records.values.class != MemoryClass::Ordinary
            || !transaction.uses_budget(records.values.memory)
        {
            return Err(ValueTreeError::Invalid(pool_error).into());
        }
        f(transaction, &mut records, error)
    })
}

pub fn validate_ordinary_write_overlay<M: MerkleNodeReader, R>(
    transaction: &ExecutionTransaction<'_, M>,
    values: &ValueReadContext<'_, R>,
    write_memory: &MemoryBudget,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    pool_error: &'static str,
) -> Result<(), WorldFieldOverlayErrorV1> {
    transaction.validate_guard(guard, live)?;
    if values.class != MemoryClass::Ordinary
        || !transaction.uses_budget(values.memory)
        || !transaction.uses_budget(write_memory)
    {
        return Err(ValueTreeError::Invalid(pool_error).into());
    }
    Ok(())
}

pub fn poll_combined_cancel<C: FnMut() -> bool, CW: FnMut() -> bool>(
    cancelled: &mut C,
    write_cancelled: &mut CW,
) -> Result<(), WorldFieldOverlayErrorV1> {
    if cancelled() || write_cancelled() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(())
}

pub fn commit_overlay_slot_write<M: MerkleNodeReader, C: FnMut() -> bool, CW: FnMut() -> bool>(
    transaction: &mut ExecutionTransaction<'_, M>,
    namespace: StateNamespaceV1,
    encoded: &WorldFieldKeyV1,
    root: Option<[u8; 32]>,
    cancelled: &mut C,
    write_cancelled: &mut CW,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    poll_combined_cancel(cancelled, write_cancelled)?;
    transaction.write(namespace, encoded.as_bytes(), root)?;
    poll_combined_cancel(cancelled, write_cancelled)?;
    Ok(true)
}

pub fn finish_single_overlay_record_write<
    K: SemanticKeyV1 + ?Sized,
    M: MerkleNodeReader,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
    C: FnMut() -> bool,
>(
    transaction: &mut ExecutionTransaction<'_, M>,
    namespace: StateNamespaceV1,
    record_kind: WorldFieldRecordKindV1,
    key: &K,
    entry: Option<(FieldDescriptor, MemberPayloadRefV1<'_>)>,
    (encoded, writer_key_error): (&WorldFieldKeyV1, &'static str),
    cancelled: &mut C,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    let root = if let Some((field, payload)) = entry {
        let write_cancelled = &mut write.cancelled;
        let mut combined = MemberRecordWriteContext {
            sink: &mut *write.sink,
            memory: write.memory,
            io: &mut *write.io,
            key_work: &mut *write.key_work,
            limits: write.limits,
            cancelled: || cancelled() || write_cancelled(),
        };
        let output = write_member_record_v1(field, record_kind, key, payload, &mut combined)?;
        if output.field_key != *encoded {
            return Err(ValueTreeError::Invalid(writer_key_error).into());
        }
        Some(output.value_root)
    } else {
        None
    };
    commit_overlay_slot_write(
        transaction,
        namespace,
        encoded,
        root,
        cancelled,
        &mut write.cancelled,
    )
}

pub fn finish_single_overlay_write<
    K: SemanticKeyV1 + ?Sized,
    M: MerkleNodeReader,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
    C: FnMut() -> bool,
>(
    transaction: &mut ExecutionTransaction<'_, M>,
    namespace: StateNamespaceV1,
    key: &K,
    entry: Option<(FieldDescriptor, MemberPayloadRefV1<'_>)>,
    encoded_and_error: (&WorldFieldKeyV1, &'static str),
    cancelled: &mut C,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    finish_single_overlay_record_write(
        transaction,
        namespace,
        WorldFieldRecordKindV1::Entry,
        key,
        entry,
        encoded_and_error,
        cancelled,
        write,
    )
}

#[doc(hidden)]
#[macro_export]
macro_rules! resolve_with_write_cancel {
    ($ctx:ident, $cancelled:ident, $write:ident, |$records:ident| $body:expr) => {{
        let mut cancel = || ($cancelled)() || ($write.cancelled)();
        let mut $records = $crate::incremental_inventory_value_read::InventoryValueReader {
            values: &mut $ctx.values,
            key_work: $ctx.key_work,
            semantic_bytes: $ctx.semantic_bytes,
            record_bytes: $ctx.record_bytes,
            cancelled: &mut cancel,
        };
        $body
    }};
}
#[doc(hidden)]
pub use crate::resolve_with_write_cancel;

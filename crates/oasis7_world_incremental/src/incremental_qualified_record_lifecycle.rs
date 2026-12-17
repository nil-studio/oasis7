//! Shared qualified record create/delete lifecycle constructor for structural-twin record families.
pub(crate) use crate::{
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, lookup},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_world_field_key::WorldFieldKeyV1,
};
pub(crate) use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, PreparedGuard},
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
pub(crate) use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};

macro_rules! define_qualified_record_lifecycle_v1 {
    (
        create_ty: $CreateTy:ident<$lt:lifetime> {
            key: $KeyTy:ty,
            source: $SourceTy:ty,
            family_qualification: $FamilyQualTy:ty,
        },
        delete_ty: $DeleteTy:ident,
        record_qualification: $RecordQualTy:ty,
        work_ty: $WorkTy:ty,
        create_fn: $create_fn:ident,
        delete_fn: $delete_fn:ident,
        invalid_msg: $invalid_msg:expr,
        key_kind: |$kind_key:ident| $kind_expr:expr,
        reject_key: |$rej_key:ident| $reject_expr:expr,
        genesis: |$g_key:ident, $g_source:ident, $g_write:ident, $g_work:ident| $genesis_expr:expr $(,)?
    ) => {
        fn invalid() -> $crate::incremental_qualified_record_lifecycle::ValueTreeError {
            $crate::incremental_qualified_record_lifecycle::ValueTreeError::Invalid($invalid_msg)
        }
        pub struct $CreateTy<$lt> {
            pub key: $KeyTy,
            pub source: $SourceTy,
            pub family: &$lt $crate::incremental_qualified_record_lifecycle::ReservedValue<$FamilyQualTy>,
        }
        pub fn $create_fn<M, R, E, C, W, CW>(
            request: $CreateTy<'_>,
            context: &mut $crate::incremental_qualified_record_lifecycle::WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            write: &mut $crate::incremental_qualified_record_lifecycle::MemberRecordWriteContext<'_, W, CW>,
            work: &mut $WorkTy,
            guard: &$crate::incremental_qualified_record_lifecycle::PreparedGuard,
            live: &$crate::incremental_qualified_record_lifecycle::ExecutionFence,
        ) -> Result<
            $crate::incremental_qualified_record_lifecycle::ReservedValue<$RecordQualTy>,
            $crate::incremental_qualified_record_lifecycle::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_qualified_record_lifecycle::MerkleNodeReader,
            R: $crate::incremental_qualified_record_lifecycle::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_qualified_record_lifecycle::ValueTreeError>,
            C: FnMut() -> bool,
            W: $crate::incremental_qualified_record_lifecycle::StatePageWriter
                + $crate::incremental_qualified_record_lifecycle::ValueNodeReader,
            CW: FnMut() -> bool,
        {
            use $crate::incremental_qualified_record_lifecycle::{
                InventoryValueReader, MemberRecordWriteContext, MemoryClass, ValueTreeError,
                WorldFieldKeyV1, lookup,
            };
            let cancel = &mut context.cancelled;
            let error = &mut context.take_state_error;
            context.transaction.contribute(|tx| {
                tx.validate_guard(guard, live)?;
                request.family.validate_binding(&tx.parent_fence().parent_roots)?;
                let kind = { let $kind_key = request.key; $kind_expr };
                let rejected = { let $rej_key = request.key; $reject_expr };
                if rejected
                    || request.source.kind() != kind
                    || context.values.class != MemoryClass::Ordinary
                    || !tx.uses_budget(context.values.memory)
                    || !tx.uses_budget(write.memory)
                    || !request.family.uses_budget(write.memory)
                {
                    return Err(invalid().into());
                }
                let outer = {
                    let mut combined = || cancel() || (write.cancelled)();
                    let mut records = InventoryValueReader {
                        values: &mut context.values,
                        key_work: &mut *context.key_work,
                        semantic_bytes: context.semantic_bytes,
                        record_bytes: context.record_bytes,
                        cancelled: &mut combined,
                    };
                    point::metadata(request.key, tx, &mut records, error)?;
                    let key = read::outer_key(request.key, &mut records)?;
                    if lookup(tx, &key.0, &mut records, error)?.is_some() {
                        return Err(invalid().into());
                    }
                    key.0
                };
                let (child, row) = {
                    let mut $g_write = MemberRecordWriteContext {
                        sink: &mut *write.sink,
                        memory: write.memory,
                        io: &mut *write.io,
                        key_work: &mut *write.key_work,
                        limits: write.limits,
                        cancelled: || cancel() || (write.cancelled)(),
                    };
                    let $g_key = request.key;
                    let $g_source = request.source;
                    let $g_work = &mut *work;
                    $genesis_expr
                };
                if row.field_key != outer {
                    return Err(invalid().into());
                }
                if cancel() || (write.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                tx.write(kind.namespace(), outer.as_bytes(), Some(row.value_root))?;
                let owner = WorldFieldKeyV1::from_bytes(outer.as_bytes())
                    .map_err(ValueTreeError::Invalid)?
                    .semantic_key
                    .ok_or_else(invalid)?;
                let proof = closure::mint(kind, owner, child, write.memory, MemoryClass::Ordinary)?;
                if cancel() || (write.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                Ok(proof)
            })
        }
        pub struct $DeleteTy<$lt> {
            pub key: $KeyTy,
            pub qualification: &$lt $crate::incremental_qualified_record_lifecycle::ReservedValue<$RecordQualTy>,
        }
        pub fn $delete_fn<M, R, E, C>(
            request: $DeleteTy<'_>,
            context: &mut $crate::incremental_qualified_record_lifecycle::WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            guard: &$crate::incremental_qualified_record_lifecycle::PreparedGuard,
            live: &$crate::incremental_qualified_record_lifecycle::ExecutionFence,
        ) -> Result<(), $crate::incremental_qualified_record_lifecycle::WorldFieldOverlayErrorV1>
        where
            M: $crate::incremental_qualified_record_lifecycle::MerkleNodeReader,
            R: $crate::incremental_qualified_record_lifecycle::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_qualified_record_lifecycle::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_qualified_record_lifecycle::{InventoryValueReader, ValueTreeError};
            context.transaction.contribute(|tx| {
                tx.validate_guard(guard, live)?;
                if { let $rej_key = request.key; $reject_expr } {
                    return Err(invalid().into());
                }
                let _workspace = context
                    .values
                    .memory
                    .reserve(16 << 10, context.values.class)
                    .map_err(ValueTreeError::Memory)?;
                let mut records = InventoryValueReader {
                    values: &mut context.values,
                    key_work: &mut *context.key_work,
                    semantic_bytes: context.semantic_bytes,
                    record_bytes: context.record_bytes,
                    cancelled: &mut context.cancelled,
                };
                let (outer, _) = point::current(
                    request.key,
                    request.qualification,
                    tx,
                    &mut records,
                    &mut context.take_state_error,
                )?;
                if (records.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                let kind = { let $kind_key = request.key; $kind_expr };
                tx.write(kind.namespace(), outer.as_bytes(), None)?;
                if (records.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                Ok(())
            })
        }
    };
}
pub(crate) use define_qualified_record_lifecycle_v1;

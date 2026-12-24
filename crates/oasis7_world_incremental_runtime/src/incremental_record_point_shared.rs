//! Shared declarative macros for qualified record-point, overlay-read, and
//! selected-body qualification drivers across authority, policy, and material families.
pub use crate::{
    incremental_expected_bytes::Compare,
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, lookup},
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_record_tree::RecordTreeWritePolicyV1,
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
pub use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::{MerkleNodeReader, StatePageWriter, StateRootV1, StateScanBudget},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
pub use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};

#[doc(hidden)]
#[macro_export]
macro_rules! _oasis7_record_binding_phase {
    (true, $family:ident, $values:ident, $tx:ident) => {
        $family.validate_binding(&$tx.parent_fence().parent_roots)?;
        let _phase = $values
            .memory
            .reserve(32 << 10, MemoryClass::Ordinary)
            .map_err(ExecutionError::Memory)?;
    };
    (false, $family:ident, $values:ident, $tx:ident) => {
        let _phase = $values
            .memory
            .reserve(32 << 10, MemoryClass::Ordinary)
            .map_err(ExecutionError::Memory)?;
        $family.validate_binding(&$tx.parent_fence().parent_roots)?;
    };
}
#[doc(hidden)]
pub use crate::_oasis7_record_binding_phase;

#[doc(hidden)]
#[macro_export]
macro_rules! define_qualified_record_selected_v1 {
    (
        $(#[$attr:meta])*
        fn_name: $fn_name:ident,
        key_ty: $KeyTy:ty,
        family_qual_ty: $FamilyQualTy:ty,
        record_qual_ty: $RecordQualTy:ty,
        qualify_fn: $qualify_fn:ident,
        key_kind: |$k:ident| $kind_expr:expr,
        validate_binding_before_phase: $before:tt,
        pool_error: $pool_err:expr,
        owner_error: $owner_err:expr $(,)?
    ) => {
        $(#[$attr])*
        pub fn $fn_name<M, P, R, E, C>(
            key: $KeyTy,
            family: &$crate::incremental_record_point_shared::ReservedValue<$FamilyQualTy>,
            state: &P,
            ctx: &mut $crate::incremental_record_point_shared::WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            scan: &mut $crate::incremental_record_point_shared::StateScanBudget,
            cells: &mut u64,
            max_payload: u64,
            guard: &$crate::incremental_record_point_shared::PreparedGuard,
            live: &$crate::incremental_record_point_shared::ExecutionFence,
        ) -> Result<
            Option<$crate::incremental_record_point_shared::ReservedValue<$RecordQualTy>>,
            $crate::incremental_record_point_shared::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_record_point_shared::MerkleNodeReader,
            P: $crate::incremental_record_point_shared::MerkleNodeReader,
            R: $crate::incremental_record_point_shared::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_record_point_shared::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_record_point_shared::{
                ExecutionError, InventoryValueReader, MemoryClass, ValueReadContext,
                ValueTreeError, WorldFieldKeyV1, WorldFieldReadContextV1, lookup,
            };
            let values = &mut ctx.values;
            let keys = &mut *ctx.key_work;
            let cancelled = &mut ctx.cancelled;
            let error = &mut ctx.take_state_error;
            let semantic_bytes = ctx.semantic_bytes;
            let record_bytes = ctx.record_bytes;
            ctx.transaction.contribute(|tx| {
                tx.validate_guard(guard, live)?;
                if (cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                if values.class != MemoryClass::Ordinary
                    || !tx.uses_budget(values.memory)
                    || !family.uses_budget(values.memory)
                    || family.allocation_class() != MemoryClass::Ordinary
                {
                    return Err(ValueTreeError::Invalid($pool_err).into());
                }
                $crate::incremental_record_point_shared::_oasis7_record_binding_phase!(
                    $before, family, values, tx
                );
                let kind = { let $k = &key; $kind_expr };
                let (child, owner) = {
                    let mut records = InventoryValueReader {
                        values: &mut *values,
                        key_work: &mut *keys,
                        semantic_bytes,
                        record_bytes,
                        cancelled: &mut *cancelled,
                    };
                    point::metadata(key, tx, &mut records, error)?;
                    let outer = read::outer_key(key, &mut records)?;
                    let Some(value) = lookup(tx, &outer.0, &mut records, error)? else {
                        if (records.cancelled)() {
                            return Err(ValueTreeError::Cancelled.into());
                        }
                        return Ok(None);
                    };
                    let child = read::outer(kind, &outer, &value, &mut records)?;
                    let owner = WorldFieldKeyV1::from_bytes(outer.0.as_bytes())
                        .map_err(ValueTreeError::Invalid)?
                        .semantic_key
                        .ok_or(ValueTreeError::Invalid($owner_err))?;
                    (child, owner)
                };
                let mut body = WorldFieldReadContextV1 {
                    root: &child,
                    state,
                    values: ValueReadContext {
                        source: values.source,
                        memory: values.memory,
                        class: values.class,
                        io: &mut *values.io,
                    },
                    key_work: &mut *keys,
                    semantic_bytes,
                    record_bytes,
                    take_state_error: &mut *error,
                    cancelled: &mut *cancelled,
                };
                let qualified = $qualify_fn(kind, owner, &mut body, scan, cells, max_payload)?;
                if let Some(error) = (body.take_state_error)() {
                    return Err(error.into());
                }
                if (body.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                Ok(Some(qualified))
            })
        }
    };
}
#[doc(hidden)]
pub use crate::define_qualified_record_selected_v1;

#[doc(hidden)]
#[macro_export]
macro_rules! define_record_point_edge_v1 {
    (
        key_ty: $KeyTy:ident,
        qual_ty: $QualTy:ty,
        record_cell: $record_cell:path,
        format_key: $format_key:expr,
        key_kind: |$k:ident| $kind_expr:expr $(,)?
    ) => {
        pub(super) fn current<M, R, E, C>(
            key: $KeyTy<'_>,
            proof: &$crate::incremental_record_point_shared::ReservedValue<$QualTy>,
            tx: &mut $crate::incremental_record_point_shared::ExecutionTransaction<'_, M>,
            records: &mut $crate::incremental_record_point_shared::InventoryValueReader<
                '_,
                '_,
                R,
                C,
            >,
            error: &mut E,
        ) -> Result<
            (
                $crate::incremental_record_point_shared::WorldFieldKeyV1,
                $crate::incremental_record_point_shared::StateRootV1,
            ),
            $crate::incremental_record_point_shared::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_record_point_shared::MerkleNodeReader,
            R: $crate::incremental_record_point_shared::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_record_point_shared::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_record_point_shared::{
                MemoryClass, ValueTreeError, WorldFieldKeyV1, lookup,
            };
            if records.values.class != MemoryClass::Ordinary
                || !tx.uses_budget(records.values.memory)
                || !proof.uses_budget(records.values.memory)
            {
                return Err(invalid().into());
            }
            metadata(key, tx, records, error)?;
            let kind = {
                let $k = &key;
                $kind_expr
            };
            let outer = read::outer_key(key, records)?;
            let value = lookup(tx, &outer.0, records, error)?.ok_or_else(invalid)?;
            let child = read::outer(kind, &outer, &value, records)?;
            let owner = WorldFieldKeyV1::from_bytes(outer.0.as_bytes())
                .map_err(ValueTreeError::Invalid)?
                .semantic_key
                .ok_or_else(invalid)?;
            proof.validate_binding(kind, &owner, &child)?;
            if (records.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok((outer.0, child))
        }
        pub(super) fn metadata<M, R, E, C>(
            key: $KeyTy<'_>,
            tx: &mut $crate::incremental_record_point_shared::ExecutionTransaction<'_, M>,
            records: &mut $crate::incremental_record_point_shared::InventoryValueReader<
                '_,
                '_,
                R,
                C,
            >,
            error: &mut E,
        ) -> Result<(), $crate::incremental_record_point_shared::WorldFieldOverlayErrorV1>
        where
            M: $crate::incremental_record_point_shared::MerkleNodeReader,
            R: $crate::incremental_record_point_shared::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_record_point_shared::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_record_point_shared::{
                ValueTreeError, WorldFieldKeyV1, WorldFieldRecordKindV1, lookup,
            };
            let kind = {
                let $k = &key;
                $kind_expr
            };
            let field = kind.descriptor()?;
            let meta = WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
                .map_err(ValueTreeError::Invalid)?;
            let value = lookup(tx, &meta, records, error)?.ok_or_else(invalid)?;
            records.presence(&value, &meta, 0)?;
            let marker = records.key(field, WorldFieldRecordKindV1::Entry, &($format_key, ()))?;
            let value = lookup(tx, &marker.0, records, error)?.ok_or_else(invalid)?;
            read::value(
                $record_cell,
                &value,
                &marker,
                records,
                0,
                &mut std::io::sink(),
            )?;
            Ok(())
        }
    };
}
#[doc(hidden)]
pub use crate::define_record_point_edge_v1;

#[doc(hidden)]
#[macro_export]
macro_rules! define_single_cell_record_point_v1 {
    (
        key_ty: $KeyTy:ident,
        qual_ty: $QualTy:ty,
        cell_ty: $CellTy:ident,
        record_cell: $record_cell:path,
        format_key: $format_key:expr,
        request_ty: $RequestTy:ident,
        value_ty: $ValueTy:ty,
        value_ref_ty: $ValueRefTy:ident,
        change_ty: $ChangeTy:ident,
        read_fn: $read_fn:ident,
        change_fn: $change_fn:ident,
        key_kind: |$k:ident| $kind_expr:expr,
        cell_accepts: |$ac_cell:ident, $ac_kind:ident| $accepts_expr:expr,
        write_cell: |$wc_key:ident, $wc_cell:ident, $wc_payload:ident, $wc_ctx:ident| $wc_expr:expr,
        write_root: |$wr_key:ident, $wr_child:ident, $wr_ctx:ident| $wr_expr:expr $(,)?
    ) => {
        $crate::incremental_record_point_shared::define_record_point_edge_v1!(
            key_ty: $KeyTy,
            qual_ty: $QualTy,
            record_cell: $record_cell,
            format_key: $format_key,
            key_kind: |$k| $kind_expr,
        );
        fn resolve<M, R, E, C>(
            request: $RequestTy<'_>,
            tx: &mut $crate::incremental_record_point_shared::ExecutionTransaction<'_, M>,
            records: &mut $crate::incremental_record_point_shared::InventoryValueReader<'_, '_, R, C>,
            error: &mut E,
            max: u64,
            output: &mut impl std::io::Write,
        ) -> Result<
            (
                $crate::incremental_record_point_shared::WorldFieldKeyV1,
                $crate::incremental_record_point_shared::StateRootV1,
                ($crate::incremental_record_point_shared::WorldFieldKeyV1, u64),
                [u8; 32],
                $ValueTy,
            ),
            $crate::incremental_record_point_shared::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_record_point_shared::MerkleNodeReader,
            R: $crate::incremental_record_point_shared::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_record_point_shared::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_record_point_shared::ValueTreeError;
            let kind = { let $k = &request.key; $kind_expr };
            let accepts = { let $ac_cell = request.cell; let $ac_kind = kind; $accepts_expr };
            if !accepts {
                return Err(invalid().into());
            }
            let (outer, child) = current(request.key, request.qualification, tx, records, error)?;
            let key = read::cell_key(kind, request.cell, records)?;
            let before = $crate::incremental_record_tree::lookup(
                &child,
                &key.0,
                records,
                genesis::LABELS,
            )?
            .ok_or_else(invalid)?;
            let value = read::value(request.cell, &before, &key, records, max, output)?;
            if (records.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok((outer, child, key, before, value))
        }
        /// Exact same-TX query; outputs remain provisional until its final shared check.
        /// Failure poisons any already successful contribution in this transaction.
        pub fn $read_fn<M, R, E, C>(
            request: $RequestTy<'_>,
            context: &mut $crate::incremental_record_point_shared::WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            max: u64,
            output: &mut impl std::io::Write,
            guard: &$crate::incremental_record_point_shared::PreparedGuard,
            live: &$crate::incremental_record_point_shared::ExecutionFence,
        ) -> Result<$ValueTy, $crate::incremental_record_point_shared::WorldFieldOverlayErrorV1>
        where
            M: $crate::incremental_record_point_shared::MerkleNodeReader,
            R: $crate::incremental_record_point_shared::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_record_point_shared::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_record_point_shared::{
                InventoryValueReader, MemoryClass, ValueTreeError,
            };
            let cancel = &mut context.cancelled;
            let error = &mut context.take_state_error;
            context.transaction.contribute(|tx| {
                tx.validate_guard(guard, live)?;
                if context.values.class != MemoryClass::Ordinary
                    || !tx.uses_budget(context.values.memory)
                    || !request.qualification.uses_budget(context.values.memory)
                {
                    return Err(invalid().into());
                }
                let _workspace = context
                    .values
                    .memory
                    .reserve(32 << 10, MemoryClass::Ordinary)
                    .map_err(ValueTreeError::Memory)?;
                let mut records = InventoryValueReader {
                    values: &mut context.values,
                    key_work: &mut *context.key_work,
                    semantic_bytes: context.semantic_bytes,
                    record_bytes: context.record_bytes,
                    cancelled: cancel,
                };
                Ok(resolve(request, tx, &mut records, error, max, output)?.4)
            })
        }
        pub struct $ChangeTy<'a> {
            pub key: $KeyTy<'a>,
            pub cell: $CellTy,
            pub qualification: &'a $crate::incremental_record_point_shared::ReservedValue<$QualTy>,
            pub expected: $ValueRefTy<'a>,
            pub after: $ValueRefTy<'a>,
            pub max_current_payload_bytes: u64,
            pub max_pending_node_bytes: usize,
        }
        /// Fixed required leaves encode original Option None as Unit. No leaf deletion.
        pub fn $change_fn<M, R, E, C, W, CW>(
            change: $ChangeTy<'_>,
            context: &mut $crate::incremental_record_point_shared::WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            write: &mut $crate::incremental_record_point_shared::MemberRecordWriteContext<'_, W, CW>,
            guard: &$crate::incremental_record_point_shared::PreparedGuard,
            live: &$crate::incremental_record_point_shared::ExecutionFence,
        ) -> Result<
            Option<$crate::incremental_record_point_shared::ReservedValue<$QualTy>>,
            $crate::incremental_record_point_shared::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_record_point_shared::MerkleNodeReader,
            R: $crate::incremental_record_point_shared::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_record_point_shared::ValueTreeError>,
            C: FnMut() -> bool,
            W: $crate::incremental_record_point_shared::StatePageWriter,
            CW: FnMut() -> bool,
        {
            use $crate::incremental_record_point_shared::{
                Compare, InventoryValueReader, MemberRecordWriteContext, MemoryClass,
                RecordTreeWritePolicyV1, ValueTreeError, WorldFieldKeyV1,
                WorldFieldOverlayErrorV1,
            };
            let cancel = &mut context.cancelled;
            let error = &mut context.take_state_error;
            let kind = { let $k = &change.key; $kind_expr };
            context.transaction.contribute(|tx| {
                tx.validate_guard(guard, live)?;
                if change.cell == $record_cell
                    || !tx.uses_budget(write.memory)
                    || context.values.class != MemoryClass::Ordinary
                    || !tx.uses_budget(context.values.memory)
                    || !change.qualification.uses_budget(context.values.memory)
                {
                    return Err(invalid().into());
                }
                change.expected.validate(kind, change.cell)?;
                change.after.validate(kind, change.cell)?;
                let _operation = write
                    .memory
                    .reserve(32 << 10, MemoryClass::Ordinary)
                    .map_err(ValueTreeError::Memory)?;
                let (outer, child, cell_key, before) = {
                    let mut combined = || cancel() || (write.cancelled)();
                    let mut records = InventoryValueReader {
                        values: &mut context.values,
                        key_work: &mut *context.key_work,
                        semantic_bytes: context.semantic_bytes,
                        record_bytes: context.record_bytes,
                        cancelled: &mut combined,
                    };
                    let mut compare = Compare::new(change.expected.text().as_bytes());
                    let (outer, child, cell_key, before, actual) = resolve(
                        $RequestTy {
                            key: change.key,
                            cell: change.cell,
                            qualification: change.qualification,
                        },
                        tx,
                        &mut records,
                        error,
                        change.max_current_payload_bytes,
                        &mut compare,
                    )?;
                    if !change.expected.matches(actual) || !compare.is_equal() {
                        return Err(invalid().into());
                    }
                    (outer, child, cell_key, before)
                };
                let unchanged = change.expected == change.after;
                if cancel() || (write.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                if unchanged {
                    return Ok(None);
                }
                let row = {
                    let mut $wc_ctx = MemberRecordWriteContext {
                        sink: &mut *write.sink,
                        memory: write.memory,
                        io: &mut *write.io,
                        key_work: &mut *write.key_work,
                        limits: write.limits,
                        cancelled: || cancel() || (write.cancelled)(),
                    };
                    let $wc_key = change.key;
                    let $wc_cell = change.cell;
                    let $wc_payload = change.after.payload();
                    $wc_expr.map_err(WorldFieldOverlayErrorV1::Member)?
                };
                if row.field_key != cell_key.0 {
                    return Err(invalid().into());
                }
                if cancel() || (write.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                let child = $crate::incremental_record_tree::edit(
                    child,
                    &cell_key.0,
                    (Some(before), Some(row.value_root)),
                    &mut context.values,
                    write,
                    cancel,
                    RecordTreeWritePolicyV1 {
                        max_pending_node_bytes: change.max_pending_node_bytes,
                        labels: genesis::LABELS,
                    },
                )?;
                let row = {
                    let mut $wr_ctx = MemberRecordWriteContext {
                        sink: &mut *write.sink,
                        memory: write.memory,
                        io: &mut *write.io,
                        key_work: &mut *write.key_work,
                        limits: write.limits,
                        cancelled: || cancel() || (write.cancelled)(),
                    };
                    let $wr_key = change.key;
                    let $wr_child = child.clone();
                    $wr_expr.map_err(WorldFieldOverlayErrorV1::Member)?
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
                Ok(Some(proof))
            })
        }
    };
}
#[doc(hidden)]
pub use crate::define_single_cell_record_point_v1;

#[doc(hidden)]
#[macro_export]
macro_rules! define_pair_cell_record_point_v1 {
    (
        key_ty: $KeyTy:ident,
        qual_ty: $QualTy:ty,
        cell_ty: $CellTy:ident,
        request_ty: $RequestTy:ident,
        value_ref_ty: $ValueRefTy:ident,
        change_ty: $ChangeTy:ident,
        record_cell: $record_cell:path,
        optional_cell: $optional_cell:path,
        format_key: $format_key:expr,
        change_fn: $change_fn:ident,
        key_kind: |$k:ident| $kind_expr:expr,
        reject_cell: |$rc:ident| $rc_expr:expr,
        write_cell: |$wc_key:ident, $wc_cell:ident, $wc_payload:ident, $wc_ctx:ident| $wc_expr:expr $(,)?
    ) => {
        pub struct $ChangeTy<'a> {
            pub key: $KeyTy<'a>,
            pub cell: $CellTy,
            pub qualification: &'a $crate::incremental_record_point_shared::ReservedValue<$QualTy>,
            pub expected: Option<$ValueRefTy<'a>>,
            pub after: Option<$ValueRefTy<'a>>,
            pub max_current_payload_bytes: u64,
            pub max_pending_node_bytes: usize,
        }
        $crate::incremental_record_point_shared::define_record_point_edge_v1!(
            key_ty: $KeyTy,
            qual_ty: $QualTy,
            record_cell: $record_cell,
            format_key: $format_key,
            key_kind: |$k| $kind_expr,
        );
        /// Every error aborts the contribution, including final no-op cancellation.
        /// The original expected/after bytes for this column remain caller-owned.
        pub fn $change_fn<M, R, E, C, W, CW>(
            change: $ChangeTy<'_>,
            context: &mut $crate::incremental_record_point_shared::WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            write: &mut $crate::incremental_record_point_shared::MemberRecordWriteContext<'_, W, CW>,
            guard: &$crate::incremental_record_point_shared::PreparedGuard,
            live: &$crate::incremental_record_point_shared::ExecutionFence,
        ) -> Result<
            Option<$crate::incremental_record_point_shared::ReservedValue<$QualTy>>,
            $crate::incremental_record_point_shared::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_record_point_shared::MerkleNodeReader,
            R: $crate::incremental_record_point_shared::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_record_point_shared::ValueTreeError>,
            C: FnMut() -> bool,
            W: $crate::incremental_record_point_shared::StatePageWriter,
            CW: FnMut() -> bool,
        {
            use $crate::incremental_record_point_shared::{
                Compare, InventoryValueReader, MemberRecordWriteContext, MemoryClass,
                RecordTreeWritePolicyV1, ValueTreeError, WorldFieldKeyV1,
                WorldFieldOverlayErrorV1,
            };
            let cancel = &mut context.cancelled;
            let error = &mut context.take_state_error;
            let kind = { let $k = &change.key; $kind_expr };
            let cell = change.cell;
            let mut new = [None; 2];
            new[0] = change.after.map($ValueRefTy::payload);
            if cell == $optional_cell {
                new[1] = Some(MemberPayloadRefV1::Bool(change.after.is_some()));
            }
            context.transaction.contribute(|tx| {
                tx.validate_guard(guard, live)?;
                let rejected = { let $rc = cell; $rc_expr };
                if rejected
                    || !cell.accepts(kind)
                    || !tx.uses_budget(write.memory)
                    || context.values.class != MemoryClass::Ordinary
                    || !tx.uses_budget(context.values.memory)
                    || !change.qualification.uses_budget(context.values.memory)
                {
                    return Err(invalid().into());
                }
                if cell != $optional_cell
                    && (change.expected.is_none() || change.after.is_none())
                {
                    return Err(invalid().into());
                }
                for value in [change.expected, change.after].into_iter().flatten() {
                    value.validate(kind, cell)?;
                }
                let _operation = write
                    .memory
                    .reserve(32 << 10, MemoryClass::Ordinary)
                    .map_err(ValueTreeError::Memory)?;
                let resolved = {
                    let mut combined = || cancel() || (write.cancelled)();
                    let mut records = InventoryValueReader {
                        values: &mut context.values,
                        key_work: &mut *context.key_work,
                        semantic_bytes: context.semantic_bytes,
                        record_bytes: context.record_bytes,
                        cancelled: &mut combined,
                    };
                    let mut compare = Compare::new(change.expected.map_or("", $ValueRefTy::text).as_bytes());
                    let resolved = overlay_read::resolve(
                        $RequestTy {
                            key: change.key,
                            cell,
                            qualification: change.qualification,
                        },
                        tx,
                        &mut records,
                        error,
                        change.max_current_payload_bytes,
                        &mut compare,
                    )?;
                    let matched = match (change.expected, resolved.value) {
                        (None, None) => true,
                        (Some(expected), Some(actual)) => expected.matches(actual),
                        _ => false,
                    };
                    if !matched || !compare.is_equal() {
                        return Err(invalid().into());
                    }
                    resolved
                };
                let unchanged = change.expected == change.after;
                if cancel() || (write.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                if unchanged {
                    return Ok(None);
                }
                let outer = resolved.outer;
                let mut child = resolved.child;
                let skip_presence_write = change.expected.is_some() == change.after.is_some();
                for (i, path) in resolved.paths.into_iter().enumerate() {
                    let Some((cell, key)) = path else { continue };
                    if i == 1 && skip_presence_write {
                        continue;
                    }
                    let after = {
                        let mut $wc_ctx = MemberRecordWriteContext {
                            sink: &mut *write.sink,
                            memory: write.memory,
                            io: &mut *write.io,
                            key_work: &mut *write.key_work,
                            limits: write.limits,
                        cancelled: || cancel() || (write.cancelled)(),
                        };
                        match new[i] {
                            Some($wc_payload) => {
                                let $wc_key = change.key;
                                let $wc_cell = cell;
                                let row = $wc_expr.map_err(WorldFieldOverlayErrorV1::Member)?;
                                if row.field_key != key.0 {
                                    return Err(invalid().into());
                                }
                                Some(row.value_root)
                            }
                            None => None,
                        }
                    };
                    if cancel() || (write.cancelled)() {
                        return Err(ValueTreeError::Cancelled.into());
                    }
                    child = $crate::incremental_record_tree::edit(
                        child,
                        &key.0,
                        (resolved.roots[i], after),
                        &mut context.values,
                        write,
                        cancel,
                        RecordTreeWritePolicyV1 {
                            max_pending_node_bytes: change.max_pending_node_bytes,
                            labels: genesis::LABELS,
                        },
                    )?;
                }
                let row = {
                    let mut combined = MemberRecordWriteContext {
                        sink: &mut *write.sink,
                        memory: write.memory,
                        io: &mut *write.io,
                        key_work: &mut *write.key_work,
                        limits: write.limits,
                        cancelled: || cancel() || (write.cancelled)(),
                    };
                    genesis::write_root(change.key, child.clone(), &mut combined)
                        .map_err(WorldFieldOverlayErrorV1::Member)?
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
                let result = closure::mint(kind, owner, child, write.memory, MemoryClass::Ordinary)?;
                if cancel() || (write.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                Ok(Some(result))
            })
        }
    };
}
#[doc(hidden)]
pub use crate::define_pair_cell_record_point_v1;

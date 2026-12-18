//! Shared transactional cell/record overlay operations for flat ValueRead record families.
pub(crate) use crate::{
    incremental_expected_bytes::Compare,
    incremental_field_member::{
        MemberPayloadCodecV1, MemberPayloadRefV1, MemberRecordWriteContext,
    },
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_ledger_value::{LedgerValueInfoV1, LedgerValueKindV1},
    incremental_record_tree::{self, RecordTreeWritePolicyV1},
    incremental_world_field_key::WorldFieldKeyV1,
};
pub(crate) use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
pub(crate) use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
pub(crate) use oasis7_world_state::MaterialLedgerId;
pub(crate) use std::io::Write;

pub(crate) fn check_pool<M: MerkleNodeReader>(
    tx: &ExecutionTransaction<'_, M>,
    class: MemoryClass,
    read_mem: &MemoryBudget,
    extra_ok: bool,
    msg: &'static str,
) -> Result<(), WorldFieldOverlayErrorV1> {
    if class != MemoryClass::Ordinary || !tx.uses_budget(read_mem) || !extra_ok {
        return Err(ValueTreeError::Invalid(msg).into());
    }
    Ok(())
}

pub(crate) fn check_not_cancelled(cancelled: bool) -> Result<(), WorldFieldOverlayErrorV1> {
    if cancelled {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(())
}

pub(crate) fn ledger_matches(ledger: &MaterialLedgerId, info: LedgerValueInfoV1) -> bool {
    let (kind, len) = match ledger {
        MaterialLedgerId::World => (LedgerValueKindV1::World, 0),
        MaterialLedgerId::Agent(s) => (LedgerValueKindV1::Agent, s.len()),
        MaterialLedgerId::Site(s) => (LedgerValueKindV1::Site, s.len()),
        MaterialLedgerId::Factory(s) => (LedgerValueKindV1::Factory, s.len()),
    };
    info.kind == kind && info.id_bytes == len as u64
}

macro_rules! define_flat_value_read_overlay_v1 {
    (
        family: ($domain:literal, $lt:lifetime, $ValueRefTy:ident, $ValueTy:ident, $CellReadTy:ident, $RecordRefTy:ident, $FamilyQualTy:ident, $WorkTy:ty),
        keys: (($KeyForLt:ty, $KeyAnon:ty), ($CellForLt:ty, $CellAnon:ty)),
        changes: ($CellChangeTy:ident, $RecordCreateTy:ident, $RecordDeleteTy:ident),
        fns: ($read_cell_fn:ident, $change_cell_fn:ident, $create_record_fn:ident, $read_root_fn:ident, $delete_record_fn:ident $(,)?),
        |$rec_cell:ident| $is_record_expr:expr,
        |$del_cell:ident| $can_delete_expr:expr
        $(, workspace_bytes: $ws_override:literal)? $(,)?
    ) => {
        mod __overlay_impl {
            use super::super::*;
            use $crate::incremental_flat_value_read_overlay::{
                Compare, ExecutionFence, ExecutionTransaction, InventoryValueReader, MaterialLedgerId,
                MemberPayloadCodecV1, MemberPayloadRefV1, MemberRecordWriteContext, MemoryClass,
                MerkleNodeReader, PreparedGuard, RecordTreeWritePolicyV1, ReservedValue, StatePageWriter,
                ValueNodeReader, ValueNodeWriter, ValueTreeError, WorldFieldKeyV1,
                WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, Write, check_not_cancelled,
                check_pool, incremental_record_tree, ledger_matches,
            };

            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub enum $ValueRefTy<$lt> { Unit, Unsigned(u64), Signed(i64), Bool(bool), Text(&$lt str), Ledger(&$lt MaterialLedgerId) }
            impl<$lt> $ValueRefTy<$lt> {
                pub(super) fn payload(self) -> MemberPayloadRefV1<$lt> {
                    use MemberPayloadRefV1 as P;
                    match self { Self::Unit => P::Unit, Self::Unsigned(v) => P::U64(v), Self::Signed(v) => P::I64(v), Self::Bool(v) => P::Bool(v), Self::Text(v) => P::Text(v), Self::Ledger(v) => P::Ledger(v) }
                }
                pub(in super::super) fn from_payload(value: MemberPayloadRefV1<$lt>) -> Result<Self, ValueTreeError> {
                    use MemberPayloadRefV1 as P;
                    Ok(match value {
                        P::Unit => Self::Unit, P::U64(v) => Self::Unsigned(v), P::I64(v) => Self::Signed(v),
                        P::Bool(v) => Self::Bool(v), P::Text(v) => Self::Text(v), P::Ledger(v) => Self::Ledger(v),
                        _ => return Err(ValueTreeError::Invalid(concat!($domain, " payload family"))),
                    })
                }
                pub(super) fn codec(self) -> MemberPayloadCodecV1 {
                    use MemberPayloadCodecV1 as C;
                    match self { Self::Unit => C::Unit, Self::Unsigned(_) => C::U64, Self::Signed(_) => C::I64, Self::Bool(_) => C::Bool, Self::Text(_) => C::Text, Self::Ledger(_) => C::Ledger }
                }
                pub(in super::super) fn text(self) -> &$lt str {
                    use MaterialLedgerId as L;
                    match self { Self::Text(s) => s, Self::Ledger(L::Agent(s) | L::Site(s) | L::Factory(s)) => s, _ => "" }
                }
                pub(in super::super) fn matches(self, current: $ValueTy) -> bool {
                    match (self, current) {
                        (Self::Unit, $ValueTy::Unit) => true, (Self::Unsigned(a), $ValueTy::Unsigned(b)) => a == b,
                        (Self::Signed(a), $ValueTy::Signed(b)) => a == b, (Self::Bool(a), $ValueTy::Bool(b)) => a == b,
                        (Self::Text(s), $ValueTy::Text { utf8_bytes }) => s.len() as u64 == utf8_bytes,
                        (Self::Ledger(v), $ValueTy::Ledger(info)) => ledger_matches(v, info),
                        _ => false,
                    }
                }
            }
            pub(in super::super) fn validate_payload(cell: $CellAnon, value: $ValueRefTy<'_>) -> Result<(), ValueTreeError> {
                let (codec, nullable) = cell.profile();
                if !(value.codec() == codec || nullable && value == $ValueRefTy::Unit) || matches!(value, $ValueRefTy::Unsigned(v) if v > cell.integer_max()) {
                    return Err(ValueTreeError::Invalid(concat!($domain, " after value type")));
                }
                Ok(())
            }
            struct Resolved { inner_key: WorldFieldKeyV1, before: Option<[u8; 32]>, outer: container::Outer, value: $CellReadTy }
            fn resolve<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
                key: $KeyAnon, cell: $CellAnon, tx: &mut ExecutionTransaction<'_, M>,
                records: &mut InventoryValueReader<'_, '_, R, C>, error: &mut E, max_bytes: u64, output: &mut impl Write,
            ) -> Result<Resolved, WorldFieldOverlayErrorV1> {
                valid_cell(key, cell)?;
                let _ws = records.values.memory.reserve(8192usize $(.max($ws_override))?, records.values.class).map_err(ValueTreeError::Memory)?;
                let (outer, keys) = (container::overlay(key, tx, records, error)?, read::child_keys(key, cell, records)?);
                let (value, before) = if let Some(child) = &outer.child {
                    let roots = read::inner_roots(child, &keys, records)?;
                    (read::resolved(cell, &keys, &roots, records, max_bytes, output)?, roots[2])
                } else { ($CellReadTy::RecordAbsent, None) };
                Ok(Resolved { inner_key: keys[2].as_ref().unwrap().0.clone(), before, outer, value })
            }
            pub fn $read_cell_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
                key: $KeyAnon, cell: $CellAnon, ctx: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>, max_bytes: u64, output: &mut impl Write,
            ) -> Result<$CellReadTy, WorldFieldOverlayErrorV1> {
                let mut r = InventoryValueReader { values: &mut ctx.values, key_work: ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut ctx.cancelled };
                ctx.transaction.contribute(|tx| {
                    check_pool(tx, r.values.class, r.values.memory, true, concat!($domain, " overlay pool/class"))?;
                    resolve(key, cell, tx, &mut r, &mut ctx.take_state_error, max_bytes, output).map(|v| v.value)
                })
            }
            #[derive(Debug, Clone, Copy)]
            pub struct $CellChangeTy<$lt> { pub key: $KeyForLt, pub cell: $CellForLt, pub expected: Option<$ValueRefTy<$lt>>, pub after: Option<$ValueRefTy<$lt>>, pub max_current_payload_bytes: u64 }
            pub fn $change_cell_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool, W: StatePageWriter, CW: FnMut() -> bool>(
                change: $CellChangeTy<'_>, ctx: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
                write: &mut MemberRecordWriteContext<'_, W, CW>, work: &mut $WorkTy, guard: &PreparedGuard, live: &ExecutionFence,
            ) -> Result<bool, WorldFieldOverlayErrorV1> {
                let ($CellChangeTy { key, cell, expected, after, max_current_payload_bytes }, cancelled) = (change, &mut ctx.cancelled);
                ctx.transaction.contribute(|tx| {
                    tx.validate_guard(guard, live)?;
                    check_pool(tx, ctx.values.class, ctx.values.memory, tx.uses_budget(write.memory), concat!($domain, " overlay pool/class"))?;
                    let _ws = write.memory.reserve(8192usize $(.max($ws_override))?, MemoryClass::Ordinary).map_err(ValueTreeError::Memory)?;
                    valid_cell(key, cell)?;
                    if { let $rec_cell = cell; $is_record_expr } { return Err(ValueTreeError::Invalid(concat!($domain, " record marker requires replacement")).into()); }
                    if after.is_none() && !({ let $del_cell = cell; $can_delete_expr }) { return Err(ValueTreeError::Invalid(concat!($domain, " required cell deletion")).into()); }
                    for v in [expected, after].into_iter().flatten() { validate_payload(cell, v)?; }
                    let mut compare = Compare::new(expected.map_or("", $ValueRefTy::text).as_bytes());
                    work.cell()?;
                    let resolved = {
                        let mut cancel = || cancelled() || (write.cancelled)();
                        let mut r = InventoryValueReader { values: &mut ctx.values, key_work: ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut cancel };
                        resolve(key, cell, tx, &mut r, &mut ctx.take_state_error, max_current_payload_bytes, &mut compare)?
                    };
                    if !match (expected, resolved.value) { (None, $CellReadTy::MemberAbsent) => true, (Some(e), $CellReadTy::Value(v)) => e.matches(v), _ => false } || !compare.is_equal() {
                        return Err(ValueTreeError::Invalid(concat!($domain, " expected cell")).into());
                    }
                    if expected == after { check_not_cancelled(cancelled() || (write.cancelled)())?; return Ok(false); }
                    let root = if let Some(after) = after {
                        let mut w = MemberRecordWriteContext { sink: &mut *write.sink, memory: write.memory, io: &mut *write.io, key_work: &mut *write.key_work, limits: write.limits, cancelled: || cancelled() || (write.cancelled)() };
                        let rec = write_cell(key, cell, after.payload(), &mut w)?;
                        if rec.field_key != resolved.inner_key { return Err(ValueTreeError::Invalid(concat!($domain, " writer key")).into()); }
                        Some(rec.value_root)
                    } else { None };
                    check_not_cancelled(cancelled() || (write.cancelled)())?;
                    let child = resolved.outer.child.ok_or(ValueTreeError::Invalid(concat!($domain, " missing record root")))?;
                    let child = incremental_record_tree::edit(
                        child, &resolved.inner_key, (resolved.before, root), &mut ctx.values, write, cancelled,
                        RecordTreeWritePolicyV1 { max_pending_node_bytes: work.max_pending_node_bytes, labels: genesis::LABELS },
                    )?;
                    let rec = {
                        let mut w = MemberRecordWriteContext { sink: &mut *write.sink, memory: write.memory, io: &mut *write.io, key_work: &mut *write.key_work, limits: write.limits, cancelled: || cancelled() || (write.cancelled)() };
                        container::write(key, child, &mut w)?
                    };
                    if rec.field_key != resolved.outer.key { return Err(ValueTreeError::Invalid(concat!($domain, " outer writer key")).into()); }
                    check_not_cancelled(cancelled() || (write.cancelled)())?;
                    tx.write(key.namespace(), rec.field_key.as_bytes(), Some(rec.value_root))?;
                    check_not_cancelled(cancelled() || (write.cancelled)())?;
                    Ok(true)
                })
            }
            pub struct $RecordCreateTy<$lt> { pub key: $KeyForLt, pub after: $RecordRefTy<$lt>, pub qualification: &$lt ReservedValue<$FamilyQualTy> }
            pub fn $create_record_fn<M: MerkleNodeReader, R: ValueNodeReader, W: StatePageWriter + ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool, CW: FnMut() -> bool>(
                change: $RecordCreateTy<'_>, ctx: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
                write: &mut MemberRecordWriteContext<'_, W, CW>, work: &mut $WorkTy, guard: &PreparedGuard, live: &ExecutionFence,
            ) -> Result<(), WorldFieldOverlayErrorV1> {
                let ($RecordCreateTy { key, after, qualification }, _ws, cancelled) = (change, 8192usize $(.max($ws_override))?, &mut ctx.cancelled);
                ctx.transaction.contribute(|tx| {
                    tx.validate_guard(guard, live)?;
                    check_pool(tx, ctx.values.class, ctx.values.memory, tx.uses_budget(write.memory) && qualification.uses_budget(ctx.values.memory), concat!($domain, " create pool/class"))?;
                    qualification.validate_binding(&tx.parent_fence().parent_roots)?;
                    if key.kind != after.kind() { return Err(ValueTreeError::Invalid(concat!($domain, " create kind")).into()); }
                    let outer = {
                        let mut cancel = || cancelled() || (write.cancelled)();
                        let mut r = InventoryValueReader { values: &mut ctx.values, key_work: ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut cancel };
                        container::overlay(key, tx, &mut r, &mut ctx.take_state_error)?
                    };
                    if outer.child.is_some() { return Err(ValueTreeError::Invalid(concat!($domain, " create expected absent")).into()); }
                    let mut remaining = work.cells_remaining;
                    let rec = {
                        let mut w = MemberRecordWriteContext { sink: &mut *write.sink, memory: write.memory, io: &mut *write.io, key_work: &mut *write.key_work, limits: write.limits, cancelled: || cancelled() || (write.cancelled)() };
                        let child = genesis::body(key, after, &mut w, &mut remaining, work)?;
                        container::write(key, child, &mut w)?
                    };
                    if rec.field_key != outer.key { return Err(ValueTreeError::Invalid(concat!($domain, " create outer key")).into()); }
                    check_not_cancelled(cancelled() || (write.cancelled)())?;
                    tx.write(key.namespace(), rec.field_key.as_bytes(), Some(rec.value_root))?;
                    check_not_cancelled(cancelled() || (write.cancelled)())?;
                    Ok(())
                })
            }
            pub fn $read_root_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
                key: $KeyAnon, ctx: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            ) -> Result<Option<[u8; 32]>, WorldFieldOverlayErrorV1> {
                let _ws = 8192usize $(.max($ws_override))?;
                ctx.transaction.contribute(|tx| {
                    check_pool(tx, ctx.values.class, ctx.values.memory, true, concat!($domain, " root read pool/class"))?;
                    let mut r = InventoryValueReader { values: &mut ctx.values, key_work: ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut ctx.cancelled };
                    let outer = container::overlay(key, tx, &mut r, &mut ctx.take_state_error)?;
                    check_not_cancelled((r.cancelled)())?;
                    Ok(outer.value_root)
                })
            }
            pub struct $RecordDeleteTy<$lt> { pub key: $KeyForLt, pub expected_root: Option<[u8; 32]>, pub qualification: &$lt ReservedValue<$FamilyQualTy> }
            pub fn $delete_record_fn<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool, CW: FnMut() -> bool>(
                change: $RecordDeleteTy<'_>, ctx: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
                write: &mut MemberRecordWriteContext<'_, W, CW>, work: &mut $WorkTy, guard: &PreparedGuard, live: &ExecutionFence,
            ) -> Result<bool, WorldFieldOverlayErrorV1> {
                let ($RecordDeleteTy { key, expected_root, qualification }, _ws, cancelled) = (change, 8192usize $(.max($ws_override))?, &mut ctx.cancelled);
                ctx.transaction.contribute(|tx| {
                    tx.validate_guard(guard, live)?;
                    check_pool(tx, ctx.values.class, ctx.values.memory, tx.uses_budget(write.memory) && qualification.uses_budget(ctx.values.memory), concat!($domain, " delete pool/class"))?;
                    qualification.validate_binding(&tx.parent_fence().parent_roots)?;
                    work.cell()?;
                    let outer = {
                        let mut cancel = || cancelled() || (write.cancelled)();
                        let mut r = InventoryValueReader { values: &mut ctx.values, key_work: ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut cancel };
                        container::overlay(key, tx, &mut r, &mut ctx.take_state_error)?
                    };
                    if outer.value_root != expected_root { return Err(ValueTreeError::Invalid(concat!($domain, " delete expected root")).into()); }
                    check_not_cancelled(cancelled() || (write.cancelled)())?;
                    if outer.value_root.is_none() { return Ok(false); }
                    tx.write(key.namespace(), outer.key.as_bytes(), None)?;
                    check_not_cancelled(cancelled() || (write.cancelled)())?;
                    Ok(true)
                })
            }
        }
        pub(super) use __overlay_impl::validate_payload;
        pub use __overlay_impl::{$CellChangeTy, $RecordCreateTy, $RecordDeleteTy, $ValueRefTy, $change_cell_fn, $create_record_fn, $delete_record_fn, $read_cell_fn, $read_root_fn};
    };
}
pub(crate) use define_flat_value_read_overlay_v1;

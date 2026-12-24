//! Shared owner-keyed WorldField complete-family qualification and record opener.
pub use crate::incremental_field_member::{MemberRecordLimitsV1, read_member_record_header_v1};
pub use oasis7_formal_protocol::{
    incremental_record_root::RECORD_ROOT_BYTES,
    incremental_state::{StateScanContext, StateScanError},
    incremental_value::ValueReadContext,
};
pub use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
pub use std::{cell::RefCell, io};

#[doc(hidden)]
#[macro_export]
macro_rules! define_world_field_records_family_ops_v1 {
    (
        family: ($N:literal, $KindTy:ident, $QualTy:ident, $qualify_fn:ident),
        labels: ($invalid_msg:literal, $format_key:expr, $format_cell:expr, $cells_limit:literal, $scan_limit:literal),
        |$dk:ident| $desc_expr:expr, |$b:ident| $match_expr:expr,
        |$bk:ident, $owner:ident, $body:ident, $inner_scan:ident, $cells:ident, $max:ident| $body_expr:expr,
        |$roots:ident, $qcounts:ident, $class:ident| $build_expr:expr
        $(, singleton_first: $singleton_first:literal)?
        $(, open: ($open_fn:ident, $KeyTy:ty, $ProofTy:ty, |$ok:ident| $open_kind:expr, $inspect_fn:path))? $(,)?
    ) => {
        fn marker<R: ValueNodeReader, C: FnMut() -> bool>($dk: $KindTy, r: &mut InventoryValueReader<'_, '_, R, C>) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
            r.key($desc_expr, WorldFieldRecordKindV1::Entry, &($format_key, ()))
        }
        pub(super) fn outer<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
            entry: &StateEntryV1, ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        ) -> Result<Option<($KindTy, [u8; 32], StateRootV1)>, ValueTreeError> {
            use $crate::incremental_world_field_records_family::{MemberRecordLimitsV1, RECORD_ROOT_BYTES, io, read_member_record_header_v1};
            if !entry.key.starts_with(b"oasis7.iws.world-field-key.v1\0") { return Ok(None); }
            let $b = WorldFieldKeyV1::from_bytes(&entry.key).map_err(ValueTreeError::Invalid)?;
            let Some($dk) = ($match_expr) else { return Ok(None) };
            let key = WorldFieldKeyV1::new($desc_expr, $b.kind, $b.semantic_key).map_err(ValueTreeError::Invalid)?;
            if key.as_bytes() != entry.key || entry.namespace != $dk.namespace() { return Err(invalid()); }
            let mut r = ctx.records();
            if $b.kind == WorldFieldRecordKindV1::Metadata { r.presence(&entry.value, &key, 0)?; return Ok(None); }
            if $b.kind != WorldFieldRecordKindV1::Entry { return Err(invalid()); }
            let fmt = marker($dk, &mut r)?;
            if key == fmt.0 { read::value($format_cell, &entry.value, &fmt, &mut r, 0, &mut io::sink())?; return Ok(None); }
            let lim = MemberRecordLimitsV1 { semantic_bytes: r.semantic_bytes, payload_bytes: RECORD_ROOT_BYTES as u64, record_bytes: r.record_bytes };
            let sem = read_member_record_header_v1(&entry.value, &key, r.values, lim, &mut *r.cancelled)?.semantic_bytes;
            let (child, owner) = (read::outer($dk, &(key, sem), &entry.value, &mut r)?, $b.semantic_key.ok_or_else(invalid)?);
            ctx.check()?;
            Ok(Some(($dk, owner, child)))
        }
        pub fn $qualify_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
            roots: &RootSetV1, ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
            outer_scan: &mut StateScanBudget, inner_scan: &mut StateScanBudget, cells: &mut u64, max_payload: u64,
        ) -> Result<ReservedValue<$QualTy>, ValueTreeError> {
            use $crate::incremental_world_field_records_family::{RefCell, StateScanContext, StateScanError, ValueReadContext, io};
            roots.validate().map_err(|_| invalid())?;
            ctx.check()?;
            if !roots.state.iter().any(|r| r == ctx.root) { return Err(invalid()); }
            let (retained, cancel, mut counts) = (ctx.values.memory.reserve(512, ctx.values.class)?, RefCell::new(&mut ctx.cancelled), [0u64; $N]);
            for sr in &roots.state {
                let mut local = WorldFieldReadContextV1 {
                    root: sr, state: ctx.state, key_work: &mut *ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes,
                    values: ValueReadContext { source: ctx.values.source, memory: ctx.values.memory, class: ctx.values.class, io: &mut *ctx.values.io },
                    take_state_error: &mut ctx.take_state_error, cancelled: || (cancel.borrow_mut())(),
                };
                for $dk in $KindTy::ALL.into_iter().filter(|k| k.namespace() == sr.namespace) {
                    let key = WorldFieldKeyV1::new($desc_expr, WorldFieldRecordKindV1::Metadata, None).map_err(ValueTreeError::Invalid)?;
                    let (val, fmt) = (local.lookup(&key)?.ok_or_else(invalid)?, marker($dk, &mut local.records())?);
                    let fval = local.lookup(&fmt.0)?.ok_or_else(invalid)?;
                    let mut r = local.records();
                    r.presence(&val, &key, 0)?;
                    read::value($format_cell, &fval, &fmt, &mut r, 0, &mut io::sink())?;
                }
                let res = StateScanContext { source: ctx.state, memory: local.values.memory, class: local.values.class, io: &mut *outer_scan }.visit_entries(sr, |entry| {
                    *cells = cells.checked_sub(1).ok_or(ValueTreeError::ResourceLimited($cells_limit))?;
                    if let Some(($bk, $owner, child)) = outer(entry, &mut local)? {
                        let mut $body = WorldFieldReadContextV1 {
                            root: &child, state: local.state, key_work: &mut *local.key_work, semantic_bytes: local.semantic_bytes, record_bytes: local.record_bytes,
                            values: ValueReadContext { source: local.values.source, memory: local.values.memory, class: local.values.class, io: &mut *local.values.io },
                            take_state_error: &mut local.take_state_error, cancelled: &mut local.cancelled,
                        };
                        let ($inner_scan, $cells, $max) = (&mut *inner_scan, &mut *cells, max_payload);
                        $body_expr?;
                        counts[index($bk)] = counts[index($bk)].checked_add(1).ok_or_else(invalid)?;
                    }
                    Ok(())
                }, || (cancel.borrow_mut())());
                let err = (local.take_state_error)();
                if (cancel.borrow_mut())() { return Err(ValueTreeError::Cancelled); }
                if let Some(err) = err { return Err(err); }
                match res {
                    Ok(_) => {}
                    Err(StateScanError::Visitor(e)) => return Err(e),
                    Err(StateScanError::Memory(e)) => return Err(e.into()),
                    Err(StateScanError::Cancelled) => return Err(ValueTreeError::Cancelled),
                    Err(StateScanError::ResourceLimited) => return Err(ValueTreeError::ResourceLimited($scan_limit)),
                    Err(_) => return Err(invalid()),
                }
            }
            if (cancel.borrow_mut())() { return Err(ValueTreeError::Cancelled); }
            $(if $singleton_first && counts[0] != 1 { return Err(invalid()); })?
            let ($roots, $qcounts, $class) = (roots.digest().map_err(|_| invalid())?, counts, ctx.values.class);
            Ok(retained.retain($build_expr))
        }
        pub(super) fn mint($roots: [u8; 32], $qcounts: [u64; $N], memory: &$crate::incremental_world_field_records_family::MemoryBudget, $class: $crate::incremental_world_field_records_family::MemoryClass) -> Result<ReservedValue<$QualTy>, ValueTreeError> {
            Ok(memory.reserve(512, $class)?.retain($build_expr))
        }
        $(
            pub fn $open_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
                $ok: $KeyTy, roots: &RootSetV1, family: &ReservedValue<$QualTy>, ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
            ) -> Result<Option<ReservedValue<$ProofTy>>, ValueTreeError> {
                ctx.check()?;
                if !family.uses_budget(ctx.values.memory) { return Err(invalid()); }
                family.validate_binding(&roots.digest().map_err(|_| invalid())?)?;
                let kind = $open_kind;
                if roots.state.iter().find(|r| r.namespace == kind.namespace()) != Some(ctx.root) { return Err(invalid()); }
                let Some(child) = $inspect_fn($ok, ctx)? else { return Ok(None) };
                let outer = read::outer_key($ok, &mut ctx.records())?;
                let owner = WorldFieldKeyV1::from_bytes(outer.0.as_bytes()).map_err(ValueTreeError::Invalid)?.semantic_key.ok_or_else(invalid)?;
                let proof = closure::mint(kind, owner, (*child).clone(), ctx.values.memory, ctx.values.class)?;
                ctx.check()?;
                Ok(Some(proof))
            }
        )?
    };
}
#[doc(hidden)]
pub use crate::define_world_field_records_family_ops_v1;

//! Shared constant-workspace qualification for closed fixed-column record trees.
pub use crate::{
    incremental_field_read::WorldFieldReadContextV1,
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
pub use oasis7_formal_protocol::{
    incremental_state::{
        MerkleNodeReader, StateRootV1, StateScanBudget, StateScanContext, StateScanError,
    },
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
pub use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
pub use std::{cell::RefCell, io};

#[doc(hidden)]
#[macro_export]
macro_rules! define_fixed_column_records_closure_v1 {
    (
        family: ($QualTy:ident, $KindTy:ty, $CellTy:ident, $qualify_fn:ident, $SLOTS:literal, $workspace_bytes:expr, $verify_closure:literal),
        labels: ($invalid_msg:literal, $cells_limit_msg:literal, $scan_limit_msg:literal),
        |$cell_var:ident, $kind_var:ident| $cell_filter_expr:expr
        $(, allow_missing: |$miss_cell:ident| $allow_missing_expr:expr)?
        $(, post_lookup: |$pl_kind:ident, $pl_keys:ident, $pl_roots:ident, $pl_ctx:ident| $post_lookup_expr:expr)? $(,)?
    ) => {
        mod __closure_impl {
            use super::super::*;
            use $crate::incremental_fixed_column_records_closure::{
                MemoryBudget, MemoryClass, MerkleNodeReader, RefCell, ReservedValue, StateRootV1,
                StateScanBudget, StateScanContext, StateScanError, ValueNodeReader,
                ValueReadContext, ValueTreeError, WorldFieldKeyV1, WorldFieldReadContextV1,
                WorldFieldRecordKindV1, io,
            };

            #[derive(Debug)]
            pub struct $QualTy { schema: [u8; 32], owner: [u8; 32], root: StateRootV1 }
            impl $QualTy {
                pub fn root(&self) -> &StateRootV1 { &self.root }
                pub fn validate_binding(&self, kind: $KindTy, owner: &[u8; 32], root: &StateRootV1) -> Result<(), ValueTreeError> {
                    if self.schema != kind.schema() || self.owner != *owner || self.root != *root { return Err(invalid()); }
                    Ok(())
                }
            }
            pub(in super::super) fn mint(
                kind: $KindTy, owner: [u8; 32], root: StateRootV1, memory: &MemoryBudget, class: MemoryClass,
            ) -> Result<ReservedValue<$QualTy>, ValueTreeError> {
                Ok(memory.reserve(512, class)?.retain($QualTy { schema: kind.schema(), owner, root }))
            }
            pub(super) fn invalid() -> ValueTreeError { ValueTreeError::Invalid($invalid_msg) }
            pub fn $qualify_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
                kind: $KindTy, owner: [u8; 32], ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
                scan: &mut StateScanBudget, cells: &mut u64, max_payload: u64,
            ) -> Result<ReservedValue<$QualTy>, ValueTreeError> {
                ctx.check()?;
                if ctx.root.namespace != kind.namespace() { return Err(invalid()); }
                let (retained, _ws) = (ctx.values.memory.reserve(512, ctx.values.class)?, ctx.values.memory.reserve($workspace_bytes, ctx.values.class)?);
                let meta = WorldFieldKeyV1::new(kind.descriptor()?, WorldFieldRecordKindV1::Metadata, None).map_err(ValueTreeError::Invalid)?;
                let meta_root = ctx.lookup(&meta)?.ok_or_else(invalid)?;
                let (mut keys, mut roots): ([Option<(WorldFieldKeyV1, u64)>; $SLOTS], _) = (std::array::from_fn(|_| None), [None; $SLOTS]);
                for (index, cell) in $CellTy::ALL.into_iter().enumerate() {
                    if !({ let ($cell_var, $kind_var) = (cell, kind); $cell_filter_expr }) { continue; }
                    let key = read::cell_key(kind, cell, &mut ctx.records())?;
                    roots[index] = ctx.lookup(&key.0)?;
                    if !(false $(|| { let $miss_cell = cell; $allow_missing_expr })?) && roots[index].is_none() { return Err(invalid()); }
                    keys[index] = Some(key);
                }
                $({ let ($pl_kind, $pl_keys, $pl_roots, $pl_ctx) = (kind, &keys, &roots, &mut *ctx); $post_lookup_expr })?
                if ctx.root.leaf_count != 1 + roots.iter().filter(|r| r.is_some()).count() as u64 { return Err(invalid()); }
                let cancel = RefCell::new(&mut ctx.cancelled);
                let mut local = WorldFieldReadContextV1 {
                    root: ctx.root, state: ctx.state, key_work: &mut *ctx.key_work, semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes,
                    values: ValueReadContext { source: ctx.values.source, memory: ctx.values.memory, class: ctx.values.class, io: &mut *ctx.values.io },
                    take_state_error: &mut ctx.take_state_error, cancelled: || (cancel.borrow_mut())(),
                };
                let result = StateScanContext { source: ctx.state, memory: local.values.memory, class: local.values.class, io: scan }
                    .visit_entries(ctx.root, |entry| {
                        *cells = cells.checked_sub(1).ok_or(ValueTreeError::ResourceLimited($cells_limit_msg))?;
                        if entry.namespace != kind.namespace() { return Err(invalid()); }
                        let mut r = local.records();
                        if $verify_closure { r.values.verify_closure(&entry.value, r.record_bytes, &mut *r.cancelled)?; }
                        if entry.key == meta.as_bytes() {
                            if entry.value != meta_root { return Err(invalid()); }
                            return r.presence(&entry.value, &meta, 0);
                        }
                        let (index, key) = keys.iter().enumerate()
                            .find_map(|(i, k)| k.as_ref().filter(|(wk, _)| wk.as_bytes() == entry.key).map(|k| (i, k)))
                            .ok_or_else(invalid)?;
                        if roots[index] != Some(entry.value) { return Err(invalid()); }
                        read::value($CellTy::ALL[index], &entry.value, key, &mut r, max_payload, &mut io::sink())?;
                        Ok(())
                    }, || (cancel.borrow_mut())());
                let original = (local.take_state_error)();
                if (cancel.borrow_mut())() { return Err(ValueTreeError::Cancelled); }
                if let Some(error) = original { return Err(error); }
                match result {
                    Ok(_) => {}
                    Err(StateScanError::Visitor(e)) => return Err(e),
                    Err(StateScanError::Memory(e)) => return Err(e.into()),
                    Err(StateScanError::Cancelled) => return Err(ValueTreeError::Cancelled),
                    Err(StateScanError::ResourceLimited) => return Err(ValueTreeError::ResourceLimited($scan_limit_msg)),
                    Err(_) => return Err(invalid()),
                }
                Ok(retained.retain($QualTy { schema: kind.schema(), owner, root: ctx.root.clone() }))
            }
        }
        pub(super) use __closure_impl::mint;
        pub use __closure_impl::{$QualTy, $qualify_fn};
    };
}
#[doc(hidden)]
pub use crate::define_fixed_column_records_closure_v1;

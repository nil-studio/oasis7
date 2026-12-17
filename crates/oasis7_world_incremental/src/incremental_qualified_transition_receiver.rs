//! Shared transition-receiver macros for structural-twin incremental record families.
pub(crate) use crate::{
    incremental_field_overlay::WorldFieldOverlayErrorV1,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_record_tree::OwnedSource,
    incremental_semantic_key::SemanticKeyBudget,
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
pub(crate) use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionParent, PreparedTransition, TransitionRecordV1, TransitionVerifier,
    },
    incremental_state::{MerkleNodeReader, StateEntryV1, StateScanBudget},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
pub(crate) use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
pub(crate) use std::cell::RefCell;

macro_rules! define_value_read_transition_receiver_v1 {
    (
        context_ty: $ContextTy:ident,
        prepared_ty: $PreparedTy:ident,
        qualification_ty: $QualTy:ident,
        work_ty: $WorkTy:ty,
        verify_fn: $verify_fn:ident,
        invalid_msg: $invalid_msg:expr,
        tree_labels: $tree_labels:expr,
        classify_field: |$field_name:ident| $classify_expr:expr $(,)?
    ) => {
        pub struct $ContextTy<'a, R, C> {
            pub values: $crate::incremental_qualified_transition_receiver::ValueReadContext<'a, R>,
            pub key_work:
                &'a mut $crate::incremental_qualified_transition_receiver::SemanticKeyBudget,
            pub semantic_bytes: u64,
            pub record_bytes: u64,
            pub max_payload_bytes: u64,
            pub cancelled: C,
        }
        pub struct $PreparedTy {
            transition: $crate::incremental_qualified_transition_receiver::ReservedValue<
                $crate::incremental_qualified_transition_receiver::PreparedTransition,
            >,
            qualification:
                $crate::incremental_qualified_transition_receiver::ReservedValue<$QualTy>,
        }
        impl $PreparedTy {
            pub fn transition(
                &self,
            ) -> &$crate::incremental_qualified_transition_receiver::PreparedTransition {
                &self.transition
            }
            pub fn qualification(
                &self,
            ) -> &$crate::incremental_qualified_transition_receiver::ReservedValue<$QualTy> {
                &self.qualification
            }
        }
        fn invalid() -> $crate::incremental_qualified_transition_receiver::ValueTreeError {
            $crate::incremental_qualified_transition_receiver::ValueTreeError::Invalid($invalid_msg)
        }
        pub fn $verify_fn<R, C>(
            parent: &$crate::incremental_qualified_transition_receiver::ExecutionParent,
            operation: [u8; 32],
            record: &$crate::incremental_qualified_transition_receiver::TransitionRecordV1,
            qualification: &$crate::incremental_qualified_transition_receiver::ReservedValue<
                $QualTy,
            >,
            context: &mut $ContextTy<'_, R, C>,
            work: &mut $WorkTy,
        ) -> Result<
            $PreparedTy,
            $crate::incremental_qualified_transition_receiver::WorldFieldOverlayErrorV1,
        >
        where
            R: $crate::incremental_qualified_transition_receiver::ValueNodeReader,
            C: FnMut() -> bool,
        {
            use $crate::incremental_qualified_transition_receiver::{
                InventoryValueReader, MemoryClass, OwnedSource, RefCell, TransitionVerifier,
                ValueTreeError, WorldFieldKeyV1, WorldFieldRecordKindV1,
            };
            if (context.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            let memory = context.values.memory;
            if context.values.class != MemoryClass::Ordinary || !qualification.uses_budget(memory) {
                return Err(invalid().into());
            }
            let _workspace = memory
                .reserve(24 << 10, MemoryClass::Ordinary)
                .map_err(ValueTreeError::Memory)?;
            qualification.validate_binding(&record.before.digest()?)?;
            let prepared = {
                let source = OwnedSource {
                    source: context.values.source,
                    memory,
                    class: MemoryClass::Ordinary,
                    io: RefCell::new(&mut *context.values.io),
                    cancelled: RefCell::new(&mut context.cancelled),
                    error: RefCell::new(None),
                    labels: $tree_labels,
                };
                let result = TransitionVerifier {
                    parent,
                    operation,
                    source: &source,
                    memory,
                    class: MemoryClass::Ordinary,
                    max_pending_node_bytes: work.max_pending_node_bytes,
                }
                .verify(record);
                if let Some(error) = source.error.borrow_mut().take() {
                    return Err(error.into());
                }
                if (source.cancelled.borrow_mut())() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                result?
            };
            let mut counts = qualification.record_counts();
            for write in &prepared.record.writes {
                if (context.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                if !write
                    .mutation
                    .key
                    .starts_with(b"oasis7.iws.world-field-key.v1\0")
                {
                    continue;
                }
                let binding = WorldFieldKeyV1::from_bytes(&write.mutation.key)
                    .map_err(ValueTreeError::Invalid)?;
                let Some((kind, index)) = ({
                    let $field_name = binding.name;
                    $classify_expr
                }) else {
                    continue;
                };
                work.cell()?;
                let field = kind.descriptor()?;
                let key = WorldFieldKeyV1::new(field, binding.kind, binding.semantic_key)
                    .map_err(ValueTreeError::Invalid)?;
                if write.namespace != kind.namespace()
                    || key.as_bytes() != write.mutation.key
                    || binding.kind != WorldFieldRecordKindV1::Entry
                {
                    return Err(invalid().into());
                }
                let mut records = InventoryValueReader {
                    values: &mut context.values,
                    key_work: &mut *context.key_work,
                    semantic_bytes: context.semantic_bytes,
                    record_bytes: context.record_bytes,
                    cancelled: &mut context.cancelled,
                };
                let format = records.key(
                    field,
                    WorldFieldRecordKindV1::Entry,
                    &(RECORD_FORMAT_KEY, ()),
                )?;
                if key == format.0 {
                    return Err(invalid().into());
                }
                let before = write
                    .mutation
                    .before
                    .map(|value| family::reference(kind, &key, &value, &mut records))
                    .transpose()?;
                let after = write
                    .mutation
                    .after
                    .map(|value| family::reference(kind, &key, &value, &mut records))
                    .transpose()?;
                match (&before, &after) {
                    (None, Some(after)) => {
                        closure::verify_child(
                            kind,
                            after,
                            &mut records,
                            context.max_payload_bytes,
                            work,
                        )?;
                        counts[index] = counts[index].checked_add(1).ok_or(invalid())?;
                    }
                    (Some(before), Some(after)) => advance::child(
                        kind,
                        before,
                        after,
                        &mut records,
                        work,
                        context.max_payload_bytes,
                    )?,
                    (Some(_), None) => {
                        counts[index] = counts[index].checked_sub(1).ok_or(invalid())?;
                    }
                    (None, None) => return Err(invalid().into()),
                }
            }
            let digest = prepared.record.after.digest()?;
            let charge = memory
                .reserve(std::mem::size_of::<$QualTy>(), MemoryClass::Ordinary)
                .map_err(ValueTreeError::Memory)?;
            if (context.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok($PreparedTy {
                transition: prepared,
                qualification: charge.retain($QualTy {
                    roots: digest,
                    records: counts,
                }),
            })
        }
    };
}
pub(crate) use define_value_read_transition_receiver_v1;

macro_rules! define_world_field_transition_receiver_v1 {
    (
        accept_fn: $accept_fn:ident,
        qualification_ty: $QualTy:ty,
        kind_ty: $KindTy:ident,
        qualify_body_fn: $qualify_body_fn:path,
        invalid_msg: $invalid_msg:expr,
        cells_limit_msg: $cells_limit_msg:expr,
        kind_index: |$kind_var:ident| $index_expr:expr $(,)?
    ) => {
        fn invalid() -> $crate::incremental_qualified_transition_receiver::ValueTreeError {
            $crate::incremental_qualified_transition_receiver::ValueTreeError::Invalid($invalid_msg)
        }
        pub fn $accept_fn<M, S, R, E, C>(
            parent: &$crate::incremental_qualified_transition_receiver::ReservedValue<$QualTy>,
            verifier: &$crate::incremental_qualified_transition_receiver::TransitionVerifier<'_, S>,
            record: &$crate::incremental_qualified_transition_receiver::TransitionRecordV1,
            ctx: &mut $crate::incremental_qualified_transition_receiver::WorldFieldReadContextV1<
                '_,
                M,
                R,
                E,
                C,
            >,
            inner_scan: &mut $crate::incremental_qualified_transition_receiver::StateScanBudget,
            cells: &mut u64,
            max: u64,
        ) -> Result<
            $crate::incremental_qualified_transition_receiver::ReservedValue<$QualTy>,
            $crate::incremental_qualified_transition_receiver::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_qualified_transition_receiver::MerkleNodeReader,
            S: $crate::incremental_qualified_transition_receiver::MerkleNodeReader,
            R: $crate::incremental_qualified_transition_receiver::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_qualified_transition_receiver::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_qualified_transition_receiver::{
                StateEntryV1, ValueReadContext, ValueTreeError, WorldFieldKeyV1,
                WorldFieldReadContextV1, WorldFieldRecordKindV1,
            };
            ctx.check()?;
            if !parent.uses_budget(ctx.values.memory)
                || !verifier.memory.same_pool(ctx.values.memory)
                || verifier.class != ctx.values.class
            {
                return Err(invalid().into());
            }
            parent.validate_binding(&record.before.digest().map_err(|_| invalid())?)?;
            let verified = verifier.verify(record);
            let error = (ctx.take_state_error)();
            ctx.check()?;
            if let Some(error) = error {
                return Err(error.into());
            }
            let verified = verified?;
            if !verified.record.after.state.iter().any(|r| r == ctx.root) {
                return Err(invalid().into());
            }
            let mut counts = parent.record_counts();
            for write in &verified.record.writes {
                *cells = cells
                    .checked_sub(1)
                    .ok_or(ValueTreeError::ResourceLimited($cells_limit_msg))?;
                if !write
                    .mutation
                    .key
                    .starts_with(b"oasis7.iws.world-field-key.v1\0")
                {
                    continue;
                }
                let binding = WorldFieldKeyV1::from_bytes(&write.mutation.key)
                    .map_err(ValueTreeError::Invalid)?;
                let Some(kind) = $KindTy::ALL
                    .into_iter()
                    .find(|k| k.field_name() == binding.name)
                else {
                    continue;
                };
                let edge = |value: Option<[u8; 32]>,
                            ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>| {
                    value
                        .map(|value| {
                            family::outer(
                                &StateEntryV1 {
                                    namespace: write.namespace,
                                    key: write.mutation.key.clone(),
                                    value,
                                },
                                ctx,
                            )
                        })
                        .transpose()
                        .map(Option::flatten)
                };
                let old = edge(write.mutation.before, ctx)?;
                let new = edge(write.mutation.after, ctx)?;
                if binding.kind == WorldFieldRecordKindV1::Metadata
                    || old.is_none() && new.is_none()
                {
                    if write.mutation.before.is_none() || write.mutation.after.is_none() {
                        return Err(invalid().into());
                    }
                    continue;
                }
                let index = {
                    let $kind_var = kind;
                    $index_expr
                };
                match (old, new) {
                    (None, Some((owner_kind, owner, root))) => {
                        let mut body = WorldFieldReadContextV1 {
                            root: &root,
                            state: ctx.state,
                            values: ValueReadContext {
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
                        $qualify_body_fn(owner_kind, owner, &mut body, inner_scan, cells, max)?;
                        counts[index] = counts[index].checked_add(1).ok_or_else(invalid)?;
                    }
                    (Some((old_kind, old_owner, old)), Some((new_kind, new_owner, new))) => {
                        if old_kind != new_kind || old_owner != new_owner {
                            return Err(invalid().into());
                        }
                        advance::child(kind, &old, &new, &mut ctx.records(), cells, max)?;
                    }
                    (Some(_), None) => {
                        counts[index] = counts[index].checked_sub(1).ok_or_else(invalid)?;
                    }
                    (None, None) => return Err(invalid().into()),
                }
                ctx.check()?;
            }
            let result = family::mint(
                verified.record.after.digest().map_err(|_| invalid())?,
                counts,
                ctx.values.memory,
                ctx.values.class,
            )?;
            ctx.check()?;
            Ok(result)
        }
    };
}
pub(crate) use define_world_field_transition_receiver_v1;

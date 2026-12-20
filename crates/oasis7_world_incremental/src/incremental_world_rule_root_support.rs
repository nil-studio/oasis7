//! Shared helpers for world-rule relative root creation and genesis streaming.
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::ValueTreeError;

pub(crate) struct FreshWorldRuleTree(pub(crate) &'static str);

impl MerkleNodeReader for FreshWorldRuleTree {
    type Node = Vec<u8>;
    fn read_node(&self, _: &str, _: usize) -> Result<Option<Self::Node>, String> {
        Err(self.0.into())
    }
}

pub(crate) fn map_fresh_tree_error(message: String, label: &'static str) -> ValueTreeError {
    if message.starts_with("ResourceLimited:") {
        ValueTreeError::ResourceLimited(label)
    } else {
        ValueTreeError::Invalid(label)
    }
}

/// Shared body for `create_qualified_{organization,supply}_empty_v1`.
/// Preserves all 4 `cancel() || (write.cancelled)()` polling points in exact
/// evaluation order, the `16 << 10` reservation, `"ResourceLimited:"` error
/// mapping, and family-specific body cardinality.
macro_rules! world_rule_create_empty_root_v1 {
    (
        change: $change:expr,
        context: $context:expr,
        write: $write:expr,
        guard: $guard:expr,
        live: $live:expr,
        cells: $cells:expr,
        source_valid: $source_valid:expr,
        fresh_error: $fresh_error:literal,
        capacity: $capacity:expr,
        labels: {
            source: $err_source:literal,
            pool: $err_pool:literal,
            rules: $err_rules:literal,
            absent: $err_absent:literal,
            empty_tree: $err_empty_tree:literal,
            create_tree: $err_create_tree:literal,
            outer_identity: $err_outer_identity:literal,
            owner_digest: $err_owner_digest:literal,
        },
        collect: |$mutations:ident, $combined_collect:ident| $collect_body:expr,
        write_ref: |$delta_ref:ident, $combined_ref:ident| $write_ref_expr:expr $(,)?
    ) => {{
        let cancel = &mut $context.cancelled;
        let error = &mut $context.take_state_error;
        $context.transaction.contribute(|tx| {
            tx.validate_guard($guard, $live)?;
            $change
                .parent
                .validate_binding(&tx.parent_fence().parent_roots)?;
            if !$source_valid {
                return Err(ValueTreeError::Invalid($err_source).into());
            }
            if $context.values.class != MemoryClass::Ordinary
                || !tx.uses_budget($context.values.memory)
                || !tx.uses_budget($write.memory)
                || !$change.parent.uses_budget($context.values.memory)
                || !$change.parent.permits_class($context.values.class)
            {
                return Err(ValueTreeError::Invalid($err_pool).into());
            }
            let key = {
                let mut combined = || cancel() || ($write.cancelled)();
                let mut records = InventoryValueReader {
                    values: &mut $context.values,
                    key_work: $context.key_work,
                    semantic_bytes: $context.semantic_bytes,
                    record_bytes: $context.record_bytes,
                    cancelled: &mut combined,
                };
                let (_, present) = crate::incremental_world_rule_parent::read_parent_overlay(
                    tx,
                    &mut records,
                    error,
                )?;
                if !present {
                    return Err(ValueTreeError::Invalid($err_rules).into());
                }
                let key = $change
                    .owner
                    .outer()
                    .overlay_path(RecordPathV1::Record, &mut records)?;
                if lookup(tx, &key.0, &mut records, error)?.is_some() {
                    return Err(ValueTreeError::Invalid($err_absent).into());
                }
                key.0
            };
            if cancel() || ($write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            let _rows = $write
                .memory
                .reserve(16 << 10, MemoryClass::Ordinary)
                .map_err(ValueTreeError::Memory)?;
            let mut $mutations = Vec::with_capacity($capacity);
            {
                let mut $combined_collect = MemberRecordWriteContext {
                    sink: &mut *$write.sink,
                    memory: $write.memory,
                    io: &mut *$write.io,
                    key_work: &mut *$write.key_work,
                    limits: $write.limits,
                    cancelled: || cancel() || ($write.cancelled)(),
                };
                $collect_body?;
            }
            $mutations.sort_by(|a, b| a.key.cmp(&b.key));
            let _tree = inner_tree::workspace($write.memory, $mutations.len())?;
            let empty = StateRootV1::empty(StateNamespaceV1::Authorization)
                .map_err(|_| ValueTreeError::Invalid($err_empty_tree))?;
            let $delta_ref = _tree.retain(
                StateDeltaV1::build(
                    empty,
                    $mutations,
                    &crate::incremental_world_rule_root_support::FreshWorldRuleTree($fresh_error),
                    $change.max_pending_node_bytes,
                )
                .map_err(|message| {
                    crate::incremental_world_rule_root_support::map_fresh_tree_error(
                        message,
                        $err_create_tree,
                    )
                })?,
            );
            if cancel() || ($write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            let reference = {
                let mut $combined_ref = MemberRecordWriteContext {
                    sink: &mut *$write.sink,
                    memory: $write.memory,
                    io: &mut *$write.io,
                    key_work: &mut *$write.key_work,
                    limits: $write.limits,
                    cancelled: || cancel() || ($write.cancelled)(),
                };
                inner_tree::persist(&$delta_ref, &mut $combined_ref)?;
                $write_ref_expr?
            };
            if reference.field_key != key {
                return Err(ValueTreeError::Invalid($err_outer_identity).into());
            }
            if cancel() || ($write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            tx.write(
                StateNamespaceV1::Authorization,
                key.as_bytes(),
                Some(reference.value_root),
            )?;
            let digest = WorldFieldKeyV1::from_bytes(key.as_bytes())
                .map_err(ValueTreeError::Invalid)?
                .semantic_key
                .ok_or(ValueTreeError::Invalid($err_owner_digest))?;
            let proof =
                closure::from_typed($change.owner, digest, &$delta_ref.after, $write.memory)?;
            if cancel() || ($write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok(proof)
        })
    }};
}
pub(crate) use world_rule_create_empty_root_v1;

/// Shared inner-COW streaming body for `prepare_{qualified_organization,supply_root}_genesis_v1`.
macro_rules! world_rule_genesis_body_v1 {
    (
        owner: $owner:expr,
        source: $source:expr,
        context: $context:expr,
        remaining: $remaining:expr,
        max_pending: $max_pending:expr,
        empty_label: $empty_label:literal,
        cells_label: $cells_label:literal,
        visit: |$visitor:ident| $visit_call:expr,
        write_ref: |$root_ref:ident| $write_ref_expr:expr $(,)?
    ) => {{
        let _operation = $context
            .memory
            .reserve(16 << 10, MemoryClass::Ordinary)
            .map_err(ValueTreeError::Memory)?;
        let mut root = StateRootV1::empty(StateNamespaceV1::Authorization)
            .map_err(|_| MemberRecordError::Invalid($empty_label))?;
        let mut step =
            |record: crate::incremental_world_rule_record::SupplyRecordKeyV1<'_>, path, payload| {
                if ($context.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                *$remaining = $remaining
                    .checked_sub(1)
                    .ok_or(ValueTreeError::ResourceLimited($cells_label))?;
                let row = record.write_path(path, payload, $context)?;
                let admission = inner_tree::workspace($context.memory, 1)?;
                let delta = {
                    let source = inner_tree::Source {
                        source: &*$context.sink,
                        memory: $context.memory,
                        class: MemoryClass::Ordinary,
                        io: RefCell::new(&mut *$context.io),
                        cancelled: RefCell::new(&mut $context.cancelled),
                        error: RefCell::new(None),
                    };
                    // Every original relative path is unique in the closed visitor;
                    // previous inner pages are already durable and readable by this sink.
                    admission.retain(source.finish(StateDeltaV1::build(
                        root.clone(),
                        vec![StateWriteV1 {
                            key: row.field_key.as_bytes().to_vec(),
                            before: None,
                            after: Some(row.value_root),
                        }],
                        &source,
                        $max_pending,
                    ))?)
                };
                inner_tree::persist(&delta, $context)?;
                root = delta.after.clone();
                if ($context.cancelled)() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                Ok(())
            };
        let $visitor = &mut step;
        $visit_call?;
        let $root_ref = &root;
        $write_ref_expr
    }};
}
pub(crate) use world_rule_genesis_body_v1;

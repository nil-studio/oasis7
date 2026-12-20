//! Shared transition verification preamble, outer-edge reader, and outer loop
//! for world-rule owner-closure receivers.
use crate::incremental_field_member::{
    FIELD_MEMBER_HEADER_BYTES, MemberPayloadCodecV1, MemberReadProfileV1, MemberRecordLimitsV1,
    read_member_record_header_v1, read_member_record_profile_v1,
};
use crate::incremental_field_overlay::WorldFieldOverlayErrorV1;
use crate::incremental_field_read::WorldFieldReadContextV1;
use crate::incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1};
use crate::incremental_world_rule_parent::{WorldRuleOuterOwner, WorldRuleOuterProbe};
use oasis7_formal_protocol::incremental_execution::{
    PreparedTransition, TransitionRecordV1, TransitionVerifier,
};
use oasis7_formal_protocol::incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1};
use oasis7_formal_protocol::incremental_state::{MerkleNodeReader, StateNamespaceV1, StateRootV1};
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use std::io::Cursor;

pub(crate) fn verify_world_rule_transition_preamble_v1<
    M: MerkleNodeReader,
    S: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    parent_pool_and_class_ok: bool,
    pool_class_error: &'static str,
    invalid: fn() -> ValueTreeError,
    validate_parent_binding: impl FnOnce([u8; 32]) -> Result<(), ValueTreeError>,
    verifier: &TransitionVerifier<'_, S>,
    record: &TransitionRecordV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<ReservedValue<PreparedTransition>, WorldFieldOverlayErrorV1> {
    context.check()?;
    if !parent_pool_and_class_ok
        || !verifier.memory.same_pool(context.values.memory)
        || verifier.class != context.values.class
    {
        return Err(ValueTreeError::Invalid(pool_class_error).into());
    }
    validate_parent_binding(record.before.digest().map_err(|_| invalid())?)?;
    let verified = verifier.verify(record);
    let original = (context.take_state_error)();
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    if let Some(error) = original {
        return Err(error.into());
    }
    let verified = verified?;
    let auth = verified
        .record
        .after
        .state
        .iter()
        .find(|root| root.namespace == StateNamespaceV1::Authorization)
        .ok_or_else(invalid)?;
    if context.root != auth {
        return Err(invalid().into());
    }
    Ok(verified)
}

pub(crate) fn read_world_rule_edge_v1<
    K: WorldRuleOuterOwner,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &WorldFieldKeyV1,
    value: Option<[u8; 32]>,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    invalid: fn() -> ValueTreeError,
    owner_schema: fn(K) -> [u8; 32],
) -> Result<Option<(K, ReservedValue<StateRootV1>)>, ValueTreeError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let info = read_member_record_header_v1(
        &value,
        key,
        &mut context.values,
        MemberRecordLimitsV1 {
            semantic_bytes: context.semantic_bytes,
            payload_bytes: context.record_bytes,
            record_bytes: context.record_bytes,
        },
        &mut context.cancelled,
    )?;
    let root = context.values.load_root(&value)?;
    let mut sink = std::io::sink();
    let mut probe = WorldRuleOuterProbe::<K>::new(&mut sink);
    let result = context.values.read_range(
        &root,
        (FIELD_MEMBER_HEADER_BYTES + key.as_bytes().len()) as u64,
        info.semantic_bytes,
        &mut probe,
        &mut context.cancelled,
    );
    if let Some(reason) = probe.bad {
        return Err(ValueTreeError::Invalid(reason));
    }
    result?;
    let Some(owner) = probe.finish()? else {
        return Ok(None);
    };
    if info.codec != MemberPayloadCodecV1::RecordRoot
        || info.payload_bytes != RECORD_ROOT_BYTES as u64
    {
        return Err(invalid());
    }
    let retained = context
        .values
        .memory
        .reserve(512 + 4096, context.values.class)?;
    let mut bytes = [0; RECORD_ROOT_BYTES];
    read_member_record_profile_v1(
        &value,
        key,
        &mut context.values,
        MemberReadProfileV1 {
            codec: MemberPayloadCodecV1::RecordRoot,
            semantic_bytes: info.semantic_bytes,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: info.semantic_bytes,
                payload_bytes: RECORD_ROOT_BYTES as u64,
                record_bytes: context.record_bytes,
            },
        },
        &mut std::io::sink(),
        &mut Cursor::new(bytes.as_mut_slice()),
        &mut context.cancelled,
    )?;
    let reference = RecordRootRefV1::from_canonical_bytes(&bytes).map_err(|_| invalid())?;
    let digest = WorldFieldKeyV1::from_bytes(key.as_bytes())
        .map_err(ValueTreeError::Invalid)?
        .semantic_key
        .ok_or_else(invalid)?;
    let child = reference
        .validate_binding(
            &owner_schema(owner),
            &digest,
            StateNamespaceV1::Authorization,
        )
        .map_err(|_| invalid())?;
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(Some((owner, retained.retain(child.clone()))))
}

pub(crate) type WorldRuleRejectWholeDeleteFn<K> = fn(K, bool, bool) -> bool;
pub(crate) type WorldRuleAdvancedQualificationFn<Q> =
    fn(
        [u8; 32],
        [u64; 2],
        bool,
        &MemoryBudget,
        MemoryClass,
    ) -> Result<ReservedValue<Q>, ValueTreeError>;

pub(crate) struct WorldRuleReceiverOps<K, Q> {
    pub pool_class_error: &'static str,
    pub outer_cells_error: &'static str,
    pub whole_delete_error: &'static str,
    pub invalid: fn() -> ValueTreeError,
    pub owner_index: fn(K) -> usize,
    pub owner_schema: fn(K) -> [u8; 32],
    pub reject_whole_delete: WorldRuleRejectWholeDeleteFn<K>,
    pub advanced: WorldRuleAdvancedQualificationFn<Q>,
}

pub(crate) struct WorldRuleParentQualification<F> {
    pub pool_and_class_ok: bool,
    pub counts: [u64; 2],
    pub validate_binding: F,
}

pub(crate) fn accept_world_rule_transition_v1<
    K: WorldRuleOuterOwner,
    Q,
    M: MerkleNodeReader,
    S: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    ops: WorldRuleReceiverOps<K, Q>,
    parent: WorldRuleParentQualification<impl FnOnce([u8; 32]) -> Result<(), ValueTreeError>>,
    verifier: &TransitionVerifier<'_, S>,
    record: &TransitionRecordV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    cells: &mut u64,
    mut visit_child: impl FnMut(
        K,
        Option<&StateRootV1>,
        &StateRootV1,
        &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        &mut u64,
    ) -> Result<(), ValueTreeError>,
) -> Result<ReservedValue<Q>, WorldFieldOverlayErrorV1> {
    let invalid = ops.invalid;
    let verified = verify_world_rule_transition_preamble_v1(
        parent.pool_and_class_ok,
        ops.pool_class_error,
        invalid,
        parent.validate_binding,
        verifier,
        record,
        context,
    )?;
    let mut counts = parent.counts;
    for write in &verified.record.writes {
        *cells = cells
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited(ops.outer_cells_error))?;
        if !write
            .mutation
            .key
            .starts_with(b"oasis7.iws.world-field-key.v1\0")
        {
            continue;
        }
        let binding =
            WorldFieldKeyV1::from_bytes(&write.mutation.key).map_err(ValueTreeError::Invalid)?;
        if binding.name != "world_rules" {
            continue;
        }
        let key = WorldFieldKeyV1::new(
            crate::incremental_world_rule_parent::descriptor()?,
            binding.kind,
            binding.semantic_key,
        )
        .map_err(ValueTreeError::Invalid)?;
        if write.namespace != StateNamespaceV1::Authorization
            || key.as_bytes() != write.mutation.key
        {
            return Err(invalid().into());
        }
        if binding.kind == WorldFieldRecordKindV1::Metadata {
            continue;
        }
        if binding.kind != WorldFieldRecordKindV1::Entry {
            return Err(invalid().into());
        }
        let old = read_world_rule_edge_v1(
            &key,
            write.mutation.before,
            context,
            invalid,
            ops.owner_schema,
        )?;
        let new = read_world_rule_edge_v1(
            &key,
            write.mutation.after,
            context,
            invalid,
            ops.owner_schema,
        )?;
        match (old, new) {
            (None, None) => {}
            (Some((owner, _)), None) => {
                if (ops.reject_whole_delete)(
                    owner,
                    write.mutation.before.is_some(),
                    write.mutation.after.is_some(),
                ) {
                    return Err(ValueTreeError::Invalid(ops.whole_delete_error).into());
                }
                counts[(ops.owner_index)(owner)] = counts[(ops.owner_index)(owner)]
                    .checked_sub(1)
                    .ok_or_else(invalid)?;
            }
            (old, Some((owner, new))) => {
                if old.as_ref().is_some_and(|(old_owner, _)| {
                    (ops.owner_index)(*old_owner) != (ops.owner_index)(owner)
                }) || old.is_none() && write.mutation.before.is_some()
                {
                    return Err(invalid().into());
                }
                if old.is_none() {
                    counts[(ops.owner_index)(owner)] = counts[(ops.owner_index)(owner)]
                        .checked_add(1)
                        .ok_or_else(invalid)?;
                }
                visit_child(
                    owner,
                    old.as_ref().map(|(_, root)| &**root),
                    &new,
                    context,
                    cells,
                )?;
            }
        }
        if (context.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
    }
    let (_, present) = crate::incremental_world_rule_parent::read_parent_fixed(context)?;
    if !present && counts != [0; 2] {
        return Err(invalid().into());
    }
    let result = (ops.advanced)(
        verified.record.after.digest().map_err(|_| invalid())?,
        counts,
        present,
        context.values.memory,
        context.values.class,
    )?;
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(result)
}

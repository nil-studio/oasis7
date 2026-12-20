//! Owner closure acceptance over authenticated changed outer/inner paths.
use super::*;
use crate::incremental_field_overlay::WorldFieldOverlayErrorV1;
use oasis7_formal_protocol::incremental_execution::{TransitionRecordV1, TransitionVerifier};
use oasis7_proto::memory_budget::ReservedValue;
use std::cell::RefCell;
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("supply transition closure")
}
fn index(owner: SupplyRootKeyV1<'_>) -> usize {
    match owner {
        SupplyRootKeyV1::Authorization(_) => 0,
        SupplyRootKeyV1::Batch(_) => 1,
    }
}
fn child<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    owner: SupplyRootKeyV1<'_>,
    before: Option<&StateRootV1>,
    after: &StateRootV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    scan: &mut StateScanBudget,
    cells: &mut u64,
    max_payload: u64,
) -> Result<(), ValueTreeError> {
    let memory = context.values.memory;
    let class = context.values.class;
    let state = context.state;
    let _fixed = memory.reserve(16 << 10, class)?;
    let empty = StateRootV1::empty(StateNamespaceV1::Authorization).map_err(|_| invalid())?;
    let old = before.unwrap_or(&empty);
    let cancelled = RefCell::new(&mut context.cancelled);
    let mut local = WorldFieldReadContextV1 {
        root: after,
        state,
        values: oasis7_formal_protocol::incremental_value::ValueReadContext {
            source: context.values.source,
            memory,
            class,
            io: &mut *context.values.io,
        },
        key_work: &mut *context.key_work,
        semantic_bytes: context.semantic_bytes,
        record_bytes: context.record_bytes,
        take_state_error: &mut context.take_state_error,
        cancelled: || (cancelled.borrow_mut())(),
    };
    closure::relations(owner, &mut local)?;
    let mut cancel = || (cancelled.borrow_mut())();
    let result =
        crate::incremental_world_rule_organization::root::OrganizationChangedTreeContextV1 {
            source: state,
            memory,
            class,
            budget: scan,
            cancelled: &mut cancel,
        }
        .visit(old, after, |old, new| {
            *cells = cells
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited("supply changed cells"))?;
            if let Some(entry) = new {
                closure::actual(owner, entry, &mut local, max_payload)?;
            }
            if new.is_none()
                && let Some(entry) = old
            {
                let (_, _, semantic) =
                    crate::incremental_world_rule_organization::root::closure::identity(
                        entry,
                        &mut local,
                        max_payload,
                    )?;
                match schema::inspect(owner, &semantic)? {
                    schema::Key::Column(_) => closure::relations(owner, &mut local)?,
                    schema::Key::Member("frozen_lineages", member)
                    | schema::Key::FrozenField(member) => {
                        closure::frozen_relation(owner, member, &mut local)?
                    }
                    schema::Key::Member(_, _) => {}
                }
            }
            if (cancelled.borrow_mut())() {
                return Err(ValueTreeError::Cancelled);
            }
            Ok(())
        });
    let original = (local.take_state_error)();
    if (cancelled.borrow_mut())() {
        return Err(ValueTreeError::Cancelled);
    }
    if let Some(error) = original {
        return Err(error);
    }
    result?;
    if (cancelled.borrow_mut())() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(())
}
/// Integrity/schema acceptance only. The exact qualified parent supplies all
/// unchanged owner closure; neither generic verification nor a codec token does.
pub fn accept_supply_transition_v1<
    M: MerkleNodeReader,
    S: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    parent: &ReservedValue<SupplyFamilyQualificationV1>,
    verifier: &TransitionVerifier<'_, S>,
    record: &TransitionRecordV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    scan: &mut StateScanBudget,
    cells: &mut u64,
    max_payload: u64,
) -> Result<ReservedValue<SupplyFamilyQualificationV1>, WorldFieldOverlayErrorV1> {
    crate::incremental_world_rule_receiver_support::accept_world_rule_transition_v1(
        crate::incremental_world_rule_receiver_support::WorldRuleReceiverOps {
            pool_class_error: "supply receiver pool/class",
            outer_cells_error: "supply outer changed cells",
            whole_delete_error: "supply whole record deletion lacks relationship proof",
            invalid,
            owner_index: index,
            owner_schema: SupplyRootKeyV1::schema,
            reject_whole_delete: |_owner, before, after| after.is_some() || before.is_some(),
            advanced: family::advanced,
        },
        crate::incremental_world_rule_receiver_support::WorldRuleParentQualification {
            pool_and_class_ok: parent.uses_budget(context.values.memory)
                && parent.permits_class(context.values.class),
            counts: parent.record_counts(),
            validate_binding: |digest| parent.validate_binding(&digest),
        },
        verifier,
        record,
        context,
        cells,
        |owner, before, after, context, cells| {
            child(owner, before, after, context, scan, cells, max_payload)
        },
    )
}

//! Owner closure acceptance over authenticated changed outer/inner paths.
use super::*;
use crate::incremental_field_overlay::WorldFieldOverlayErrorV1;
use oasis7_formal_protocol::incremental_execution::{TransitionRecordV1, TransitionVerifier};
use oasis7_proto::memory_budget::ReservedValue;
use std::cell::RefCell;
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("organization transition closure")
}
fn index(owner: OrganizationRootKeyV1<'_>) -> usize {
    match owner {
        OrganizationRootKeyV1::Case(_) => 0,
        OrganizationRootKeyV1::Estate(_) => 1,
    }
}
fn child<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    owner: OrganizationRootKeyV1<'_>,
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
    let old_length = if index(owner) == 0 && before.is_some() {
        let mut local = WorldFieldReadContextV1 {
            root: old,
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
            cancelled: &mut context.cancelled,
        };
        closure::length(&mut local)?
    } else {
        0
    };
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
    closure::relations(closure::owner_record(owner), &mut local, false)?;
    let new_length = if index(owner) == 0 {
        closure::length(&mut local)?
    } else {
        0
    };
    let mut receipt_counts = [0u64; 2];
    let mut cancel = || (cancelled.borrow_mut())();
    let result =
        OrganizationChangedTreeContextV1 {
            source: state,
            memory,
            class,
            budget: scan,
            cancelled: &mut cancel,
        }
        .visit(old, after, |old, new| {
            *cells = cells.checked_sub(1).ok_or(ValueTreeError::ResourceLimited(
                "organization changed cells",
            ))?;
            if let Some(entry) = new
                && closure::actual(owner, entry, &mut local, max_payload)?
            {
                receipt_counts[1] = receipt_counts[1].checked_add(1).ok_or_else(invalid)?;
            }
            if let Some(entry) = old {
                let (_, _, semantic) = closure::identity(entry, &mut local, context.record_bytes)?;
                let parsed = inspect_organization_relative_key_v1(owner, &semantic)?;
                if matches!(parsed, OrganizationRelativeKeyV1::Receipt(_)) {
                    receipt_counts[0] = receipt_counts[0].checked_add(1).ok_or_else(invalid)?;
                }
                if new.is_none() {
                    match parsed {
                        OrganizationRelativeKeyV1::Column {
                            record:
                                OrganizationRelativeRecordV1::Case
                                | OrganizationRelativeRecordV1::Estate,
                            ..
                        } => {
                            closure::relations(closure::owner_record(owner), &mut local, false)?;
                        }
                        OrganizationRelativeKeyV1::Column {
                            record: OrganizationRelativeRecordV1::Grant(_),
                            slot: 0,
                        } => {
                            return Err(ValueTreeError::Invalid(
                                "organization whole Grant deletion lacks relationship proof",
                            ));
                        }
                        OrganizationRelativeKeyV1::Column {
                            record: record @ OrganizationRelativeRecordV1::Grant(_),
                            ..
                        } => {
                            closure::relations(record, &mut local, false)?;
                        }
                        OrganizationRelativeKeyV1::Column {
                            record: record @ OrganizationRelativeRecordV1::Recovery(_),
                            ..
                        } => {
                            closure::relations(record, &mut local, true)?;
                        }
                        OrganizationRelativeKeyV1::Scope { grant, .. } => {
                            closure::relations(
                                OrganizationRelativeRecordV1::Grant(grant),
                                &mut local,
                                false,
                            )?;
                        }
                        OrganizationRelativeKeyV1::Receipt(ordinal) if ordinal < new_length => {
                            return Err(ValueTreeError::Invalid(
                                "organization receipt deletion leaves a gap",
                            ));
                        }
                        OrganizationRelativeKeyV1::Receipt(_)
                        | OrganizationRelativeKeyV1::Member(_) => {}
                    }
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
    if index(owner) == 0
        && i128::from(old_length) + i128::from(receipt_counts[1]) - i128::from(receipt_counts[0])
            != i128::from(new_length)
    {
        return Err(ValueTreeError::Invalid("organization receipt length delta"));
    }
    if (cancelled.borrow_mut())() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(())
}
/// Integrity/schema acceptance only. The exact qualified parent supplies all
/// unchanged owner closure; neither generic verification nor a codec token does.
pub fn accept_organization_transition_v1<
    M: MerkleNodeReader,
    S: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    parent: &ReservedValue<OrganizationFamilyQualificationV1>,
    verifier: &TransitionVerifier<'_, S>,
    record: &TransitionRecordV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    scan: &mut StateScanBudget,
    cells: &mut u64,
    max_payload: u64,
) -> Result<ReservedValue<OrganizationFamilyQualificationV1>, WorldFieldOverlayErrorV1> {
    crate::incremental_world_rule_receiver_support::accept_world_rule_transition_v1(
        crate::incremental_world_rule_receiver_support::WorldRuleReceiverOps {
            pool_class_error: "organization receiver pool/class",
            outer_cells_error: "organization outer changed cells",
            whole_delete_error: "organization whole Case deletion lacks relationship proof",
            invalid,
            owner_index: index,
            owner_schema: OrganizationRootKeyV1::schema,
            reject_whole_delete: |owner, _has_before, has_after| has_after || index(owner) == 0,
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

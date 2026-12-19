//! Shared transition verification preamble for world-rule owner-closure receivers.
use crate::incremental_field_overlay::WorldFieldOverlayErrorV1;
use crate::incremental_field_read::WorldFieldReadContextV1;
use oasis7_formal_protocol::incremental_execution::{
    PreparedTransition, TransitionRecordV1, TransitionVerifier,
};
use oasis7_formal_protocol::incremental_state::{MerkleNodeReader, StateNamespaceV1};
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueTreeError};
use oasis7_proto::memory_budget::ReservedValue;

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
    validate_parent_binding: impl FnOnce(&[u8; 32]) -> Result<(), ValueTreeError>,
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
    validate_parent_binding(&record.before.digest().map_err(|_| invalid())?)?;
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

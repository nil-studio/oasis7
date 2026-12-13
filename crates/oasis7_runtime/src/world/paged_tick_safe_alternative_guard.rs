//! Ordered borrowed guard kernel, shared by the real Hot consumer.
//! Scope and typed-action operations stay at their original lazy positions.
//! This kernel performs no DATA construction and confers no paid qualification.
use super::super::control_prepare::{HotSafeAlternativeWork, SafeAlternativeWork};
use serde_json::Value;

#[derive(Debug)]
pub(in crate::world) enum GuardFailure<S, D> {
    Static(&'static str),
    Scope(S),
    Identity(D),
}

pub(in crate::world) fn ordered_guard<'a, S, D>(
    records: impl IntoIterator<Item = &'a Value>,
    action_id: u64,
    now: u64,
    mut scope: impl FnMut(&'a Value, &'a Value) -> Result<(), S>,
    mut typed_action: impl FnMut(&'a Value, &'a Value) -> Result<(), D>,
) -> Result<(), GuardFailure<S, D>> {
    ordered_guard_with_work(
        records,
        action_id,
        now,
        &mut HotSafeAlternativeWork,
        |record, candidate, _| scope(record, candidate),
        |record, candidate, _| typed_action(record, candidate),
    )
    .map_err(|failure| match failure {
        GuardReadError::Decision(failure) => failure,
        GuardReadError::Work(_) => {
            unreachable!("Hot guard field reads and equality are infallible")
        }
    })
}

#[derive(Debug)]
pub(in crate::world) enum GuardReadError<S, D, E> {
    Decision(GuardFailure<S, D>),
    Work(E),
}

pub(in crate::world) fn ordered_guard_with_work<'a, S, D, W: SafeAlternativeWork>(
    records: impl IntoIterator<Item = &'a Value>,
    action_id: u64,
    now: u64,
    work: &mut W,
    mut scope: impl FnMut(&'a Value, &'a Value, &mut W) -> Result<(), S>,
    mut typed_action: impl FnMut(&'a Value, &'a Value, &mut W) -> Result<(), D>,
) -> Result<(), GuardReadError<S, D, W::Error>> {
    for record in records {
        let candidate = match bound_candidate(record, action_id, now, work) {
            Ok(Some(candidate)) => candidate,
            Ok(None) => continue,
            Err(BoundCandidateError::Refused(reason)) => {
                return Err(GuardReadError::Decision(GuardFailure::Static(reason)));
            }
            Err(BoundCandidateError::Work(error)) => return Err(GuardReadError::Work(error)),
        };
        scope(record, candidate, work)
            .map_err(|error| GuardReadError::Decision(GuardFailure::Scope(error)))?;
        typed_action(record, candidate, work)
            .map_err(|error| GuardReadError::Decision(GuardFailure::Identity(error)))?;
    }
    Ok(())
}

#[derive(Debug)]
pub(in crate::world) enum BoundCandidateError<E> {
    Refused(&'static str),
    Work(E),
}

// dark: #8600 also calls this separately to release the indexed read loan
// before deriving the full cognition binding and latest paid prefix root.
pub(in crate::world) fn bound_candidate<'a, W: SafeAlternativeWork>(
    record: &'a Value,
    action_id: u64,
    now: u64,
    work: &mut W,
) -> Result<Option<&'a Value>, BoundCandidateError<W::Error>> {
    use BoundCandidateError::{Refused, Work};
    work.next().map_err(Work)?;
    let auth = work.field(record, "authorization").map_err(Work)?;
    if work.field(auth, "action_id").map_err(Work)?.as_u64() != Some(action_id) {
        return Ok(None);
    }
    let expired = Refused("authorization_expired_or_revoked");
    if work.field(record, "state").map_err(Work)? != "execution_bound"
        || work.field(auth, "state").map_err(Work)? != "bound"
    {
        return Err(expired);
    }
    let confirmation = work.field(record, "confirmation").map_err(Work)?;
    if now
        >= work
            .field(confirmation, "valid_until_tick")
            .map_err(Work)?
            .as_u64()
            .unwrap_or(0)
    {
        return Err(expired);
    }
    if let Some(items) = work.field(record, "candidates").map_err(Work)?.as_array() {
        for candidate in items {
            work.next().map_err(Work)?;
            let id = work.field(candidate, "candidate_id").map_err(Work)?;
            let expected = work.field(confirmation, "candidate_id").map_err(Work)?;
            if work.equal(id, expected).map_err(Work)? {
                return Ok(Some(candidate));
            }
        }
    }
    Err(Refused("outcome_unknown"))
}

#[cfg(test)]
#[path = "paged_tick_safe_alternative_guard_tests.rs"]
pub(in crate::world) mod tests;

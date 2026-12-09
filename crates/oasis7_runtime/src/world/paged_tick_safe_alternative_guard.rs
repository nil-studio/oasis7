//! Ordered borrowed guard kernel, shared by the real Hot consumer.
//! Scope and typed-action operations stay at their original lazy positions.
//! This kernel performs no DATA construction and confers no paid qualification.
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
    for record in records {
        if record["authorization"]["action_id"].as_u64() != Some(action_id) {
            continue;
        }
        if record["state"] != "execution_bound"
            || record["authorization"]["state"] != "bound"
            || now
                >= record["confirmation"]["valid_until_tick"]
                    .as_u64()
                    .unwrap_or(0)
        {
            return Err(GuardFailure::Static("authorization_expired_or_revoked"));
        }
        let candidate = record["candidates"]
            .as_array()
            .and_then(|items| {
                items.iter().find(|candidate| {
                    candidate["candidate_id"] == record["confirmation"]["candidate_id"]
                })
            })
            .ok_or(GuardFailure::Static("outcome_unknown"))?;
        scope(record, candidate).map_err(GuardFailure::Scope)?;
        typed_action(record, candidate).map_err(GuardFailure::Identity)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "paged_tick_safe_alternative_guard_tests.rs"]
mod tests;

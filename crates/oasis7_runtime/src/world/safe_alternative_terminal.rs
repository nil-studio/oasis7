//! Inspect the original action result with the same borrowed checks in Hot and a paid Tick.
use super::super::control_prepare::SafeAlternativeWork;
use crate::{DomainEvent, RejectReason, WorldEvent, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use serde_json::Value;

pub(in crate::world) fn exact_position<W: SafeAlternativeWork>(
    position: GeoPos,
    value: &Value,
    work: &mut W,
) -> Result<bool, W::Error> {
    work.next()?;
    if value.as_object().is_none_or(|map| map.len() != 3) {
        return Ok(false);
    }
    for (key, scalar) in [
        ("x_cm", position.x_cm),
        ("y_cm", position.y_cm),
        ("z_cm", position.z_cm),
    ] {
        if work.field(value, key)?.as_i64() != Some(scalar) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(in crate::world) type TerminalOutcome<'a> = Result<Option<&'a RejectReason>, &'static str>;

pub(in crate::world) fn inspect<'a, W: SafeAlternativeWork>(
    record: &Value,
    action_id: u64,
    event: &'a WorldEvent,
    work: &mut W,
) -> Result<TerminalOutcome<'a>, W::Error> {
    const UNKNOWN: &str = "outcome_unknown";
    work.next()?;
    match &event.body {
        WorldEventBody::Domain(DomainEvent::AgentMoved { agent_id, from, to }) => {
            let confirmation = work.field(record, "confirmation")?;
            let expected = work.field(confirmation, "candidate_id")?;
            let Some(items) = work.field(record, "candidates")?.as_array() else {
                return Ok(Err(UNKNOWN));
            };
            for candidate in items {
                work.next()?;
                let id = work.field(candidate, "candidate_id")?;
                if !work.equal(id, expected)? {
                    continue;
                }
                let Some(actor) = work.field(record, "agent_id")?.as_str() else {
                    return Ok(Err("identity_conflict"));
                };
                if !work.text_equal(actor, agent_id)?
                    || !exact_position(*from, work.field(record, "initial_position")?, work)?
                    || !exact_position(*to, work.field(candidate, "to")?, work)?
                {
                    return Ok(Err("identity_conflict"));
                }
                return Ok(Ok(None));
            }
            Ok(Err(UNKNOWN))
        }
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: id,
            reason,
        }) if *id == action_id => Ok(Ok(Some(reason))),
        _ => Ok(Err(UNKNOWN)),
    }
}

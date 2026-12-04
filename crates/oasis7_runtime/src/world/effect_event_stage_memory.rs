//! Requested allocations of the four concrete effect journal bodies.
//! The caller must first pass the shared reader's Global/JSON qualification.
use super::*;
use std::mem::size_of;

fn add(a: usize, b: usize) -> StageResult<usize> {
    a.checked_add(b)
        .ok_or(StageError::Invalid("event allocation overflow"))
}
fn strings(values: &[&str]) -> StageResult<usize> {
    values.iter().try_fold(0, |n, s| add(n, s.len()))
}
fn json<C: FnMut() -> bool>(
    v: &serde_json::Value,
    depth: usize,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge_depth(1, 0, depth)?;
    match v {
        serde_json::Value::String(s) => {
            work.charge(1, s.len() as u64)?;
            Ok(s.len())
        }
        serde_json::Value::Array(v) => {
            let mut n = v
                .len()
                .checked_mul(size_of::<serde_json::Value>())
                .ok_or(StageError::Invalid("event array overflow"))?;
            for child in v {
                n = add(n, json(child, depth + 1, work)?)?;
            }
            Ok(n)
        }
        serde_json::Value::Object(v) => {
            let mut n = work.ctx.event_json_map_allocation_bytes(v.len())?;
            for (k, child) in v {
                work.charge(1, k.len() as u64)?;
                n = add(add(n, k.len())?, json(child, depth + 1, work)?)?;
            }
            Ok(n)
        }
        _ => Ok(0),
    }
}
pub(super) fn receipt<C: FnMut() -> bool>(
    r: &crate::EffectReceipt,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge_depth(1, 0, 3)?;
    let mut n = strings(&[&r.intent_id, &r.status])?;
    if let Some(v) = &r.intent_payload_digest {
        n = add(n, v.len())?;
    }
    if let Some(w) = &r.world {
        work.charge_depth(1, 0, 4)?;
        n = add(n, strings(&[&w.world_id, &w.chain_id, &w.genesis_digest])?)?;
    }
    n = add(n, json(&r.payload, 3, work)?)?;
    if let Some(s) = &r.signature {
        work.charge_depth(1, 0, 4)?;
        n = add(n, s.signature_hex.len())?;
        for text in [&s.signer_node_id, &s.receipts_root].into_iter().flatten() {
            n = add(n, text.len())?;
        }
        n = add(
            n,
            s.participants
                .len()
                .checked_mul(size_of::<String>())
                .ok_or(StageError::Invalid("signature participants"))?,
        )?;
        for text in &s.participants {
            work.charge_depth(1, text.len() as u64, 5)?;
            n = add(n, text.len())?;
        }
        n = add(
            n,
            s.participant_signatures
                .len()
                .checked_mul(size_of::<crate::ReceiptParticipantSignature>())
                .ok_or(StageError::Invalid("signature participants"))?,
        )?;
        for s in &s.participant_signatures {
            work.charge_depth(
                1,
                add(s.signer_node_id.len(), s.signature_hex.len())? as u64,
                6,
            )?;
            n = add(n, strings(&[&s.signer_node_id, &s.signature_hex])?)?;
        }
    }
    Ok(n)
}
pub(super) fn event<C: FnMut() -> bool>(
    body: &WorldEventBody,
    cause: &Option<crate::CausedBy>,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge(1, 0)?;
    let mut n = size_of::<WorldEvent>();
    if let Some(crate::CausedBy::Effect { intent_id }) = cause {
        n = add(n, intent_id.len())?;
    }
    let children = match body {
        WorldEventBody::PolicyDecisionRecorded(r) => {
            work.charge_depth(1, 0, if r.decision.is_allowed() { 4 } else { 5 })?;
            let reason = match &r.decision {
                crate::PolicyDecision::Allow => "",
                crate::PolicyDecision::Deny { reason } => reason,
            };
            strings(&[&r.intent_id, &r.effect_kind, &r.cap_ref, reason])?
        }
        WorldEventBody::EffectQueued(r) => {
            work.charge_depth(1, 0, 4)?;
            let origin = match &r.origin {
                crate::EffectOrigin::Reducer { name } | crate::EffectOrigin::Plan { name } => {
                    name.as_str()
                }
                crate::EffectOrigin::Module { module_id } => module_id.as_str(),
                crate::EffectOrigin::System => "",
            };
            add(
                strings(&[&r.intent_id, &r.kind, &r.cap_ref, origin])?,
                json(&r.params, 3, work)?,
            )?
        }
        WorldEventBody::CapabilityAuthorization(
            crate::CapabilityAuthorizationEvent::EffectReceiptCommitted {
                intent_id,
                authorization_receipt_id,
                effect_receipt_id,
            },
        ) => strings(&[intent_id, authorization_receipt_id, effect_receipt_id])?,
        WorldEventBody::ReceiptAppended(r) => receipt(r, work)?,
        _ => return Err(StageError::Invalid("unsupported effect stage event")),
    };
    work.charge(1, children as u64)?;
    add(n, children)
}

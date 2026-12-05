//! Requested allocations of concrete Effects and trusted-command journal bodies.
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
fn text<const RETAINED: bool>(s: &String) -> usize {
    if RETAINED { s.capacity() } else { s.len() }
}
fn typed_strings<const RETAINED: bool>(values: &[&String]) -> StageResult<usize> {
    values
        .iter()
        .try_fold(0, |n, s| add(n, text::<RETAINED>(s)))
}
fn slots<const RETAINED: bool>(len: usize, capacity: usize) -> usize {
    if RETAINED { capacity } else { len }
}
fn tree_entries<const RETAINED: bool>(len: usize) -> usize {
    if RETAINED { len.max(1) } else { len }
}
pub(super) fn json<C: FnMut() -> bool>(
    v: &serde_json::Value,
    depth: usize,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    json_with_capacity::<false, _>(v, depth, work)
}
pub(super) fn json_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    v: &serde_json::Value,
    depth: usize,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge_depth(1, 0, depth)?;
    match v {
        serde_json::Value::String(s) => {
            work.charge(1, s.len() as u64)?;
            Ok(text::<RETAINED>(s))
        }
        serde_json::Value::Array(v) => {
            if RETAINED {
                work.charge(v.len() as u64 + 1, 0)?;
            }
            let mut n = slots::<RETAINED>(v.len(), v.capacity())
                .checked_mul(size_of::<serde_json::Value>())
                .ok_or(StageError::Invalid("event array overflow"))?;
            for child in v {
                n = add(
                    n,
                    json_with_capacity::<RETAINED, _>(child, depth + 1, work)?,
                )?;
            }
            Ok(n)
        }
        serde_json::Value::Object(v) => {
            if RETAINED {
                let height = usize::BITS as usize - v.len().max(1).leading_zeros() as usize;
                work.charge(add(add(mul(v.len(), 2)?, mul(height, 2)?)?, 1)? as u64, 0)?;
            }
            let mut n = work
                .ctx
                .event_json_map_allocation_bytes(tree_entries::<RETAINED>(v.len()))?;
            for (k, child) in v {
                work.charge(1, k.len() as u64)?;
                n = add(
                    add(n, text::<RETAINED>(k))?,
                    json_with_capacity::<RETAINED, _>(child, depth + 1, work)?,
                )?;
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
    receipt_with_capacity::<false, _>(r, work)
}
fn receipt_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    r: &crate::EffectReceipt,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge_depth(1, 0, 3)?;
    let crate::EffectReceipt {
        birth_era: _,
        world,
        intent_payload_digest,
        intent_id,
        status,
        payload,
        cost_cents: _,
        signature,
    } = r;
    let mut n = typed_strings::<RETAINED>(&[intent_id, status])?;
    if let Some(v) = intent_payload_digest {
        n = add(n, text::<RETAINED>(v))?;
    }
    if let Some(w) = world {
        work.charge_depth(1, 0, 4)?;
        n = add(n, {
            let oasis7_formal_protocol::controlled_authority::formal::FormalWorldIdentityV1 {
                world_id,
                chain_id,
                genesis_digest,
            } = w;
            typed_strings::<RETAINED>(&[world_id, chain_id, genesis_digest])?
        })?;
    }
    n = add(n, json_with_capacity::<RETAINED, _>(payload, 3, work)?)?;
    if let Some(s) = signature {
        work.charge_depth(1, 0, 4)?;
        let crate::ReceiptSignature {
            algorithm: _,
            signature_hex,
            signer_node_id,
            threshold: _,
            participants,
            consensus_height: _,
            receipts_root,
            participant_signatures,
        } = s;
        n = add(n, text::<RETAINED>(signature_hex))?;
        for text in [signer_node_id, receipts_root].into_iter().flatten() {
            n = add(n, self::text::<RETAINED>(text))?;
        }
        n = add(
            n,
            slots::<RETAINED>(participants.len(), participants.capacity())
                .checked_mul(size_of::<String>())
                .ok_or(StageError::Invalid("signature participants"))?,
        )?;
        if RETAINED {
            work.charge_depth(participants.len() as u64 + 1, 0, 5)?;
        }
        for text in participants {
            work.charge_depth(1, text.len() as u64, if RETAINED { 6 } else { 5 })?;
            n = add(n, self::text::<RETAINED>(text))?;
        }
        n = add(
            n,
            slots::<RETAINED>(
                participant_signatures.len(),
                participant_signatures.capacity(),
            )
            .checked_mul(size_of::<crate::ReceiptParticipantSignature>())
            .ok_or(StageError::Invalid("signature participants"))?,
        )?;
        if RETAINED {
            work.charge_depth(participant_signatures.len() as u64 + 1, 0, 5)?;
        }
        for s in participant_signatures {
            let crate::ReceiptParticipantSignature {
                signer_node_id,
                signature_hex,
            } = s;
            work.charge_depth(1, add(signer_node_id.len(), signature_hex.len())? as u64, 6)?;
            n = add(
                n,
                typed_strings::<RETAINED>(&[signer_node_id, signature_hex])?,
            )?;
        }
    }
    Ok(n)
}
pub(super) fn event<C: FnMut() -> bool>(
    body: &WorldEventBody,
    cause: &Option<CausedBy>,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    event_with_capacity::<false, _>(body, cause, work)
}
pub(super) fn event_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    body: &WorldEventBody,
    cause: &Option<crate::CausedBy>,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge(1, 0)?;
    let mut n = size_of::<WorldEvent>();
    if let Some(crate::CausedBy::Effect { intent_id }) = cause {
        n = add(n, text::<RETAINED>(intent_id))?;
    }
    let children = match body {
        WorldEventBody::PolicyDecisionRecorded(r) => {
            policy_children_with_capacity::<RETAINED, _>(r, work)?
        }
        WorldEventBody::EffectQueued(r) => queued_children_with_capacity::<RETAINED, _>(r, work)?,
        WorldEventBody::CapabilityAuthorization(
            crate::CapabilityAuthorizationEvent::EffectReceiptCommitted {
                intent_id,
                authorization_receipt_id,
                effect_receipt_id,
            },
        ) => typed_strings::<RETAINED>(&[intent_id, authorization_receipt_id, effect_receipt_id])?,
        WorldEventBody::CapabilityAuthorization(
            event @ (crate::CapabilityAuthorizationEvent::CommandCommitted { .. }
            | crate::CapabilityAuthorizationEvent::InvocationContextInstalled { .. }),
        ) => {
            if RETAINED {
                super::owned::authorization_allocation(event, work.ctx)?
            } else {
                super::authorization_event_allocation(event, work.ctx)?
            }
        }
        WorldEventBody::ReceiptAppended(r) => receipt_with_capacity::<RETAINED, _>(r, work)?,
        WorldEventBody::ModuleEmitted(r) => {
            let oasis7_wasm_abi::ModuleEmitEvent {
                module_id,
                trace_id,
                kind,
                payload,
            } = r;
            work.charge_depth(4, 0, 3)?;
            add(
                typed_strings::<RETAINED>(&[module_id, trace_id, kind])?,
                json_with_capacity::<RETAINED, _>(payload, 3, work)?,
            )?
        }
        WorldEventBody::ModuleStateUpdated(r) => {
            let oasis7_wasm_abi::ModuleStateUpdate {
                module_id,
                trace_id,
                state,
            } = r;
            work.charge_depth(3, 0, 3)?;
            if !state.is_empty() {
                work.charge_depth(state.len() as u64, 0, 4)?;
            }
            add(
                typed_strings::<RETAINED>(&[module_id, trace_id])?,
                slots::<RETAINED>(state.len(), state.capacity()),
            )?
        }
        WorldEventBody::ModuleRuntimeCharged(r) => {
            let crate::ModuleRuntimeChargeEvent {
                module_id,
                trace_id,
                payer_agent_id,
                compute_fee_kind: _,
                compute_fee_amount: _,
                electricity_fee_kind: _,
                electricity_fee_amount: _,
                input_bytes: _,
                output_bytes: _,
                effect_count: _,
                emit_count: _,
            } = r;
            work.charge_depth(12, 0, 3)?;
            typed_strings::<RETAINED>(&[module_id, trace_id, payer_agent_id])?
        }
        WorldEventBody::Domain(crate::DomainEvent::ModuleTickScheduleUpdated {
            instance_id,
            next_tick: _,
        }) => {
            work.charge_depth(3, 0, 4)?;
            text::<RETAINED>(instance_id)
        }
        _ => return Err(StageError::Invalid("unsupported effect stage event")),
    };
    work.charge(1, children as u64)?;
    add(n, children)
}

pub(super) fn intent_parts<C: FnMut() -> bool>(
    r: &IntentParts<'_>,
    params_depth: usize,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    let (origin, relative) = match r.origin {
        crate::EffectOrigin::Reducer { name } | crate::EffectOrigin::Plan { name } => {
            (name.as_str(), 2)
        }
        crate::EffectOrigin::Module { module_id } => (module_id.as_str(), 2),
        crate::EffectOrigin::System => ("", 1),
    };
    work.charge_depth(
        1,
        origin.len() as u64,
        params_depth
            .checked_add(relative)
            .ok_or(StageError::Invalid("intent depth overflow"))?,
    )?;
    let strings = strings(&[r.intent_id, r.kind, r.cap_ref, origin])?;
    work.charge_depth(7, strings as u64, params_depth)?;
    add(strings, json(r.params, params_depth, work)?)
}

fn policy_children_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    r: &crate::PolicyDecisionRecord,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    let crate::PolicyDecisionRecord {
        intent_id,
        decision,
        effect_kind,
        cap_ref,
        origin_kind: _,
    } = r;
    work.charge_depth(1, 0, if decision.is_allowed() { 4 } else { 5 })?;
    let reason = match decision {
        crate::PolicyDecision::Allow => 0,
        crate::PolicyDecision::Deny { reason } => text::<RETAINED>(reason),
    };
    add(
        typed_strings::<RETAINED>(&[intent_id, effect_kind, cap_ref])?,
        reason,
    )
}

fn queued_children_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    r: &crate::EffectIntent,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    let crate::EffectIntent {
        birth_era,
        intent_id,
        kind,
        params,
        cap_ref,
        origin,
    } = r;
    work.charge_depth(1, 0, 4)?;
    if !RETAINED {
        return intent_parts(
            &IntentParts {
                birth_era: *birth_era,
                intent_id,
                kind,
                params,
                cap_ref,
                origin,
            },
            3,
            work,
        );
    }
    let (origin, relative) = match origin {
        crate::EffectOrigin::Reducer { name } | crate::EffectOrigin::Plan { name } => {
            (Some(name), 2)
        }
        crate::EffectOrigin::Module { module_id } => (Some(module_id), 2),
        crate::EffectOrigin::System => (None, 1),
    };
    work.charge_depth(1, origin.map_or(0, |s| s.len()) as u64, 3 + relative)?;
    let bytes = add(
        typed_strings::<true>(&[intent_id, kind, cap_ref])?,
        origin.map_or(0, |s| s.capacity()),
    )?;
    work.charge_depth(7, bytes as u64, 3)?;
    add(bytes, json_with_capacity::<true, _>(params, 3, work)?)
}

pub(super) fn queued<C: FnMut() -> bool>(
    r: &crate::EffectIntent,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge(1, 0)?;
    let children = queued_children_with_capacity::<false, _>(r, work)?;
    work.charge(1, children as u64)?;
    add(size_of::<WorldEvent>(), children)
}
pub(super) fn policy<C: FnMut() -> bool>(
    r: &crate::PolicyDecisionRecord,
    work: &mut Admission<'_, '_, C>,
) -> StageResult<usize> {
    work.charge(1, 0)?;
    let children = policy_children_with_capacity::<false, _>(r, work)?;
    work.charge(1, children as u64)?;
    add(size_of::<WorldEvent>(), children)
}

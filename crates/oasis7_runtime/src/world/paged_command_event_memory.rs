//! Requested clone children of the two concrete authorization journal events.
//! Inline structs belong to the outer WorldEvent allocation. No caller's
//! existing DTO or custom Serialize implementation is a layout attestation.
use crate::world::effect_event_stage::{EffectEventStage, StageError};
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_wasm_abi::{
    CapabilityAudience, CapabilityGrantV2, CapabilityPresenter, CapabilitySubject,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::mem::size_of;
type Result<T> = std::result::Result<T, StageError>;
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or(StageError::Invalid("command event allocation"))
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or(StageError::Invalid("command event allocation"))
}
fn json_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    value: &serde_json::Value,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    if RETAINED {
        EffectEventStage::json_retained_allocation(value, depth, ctx)
    } else {
        EffectEventStage::json_clone_allocation(value, depth, ctx)
    }
}
fn tree_entries_with_capacity<const RETAINED: bool>(len: usize) -> usize {
    if RETAINED { len.max(1) } else { len }
}
fn tree_iteration_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    len: usize,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let visits = if RETAINED {
        let height = usize::BITS as usize - len.max(1).leading_zeros() as usize;
        add(add(mul(len, 2)?, mul(height, 2)?)?, 1)?
    } else {
        len
    };
    ctx.charge_work_at_depth(visits as u64, 0, depth)?;
    Ok(())
}

fn text_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &String,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    c.charge_work_at_depth(1, s.len() as u64, d)?;
    Ok(if RETAINED { s.capacity() } else { s.len() })
}
fn optional_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &Option<String>,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    match s {
        Some(s) => text_with_capacity::<RETAINED, _>(s, d, c),
        None => {
            c.charge_work_at_depth(1, 0, d)?;
            Ok(0)
        }
    }
}
fn strings_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &[&String],
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    c.charge_work_at_depth(s.len() as u64, 0, d)?;
    s.iter().try_fold(0, |n, s| {
        add(n, text_with_capacity::<RETAINED, _>(s, d, c)?)
    })
}
fn list_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    v: &Option<Vec<String>>,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let Some(v) = v else {
        c.charge_work_at_depth(1, 0, d)?;
        return Ok(0);
    };
    c.charge_work_at_depth(v.len() as u64, 0, d)?;
    v.iter().try_fold(
        mul(
            if RETAINED { v.capacity() } else { v.len() },
            size_of::<String>(),
        )?,
        |n, s| add(n, text_with_capacity::<RETAINED, _>(s, d + 1, c)?),
    )
}
fn subject_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &CapabilitySubject,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    c.charge_work_at_depth(1, 0, d)?;
    match s {
        CapabilitySubject::Agent {
            agent_id,
            owner_binding,
            generation: _,
        } => strings_with_capacity::<RETAINED, _>(&[agent_id, owner_binding], d + 1, c),
        CapabilitySubject::Module {
            module_id,
            module_version,
            instance_id,
        } => strings_with_capacity::<RETAINED, _>(
            &[module_id, module_version, instance_id],
            d + 1,
            c,
        ),
        CapabilitySubject::System {
            system_id,
            epoch: _,
        } => text_with_capacity::<RETAINED, _>(system_id, d + 1, c),
    }
}
fn audience_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &CapabilityAudience,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let CapabilityAudience {
        world_id,
        branch_id,
        finality_epoch: _,
        target_kind,
        target_id,
    } = s;
    add(
        strings_with_capacity::<RETAINED, _>(&[world_id, branch_id, target_kind], d + 1, c)?,
        optional_with_capacity::<RETAINED, _>(target_id, d + 1, c)?,
    )
}
fn presenter_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &CapabilityPresenter,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let CapabilityPresenter {
        presenter_id,
        presenter_kind,
        session_id,
        attestation_ref,
    } = s;
    add(
        add(
            strings_with_capacity::<RETAINED, _>(&[presenter_id, presenter_kind], d + 1, c)?,
            optional_with_capacity::<RETAINED, _>(session_id, d + 1, c)?,
        )?,
        optional_with_capacity::<RETAINED, _>(attestation_ref, d + 1, c)?,
    )
}
fn grant_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &CapabilityGrantV2,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let CapabilityGrantV2 {
        grant_id,
        grant_version: _,
        subject: who,
        audience: target,
        issuer,
        scope,
        issued_at_tick: _,
        expires_at_tick: _,
        grant_nonce,
        parent_grant_id,
        delegation_depth: _,
        revocation_epoch: _,
        status,
        canonical_body_hash,
        issuance_signature,
    } = s;
    let mut n = strings_with_capacity::<RETAINED, _>(
        &[
            grant_id,
            grant_nonce,
            status,
            canonical_body_hash,
            issuance_signature,
        ],
        d + 1,
        c,
    )?;
    n = add(
        n,
        optional_with_capacity::<RETAINED, _>(parent_grant_id, d + 1, c)?,
    )?;
    n = add(n, subject_with_capacity::<RETAINED, _>(who, d + 1, c)?)?;
    n = add(n, audience_with_capacity::<RETAINED, _>(target, d + 1, c)?)?;
    let oasis7_wasm_abi::CapabilityIssuer {
        issuer_id,
        issuer_kind,
        governance_epoch: _,
        finalized_receipt_id,
        key_id,
        issuer_key_epoch: _,
        authority_rotation_receipt_id,
        signature,
    } = issuer;
    n = add(
        n,
        strings_with_capacity::<RETAINED, _>(
            &[
                issuer_id,
                issuer_kind,
                finalized_receipt_id,
                key_id,
                signature,
            ],
            d + 2,
            c,
        )?,
    )?;
    n = add(
        n,
        optional_with_capacity::<RETAINED, _>(authority_rotation_receipt_id, d + 2, c)?,
    )?;
    let oasis7_wasm_abi::CapabilityScope {
        module_id,
        module_version,
        namespace,
        object_kind,
        object_name,
        operation,
        entity_selector,
        resource_selector,
        max_payload_bytes: _,
        policy_class,
    } = scope;
    n = add(
        n,
        strings_with_capacity::<RETAINED, _>(
            &[
                module_id,
                module_version,
                namespace,
                object_kind,
                object_name,
                operation,
            ],
            d + 2,
            c,
        )?,
    )?;
    n = add(
        n,
        list_with_capacity::<RETAINED, _>(entity_selector, d + 2, c)?,
    )?;
    n = add(
        n,
        list_with_capacity::<RETAINED, _>(resource_selector, d + 2, c)?,
    )?;
    add(
        n,
        optional_with_capacity::<RETAINED, _>(policy_class, d + 2, c)?,
    )
}
fn context_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &crate::CapabilityInvocationContext,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let crate::CapabilityInvocationContext {
        grant_id,
        subject: who,
        presenter: by,
        audience: target,
        catalog_snapshot_id,
        module_id,
        module_version,
        response_nonce,
    } = s;
    let n = strings_with_capacity::<RETAINED, _>(
        &[
            grant_id,
            catalog_snapshot_id,
            module_id,
            module_version,
            response_nonce,
        ],
        d + 1,
        c,
    )?;
    add(
        add(
            add(n, subject_with_capacity::<RETAINED, _>(who, d + 1, c)?)?,
            presenter_with_capacity::<RETAINED, _>(by, d + 1, c)?,
        )?,
        audience_with_capacity::<RETAINED, _>(target, d + 1, c)?,
    )
}
fn audit_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    s: &crate::CapabilityAuthorizationAuditReceipt,
    d: usize,
    c: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let crate::CapabilityAuthorizationAuditReceipt {
        receipt_id,
        root_receipt_id,
        grant_id,
        subject,
        presenter,
        audience,
        scope_hash,
        module_id,
        module_version,
        manifest_hash,
        catalog_snapshot_id,
        response_nonce,
        authorization_nonce_key_hash,
        decision,
        denial_code,
        budget_before: _,
        budget_after: _,
        world_head_before: _,
        world_head_after: _,
        branch_id,
        finality_epoch: _,
        finality_block_hash,
        finality_status,
        state_hash_before,
        state_hash_after,
        committed_effect_receipt_id,
        committed_effect_receipt_ids,
        canonical_request_hash,
        canonical_result_hash,
    } = s;
    let mut n = strings_with_capacity::<RETAINED, _>(
        &[
            receipt_id,
            scope_hash,
            decision,
            branch_id,
            finality_status,
            state_hash_before,
            canonical_request_hash,
            canonical_result_hash,
        ],
        d + 1,
        c,
    )?;
    for s in [
        root_receipt_id,
        grant_id,
        module_id,
        module_version,
        manifest_hash,
        catalog_snapshot_id,
        response_nonce,
        authorization_nonce_key_hash,
        denial_code,
        finality_block_hash,
        state_hash_after,
        committed_effect_receipt_id,
    ] {
        n = add(n, optional_with_capacity::<RETAINED, _>(s, d + 1, c)?)?;
    }
    n = add(n, json_with_capacity::<RETAINED, _>(subject, d + 1, c)?)?;
    if let Some(value) = presenter {
        n = add(n, json_with_capacity::<RETAINED, _>(value, d + 1, c)?)?;
    }
    n = add(n, json_with_capacity::<RETAINED, _>(audience, d + 1, c)?)?;
    tree_iteration_with_capacity::<RETAINED, _>(committed_effect_receipt_ids.len(), d + 1, c)?;
    n = add(
        n,
        requested_btree_bytes::<String, ()>(tree_entries_with_capacity::<RETAINED>(
            committed_effect_receipt_ids.len(),
        ))
        .ok_or(StageError::Invalid("audit Set allocation"))?,
    )?;
    for id in committed_effect_receipt_ids {
        n = add(n, text_with_capacity::<RETAINED, _>(id, d + 2, c)?)?;
    }
    Ok(n)
}
fn budget_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    value: &crate::CapabilityBudgetAccount,
    d: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let crate::CapabilityBudgetAccount {
        subject: who,
        grant_id,
        remaining_units: _,
        reserved_units: _,
        spent_units: _,
    } = value;
    add(
        subject_with_capacity::<RETAINED, _>(who, d + 1, ctx)?,
        text_with_capacity::<RETAINED, _>(grant_id, d + 1, ctx)?,
    )
}
fn nonce_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    value: &crate::CapabilityAuthorizationNonceRecord,
    d: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let crate::CapabilityAuthorizationNonceRecord {
        request_hash,
        outcome_hash,
        committed_receipt_id,
        state,
    } = value;
    add(
        strings_with_capacity::<RETAINED, _>(&[request_hash, outcome_hash, state], d + 1, ctx)?,
        optional_with_capacity::<RETAINED, _>(committed_receipt_id, d + 1, ctx)?,
    )
}

fn command_event_allocation_with_capacity<const RETAINED: bool, C: FnMut() -> bool>(
    body: &crate::CapabilityAuthorizationEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    ctx.qualify_owned_control_allocations()?;
    match body {
        crate::CapabilityAuthorizationEvent::InvocationContextInstalled {
            key,
            context: value,
        } => add(
            text_with_capacity::<RETAINED, _>(key, 4, ctx)?,
            context_with_capacity::<RETAINED, _>(value, 4, ctx)?,
        ),
        crate::CapabilityAuthorizationEvent::CommandCommitted {
            budget_key,
            budget_before_remaining_units: _,
            budget_before_spent_units: _,
            state_hash_before,
            receipt_hash,
            budget_account,
            grant: value,
            nonce_key,
            nonce_record,
            receipt,
            effect_receipt_links,
        } => {
            let mut n = strings_with_capacity::<RETAINED, _>(
                &[budget_key, state_hash_before, receipt_hash, nonce_key],
                4,
                ctx,
            )?;
            n = add(
                n,
                budget_with_capacity::<RETAINED, _>(budget_account, 4, ctx)?,
            )?;
            n = add(n, grant_with_capacity::<RETAINED, _>(value, 4, ctx)?)?;
            n = add(n, nonce_with_capacity::<RETAINED, _>(nonce_record, 4, ctx)?)?;
            n = add(n, audit_with_capacity::<RETAINED, _>(receipt, 4, ctx)?)?;
            tree_iteration_with_capacity::<RETAINED, _>(effect_receipt_links.len(), 4, ctx)?;
            n = add(
                n,
                requested_btree_bytes::<String, crate::CapabilityEffectReceiptLink>(
                    tree_entries_with_capacity::<RETAINED>(effect_receipt_links.len()),
                )
                .ok_or(StageError::Invalid("command links allocation"))?,
            )?;
            for (key, link) in effect_receipt_links {
                let crate::CapabilityEffectReceiptLink {
                    authorization_receipt_id,
                } = link;
                n = add(
                    n,
                    add(
                        text_with_capacity::<RETAINED, _>(key, 5, ctx)?,
                        text_with_capacity::<RETAINED, _>(authorization_receipt_id, 6, ctx)?,
                    )?,
                )?;
            }
            Ok(n)
        }
        _ => Err(StageError::Invalid("command authorization event kind")),
    }
}

// Clone callers retain their original, concrete entry points. Only the final
// owned-event adopter selects retained capacity; the typed schema above is shared.
pub(in crate::world) fn subject<C: FnMut() -> bool>(
    value: &CapabilitySubject,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    subject_with_capacity::<false, _>(value, depth, ctx)
}
pub(in crate::world) fn audience<C: FnMut() -> bool>(
    value: &CapabilityAudience,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    audience_with_capacity::<false, _>(value, depth, ctx)
}
pub(super) fn presenter<C: FnMut() -> bool>(
    value: &CapabilityPresenter,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    presenter_with_capacity::<false, _>(value, depth, ctx)
}
pub(in crate::world) fn grant<C: FnMut() -> bool>(
    value: &CapabilityGrantV2,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    grant_with_capacity::<false, _>(value, depth, ctx)
}
pub(in crate::world) fn context<C: FnMut() -> bool>(
    value: &crate::CapabilityInvocationContext,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    context_with_capacity::<false, _>(value, depth, ctx)
}
pub(in crate::world) fn audit<C: FnMut() -> bool>(
    value: &crate::CapabilityAuthorizationAuditReceipt,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    audit_with_capacity::<false, _>(value, depth, ctx)
}
pub(in crate::world) fn budget<C: FnMut() -> bool>(
    value: &crate::CapabilityBudgetAccount,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    budget_with_capacity::<false, _>(value, depth, ctx)
}
pub(in crate::world) fn nonce<C: FnMut() -> bool>(
    value: &crate::CapabilityAuthorizationNonceRecord,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    nonce_with_capacity::<false, _>(value, depth, ctx)
}
pub(in crate::world) fn command_event_allocation<C: FnMut() -> bool>(
    body: &crate::CapabilityAuthorizationEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    command_event_allocation_with_capacity::<false, _>(body, ctx)
}
pub(in crate::world) fn retained_command_event_allocation<C: FnMut() -> bool>(
    body: &crate::CapabilityAuthorizationEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    command_event_allocation_with_capacity::<true, _>(body, ctx)
}

//! Late DATA contribution of one already-validated command's audit/link list.
//! This grants neither issuer/nonce authority nor execution or recovery rights.
use super::*;
use crate::CapabilityEffectReceiptLink;

pub(super) fn set_pending_eligibility<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    head: &Head,
    birth: Option<u64>,
    id: &str,
    reference: &str,
    maximum: usize,
    eligible: bool,
) -> Result<()> {
    identity::visit_parts(io, birth, id, head.8, |io, loc| {
        let original = operations::original(io, head, &loc, maximum)?;
        let value = original.value();
        io.ctx.charge_work(
            2,
            value
                .intent_id
                .len()
                .checked_add(id.len())
                .ok_or_else(|| bad("command identity width"))? as u64,
        )?;
        if value.intent_id != id || value.birth_era != birth {
            return Err(bad("command original/index binding"));
        }
        let key = operations::identity_key(value, io.ctx)?;
        io.ctx.charge_work(
            1,
            key.text
                .len()
                .checked_add(reference.len())
                .ok_or_else(|| bad("command wire identity width"))? as u64,
        )?;
        if key.text != reference {
            return Err(bad("command reference binding"));
        }
        drop(original);
        io.kind = OrderKind::Pending;
        let key = operations::sequence_key(loc.sequence);
        let node = io.find(&key)?.ok_or_else(|| bad("command pending node"))?;
        if io.fixed::<ControlQueueLocator>(&node.payload)? != loc {
            return Err(bad("command pending locator"));
        }
        io.put(
            std::str::from_utf8(&key).map_err(|_| bad("command pending key"))?,
            node.payload,
            eligible,
        )
    })?;
    Ok(())
}

/// Finalize after every output has been appended and the Runtime's shared
/// authorization validator has checked the exact audit and reference list.
/// Keeping this late preserves the old eviction order. Both possible typed
/// identities of a legacy-looking wire key are protected, just like the old
/// String-keyed link map; no new-original-only requirement is introduced.
pub fn finalize_indexed_command_effects<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    audit: &crate::capability_authorization::CapabilityAuthorizationAuditReceipt,
    links: &std::collections::BTreeMap<String, CapabilityEffectReceiptLink>,
    maximum: usize,
) -> Result<()> {
    tx.contribute(|tx| {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            ctx.charge_work(1, audit.receipt_id.len() as u64)?;
            if audit.receipt_id.trim().is_empty() {
                return Err(bad("command audit identity"));
            }
            ctx.charge_work(links.len() as u64 + 1, 0)?;
            for (reference, link) in links {
                let bytes = reference
                    .len()
                    .checked_mul(3)
                    .and_then(|n| n.checked_add(link.authorization_receipt_id.len()))
                    .and_then(|n| n.checked_add(audit.receipt_id.len()))
                    .ok_or_else(|| bad("command link width"))?;
                ctx.charge_work(3, bytes as u64)?;
                if reference.trim().is_empty() || link.authorization_receipt_id != audit.receipt_id
                {
                    return Err(bad("command audit/link binding"));
                }
                if !command_data::contains_indexed_effect_reference(
                    tx, source, sink, ctx, reference, maximum,
                )? {
                    return Err(bad("command reference is not durable"));
                }
                let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
                let (_, head) = operations::checked(&mut io)?;
                io.kind = OrderKind::Links;
                if let Some(existing) = io.find(reference.as_bytes())? {
                    let existing = reader::read_link_value_owned(
                        io.source,
                        &existing.payload,
                        io.ctx,
                        maximum,
                    )?;
                    io.ctx.charge_work(
                        1,
                        existing
                            .value()
                            .authorization_receipt_id
                            .len()
                            .checked_add(link.authorization_receipt_id.len())
                            .ok_or_else(|| bad("command existing link width"))?
                            as u64,
                    )?;
                    if existing.value() != link {
                        return Err(bad("command immutable link"));
                    }
                }
                set_pending_eligibility(
                    &mut io, &head, None, reference, reference, maximum, false,
                )?;
                if let Some((era, id)) = reference
                    .strip_prefix("effect:v2:")
                    .and_then(|s| s.split_once(':'))
                    && !era.is_empty()
                    && era.len() <= 20
                    && (era == "0" || !era.starts_with('0'))
                    && era.bytes().all(|b| b.is_ascii_digit())
                    && let Ok(era) = era.parse::<u64>()
                {
                    set_pending_eligibility(
                        &mut io,
                        &head,
                        Some(era),
                        id,
                        reference,
                        maximum,
                        false,
                    )?;
                }
                io.kind = OrderKind::Links;
                let payload = writer::small(link, io.sink, io.ctx)?;
                io.put(reference, payload, false)?;
            }
            Ok(())
        })
    })
}

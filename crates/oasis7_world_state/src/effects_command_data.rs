//! Selected original-backed presence for trusted-command preparation, DATA only.
use super::*;
fn reference_matches<C: FnMut() -> bool>(
    intent: &EffectIntent,
    reference: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    let key = operations::identity_key(intent, ctx)?;
    let bytes = key
        .text
        .len()
        .checked_add(reference.len())
        .ok_or_else(|| bad("command reference width"))?;
    ctx.charge_work(1, bytes as u64)?;
    Ok(key.text == reference)
}
fn pending<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    head: &Head,
    birth: Option<u64>,
    id: &str,
    reference: &str,
    maximum: usize,
) -> Result<bool> {
    let digest = identity::identity_parts(birth, id, io.ctx)?;
    let Some(root) = io.state_read(&identity::key(&digest, None))? else {
        return Ok(false);
    };
    let h: identity::Head = identity::decode(io.source, &root, io.ctx)?;
    identity::head_valid(&h)?;
    if h.count > head.4 {
        return Err(bad("command identity count"));
    }
    let Some(first) = h.first else {
        return Ok(false);
    };
    let root = io
        .state_read(&identity::key(&digest, Some(first)))?
        .ok_or_else(|| bad("command identity bucket"))?;
    let bucket: identity::Bucket = identity::decode(io.source, &root, io.ctx)?;
    identity::bucket_valid(&bucket, first, &h, head.8)?;
    let loc = bucket
        .rows
        .into_iter()
        .flatten()
        .next()
        .ok_or_else(|| bad("command identity locator"))?;
    let original = operations::original(io, head, &loc, maximum)?;
    let bytes = original
        .value()
        .intent_id
        .len()
        .checked_add(id.len())
        .ok_or_else(|| bad("command identity comparison"))?;
    io.ctx.charge_work(1, bytes as u64)?;
    if original.value().intent_id != id || original.value().birth_era != birth {
        return Err(bad("command original identity binding"));
    }
    reference_matches(original.value(), reference, io.ctx)
}
/// Point-read inflight and the two possible pending identity-index keys. A
/// legacy unscoped ID can itself look like a scoped reference; parsing never
/// substitutes for a real locator, original hash and typed identity check.
pub fn contains_indexed_effect_reference<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    reference: &str,
    maximum: usize,
) -> Result<bool> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            let (_, head) = operations::checked(&mut io)?;
            io.kind = OrderKind::Inflight;
            if let Some(node) = io.find(reference.as_bytes())? {
                let original =
                    reader::read_effect_value_owned(io.source, &node.payload, io.ctx, maximum)?;
                if !reference_matches(original.value(), reference, io.ctx)? {
                    return Err(bad("command inflight reference binding"));
                }
                return Ok(true);
            }
            if pending(&mut io, &head, None, reference, reference, maximum)? {
                return Ok(true);
            }
            io.ctx.charge_work(
                2,
                (reference.len() as u64)
                    .checked_mul(2)
                    .ok_or_else(|| bad("command reference parse width"))?,
            )?;
            if let Some((era, id)) = reference
                .strip_prefix("effect:v2:")
                .and_then(|s| s.split_once(':'))
            {
                if !era.is_empty()
                    && era.len() <= 20
                    && (era == "0" || !era.starts_with('0'))
                    && era.bytes().all(|b| b.is_ascii_digit())
                {
                    if let Ok(era) = era.parse::<u64>() {
                        return pending(&mut io, &head, Some(era), id, reference, maximum);
                    }
                }
            }
            Ok(false)
        })
    })
}

#[cfg(test)]
#[path = "effects_command_data_tests.rs"]
mod tests;

//! Bounded original matching for receipt admission; this grants no permission.
use super::*;
use std::io::Write;
struct CompareWork<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    error: Option<ControlPageError>,
}
impl<C: FnMut() -> bool> Write for CompareWork<'_, '_, C> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let amount = (bytes.len() as u64)
            .checked_mul(2)
            .ok_or_else(|| std::io::Error::other("effect comparison work overflow"))?;
        if let Err(error) = self.ctx.charge_work(2, amount) {
            if self.error.is_none() {
                self.error = Some(error);
            }
            return Err(std::io::Error::other("effect comparison work failed"));
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
// A no-allocation encoded walk prepays itself and the subsequent typed equality
// walk. Equality itself preserves legacy JSON Number semantics (+0 == -0);
// payload digests are not substituted for original-body equality.
fn same<C: FnMut() -> bool>(
    a: &EffectIntent,
    b: &EffectIntent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    let mut sink = CompareWork { ctx, error: None };
    let result =
        serde_cbor::to_writer(&mut sink, a).and_then(|_| serde_cbor::to_writer(&mut sink, b));
    if let Some(error) = sink.error {
        return Err(error);
    }
    result?;
    Ok(a == b)
}
// Every identity comparison prepays both string ranges before str equality.
fn matches_identity<C: FnMut() -> bool>(
    intent: &EffectIntent,
    birth: Option<u64>,
    id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    let bytes = intent
        .intent_id
        .len()
        .checked_add(id.len())
        .ok_or_else(|| bad("Effects identity comparison width"))?;
    ctx.charge_work(1, bytes as u64)?;
    Ok(intent.intent_id == id && intent.birth_era == birth)
}
/// Read every matching pending original and the actual inflight body, never a
/// full queue/map capture. Ambiguous bodies fail closed in the same prefix.
pub fn read_indexed_effect_original<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    birth: Option<u64>,
    id: &str,
    maximum: usize,
) -> Result<Option<ReservedValue<EffectIntent>>> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            let (_, head) = operations::checked(&mut io)?;
            let key = operations::identity_key_parts(birth, id, io.ctx)?;
            io.kind = OrderKind::Inflight;
            let mut selected = if let Some(n) = io.find(key.text.as_bytes())? {
                let original =
                    reader::read_effect_value_owned(io.source, &n.payload, io.ctx, maximum)?;
                if !matches_identity(original.value(), birth, id, io.ctx)? {
                    return Err(bad("Effects inflight original binding"));
                }
                Some(original)
            } else {
                None
            };
            if selected.is_none() {
                let identity = identity::identity_parts(birth, id, io.ctx)?;
                if let Some(root) = io.state_read(&identity::key(&identity, None))? {
                    let h: identity::Head = identity::decode(io.source, &root, io.ctx)?;
                    identity::head_valid(&h)?;
                    if h.count > head.4 {
                        return Err(bad("Effects identity count exceeds queue"));
                    }
                    if let Some(first) = h.first {
                        let root = io
                            .state_read(&identity::key(&identity, Some(first)))?
                            .ok_or_else(|| bad("Effects identity first bucket"))?;
                        let bucket: identity::Bucket = identity::decode(io.source, &root, io.ctx)?;
                        identity::bucket_valid(&bucket, first, &h, head.8)?;
                        let loc = bucket
                            .rows
                            .into_iter()
                            .flatten()
                            .next()
                            .ok_or_else(|| bad("Effects identity first locator"))?;
                        let original = operations::original(&mut io, &head, &loc, maximum)?;
                        if !matches_identity(original.value(), birth, id, io.ctx)? {
                            return Err(bad("Effects original identity index"));
                        }
                        selected = Some(original);
                    }
                }
            }
            let Some(first) = selected else {
                return Ok(None);
            };
            identity::visit(&mut io, first.value(), head.8, |io, loc| {
                let other = operations::original(io, &head, &loc, maximum)?;
                if !matches_identity(other.value(), birth, id, io.ctx)? {
                    return Err(bad("Effects original identity index"));
                }
                if !same(first.value(), other.value(), io.ctx)? {
                    return Err(bad("ambiguous original effect identity"));
                }
                Ok(())
            })?;
            Ok(Some(first.retain()))
        })
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "effects_receipt_data_tests.rs"]
mod tests;

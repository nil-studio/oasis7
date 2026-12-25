//! Actual same-prefix Effects queue, identity and ordered-index contributions.
use super::*;
use std::fmt::Write as _;

pub enum EffectAppendResult {
    Appended { evicted: u64 },
    ProtectedFull,
}
pub struct EffectDispatchResult {
    effect: Option<ReservedValue<EffectIntent>>,
    capacity_blocked: bool,
}
impl EffectDispatchResult {
    pub fn capacity_blocked(&self) -> bool {
        self.capacity_blocked
    }
    pub fn into_effect(self) -> Option<ReservedValue<EffectIntent>> {
        self.effect
    }
}
pub(super) struct EffectKey {
    pub(super) text: String,
    _fee: MemoryReservation,
}
pub(super) fn identity_key<C: FnMut() -> bool>(
    intent: &EffectIntent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<EffectKey> {
    identity_key_parts(intent.birth_era, &intent.intent_id, ctx)
}
pub(super) fn identity_key_parts<C: FnMut() -> bool>(
    birth: Option<u64>,
    id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<EffectKey> {
    let capacity = id
        .len()
        .checked_add(32)
        .ok_or_else(|| bad("Effects identity length"))?;
    ctx.charge_work(1, capacity as u64)?;
    let fee = ctx.memory.reserve(capacity, MemoryClass::Ordinary)?;
    let mut text = String::with_capacity(capacity);
    if text.capacity() > capacity {
        return Err(bad("Effects identity capacity"));
    }
    if let Some(era) = birth {
        write!(&mut text, "effect:v2:{era}:").map_err(|_| bad("Effects identity format"))?;
    }
    text.push_str(id);
    Ok(EffectKey { text, _fee: fee })
}
pub(super) fn sequence_key(mut value: u64) -> [u8; 16] {
    let mut bytes = [b'0'; 16];
    for b in bytes.iter_mut().rev() {
        *b = b"0123456789abcdef"[(value & 15) as usize];
        value >>= 4;
    }
    bytes
}
pub(super) fn put_pending<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    loc: ControlQueueLocator,
    eligible: bool,
) -> Result<()> {
    io.kind = OrderKind::Pending;
    let payload = writer::small(&loc, io.sink, io.ctx)?;
    let bytes = sequence_key(loc.sequence);
    io.put(
        std::str::from_utf8(&bytes).map_err(|_| bad("Effects sequence key"))?,
        payload,
        eligible,
    )
}
pub(super) fn checked<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
) -> Result<(owner_bootstrap::Schema, Head)> {
    let schema: owner_bootstrap::Schema = io
        .load(owner_bootstrap::SCHEMA)?
        .ok_or_else(|| bad("missing Effects owner schema"))?;
    let id = io
        .state_read(&key(ControlFamilyV1::PendingEffects, None))?
        .ok_or_else(|| bad("missing Effects queue head"))?;
    let h = decode_head(io.source, &id, ControlFamilyV1::PendingEffects, io.ctx)?;
    if schema.version != 1 || schema.birth != h.8 {
        return Err(bad("Effects owner schema/birth"));
    }
    io.kind = OrderKind::Pending;
    if io.head()?.count != h.4 {
        return Err(bad("Effects pending index count"));
    }
    Ok((schema, h))
}
fn queue_edit<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    change: ControlQueueEdit<'_>,
) -> Result<Option<ControlQueueLocator>> {
    let OrderTarget::Execution(tx) = &mut io.target else {
        return Err(bad("Effects edit requires current prefix"));
    };
    edit_control_queue(tx, io.source, io.sink, io.ctx, change)
}
pub(super) fn original<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    h: &Head,
    loc: &ControlQueueLocator,
    maximum: usize,
) -> Result<action_reader::PaidAction<EffectIntent>> {
    let OrderTarget::Execution(tx) = &mut io.target else {
        return Err(bad("Effects original requires current prefix"));
    };
    let page = edit::page(
        tx,
        io.source,
        ControlFamilyV1::PendingEffects,
        loc.page,
        h,
        io.ctx,
    )?;
    indexed_actions::effect_original(io.source, &page, loc, io.ctx, maximum)
}
fn remove_pending<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    io: &mut OrderIo<'_, '_, '_, M, R, W, C>,
    intent: &EffectIntent,
    loc: ControlQueueLocator,
) -> Result<()> {
    io.kind = OrderKind::Pending;
    let key = sequence_key(loc.sequence);
    let node = io
        .find(&key)?
        .ok_or_else(|| bad("missing Effects pending index"))?;
    if io.fixed::<ControlQueueLocator>(&node.payload)? != loc {
        return Err(bad("Effects pending locator"));
    }
    identity::remove(io, intent, loc)?;
    io.delete(std::str::from_utf8(&key).map_err(|_| bad("Effects sequence key"))?)?;
    if queue_edit(io, ControlQueueEdit::Remove(&loc))? != Some(loc) {
        return Err(bad("Effects removed locator"));
    }
    Ok(())
}
pub fn read_effect_owner_metadata<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<EffectOwnerMetadata> {
    // Read-only metadata uses the same bounded fixed codec and prefix.
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            let id =
                writer::state_read(tx, StateNamespaceV1::Effects, owner_bootstrap::SCHEMA, ctx)?
                    .ok_or_else(|| bad("missing Effects owner schema"))?;
            let root = reader::root(source, &id, ctx)?;
            if root.0.logical_len > 512 {
                return Err(bad("Effects schema bound"));
            }
            let _fee = ctx.memory.reserve(8192, MemoryClass::Ordinary)?;
            let mut bytes = [0; 512];
            reader::range(
                source,
                &root,
                0,
                root.0.logical_len,
                ctx,
                &mut &mut bytes[..root.0.logical_len as usize],
            )?;
            ctx.preflight(&bytes[..root.0.logical_len as usize])?;
            let schema: owner_bootstrap::Schema =
                serde_cbor::from_slice(&bytes[..root.0.logical_len as usize])?;
            compare(ctx, &schema, &bytes[..root.0.logical_len as usize])?;
            let head = writer::state_read(
                tx,
                StateNamespaceV1::Effects,
                &key(ControlFamilyV1::PendingEffects, None),
                ctx,
            )?
            .ok_or_else(|| bad("missing Effects queue head"))?;
            let h = decode_head(source, &head, ControlFamilyV1::PendingEffects, ctx)?;
            if schema.version != 1 || schema.birth != h.8 {
                return Err(bad("Effects owner schema/birth"));
            }
            Ok(schema.metadata)
        })
    })
}
pub fn write_effect_owner_metadata<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    metadata: EffectOwnerMetadata,
) -> Result<()> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            let (mut schema, _) = checked(&mut io)?;
            schema.metadata = metadata;
            io.save(owner_bootstrap::SCHEMA.to_vec(), Some(&schema))
        })
    })
}
pub fn append_indexed_effect<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    intent: &EffectIntent,
    maximum: usize,
    max_original: usize,
) -> Result<EffectAppendResult> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            let (_, h) = checked(&mut io)?;
            let pending = io.head()?;
            if h.4 >= maximum.max(1) as u64 && pending.root != NONE {
                let root = io.read(pending.root)?;
                if root.eligible_count == 0 {
                    return Ok(EffectAppendResult::ProtectedFull);
                }
            }
            let key = identity_key(intent, io.ctx)?;
            io.kind = OrderKind::Links;
            let eligible = io.find(key.text.as_bytes())?.is_none();
            let loc = queue_edit(&mut io, ControlQueueEdit::AppendEffect(intent))?
                .ok_or_else(|| bad("Effects append locator"))?;
            identity::append(&mut io, intent, loc)?;
            put_pending(&mut io, loc, eligible)?;
            let mut evicted = 0u64;
            while io.head()?.count > maximum.max(1) as u64 {
                let node = io
                    .first_eligible()?
                    .ok_or_else(|| bad("Effects pending eligibility"))?;
                let loc: ControlQueueLocator = io.fixed(&node.payload)?;
                let (_, h) = checked(&mut io)?;
                let value = original(&mut io, &h, &loc, max_original)?;
                remove_pending(&mut io, value.value(), loc)?;
                evicted = evicted.saturating_add(1);
            }
            Ok(EffectAppendResult::Appended { evicted })
        })
    })
}
pub fn dispatch_indexed_effect_front<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    maximum_inflight: usize,
    max_original: usize,
) -> Result<EffectDispatchResult> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            let (_, h) = checked(&mut io)?;
            io.kind = OrderKind::Inflight;
            if io.head()?.count >= maximum_inflight.max(1) as u64 {
                return Ok(EffectDispatchResult {
                    effect: None,
                    capacity_blocked: true,
                });
            }
            let Some(front) = h.2 else {
                return Ok(EffectDispatchResult {
                    effect: None,
                    capacity_blocked: false,
                });
            };
            let OrderTarget::Execution(tx) = &mut io.target else {
                unreachable!()
            };
            let page = edit::page(
                tx,
                io.source,
                ControlFamilyV1::PendingEffects,
                front,
                &h,
                io.ctx,
            )?;
            let loc = page
                .locators()
                .next()
                .ok_or_else(|| bad("Effects queue front"))?;
            if page.meta.prev.is_some() {
                return Err(bad("Effects front previous"));
            }
            let value =
                indexed_actions::effect_original(io.source, &page, &loc, io.ctx, max_original)?;
            let key = identity_key(value.value(), io.ctx)?;
            if io.find(key.text.as_bytes())?.is_some() {
                return Ok(EffectDispatchResult {
                    effect: None,
                    capacity_blocked: false,
                });
            }
            io.kind = OrderKind::Links;
            let eligible = io.find(key.text.as_bytes())?.is_none();
            io.kind = OrderKind::Inflight;
            let payload = writer::small(value.value(), io.sink, io.ctx)?;
            io.put(&key.text, payload, eligible)?;
            remove_pending(&mut io, value.value(), loc)?;
            Ok(EffectDispatchResult {
                effect: Some(value.retain()),
                capacity_blocked: false,
            })
        })
    })
}

/// Read the current-prefix link as DATA; this conveys no command/receipt authority.
pub fn read_indexed_effect_receipt_link<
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
) -> Result<Option<ReservedValue<crate::capability_authorization::CapabilityEffectReceiptLink>>> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            checked(&mut io)?;
            let key = identity_key_parts(birth, id, io.ctx)?;
            io.kind = OrderKind::Links;
            match io.find(key.text.as_bytes())? {
                Some(node) => Ok(Some(
                    reader::read_link_value_owned(io.source, &node.payload, io.ctx, maximum)?
                        .retain(),
                )),
                None => Ok(None),
            }
        })
    })
}
/// Remove one validated closure's wire-key link while retaining its originals.
/// This DATA contribution grants no receipt, execution or recovery authority.
pub fn remove_indexed_effect_receipt_link<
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
) -> Result<()> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            let (_, head) = checked(&mut io)?;
            let key = identity_key_parts(birth, id, io.ctx)?;
            io.kind = OrderKind::Links;
            io.delete(&key.text)?;
            super::command_finalize::set_pending_eligibility(
                &mut io, &head, None, &key.text, &key.text, maximum, true,
            )?;
            if let Some((era, id)) = key
                .text
                .strip_prefix("effect:v2:")
                .and_then(|s| s.split_once(':'))
                && !era.is_empty()
                && era.len() <= 20
                && (era == "0" || !era.starts_with('0'))
                && era.bytes().all(|b| b.is_ascii_digit())
                && let Ok(era) = era.parse::<u64>()
            {
                super::command_finalize::set_pending_eligibility(
                    &mut io,
                    &head,
                    Some(era),
                    id,
                    &key.text,
                    maximum,
                    true,
                )?;
            }
            Ok(())
        })
    })
}
/// Remove only the selected identity from this DATA prefix. The World owner
/// must perform its receipt/command validation inside the same contribution.
pub fn remove_indexed_effect_receipt_state<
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
) -> Result<()> {
    remove_original_state(tx, source, sink, ctx, (birth, id, maximum), true)
}
/// Remove pending/inflight originals without changing capability links. This is
/// DATA editing only; replay validates the original ACK and closure separately.
pub fn remove_indexed_effect_original<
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
) -> Result<()> {
    remove_original_state(tx, source, sink, ctx, (birth, id, maximum), false)
}
fn remove_original_state<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    selected: (Option<u64>, &str, usize),
    remove_link: bool,
) -> Result<()> {
    let (birth, id, maximum) = selected;
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            let selected = super::receipt_data::read_indexed_effect_original(
                tx, source, sink, ctx, birth, id, maximum,
            )?;
            let mut io = OrderIo::new(tx, source, sink, ctx, OrderKind::Links)?;
            checked(&mut io)?;
            let key = identity_key_parts(birth, id, io.ctx)?;
            if remove_link {
                io.kind = OrderKind::Links;
                io.delete(&key.text)?;
            }
            io.kind = OrderKind::Inflight;
            io.delete(&key.text)?;
            let Some(original) = selected else {
                return Ok(());
            };
            let identity = identity::identity_parts(birth, id, io.ctx)?;
            loop {
                let (_, head) = checked(&mut io)?;
                let Some(root) = io.state_read(&identity::key(&identity, None))? else {
                    break;
                };
                let h: identity::Head = identity::decode(io.source, &root, io.ctx)?;
                identity::head_valid(&h)?;
                if h.count > head.4 {
                    return Err(bad("Effects identity count exceeds queue"));
                }
                let Some(first) = h.first else {
                    break;
                };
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
                remove_pending(&mut io, &original, loc)?;
            }
            Ok(())
        })
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "effects_remove_tests.rs"]
mod removal_tests;

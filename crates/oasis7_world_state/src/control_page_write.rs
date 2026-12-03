use super::*;
enum Input<'a> {
    Actions(&'a VecDeque<ActionEnvelope>),
    Effects(&'a VecDeque<EffectIntent>),
}
pub(super) enum Record<'a> {
    Action(&'a ActionEnvelope),
    Effect(&'a EffectIntent),
}
impl Serialize for Record<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Action(a) => a.serialize(s),
            Self::Effect(e) => e.serialize(s),
        }
    }
}
impl Input<'_> {
    fn family(&self) -> ControlFamilyV1 {
        match self {
            Self::Actions(_) => ControlFamilyV1::PendingActions,
            Self::Effects(_) => ControlFamilyV1::PendingEffects,
        }
    }
    fn len(&self) -> usize {
        match self {
            Self::Actions(a) => a.len(),
            Self::Effects(e) => e.len(),
        }
    }
    fn record(&self, n: usize) -> Result<Record<'_>> {
        match self {
            Self::Actions(a) => a.get(n).map(Record::Action),
            Self::Effects(e) => e.get(n).map(Record::Effect),
        }
        .ok_or(ControlPageError::Invalid("source record"))
    }
}
impl From<io::Error> for ControlPageError {
    fn from(e: io::Error) -> Self {
        Self::Value(ValueTreeError::Io(e))
    }
}
pub(super) fn finished(
    result: Result<()>,
    finish: std::result::Result<ValueRootV1, ValueTreeError>,
) -> Result<[u8; 32]> {
    match result {
        Ok(()) => Ok(finish?.digest()?),
        Err(error) => {
            if matches!(
                error,
                ControlPageError::Value(ValueTreeError::Io(_))
                    | ControlPageError::Canonical(CanonicalCborStreamError::Io(_))
            ) && let Err(original) = finish
            {
                return Err(original.into());
            }
            Err(error)
        }
    }
}
pub(super) fn small<T: Serialize, W: ValueNodeWriter, C: FnMut() -> bool>(
    value: &T,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<[u8; 32]> {
    let mut count = Hashing::new(None);
    let len = canonical(ctx.memory, &mut ctx.work, &ctx.cancelled, value, &mut count)?;
    let mut writer = ValueStreamWriter::new(sink, ctx.memory, &mut *ctx.io, len, || {
        (ctx.cancelled.borrow_mut())()
    })?;
    let written = canonical(
        ctx.memory,
        &mut ctx.work,
        &ctx.cancelled,
        value,
        &mut writer,
    )
    .map(|_| ());
    finished(written, writer.finish())
}
fn page<W: ValueNodeWriter, C: FnMut() -> bool>(
    input: &Input<'_>,
    index: u64,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<[u8; 32]> {
    let start = usize::try_from(
        index
            .checked_mul(32)
            .ok_or(ControlPageError::Invalid("page position overflow"))?,
    )
    .map_err(|_| ControlPageError::Invalid("page position"))?;
    let count = (input.len() - start).min(CONTROL_PAGE_RECORDS);
    let mut rows = Vec::with_capacity(CONTROL_PAGE_RECORDS);
    let mut payload = 0u64;
    for slot in 0..count {
        let mut hash = Hashing::new(None);
        canonical(
            ctx.memory,
            &mut ctx.work,
            &ctx.cancelled,
            &input.record(start + slot)?,
            &mut hash,
        )?;
        if hash.bytes == 0 {
            return Err(ControlPageError::Invalid("empty original"));
        }
        rows.push(Row {
            slot: slot as u8,
            offset: payload,
            len: hash.bytes,
            hash: *hash.hash.finalize().as_bytes(),
        });
        payload = payload
            .checked_add(hash.bytes)
            .ok_or(ControlPageError::Invalid("payload overflow"))?;
    }
    let meta = Metadata {
        version: 1,
        family: input.family().tag(),
        page: index,
        payload_len: payload,
        rows,
    };
    let mut counter = Hashing::new(None);
    let meta_len = canonical(
        ctx.memory,
        &mut ctx.work,
        &ctx.cancelled,
        &meta,
        &mut counter,
    )?;
    if meta_len > META_MAX as u64 {
        return Err(ControlPageError::Invalid("metadata schema bound"));
    }
    let meta_header = argument(0, meta_len);
    let body_header = argument(2, payload);
    let total = 1u64
        .checked_add(meta_header.len() as u64)
        .and_then(|n| n.checked_add(meta_len))
        .and_then(|n| n.checked_add(body_header.len() as u64))
        .and_then(|n| n.checked_add(payload))
        .ok_or(ControlPageError::Invalid("frame overflow"))?;
    let mut writer = ValueStreamWriter::new(sink, ctx.memory, &mut *ctx.io, total, || {
        (ctx.cancelled.borrow_mut())()
    })?;
    let writing = (|| {
        writer.write_all(&[0x83])?;
        writer.write_all(&meta_header)?;
        canonical(
            ctx.memory,
            &mut ctx.work,
            &ctx.cancelled,
            &meta,
            &mut writer,
        )?;
        writer.write_all(&body_header)?;
        for (slot, row) in meta.rows.iter().enumerate() {
            let mut hash = Hashing::new(Some(&mut writer));
            canonical(
                ctx.memory,
                &mut ctx.work,
                &ctx.cancelled,
                &input.record(start + slot)?,
                &mut hash,
            )?;
            if hash.bytes != row.len || hash.hash.finalize().as_bytes() != &row.hash {
                return Err(ControlPageError::Invalid("unstable original snapshot"));
            }
        }
        Ok(())
    })();
    finished(writing, writer.finish())
}
// StateRootV1::get traverses 0..=256 for a 32-byte digest; StateCodec
// bounds each physical request by STATE_MAX_PAGE_BYTES. Prepay cached reads too.
pub(super) fn state_read<M: MerkleNodeReader, C: FnMut() -> bool>(
    txn: &mut ExecutionTransaction<'_, M>,
    namespace: StateNamespaceV1,
    key: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<[u8; 32]>> {
    const NODES: u64 = (blake3::OUT_LEN * u8::BITS as usize + 1) as u64;
    const BYTES: u64 =
        NODES * oasis7_formal_protocol::incremental_state::STATE_MAX_PAGE_BYTES as u64;
    ctx.check()?;
    ctx.io.nodes_remaining = ctx
        .io
        .nodes_remaining
        .checked_sub(NODES)
        .ok_or(ValueTreeError::ResourceLimited("control state nodes"))?;
    ctx.io.read_bytes_remaining = ctx
        .io
        .read_bytes_remaining
        .checked_sub(BYTES)
        .ok_or(ValueTreeError::ResourceLimited("control state bytes"))?;
    let value = txn.read(namespace, key)?;
    ctx.check()?;
    Ok(value)
}
fn capture<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    txn: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    input: Input<'_>,
) -> Result<()> {
    // The contribution owns even the context's entry/final cancellation checks.
    txn.contribute(|txn| {
        ctx.run(|ctx| {
            if !txn.uses_budget(ctx.memory) {
                return Err(ControlPageError::Invalid("capture pool"));
            }
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            ctx.operation()?;
            let family = input.family();
            let namespace = family.namespace();
            let key = family.key(None);
            let old = match state_read(txn, namespace, &key, ctx)? {
                Some(id) => reader::head(source, &id, family, ctx)?,
                None if txn.parent_state_root(namespace).leaf_count == 0 => {
                    Head(1, family.tag(), 0, 0)
                }
                None => return Err(ControlPageError::Invalid("missing known control head")),
            };
            let count = u64::try_from(input.len())
                .map_err(|_| ControlPageError::Invalid("queue length"))?;
            let pages = count / 32 + u64::from(!count.is_multiple_of(32));
            for index in 0..pages {
                ctx.operation()?;
                let key = family.key(Some(index));
                if state_read(txn, namespace, &key, ctx)?.is_some() != (index < old.3) {
                    return Err(ControlPageError::Invalid("current page presence/head"));
                }
                let id = page(&input, index, sink, ctx)?;
                txn.write(namespace, &key, Some(id))?;
            }
            for index in pages..old.3 {
                ctx.operation()?;
                let key = family.key(Some(index));
                if state_read(txn, namespace, &key, ctx)?.is_none() {
                    return Err(ControlPageError::Invalid("missing retired current page"));
                }
                txn.write(namespace, &key, None)?;
            }
            ctx.operation()?;
            let id = small(&Head(1, family.tag(), count, pages), sink, ctx)?;
            txn.write(namespace, &key, Some(id))?;
            Ok(())
        })
    })
}
/// Capture actual pending Action originals into stable current-page addresses.
/// Errors poison the complete supplied transaction; provisional objects are not commits.
pub fn capture_pending_actions<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    txn: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    input: &VecDeque<ActionEnvelope>,
) -> Result<()> {
    capture(txn, source, sink, ctx, Input::Actions(input))
}
/// Same fixed page schema for actual pending external-effect originals.
pub fn capture_pending_effects<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    txn: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    input: &VecDeque<EffectIntent>,
) -> Result<()> {
    capture(txn, source, sink, ctx, Input::Effects(input))
}

//! One closed Scheduler owner: stable queue and complete ActionId index.
use super::*;
use oasis7_formal_protocol::incremental_state::StateWriteV1;
const NS: StateNamespaceV1 = StateNamespaceV1::Scheduler;
const SCHEMA: &[u8] = b"oasis7.actions.owner.v1";
const MAX_INDEX: u64 = 8192;
const CATALOG: &[u8] = b"oasis7.actions.identity.catalog.v1";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    records: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema {
    version: u8,
    birth: [u8; 32],
    metadata: ActionOwnerMetadata,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionOwnerMetadata {
    pub next_id: u64,
    pub era: u64,
    pub evicted: u64,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexHead {
    first: Option<u64>,
    last: Option<u64>,
    count: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bucket {
    previous: Option<u64>,
    next: Option<u64>,
    #[serde(deserialize_with = "locators")]
    rows: Vec<ControlQueueLocator>,
}
fn locators<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<ControlQueueLocator>, D::Error> {
    struct Rows;
    impl<'de> serde::de::Visitor<'de> for Rows {
        type Value = Vec<ControlQueueLocator>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("at most 32 locators")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut a: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            if a.size_hint().is_some_and(|n| n > 32) {
                return Err(serde::de::Error::custom("index rows"));
            }
            let mut rows = Vec::with_capacity(32);
            while let Some(v) = a.next_element()? {
                if rows.len() == 32 {
                    return Err(serde::de::Error::custom("index rows"));
                }
                rows.push(v);
            }
            Ok(rows)
        }
    }
    d.deserialize_seq(Rows)
}
fn index_key(id: u64, bucket: Option<u64>) -> Vec<u8> {
    let mut k = b"oasis7.actions.identity.v1\0".to_vec();
    k.extend(id.to_be_bytes());
    k.push(u8::from(bucket.is_some()));
    if let Some(n) = bucket {
        k.extend(n.to_be_bytes());
    }
    k
}
fn decode<T: serde::de::DeserializeOwned + Serialize, R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    id: &[u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T> {
    let root = reader::root(source, id, ctx)?;
    if root.0.logical_len > MAX_INDEX {
        return Err(bad("action index bound"));
    }
    let _phase = ctx.memory.reserve(64 << 10, MemoryClass::Ordinary)?;
    let mut bytes = Vec::with_capacity(root.0.logical_len as usize);
    reader::range(source, &root, 0, root.0.logical_len, ctx, &mut bytes)?;
    ctx.preflight(&bytes)?;
    let value = serde_cbor::from_slice(&bytes)?;
    compare(ctx, &value, &bytes)?;
    Ok(value)
}
// Context is passed explicitly so every lookup consumes the same continuous allowance.
fn index_read<
    T: serde::de::DeserializeOwned + Serialize,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    k: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<T>> {
    writer::state_read(tx, NS, k, ctx)?
        .map(|id| decode(source, &id, ctx))
        .transpose()
}
fn index_save<T: Serialize, M: MerkleNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    sink: &mut W,
    k: Vec<u8>,
    value: Option<&T>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    writer::state_read(tx, NS, &k, ctx)?;
    let value = value.map(|v| writer::small(v, sink, ctx)).transpose()?;
    tx.write(NS, &k, value)?;
    Ok(())
}
fn check_head(h: &IndexHead) -> Result<()> {
    if (h.count == 0) != (h.first.is_none() && h.last.is_none())
        || (h.count > 0 && (h.first.is_none() || h.last.is_none()))
    {
        return Err(bad("action index head"));
    }
    Ok(())
}
fn check_bucket(b: &Bucket, n: u64, h: &IndexHead, birth: [u8; 32]) -> Result<()> {
    if b.rows.is_empty()
        || b.rows.len() > 32
        || (b.previous.is_none()) != (h.first == Some(n))
        || (b.next.is_none()) != (h.last == Some(n))
        || b.previous.is_some_and(|v| v >= n)
        || b.next.is_some_and(|v| v <= n)
        || b.rows.iter().any(|r| {
            r.family != ControlFamilyV1::PendingActions || r.scope != birth || r.sequence / 32 != n
        })
        || b.rows.windows(2).any(|v| v[0].sequence >= v[1].sequence)
    {
        return Err(bad("action index bucket"));
    }
    Ok(())
}
fn schema<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Head> {
    let s: Schema =
        index_read(tx, source, SCHEMA, ctx)?.ok_or_else(|| bad("missing action owner schema"))?;
    let id = writer::state_read(tx, NS, &key(ControlFamilyV1::PendingActions, None), ctx)?
        .ok_or_else(|| bad("missing indexed action head"))?;
    let h = decode_head(source, &id, ControlFamilyV1::PendingActions, ctx)?;
    let catalog: Catalog =
        index_read(tx, source, CATALOG, ctx)?.ok_or_else(|| bad("missing action index catalog"))?;
    if catalog.version != 1 || catalog.records != h.4 {
        return Err(bad("action index catalog count"));
    }
    if s.version != 1 || s.birth != h.8 {
        return Err(bad("action owner schema/birth"));
    }
    Ok(h)
}
fn append_index<A: IndexAccess>(io: &mut A, id: u64, loc: ControlQueueLocator) -> Result<()> {
    let mut h: IndexHead = io.read(&index_key(id, None))?.unwrap_or_default();
    check_head(&h)?;
    let n = loc.sequence / 32;
    let mut b = if h.last == Some(n) {
        let b: Bucket = io
            .read(&index_key(id, Some(n)))?
            .ok_or_else(|| bad("missing action bucket"))?;
        check_bucket(&b, n, &h, loc.scope)?;
        b
    } else {
        if h.last.is_some_and(|v| v >= n) || io.read::<Bucket>(&index_key(id, Some(n)))?.is_some() {
            return Err(bad("occupied action bucket"));
        }
        if let Some(tail) = h.last {
            let mut b: Bucket = io
                .read(&index_key(id, Some(tail)))?
                .ok_or_else(|| bad("missing index tail"))?;
            check_bucket(&b, tail, &h, loc.scope)?;
            b.next = Some(n);
            io.save(index_key(id, Some(tail)), Some(&b))?;
        } else {
            h.first = Some(n);
        }
        let b = Bucket {
            previous: h.last,
            next: None,
            rows: Vec::with_capacity(32),
        };
        h.last = Some(n);
        b
    };
    if b.rows.len() == 32 || b.rows.last().is_some_and(|r| r.sequence >= loc.sequence) {
        return Err(bad("action bucket order"));
    }
    b.rows.push(loc);
    h.count = h
        .count
        .checked_add(1)
        .ok_or_else(|| bad("action index overflow"))?;
    io.save(index_key(id, Some(n)), Some(&b))?;
    io.save(index_key(id, None), Some(&h))
}
fn remove_index<A: IndexAccess>(io: &mut A, id: u64, loc: ControlQueueLocator) -> Result<()> {
    let mut h: IndexHead = io
        .read(&index_key(id, None))?
        .ok_or_else(|| bad("missing action identity"))?;
    check_head(&h)?;
    let n = loc.sequence / 32;
    let mut b: Bucket = io
        .read(&index_key(id, Some(n)))?
        .ok_or_else(|| bad("missing action identity bucket"))?;
    check_bucket(&b, n, &h, loc.scope)?;
    let at = b
        .rows
        .iter()
        .position(|r| *r == loc)
        .ok_or_else(|| bad("missing action locator"))?;
    b.rows.remove(at);
    h.count = h
        .count
        .checked_sub(1)
        .ok_or_else(|| bad("action count underflow"))?;
    if b.rows.is_empty() {
        for (neighbor, previous) in [(b.previous, true), (b.next, false)] {
            if let Some(neighbor) = neighbor {
                let mut v: Bucket = io
                    .read(&index_key(id, Some(neighbor)))?
                    .ok_or_else(|| bad("missing action index neighbor"))?;
                // h still contains the old endpoints until both links are checked.
                let link = if previous {
                    &mut v.next
                } else {
                    &mut v.previous
                };
                if *link != Some(n) {
                    return Err(bad("action identity link"));
                }
                *link = if previous { b.next } else { b.previous };
                io.save(index_key(id, Some(neighbor)), Some(&v))?;
            }
        }
        if h.first == Some(n) {
            h.first = b.next;
        }
        if h.last == Some(n) {
            h.last = b.previous;
        }
        io.save::<Bucket>(index_key(id, Some(n)), None)?;
    } else {
        io.save(index_key(id, Some(n)), Some(&b))?;
    }
    check_head(&h)?;
    io.save(index_key(id, None), (h.count > 0).then_some(&h))
}
/// Typed queue/index operations. These are DATA contributions, not execution.
pub enum IndexedActionEdit<'a> {
    Append(&'a ActionEnvelope),
    PopFront,
    RemoveId(u64),
}

trait IndexAccess {
    fn read<T: serde::de::DeserializeOwned + Serialize>(&mut self, key: &[u8])
    -> Result<Option<T>>;
    fn save<T: Serialize>(&mut self, key: Vec<u8>, value: Option<&T>) -> Result<()>;
}
struct TxIndex<'a, 'tx, 'io, M, R, W, C> {
    tx: &'a mut ExecutionTransaction<'tx, M>,
    source: &'a R,
    sink: &'a mut W,
    ctx: &'a mut ControlPageContext<'io, C>,
}
impl<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool> IndexAccess
    for TxIndex<'_, '_, '_, M, R, W, C>
{
    fn read<T: serde::de::DeserializeOwned + Serialize>(&mut self, k: &[u8]) -> Result<Option<T>> {
        index_read(self.tx, self.source, k, self.ctx)
    }
    fn save<T: Serialize>(&mut self, k: Vec<u8>, v: Option<&T>) -> Result<()> {
        index_save(self.tx, self.sink, k, v, self.ctx)
    }
}
struct BootstrapIndex<'a, 'io, R, W, C> {
    roots: &'a mut RootSetV1,
    source: &'a R,
    sink: &'a mut W,
    ctx: &'a mut ControlPageContext<'io, C>,
    writes: Vec<StateWriteV1>,
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool> IndexAccess
    for BootstrapIndex<'_, '_, R, W, C>
{
    fn read<T: serde::de::DeserializeOwned + Serialize>(&mut self, k: &[u8]) -> Result<Option<T>> {
        let id = if let Some(w) = self.writes.iter().find(|w| w.key == k) {
            w.after
        } else {
            reader::lookup(self.roots.state_root(NS), self.source, k, self.ctx)?
        };
        id.map(|id| decode(self.source, &id, self.ctx)).transpose()
    }
    fn save<T: Serialize>(&mut self, k: Vec<u8>, v: Option<&T>) -> Result<()> {
        let after = v
            .map(|v| writer::small(v, self.sink, self.ctx))
            .transpose()?;
        if let Some(w) = self.writes.iter_mut().find(|w| w.key == k) {
            w.after = after;
        } else {
            if self.writes.len() == 8 {
                return Err(bad("bootstrap index writes"));
            }
            let before = reader::lookup(self.roots.state_root(NS), self.source, &k, self.ctx)?;
            self.writes.push(StateWriteV1 {
                key: k,
                before,
                after,
            });
        }
        Ok(())
    }
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    BootstrapIndex<'_, '_, R, W, C>
{
    fn flush(&mut self) -> Result<()> {
        self.writes.retain(|w| w.before != w.after);
        self.writes.sort_by(|a, b| a.key.cmp(&b.key));
        if self.writes.is_empty() {
            return Ok(());
        }
        let delta = reader::build_state_delta(
            self.source,
            self.roots.state_root(NS).clone(),
            std::mem::take(&mut self.writes),
            2 << 20,
            self.ctx,
        )?;
        bootstrap::put_delta(delta.delta(), self.sink, self.ctx)?;
        self.roots
            .state
            .iter_mut()
            .find(|r| r.namespace == NS)
            .ok_or_else(|| bad("Scheduler namespace"))?
            .clone_from(&delta.delta().after);
        Ok(())
    }
}
fn original_record<T, R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    p: &ControlQueuePage,
    loc: &ControlQueueLocator,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
    family: ControlFamilyV1,
    decode: reader::OriginalDecoder<C, T>,
) -> Result<action_reader::PaidAction<T>> {
    action_reader::qualify_allocations()?;
    // Value reads receive the caller's Ordinary allocation contract. range()
    // verifies each actual node's pool, charge, capacity, length and digest;
    // the separate Merkle source retains its own qualification checks.
    let row = p
        .meta
        .rows
        .iter()
        .find(|r| r.slot == loc.slot && r.sequence == loc.sequence && r.hash == loc.hash)
        .ok_or_else(|| bad("action original locator"))?;
    if loc.scope != p.domain || loc.family != family || loc.page != p.meta.page {
        return Err(bad("action original binding"));
    }
    let len = usize::try_from(row.len).map_err(|_| bad("action original size"))?;
    if len > maximum {
        return Err(bad("action raw output limit"));
    }
    let _raw = ctx.memory.reserve(len, MemoryClass::Ordinary)?;
    let mut out = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| bad("action buffer allocation"))?;
    let mut exact = reader::ExactOriginal {
        bytes: &mut out,
        limit: len,
    };
    reader::range(
        source,
        &p.root,
        p.payload + row.offset,
        row.len,
        ctx,
        &mut exact,
    )?;
    if out.len() != len || blake3::hash(&out).as_bytes() != &row.hash {
        return Err(bad("action original digest"));
    }
    decode(&out, ctx, maximum)
}
fn original<R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    p: &ControlQueuePage,
    loc: &ControlQueueLocator,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<action_reader::PaidAction> {
    original_record(
        source,
        p,
        loc,
        ctx,
        maximum,
        ControlFamilyV1::PendingActions,
        action_reader::decode_owned,
    )
}
pub(super) fn effect_original<R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    p: &ControlQueuePage,
    loc: &ControlQueueLocator,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<action_reader::PaidAction<EffectIntent>> {
    original_record(
        source,
        p,
        loc,
        ctx,
        maximum,
        ControlFamilyV1::PendingEffects,
        action_reader::decode_effect_owned,
    )
}

fn front<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    h: &Head,
    max: usize,
) -> Result<(
    Option<action_reader::PaidAction>,
    Option<ControlQueueLocator>,
)> {
    let Some(id) = h.2 else {
        return Ok((None, None));
    };
    let p = edit::page(tx, source, ControlFamilyV1::PendingActions, id, h, ctx)?;
    let loc = p
        .locators()
        .next()
        .ok_or_else(|| bad("empty action front"))?;
    if p.meta.prev.is_some() {
        return Err(bad("action front link"));
    }
    let a = original(source, &p, &loc, ctx, max)?;
    Ok((Some(a), Some(loc)))
}
/// Read the actual same-transaction front, including all earlier queue edits.
pub fn read_indexed_action_front<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<Option<ReservedValue<ActionEnvelope>>> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.operation()?;
            if !tx.uses_budget(ctx.memory) {
                return Err(bad("indexed action pool"));
            }
            let h = schema(tx, source, ctx)?;
            Ok(front(tx, source, ctx, &h, maximum)?
                .0
                .map(action_reader::PaidAction::retain))
        })
    })
}
/// Consume and return one paid original in the same queue/index prefix.
pub fn consume_indexed_action_front<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<Option<ReservedValue<ActionEnvelope>>> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.operation()?;
            if !tx.uses_budget(ctx.memory) {
                return Err(bad("indexed action pool"));
            }
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let h = schema(tx, source, ctx)?;
            let (a, loc) = front(tx, source, ctx, &h, maximum)?;
            if let (Some(a), Some(loc)) = (a, loc) {
                edit_control_queue(tx, source, sink, ctx, ControlQueueEdit::Remove(&loc))?;
                remove_index(
                    &mut TxIndex {
                        tx,
                        source,
                        sink,
                        ctx,
                    },
                    a.value().id,
                    loc,
                )?;
                index_save(
                    tx,
                    sink,
                    CATALOG.to_vec(),
                    Some(&Catalog {
                        version: 1,
                        records: h
                            .4
                            .checked_sub(1)
                            .ok_or_else(|| bad("action count underflow"))?,
                    }),
                    ctx,
                )?;
                Ok(Some(a.retain()))
            } else {
                Ok(None)
            }
        })
    })
}
/// Queue and complete identity index change atomically in the caller's TX.
pub fn edit_indexed_actions<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    edit: IndexedActionEdit<'_>,
    max_record_bytes: usize,
) -> Result<u64> {
    if matches!(edit, IndexedActionEdit::PopFront) {
        return Ok(u64::from(
            consume_indexed_action_front(tx, source, sink, ctx, max_record_bytes)?.is_some(),
        ));
    }
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            ctx.operation()?;
            if !tx.uses_budget(ctx.memory) {
                return Err(bad("indexed action pool"));
            }
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let h = schema(tx, source, ctx)?;
            match edit {
                IndexedActionEdit::Append(a) => {
                    let loc = edit_control_queue(
                        tx,
                        source,
                        sink,
                        ctx,
                        ControlQueueEdit::AppendAction(a),
                    )?
                    .ok_or_else(|| bad("append locator"))?;
                    append_index(
                        &mut TxIndex {
                            tx,
                            source,
                            sink,
                            ctx,
                        },
                        a.id,
                        loc,
                    )?;
                    index_save(
                        tx,
                        sink,
                        CATALOG.to_vec(),
                        Some(&Catalog {
                            version: 1,
                            records: h
                                .4
                                .checked_add(1)
                                .ok_or_else(|| bad("action count overflow"))?,
                        }),
                        ctx,
                    )?;
                    Ok(1)
                }
                IndexedActionEdit::PopFront => unreachable!(),
                IndexedActionEdit::RemoveId(id) => {
                    let mut removed = 0u64;
                    loop {
                        ctx.operation()?;
                        let Some(ih) = index_read::<IndexHead, _, _, _>(
                            tx,
                            source,
                            &index_key(id, None),
                            ctx,
                        )?
                        else {
                            break;
                        };
                        check_head(&ih)?;
                        let n = ih.first.ok_or_else(|| bad("empty known action identity"))?;
                        let b: Bucket = index_read(tx, source, &index_key(id, Some(n)), ctx)?
                            .ok_or_else(|| bad("missing identity chain"))?;
                        check_bucket(&b, n, &ih, h.8)?;
                        let loc = b.rows[0];
                        let current = schema(tx, source, ctx)?;
                        let p = edit::page(
                            tx,
                            source,
                            ControlFamilyV1::PendingActions,
                            loc.page,
                            &current,
                            ctx,
                        )?;
                        let a = original(source, &p, &loc, ctx, max_record_bytes)?;
                        if a.value().id != id {
                            return Err(bad("action identity/original mismatch"));
                        }
                        edit_control_queue(tx, source, sink, ctx, ControlQueueEdit::Remove(&loc))?;
                        remove_index(
                            &mut TxIndex {
                                tx,
                                source,
                                sink,
                                ctx,
                            },
                            id,
                            loc,
                        )?;
                        index_save(
                            tx,
                            sink,
                            CATALOG.to_vec(),
                            Some(&Catalog {
                                version: 1,
                                records: current
                                    .4
                                    .checked_sub(1)
                                    .ok_or_else(|| bad("action count underflow"))?,
                            }),
                            ctx,
                        )?;
                        removed = removed
                            .checked_add(1)
                            .ok_or_else(|| bad("action removal count"))?;
                    }
                    Ok(removed)
                }
            }
        })
    })
}
/// Isolated queue+index bootstrap. Non-empty Scheduler is never auto-migrated.
pub fn bootstrap_indexed_actions<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    parent: &RootSetV1,
    actions: &VecDeque<ActionEnvelope>,
    metadata: ActionOwnerMetadata,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>> {
    ctx.run(|ctx| {
        if parent.state_root(NS).leaf_count != 0 {
            return Err(bad("action owner migration required"));
        }
        let charge = ctx
            .memory
            .reserve(8192 + parent.world_id.len(), MemoryClass::Ordinary)?;
        let _workspace = ctx.memory.reserve(128 << 10, MemoryClass::Ordinary)?;
        let mut roots = (*bootstrap_control_queue(
            parent,
            ControlQueueInput::Actions(actions),
            source,
            sink,
            ctx,
        )?)
        .clone();
        let id = reader::lookup(
            roots.state_root(NS),
            source,
            &key(ControlFamilyV1::PendingActions, None),
            ctx,
        )?
        .ok_or_else(|| bad("bootstrap queue head"))?;
        let h = decode_head(source, &id, ControlFamilyV1::PendingActions, ctx)?;
        for (i, a) in actions.iter().enumerate() {
            ctx.operation()?;
            let sequence = u64::try_from(i).map_err(|_| bad("bootstrap sequence"))?;
            let part = write::fresh(
                writer::Record::Action(a),
                (sequence % 32) as u8,
                sequence,
                ctx,
            )?;
            let loc = ControlQueueLocator {
                scope: h.8,
                family: ControlFamilyV1::PendingActions,
                page: sequence / 32,
                slot: (sequence % 32) as u8,
                sequence,
                hash: part.hash,
            };
            let mut io = BootstrapIndex {
                roots: &mut roots,
                source,
                sink,
                ctx,
                writes: Vec::with_capacity(8),
            };
            append_index(&mut io, a.id, loc)?;
            io.flush()?;
        }
        let mut io = BootstrapIndex {
            roots: &mut roots,
            source,
            sink,
            ctx,
            writes: Vec::with_capacity(8),
        };
        io.save(
            CATALOG.to_vec(),
            Some(&Catalog {
                version: 1,
                records: h.4,
            }),
        )?;
        io.save(
            SCHEMA.to_vec(),
            Some(&Schema {
                version: 1,
                birth: h.8,
                metadata,
            }),
        )?;
        io.flush()?;
        Ok(charge.retain(roots))
    })
}
/// Complete cold originals; all children are destroyed before their aggregate charge.
pub struct IndexedActionSnapshot {
    root: [u8; 32],
    actions: Vec<ActionEnvelope>,
    fee: MemoryReservation,
}
impl std::ops::Deref for IndexedActionSnapshot {
    type Target = Vec<ActionEnvelope>;
    fn deref(&self) -> &Self::Target {
        &self.actions
    }
}
/// Cold output charge only; remaining Hot DTO allocations keep their old contract.
pub struct GenericPagedActionSnapshot<S> {
    root: [u8; 32],
    snapshot: S,
    _actions: MemoryReservation,
}
impl<S> std::ops::Deref for GenericPagedActionSnapshot<S> {
    type Target = S;
    fn deref(&self) -> &Self::Target {
        &self.snapshot
    }
}
impl<S: PagedSnapshotTarget> GenericPagedActionSnapshot<S> {
    /// Pair only DATA projected from the exact same RootSet. Both values and
    /// their backing allocations remain owned until the combined DTO dies.
    pub fn with_effects(mut self, effects: IndexedEffectSnapshot) -> Result<Self> {
        if self.root != effects.root_digest() {
            return Err(bad("mixed snapshot RootSet"));
        }
        effects.install_into(&mut self.snapshot, &mut self._actions)?;
        Ok(self)
    }
    pub fn reserved_control_bytes(&self) -> usize {
        self._actions.bytes()
    }
}
impl IndexedActionSnapshot {
    pub fn reserved_control_bytes(&self) -> usize {
        self.fee.bytes()
    }
    pub fn into_snapshot<S: PagedSnapshotTarget>(
        self,
        mut snapshot: S,
    ) -> GenericPagedActionSnapshot<S> {
        let Self { root, actions, fee } = self;
        snapshot.set_pending_actions(actions);
        GenericPagedActionSnapshot {
            root,
            snapshot,
            _actions: fee,
        }
    }
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    /// Complete original records, with one explicit output admission. DATA only.
    pub fn indexed_action_snapshot<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
        max_output_bytes: usize,
    ) -> Result<IndexedActionSnapshot> {
        ctx.run(|ctx| {
            action_reader::qualify_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let id = reader::lookup(self.roots().state_root(NS), self.source(), SCHEMA, ctx)?
                .ok_or_else(|| bad("missing snapshot action schema"))?;
            let s: Schema = decode(self.source(), &id, ctx)?;
            let hid = reader::lookup(
                self.roots().state_root(NS),
                self.source(),
                &key(ControlFamilyV1::PendingActions, None),
                ctx,
            )?
            .ok_or_else(|| bad("missing snapshot action head"))?;
            let h = decode_head(self.source(), &hid, ControlFamilyV1::PendingActions, ctx)?;
            let catalog_id =
                reader::lookup(self.roots().state_root(NS), self.source(), CATALOG, ctx)?
                    .ok_or_else(|| bad("missing snapshot identity catalog"))?;
            let catalog: Catalog = decode(self.source(), &catalog_id, ctx)?;
            if catalog.version != 1 || catalog.records != h.4 {
                return Err(bad("snapshot identity catalog count"));
            }
            if s.version != 1 || s.birth != h.8 {
                return Err(bad("snapshot action schema"));
            }
            let mut cursor = self.open_control_queue(ControlFamilyV1::PendingActions, ctx)?;
            let count = usize::try_from(h.4).map_err(|_| bad("snapshot action count"))?;
            let vector_bytes = count
                .checked_mul(std::mem::size_of::<ActionEnvelope>())
                .ok_or_else(|| bad("snapshot output overflow"))?;
            if vector_bytes > max_output_bytes {
                return Err(bad("snapshot output limit"));
            }
            let fee = ctx.memory.reserve(vector_bytes, MemoryClass::Ordinary)?;
            let mut out = IndexedActionSnapshot {
                root: cursor.scope,
                actions: Vec::new(),
                fee,
            };
            out.actions
                .try_reserve_exact(count)
                .map_err(|_| bad("snapshot output allocation"))?;
            while let Some(p) = self.next_control_queue_page(&mut cursor, ctx)? {
                for loc in p.locators() {
                    let remaining = max_output_bytes
                        .checked_sub(out.fee.bytes())
                        .ok_or_else(|| bad("snapshot output limit"))?;
                    let original = original(self.source(), &p, &loc, ctx, remaining)?;
                    let ih_id = reader::lookup(
                        self.roots().state_root(NS),
                        self.source(),
                        &index_key(original.value().id, None),
                        ctx,
                    )?
                    .ok_or_else(|| bad("snapshot missing identity"))?;
                    let ih: IndexHead = decode(self.source(), &ih_id, ctx)?;
                    check_head(&ih)?;
                    let n = loc.sequence / 32;
                    let bid = reader::lookup(
                        self.roots().state_root(NS),
                        self.source(),
                        &index_key(original.value().id, Some(n)),
                        ctx,
                    )?
                    .ok_or_else(|| bad("snapshot missing identity bucket"))?;
                    let bucket: Bucket = decode(self.source(), &bid, ctx)?;
                    check_bucket(&bucket, n, &ih, h.8)?;
                    if !bucket.rows.contains(&loc) {
                        return Err(bad("snapshot identity locator"));
                    }
                    original.append(&mut out.actions, &mut out.fee)?;
                }
            }
            Ok(out)
        })
    }
}

/// Root-bound allocator/eviction DATA; no inferred epoch or execution authority.
pub fn read_action_owner_metadata<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ActionOwnerMetadata> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            schema(tx, source, ctx)?;
            let s: Schema =
                index_read(tx, source, SCHEMA, ctx)?.ok_or_else(|| bad("action metadata"))?;
            Ok(s.metadata)
        })
    })
}
pub fn write_action_owner_metadata<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
    metadata: ActionOwnerMetadata,
) -> Result<()> {
    tx.contribute(|tx| {
        ctx.run(|ctx| {
            schema(tx, source, ctx)?;
            let mut s: Schema =
                index_read(tx, source, SCHEMA, ctx)?.ok_or_else(|| bad("action metadata"))?;
            s.metadata = metadata;
            index_save(tx, sink, SCHEMA.to_vec(), Some(&s), ctx)
        })
    })
}

pub fn indexed_action_count<M: MerkleNodeReader, R: ValueNodeReader, C: FnMut() -> bool>(
    tx: &mut ExecutionTransaction<'_, M>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<u64> {
    tx.contribute(|tx| ctx.run(|ctx| Ok(schema(tx, source, ctx)?.4)))
}

#[cfg(test)]
#[path = "indexed_actions_tests.rs"]
mod tests;

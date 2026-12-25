//! Read-only DATA view of one actual Effects transaction prefix, not a seal.
use super::*;
use oasis7_formal_protocol::incremental_execution::{
    EXECUTION_MAX_READS, EXECUTION_MAX_WRITES, ExecutionFence, PreparedGuard,
};

#[path = "effects_authorization.rs"]
mod authorization;
pub(super) use authorization::stream_cold_authorization_root;
pub use authorization::{
    CommandAuthorizationOverlay, MixedCommandAuthorizationOverlay, ReceiptClosure,
    StageS1AuthorizationOverlay, indexed_command_authorization_root,
    indexed_effect_authorization_root, indexed_mixed_authorization_root,
    indexed_stage_s1_authorization_root,
};
#[path = "effects_snapshot.rs"]
mod snapshot;
pub(super) use snapshot::SnapshotOrder;
#[path = "effects_snapshot_output.rs"]
mod output;
pub use output::IndexedEffectSnapshot;

struct Delta {
    key: Vec<u8>,
    after: Option<[u8; 32]>,
}
enum SourceAnchor<'a, 'tx, M> {
    Current {
        tx: &'a ExecutionTransaction<'tx, M>,
        guard: Box<PreparedGuard>,
        live: ExecutionFence,
    },
    Immutable {
        roots: &'a RootSetV1,
        digest: [u8; 32],
    },
}

pub(super) struct FrozenEffectsPrefix<'a, 'tx, 'io, M, R, C> {
    // All owned key buffers die before their aggregate fee.
    delta: Vec<Delta>,
    anchor: SourceAnchor<'a, 'tx, M>,
    state_on_entry: bool,
    pub(super) source: &'a R,
    pub(super) ctx: &'a mut ControlPageContext<'io, C>,
    _fee: MemoryReservation,
}
impl<M, R, C> Drop for FrozenEffectsPrefix<'_, '_, '_, M, R, C> {
    fn drop(&mut self) {
        // Direct prefix readers need the same lifetime as the root/DTO phase:
        // preserve a caller workspace and retire only one created in this scope.
        if !self.state_on_entry {
            drop(self.ctx.state_data.take());
        }
    }
}
impl<'a, 'tx, 'io, M, R, C> FrozenEffectsPrefix<'a, 'tx, 'io, M, R, C>
where
    M: MerkleNodeReader,
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    pub(super) fn new(
        tx: &'a ExecutionTransaction<'tx, M>,
        source: &'a R,
        ctx: &'a mut ControlPageContext<'io, C>,
        live: &ExecutionFence,
    ) -> Result<Self> {
        ctx.check()?;
        action_reader::qualify_allocations()?;
        if !tx.uses_budget(ctx.memory)
            || source.allocation_class() != Some(MemoryClass::Ordinary)
            || !source
                .allocation_budget()
                .is_some_and(|m| m.same_pool(ctx.memory))
        {
            return Err(bad("Effects prefix source/pool"));
        }
        let guard = tx.guard();
        tx.validate_read_source_guard(&guard, live)?;
        let mut fee = ctx.memory.reserve(
            std::mem::size_of::<Self>()
                + std::mem::size_of::<PreparedGuard>()
                + EXECUTION_MAX_WRITES * std::mem::size_of::<Delta>()
                + 8192, // bounded inorder path, fixed metadata and comparison buffers
            MemoryClass::Ordinary,
        )?;
        let mut delta = Vec::<Delta>::with_capacity(EXECUTION_MAX_WRITES);
        if delta.capacity() != EXECUTION_MAX_WRITES {
            return Err(bad("Effects prefix Vec allocation contract"));
        }
        {
            let context = RefCell::new(&mut *ctx);
            // Inspection includes unchanged reads, even though only changed final
            // writes enter the lookup vector. These are different hard limits.
            let mut entries = EXECUTION_MAX_READS;
            tx.visit_pending_writes(
                StateNamespaceV1::Effects,
                &mut entries,
                || {
                    let mut ctx = context.borrow_mut();
                    charge(&mut ctx, 1, 0)
                },
                |key, _, after| {
                    let mut ctx = context.borrow_mut();
                    charge(&mut ctx, 1, key.len())?;
                    if delta.len() == EXECUTION_MAX_WRITES
                        || delta.last().is_some_and(|d| d.key.as_slice() >= key)
                    {
                        return Err(bad("Effects prefix delta order/count"));
                    }
                    let mut paid = ctx.memory.reserve(key.len(), MemoryClass::Ordinary)?;
                    fee.merge(&mut paid).map_err(ControlPageError::Invalid)?;
                    let owned = key.to_vec();
                    if owned.capacity() != key.len() {
                        return Err(bad("Effects prefix key allocation contract"));
                    }
                    delta.push(Delta { key: owned, after });
                    Ok(())
                },
            )?;
        }
        tx.validate_read_source_guard(&guard, live)?;
        Ok(Self {
            delta,
            anchor: SourceAnchor::Current {
                tx,
                guard: Box::new(guard),
                live: *live,
            },
            state_on_entry: ctx.state_data.is_some(),
            source,
            ctx,
            _fee: fee,
        })
    }
    fn check_source(&mut self) -> Result<()> {
        charge(self.ctx, 1, 128)?;
        if self.source.allocation_class() != Some(MemoryClass::Ordinary)
            || !self
                .source
                .allocation_budget()
                .is_some_and(|m| m.same_pool(self.ctx.memory))
        {
            return Err(bad("Effects prefix source/pool"));
        }
        if let SourceAnchor::Current { tx, guard, live } = &self.anchor {
            tx.validate_read_source_guard(guard, live)?;
            if !tx.uses_budget(self.ctx.memory) {
                return Err(bad("Effects prefix pool"));
            }
        }
        Ok(())
    }
    pub(super) fn lookup(&mut self, key: &[u8]) -> Result<Option<[u8; 32]>> {
        self.check_source()?;
        let (mut low, mut high) = (0, self.delta.len());
        while low < high {
            let middle = low + (high - low) / 2;
            let entry = &self.delta[middle];
            charge(
                self.ctx,
                1,
                key.len()
                    .checked_add(entry.key.len())
                    .ok_or_else(|| bad("Effects prefix comparison"))?,
            )?;
            match entry.key.as_slice().cmp(key) {
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
                Ordering::Equal => {
                    let result = entry.after;
                    self.check_source()?;
                    return Ok(result);
                }
            }
        }
        let root = match &self.anchor {
            SourceAnchor::Current { tx, .. } => tx.parent_state_root(StateNamespaceV1::Effects),
            SourceAnchor::Immutable { roots, .. } => roots.state_root(StateNamespaceV1::Effects),
        };
        let result = reader::lookup(root, self.source, key, self.ctx)?;
        self.check_source()?;
        Ok(result)
    }
    pub(super) fn finish(mut self, live: &ExecutionFence) -> Result<()> {
        self.check_source()?;
        match &self.anchor {
            SourceAnchor::Current { tx, guard, .. } => tx
                .validate_read_source_guard(guard, live)
                .map_err(Into::into),
            SourceAnchor::Immutable { .. } => {
                Err(bad("snapshot is not a current transaction prefix"))
            }
        }
    }
    pub(super) fn order(&mut self, kind: OrderKind) -> FrozenOrder<'_, 'a, 'tx, 'io, M, R, C> {
        FrozenOrder {
            prefix: self,
            kind,
            cache: None,
        }
    }
}

// One order borrows exactly one immutable source/prefix and kind. Only node
// records whose ID and both direct StateRoot anchors were checked enter this
// fixed ring. No raw page, logical key, or unbounded index is retained.
const ANCHORED_NODE_SLOTS: usize = 32;
struct AnchoredNodes {
    entries: [Option<Node>; ANCHORED_NODE_SLOTS],
    next: usize,
    _fee: MemoryReservation,
}

pub(super) struct FrozenOrder<'p, 'a, 'tx, 'io, M, R, C> {
    prefix: &'p mut FrozenEffectsPrefix<'a, 'tx, 'io, M, R, C>,
    kind: OrderKind,
    cache: Option<AnchoredNodes>,
}
impl<M, R, C> FrozenOrder<'_, '_, '_, '_, M, R, C>
where
    M: MerkleNodeReader,
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    fn check(&mut self) -> Result<()> {
        self.prefix.check_source()
    }
    fn small<T: serde::de::DeserializeOwned + Serialize>(
        &mut self,
        key: &[u8],
    ) -> Result<Option<T>> {
        let Some(id) = self.prefix.lookup(key)? else {
            return Ok(None);
        };
        let p = &mut self.prefix;
        let root = reader::root(p.source, &id, p.ctx)?;
        let len =
            usize::try_from(root.0.logical_len).map_err(|_| bad("Effects metadata length"))?;
        if len > 512 {
            return Err(bad("Effects fixed metadata"));
        }
        let mut bytes = [0; 512];
        reader::range(
            p.source,
            &root,
            0,
            len as u64,
            p.ctx,
            &mut &mut bytes[..len],
        )?;
        p.ctx.preflight(&bytes[..len])?;
        let value = serde_cbor::from_slice(&bytes[..len])?;
        compare(p.ctx, &value, &bytes[..len])?;
        self.check()?;
        Ok(Some(value))
    }
    fn anchor(&mut self, n: Node, payload: bool) -> Result<[u8; 32]> {
        let actual = self.read(n.id)?;
        charge(self.prefix.ctx, 17, 2 * std::mem::size_of::<[u64; 17]>())?;
        if <[u64; 17]>::from(actual) != <[u64; 17]>::from(n) {
            return Err(bad("Effects cached node binding"));
        }
        Ok(if payload { actual.payload } else { actual.key })
    }
    fn read_anchor(&mut self, n: Node, payload: bool) -> Result<[u8; 32]> {
        let id = self
            .prefix
            .lookup(&self.kind.anchor(n.id, payload))?
            .ok_or_else(|| bad("missing Effects direct ValueRoot"))?;
        if id != if payload { n.payload } else { n.key } {
            return Err(bad("Effects direct ValueRoot binding"));
        }
        Ok(id)
    }
    fn key_root(&mut self, n: Node) -> Result<(ValueRootV1, u64)> {
        let id = self.anchor(n, false)?;
        let p = &mut self.prefix;
        let root = reader::root(p.source, &id, p.ctx)?;
        let header = match n.key_bytes {
            0..=23 => 1,
            24..=255 => 2,
            256..=65535 => 3,
            65536..=4294967295 => 5,
            _ => 9,
        };
        if root.0.logical_len
            != n.key_bytes
                .checked_add(header)
                .ok_or_else(|| bad("Effects key length"))?
        {
            return Err(bad("Effects key ValueDAG length"));
        }
        let mut bytes = [0; 9];
        reader::range(
            p.source,
            &root,
            0,
            header,
            p.ctx,
            &mut &mut bytes[..header as usize],
        )?;
        let (len, used) = parse_argument(&bytes[..header as usize], 3)?;
        if len != n.key_bytes || used as u64 != header {
            return Err(bad("Effects key encoding"));
        }
        self.check()?;
        Ok((root, header))
    }
    pub(super) fn head(&mut self) -> Result<OrderHead> {
        let h: OrderHead = self
            .small(&self.kind.key(None))?
            .ok_or_else(|| bad("missing Effects ordered head"))?;
        if (h.root == NONE) != (h.count == 0) || h.root != NONE && h.root >= h.next {
            return Err(bad("Effects ordered head"));
        }
        if let Some(n) = child(self, h.root, NONE)?
            && n.count != h.count
        {
            return Err(bad("Effects ordered count"));
        }
        Ok(h)
    }
    pub(super) fn inorder(
        &mut self,
        visit: impl FnMut(&mut Self, Node) -> Result<()>,
    ) -> Result<u64> {
        let h = self.head()?;
        let n = super::inorder(self, h, visit)?;
        self.check()?;
        Ok(n)
    }
    pub(super) fn stream_key(&mut self, n: Node, output: &mut impl Write) -> Result<()> {
        let (root, header) = self.key_root(n)?;
        let p = &mut self.prefix;
        charge(
            p.ctx,
            1,
            usize::try_from(root.0.logical_len).map_err(|_| bad("Effects key output width"))?,
        )?;
        let mut bytes = [0u8; 256];
        let mut utf8 = KeyUtf8::default();
        let mut at = 0;
        while at < root.0.logical_len {
            let count = (root.0.logical_len - at).min(bytes.len() as u64) as usize;
            reader::range(
                p.source,
                &root,
                at,
                count as u64,
                p.ctx,
                &mut &mut bytes[..count],
            )?;
            let start = header.saturating_sub(at).min(count as u64) as usize;
            charge(p.ctx, 1, count - start)?;
            utf8.read(&bytes[start..count])?;
            let (mut written, mut first) = (0, true);
            while written < count {
                // The first complete-key pass was prepaid above. A short or
                // Interrupted writer receives repeated bytes, charged anew.
                charge(p.ctx, 1, if first { 0 } else { count - written })?;
                first = false;
                match output.write(&bytes[written..count]) {
                    Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero).into()),
                    Ok(n) if n <= count - written => written += n,
                    Ok(_) => return Err(bad("Effects key writer length")),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.into()),
                }
            }
            at += count as u64;
        }
        if utf8.remaining != 0 {
            return Err(bad("Effects incomplete key UTF8"));
        }
        self.check()
    }
    pub(super) fn link(
        &mut self,
        n: Node,
        maximum: usize,
    ) -> Result<
        action_reader::PaidAction<crate::capability_authorization::CapabilityEffectReceiptLink>,
    > {
        let id = self.anchor(n, true)?;
        let p = &mut self.prefix;
        let value = reader::read_link_value_owned(p.source, &id, p.ctx, maximum)?;
        self.check()?;
        Ok(value)
    }
}
impl<M, R, C> EffectsOrderRead for FrozenOrder<'_, '_, '_, '_, M, R, C>
where
    M: MerkleNodeReader,
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    fn read(&mut self, id: u64) -> Result<Node> {
        self.check()?;
        if self.cache.is_none() {
            let fee = self
                .prefix
                .ctx
                .memory
                .reserve(std::mem::size_of::<AnchoredNodes>(), MemoryClass::Ordinary)?;
            self.cache = Some(AnchoredNodes {
                entries: [None; ANCHORED_NODE_SLOTS],
                next: 0,
                _fee: fee,
            });
        }
        // Charge the complete bounded search even on a hit. A hit never
        // replaces the live guard or source/pool checks above and below.
        charge(
            self.prefix.ctx,
            ANCHORED_NODE_SLOTS as u64,
            ANCHORED_NODE_SLOTS * std::mem::size_of::<u64>(),
        )?;
        let found = self
            .cache
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .flatten()
            .find(|n| n.id == id)
            .copied();
        if let Some(n) = found {
            self.check()?;
            return Ok(n);
        }
        let n: Node = self
            .small(&self.kind.key(Some(id)))?
            .ok_or_else(|| bad("missing Effects node"))?;
        if n.id != id {
            return Err(bad("Effects node ID binding"));
        }
        self.read_anchor(n, false)?;
        self.read_anchor(n, true)?;
        self.check()?;
        let cache = self.cache.as_mut().unwrap();
        cache.entries[cache.next] = Some(n);
        cache.next = (cache.next + 1) % ANCHORED_NODE_SLOTS;
        Ok(n)
    }
    fn compare_nodes(&mut self, a: Node, b: Node) -> Result<Ordering> {
        let (ar, ah) = self.key_root(a)?;
        let (br, bh) = self.key_root(b)?;
        if matches!(self.kind, OrderKind::Links) && a.key_bytes != b.key_bytes {
            return Ok(a.key_bytes.cmp(&b.key_bytes));
        }
        let mut left = [0; 256];
        let mut right = [0; 256];
        let mut at = 0;
        let end = a.key_bytes.min(b.key_bytes);
        while at < end {
            let n = (end - at).min(256) as usize;
            let p = &mut self.prefix;
            charge(p.ctx, 1, n * 2)?;
            reader::range(p.source, &ar, ah + at, n as u64, p.ctx, &mut &mut left[..n])?;
            reader::range(
                p.source,
                &br,
                bh + at,
                n as u64,
                p.ctx,
                &mut &mut right[..n],
            )?;
            let order = left[..n].cmp(&right[..n]);
            self.check()?;
            if order != Ordering::Equal {
                return Ok(order);
            }
            at += n as u64;
        }
        Ok(a.key_bytes.cmp(&b.key_bytes))
    }
}

#[derive(Default)]
struct KeyUtf8 {
    remaining: u8,
    low: u8,
    high: u8,
}
impl KeyUtf8 {
    fn read(&mut self, bytes: &[u8]) -> Result<()> {
        for &byte in bytes {
            if self.remaining != 0 {
                if byte < self.low || byte > self.high {
                    return Err(bad("Effects key UTF8"));
                }
                self.remaining -= 1;
                self.low = 0x80;
                self.high = 0xbf;
            } else {
                let (remaining, low, high) = match byte {
                    0x00..=0x7f => (0, 0, 0),
                    0xc2..=0xdf => (1, 0x80, 0xbf),
                    0xe0 => (2, 0xa0, 0xbf),
                    0xe1..=0xec | 0xee..=0xef => (2, 0x80, 0xbf),
                    0xed => (2, 0x80, 0x9f),
                    0xf0 => (3, 0x90, 0xbf),
                    0xf1..=0xf3 => (3, 0x80, 0xbf),
                    0xf4 => (3, 0x80, 0x8f),
                    _ => return Err(bad("Effects key UTF8")),
                };
                self.remaining = remaining;
                self.low = low;
                self.high = high;
            }
        }
        Ok(())
    }
}
fn charge<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    visits: u64,
    bytes: usize,
) -> Result<()> {
    ctx.check()?;
    let work = ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
    work.visits_remaining = work
        .visits_remaining
        .checked_sub(visits)
        .ok_or(ValueTreeError::ResourceLimited("Effects prefix work"))?;
    work.bytes_remaining = work
        .bytes_remaining
        .checked_sub(bytes as u64)
        .ok_or(ValueTreeError::ResourceLimited("Effects prefix bytes"))?;
    Ok(())
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "effects_prefix_tests.rs"]
mod tests;

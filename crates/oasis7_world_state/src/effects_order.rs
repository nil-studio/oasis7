//! Private Effects index. Node IDs and ValueDAG roots, never owned legacy keys.
use super::*;
use std::cmp::Ordering;

const NONE: u64 = u64::MAX;
const MAX_PATH: usize = 128;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    left: u64,
    right: u64,
    parent: u64,
    height: u64,
    count: u64,
    eligible_count: u64,
    eligible: bool,
    key: [u8; 32],
    key_bytes: u64,
    payload: [u8; 32],
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderHead {
    root: u64,
    count: u64,
    next: u64,
}
impl Default for OrderHead {
    fn default() -> Self {
        Self { root: NONE, count: 0, next: 0 }
    }
}

// Implemented only by the same Effects transaction adapter. All reads, key
// comparisons and writes consume its existing continuous work/IO allowance.
trait EffectsOrderStore {
    fn read(&mut self, id: u64) -> Result<Node>;
    fn write(&mut self, id: u64, value: Option<Node>) -> Result<()>;
    fn compare(&mut self, incoming: &[u8], node: Node) -> Result<Ordering>;
}

fn child(io: &mut impl EffectsOrderStore, id: u64, parent: u64) -> Result<Option<Node>> {
    if id == NONE { return Ok(None); }
    let n = io.read(id)?;
    if n.parent != parent || n.height == 0 || n.height > MAX_PATH as u64 || n.count == 0
        || n.eligible_count > n.count
    {
        return Err(bad("Effects ordered child"));
    }
    Ok(Some(n))
}
fn refresh(io: &mut impl EffectsOrderStore, id: u64, n: &mut Node) -> Result<i64> {
    let l = child(io, n.left, id)?;
    let r = child(io, n.right, id)?;
    let lh = l.map_or(0, |x| x.height);
    let rh = r.map_or(0, |x| x.height);
    n.height = lh.max(rh).checked_add(1).ok_or_else(|| bad("Effects height"))?;
    n.count = l.map_or(0, |x| x.count).checked_add(r.map_or(0, |x| x.count))
        .and_then(|v| v.checked_add(1)).ok_or_else(|| bad("Effects count"))?;
    n.eligible_count = l.map_or(0, |x| x.eligible_count)
        .checked_add(r.map_or(0, |x| x.eligible_count))
        .and_then(|v| v.checked_add(u64::from(n.eligible)))
        .ok_or_else(|| bad("Effects eligible count"))?;
    Ok(lh as i64 - rh as i64)
}

fn set_parent(io: &mut impl EffectsOrderStore, id: u64, parent: u64) -> Result<()> {
    if id != NONE {
        let mut n = io.read(id)?;
        n.parent = parent;
        io.write(id, Some(n))?;
    }
    Ok(())
}

// Pure AVL rotations mirror the existing marketplace index invariant, while
// the Effects adapter owns its distinct key comparator and transaction pages.
fn rotate(io: &mut impl EffectsOrderStore, id: u64, mut n: Node, left: bool) -> Result<u64> {
    let pivot_id = if left { n.right } else { n.left };
    let mut pivot = child(io, pivot_id, id)?.ok_or_else(|| bad("Effects rotation"))?;
    let middle = if left { pivot.left } else { pivot.right };
    if left { n.right = middle; pivot.left = id; }
    else { n.left = middle; pivot.right = id; }
    pivot.parent = n.parent;
    n.parent = pivot_id;
    set_parent(io, middle, id)?;
    refresh(io, id, &mut n)?;
    io.write(id, Some(n))?;
    refresh(io, pivot_id, &mut pivot)?;
    io.write(pivot_id, Some(pivot))?;
    Ok(pivot_id)
}

fn balance(io: &mut impl EffectsOrderStore, id: u64, mut n: Node) -> Result<u64> {
    let delta = refresh(io, id, &mut n)?;
    if delta.abs() > 2 { return Err(bad("Effects AVL balance")); }
    if delta == 2 {
        let mut l = child(io, n.left, id)?.ok_or_else(|| bad("Effects left"))?;
        if refresh(io, n.left, &mut l)? < 0 {
            n.left = rotate(io, n.left, l, true)?;
        }
        rotate(io, id, n, false)
    } else if delta == -2 {
        let mut r = child(io, n.right, id)?.ok_or_else(|| bad("Effects right"))?;
        if refresh(io, n.right, &mut r)? > 0 {
            n.right = rotate(io, n.right, r, false)?;
        }
        rotate(io, id, n, true)
    } else {
        io.write(id, Some(n))?;
        Ok(id)
    }
}

fn insert(
    io: &mut impl EffectsOrderStore, root: u64, parent: u64,
    id: u64, value: Node, key: &[u8], depth: usize,
) -> Result<(u64, bool)> {
    if depth == MAX_PATH { return Err(bad("Effects ordered path")); }
    if root == NONE {
        io.write(id, Some(Node { parent, ..value }))?;
        return Ok((id, true));
    }
    let mut n = child(io, root, parent)?.ok_or_else(|| bad("Effects node"))?;
    let added = match io.compare(key, n)? {
        Ordering::Equal => {
            n.payload = value.payload;
            n.eligible = value.eligible;
            false
        }
        Ordering::Less => {
            let (next, added) = insert(io, n.left, root, id, value, key, depth + 1)?;
            n.left = next;
            added
        }
        Ordering::Greater => {
            let (next, added) = insert(io, n.right, root, id, value, key, depth + 1)?;
            n.right = next;
            added
        }
    };
    Ok((balance(io, root, n)?, added))
}

fn remove_min(io: &mut impl EffectsOrderStore, id: u64, parent: u64, depth: usize)
    -> Result<(u64, u64, Node)>
{
    if depth == MAX_PATH { return Err(bad("Effects ordered path")); }
    let mut n = child(io, id, parent)?.ok_or_else(|| bad("Effects minimum"))?;
    if n.left == NONE {
        set_parent(io, n.right, parent)?;
        return Ok((n.right, id, n));
    }
    let (next, found, value) = remove_min(io, n.left, id, depth + 1)?;
    n.left = next;
    Ok((balance(io, id, n)?, found, value))
}

fn remove(io: &mut impl EffectsOrderStore, id: u64, parent: u64, key: &[u8], depth: usize)
    -> Result<(u64, bool)>
{
    if id == NONE { return Ok((NONE, false)); }
    if depth == MAX_PATH { return Err(bad("Effects ordered path")); }
    let mut n = child(io, id, parent)?.ok_or_else(|| bad("Effects remove"))?;
    match io.compare(key, n)? {
        Ordering::Less => {
            let (next, found) = remove(io, n.left, id, key, depth + 1)?;
            n.left = next;
            Ok((balance(io, id, n)?, found))
        }
        Ordering::Greater => {
            let (next, found) = remove(io, n.right, id, key, depth + 1)?;
            n.right = next;
            Ok((balance(io, id, n)?, found))
        }
        Ordering::Equal => {
            let next = if n.left == NONE || n.right == NONE {
                let next = if n.left == NONE { n.right } else { n.left };
                set_parent(io, next, parent)?;
                next
            } else {
                let (right, successor, mut s) = remove_min(io, n.right, id, depth + 1)?;
                s.left = n.left;
                s.right = right;
                s.parent = parent;
                set_parent(io, s.left, successor)?;
                set_parent(io, s.right, successor)?;
                balance(io, successor, s)?
            };
            io.write(id, None)?;
            Ok((next, true))
        }
    }
}

#[derive(Clone, Copy)]
enum OrderKind { Links, Inflight }
impl OrderKind {
    fn key(self, id: Option<u64>) -> Vec<u8> {
        let mut k = b"oasis7.effects.order.v1\0".to_vec();
        k.push(match self { Self::Links => 0, Self::Inflight => 1 });
        k.push(u8::from(id.is_some()));
        if let Some(id) = id { k.extend(id.to_be_bytes()); }
        k
    }
}

struct OrderIo<'a, 'tx, 'io, M, R, W, C> {
    tx: &'a mut ExecutionTransaction<'tx, M>,
    source: &'a R,
    sink: &'a mut W,
    ctx: &'a mut ControlPageContext<'io, C>,
    kind: OrderKind,
}
impl<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    OrderIo<'_, '_, '_, M, R, W, C>
{
    fn load<T: serde::de::DeserializeOwned + Serialize>(&mut self, key: &[u8]) -> Result<Option<T>> {
        let Some(id) = writer::state_read(self.tx, StateNamespaceV1::Effects, key, self.ctx)?
        else { return Ok(None); };
        let root = reader::root(self.source, &id, self.ctx)?;
        let len = usize::try_from(root.0.logical_len).map_err(|_| bad("Effects metadata length"))?;
        if len > 512 { return Err(bad("Effects fixed metadata")); }
        let mut bytes = [0u8; 512];
        reader::range(self.source, &root, 0, len as u64, self.ctx, &mut &mut bytes[..len])?;
        self.ctx.preflight(&bytes[..len])?;
        let value = serde_cbor::from_slice(&bytes[..len])?;
        compare(self.ctx, &value, &bytes[..len])?;
        Ok(Some(value))
    }
    fn save<T: Serialize>(&mut self, key: Vec<u8>, value: Option<&T>) -> Result<()> {
        writer::state_read(self.tx, StateNamespaceV1::Effects, &key, self.ctx)?;
        let id = value.map(|v| writer::small(v, self.sink, self.ctx)).transpose()?;
        self.tx.write(StateNamespaceV1::Effects, &key, id)?;
        Ok(())
    }
    fn head(&mut self) -> Result<OrderHead> {
        let h: OrderHead = self.load(&self.kind.key(None))?
            .ok_or_else(|| bad("missing Effects ordered head"))?;
        if (h.root == NONE) != (h.count == 0) || h.root != NONE && h.root >= h.next {
            return Err(bad("Effects ordered head"));
        }
        if let Some(n) = child(self, h.root, NONE)?
            && n.count != h.count { return Err(bad("Effects ordered count")); }
        Ok(h)
    }
    fn find(&mut self, key: &[u8]) -> Result<Option<Node>> {
        let h = self.head()?;
        let (mut id, mut parent) = (h.root, NONE);
        for _ in 0..MAX_PATH {
            let Some(n) = child(self, id, parent)? else { return Ok(None); };
            let order = self.compare(key, n)?;
            if order == Ordering::Equal { return Ok(Some(n)); }
            parent = id;
            id = if order == Ordering::Less { n.left } else { n.right };
        }
        Err(bad("Effects ordered path"))
    }
    fn put(&mut self, key: &str, payload: [u8; 32], eligible: bool) -> Result<()> {
        let mut h = self.head()?;
        if h.next == NONE { return Err(bad("Effects node ID exhausted")); }
        let key_root = writer::small(&key, self.sink, self.ctx)?;
        let node = Node { left: NONE, right: NONE, parent: NONE, height: 1,
            count: 1, eligible_count: u64::from(eligible), eligible,
            key: key_root, key_bytes: key.len() as u64, payload };
        let (root, added) = insert(self, h.root, NONE, h.next, node, key.as_bytes(), 0)?;
        h.root = root;
        if added {
            h.count = h.count.checked_add(1).ok_or_else(|| bad("Effects ordered count"))?;
            h.next += 1;
        }
        self.save(self.kind.key(None), Some(&h))
    }
    fn delete(&mut self, key: &str) -> Result<bool> {
        let mut h = self.head()?;
        let (root, removed) = remove(self, h.root, NONE, key.as_bytes(), 0)?;
        h.root = root;
        if removed { h.count = h.count.checked_sub(1).ok_or_else(|| bad("Effects ordered count"))?; }
        self.save(self.kind.key(None), Some(&h))?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_page_cbor::tests::{Pages, parent};
    use oasis7_formal_protocol::incremental_execution::{RootSetV1, TransactionLimits};

    #[test]
    fn real_effects_transaction_orders_long_keys_and_rebalances_after_delete() {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = Pages::new(&memory);
        let base = parent(RootSetV1::empty("effects-order".into(), [7; 32]).unwrap());
        let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &p.memory, TransactionLimits {
            max_reads: 4096, max_writes: 1024, max_facts: 8,
            max_pending_node_bytes: 64 << 20,
        }).unwrap();
        let mut io = ValueIoBudget { nodes_remaining: 10_000_000,
            read_bytes_remaining: 1 << 34, write_bytes_remaining: 1 << 34 };
        let mut ctx = ControlPageContext::new(&p.memory, &mut io, CanonicalCborWorkV1 {
            visits_remaining: 10_000_000, bytes_remaining: 1 << 34,
            max_depth: 64, max_map_keys: 64, max_key_bytes: 64 << 10,
        }, 100_000, || false).unwrap();
        let mut sink = p.clone();
        let mut tree = OrderIo { tx: &mut tx, source: &p, sink: &mut sink,
            ctx: &mut ctx, kind: OrderKind::Links };
        tree.save(OrderKind::Links.key(None), Some(&OrderHead::default())).unwrap();
        for n in 0..96 {
            if let Err(error) = tree.put(&format!("key-{n:03}"), [n as u8; 32], n % 2 == 0) {
                let work = tree.ctx.work.as_ref().unwrap();
                panic!("insert {n}: {error:?}; remaining visits={} bytes={} depth={}",
                    work.visits_remaining, work.bytes_remaining, work.max_depth);
            }
        }
        let long = "long-identity-".repeat(400);
        tree.put(&long, [101; 32], true).unwrap();
        tree.put("z", [102; 32], false).unwrap();
        tree.put("aa", [103; 32], false).unwrap();
        assert_eq!(tree.head().unwrap().count, 99);
        assert_eq!(tree.find(long.as_bytes()).unwrap().unwrap().payload, [101; 32]);
        let aa = tree.find(b"aa").unwrap().unwrap();
        assert_eq!(tree.compare(b"z", aa).unwrap(), Ordering::Less);
        for n in (0..96).step_by(3) {
            assert!(tree.delete(&format!("key-{n:03}")).unwrap());
        }
        assert!(!tree.delete("not-present").unwrap());
        assert_eq!(tree.head().unwrap().count, 67);
        for n in 0..96 {
            assert_eq!(tree.find(format!("key-{n:03}").as_bytes()).unwrap().is_some(), n % 3 != 0);
        }
        assert!(tree.delete(&long).unwrap());
        assert!(tree.find(long.as_bytes()).unwrap().is_none());
    }
}

impl<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    EffectsOrderStore for OrderIo<'_, '_, '_, M, R, W, C>
{
    fn read(&mut self, id: u64) -> Result<Node> {
        self.load(&self.kind.key(Some(id)))?.ok_or_else(|| bad("missing Effects node"))
    }
    fn write(&mut self, id: u64, value: Option<Node>) -> Result<()> {
        self.save(self.kind.key(Some(id)), value.as_ref())
    }
    fn compare(&mut self, incoming: &[u8], node: Node) -> Result<Ordering> {
        // Canonical CBOR text-map order is encoded length, then UTF8 bytes.
        // Inflight intentionally preserves the legacy lexical comparator.
        let root = reader::root(self.source, &node.key, self.ctx)?;
        let header = match node.key_bytes { 0..=23 => 1, 24..=255 => 2,
            256..=65535 => 3, 65536..=4294967295 => 5, _ => 9 };
        if root.0.logical_len != node.key_bytes.checked_add(header).ok_or_else(|| bad("Effects key length"))? {
            return Err(bad("Effects key ValueDAG length"));
        }
        let mut encoded = [0u8; 9];
        reader::range(self.source, &root, 0, header, self.ctx, &mut &mut encoded[..header as usize])?;
        let (len, used) = parse_argument(&encoded[..header as usize], 3)?;
        if len != node.key_bytes || used as u64 != header { return Err(bad("Effects key encoding")); }
        if matches!(self.kind, OrderKind::Links) {
            let order = (incoming.len() as u64).cmp(&node.key_bytes);
            if order != Ordering::Equal { return Ok(order); }
        }
        let mut bytes = [0u8; 256];
        let common = node.key_bytes.min(incoming.len() as u64);
        let mut at = 0u64;
        while at < common {
            self.ctx.check()?;
            let n = (common - at).min(bytes.len() as u64) as usize;
            let work = self.ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
            work.bytes_remaining = work.bytes_remaining.checked_sub(n as u64)
                .ok_or(ValueTreeError::ResourceLimited("Effects key comparison"))?;
            work.visits_remaining = work.visits_remaining.checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited("Effects key comparison"))?;
            reader::range(self.source, &root, header + at, n as u64, self.ctx, &mut &mut bytes[..n])?;
            let order = incoming[at as usize..at as usize + n].cmp(&bytes[..n]);
            if order != Ordering::Equal { return Ok(order); }
            at += n as u64;
        }
        Ok((incoming.len() as u64).cmp(&node.key_bytes))
    }
}

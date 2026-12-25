//! Private Effects index. Node IDs and ValueDAG roots, never owned legacy keys.
use super::*;
use std::cmp::Ordering;

const NONE: u64 = u64::MAX;
const MAX_PATH: usize = 128;
#[path = "effects_prefix.rs"]
mod prefix;
pub use prefix::{
    CommandAuthorizationOverlay, IndexedEffectSnapshot, MixedCommandAuthorizationOverlay,
    PagedSnapshotTarget, ReceiptClosure, StageS1AuthorizationOverlay,
    indexed_command_authorization_root, indexed_effect_authorization_root,
    indexed_mixed_authorization_root, indexed_stage_s1_authorization_root,
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(try_from = "[u64; 17]", into = "[u64; 17]")]
struct Node {
    id: u64,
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
impl From<Node> for [u64; 17] {
    fn from(n: Node) -> Self {
        let mut v = [0; 17];
        v[..9].copy_from_slice(&[
            n.id,
            n.left,
            n.right,
            n.parent,
            n.height,
            n.count,
            n.eligible_count,
            u64::from(n.eligible),
            n.key_bytes,
        ]);
        for (at, digest) in [(9, n.key), (13, n.payload)] {
            for (i, bytes) in digest.chunks_exact(8).enumerate() {
                v[at + i] = u64::from_be_bytes(bytes.try_into().unwrap());
            }
        }
        v
    }
}
impl TryFrom<[u64; 17]> for Node {
    type Error = &'static str;
    fn try_from(v: [u64; 17]) -> std::result::Result<Self, Self::Error> {
        if v[7] > 1 {
            return Err("Effects eligible flag");
        }
        let digest = |at: usize| {
            let mut bytes = [0; 32];
            for i in 0..4 {
                bytes[i * 8..i * 8 + 8].copy_from_slice(&v[at + i].to_be_bytes());
            }
            bytes
        };
        Ok(Self {
            id: v[0],
            left: v[1],
            right: v[2],
            parent: v[3],
            height: v[4],
            count: v[5],
            eligible_count: v[6],
            eligible: v[7] == 1,
            key_bytes: v[8],
            key: digest(9),
            payload: digest(13),
        })
    }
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
        Self {
            root: NONE,
            count: 0,
            next: 0,
        }
    }
}

// Implemented only by the same Effects transaction adapter. All reads, key
// comparisons and writes consume its existing continuous work/IO allowance.
trait EffectsOrderRead {
    fn read(&mut self, id: u64) -> Result<Node>;
    fn compare_nodes(&mut self, a: Node, b: Node) -> Result<Ordering>;
}
trait EffectsOrderStore: EffectsOrderRead {
    fn write(&mut self, id: u64, value: Option<Node>) -> Result<()>;
    fn compare(&mut self, incoming: &[u8], node: Node) -> Result<Ordering>;
}

fn child(io: &mut impl EffectsOrderRead, id: u64, parent: u64) -> Result<Option<Node>> {
    if id == NONE {
        return Ok(None);
    }
    let n = io.read(id)?;
    if n.parent != parent
        || n.height == 0
        || n.height > MAX_PATH as u64
        || n.count == 0
        || n.eligible_count > n.count
    {
        return Err(bad("Effects ordered child"));
    }
    Ok(Some(n))
}
fn refresh(io: &mut impl EffectsOrderRead, id: u64, n: &mut Node) -> Result<i64> {
    let l = child(io, n.left, id)?;
    let r = child(io, n.right, id)?;
    let lh = l.map_or(0, |x| x.height);
    let rh = r.map_or(0, |x| x.height);
    n.height = lh
        .max(rh)
        .checked_add(1)
        .ok_or_else(|| bad("Effects height"))?;
    n.count = l
        .map_or(0, |x| x.count)
        .checked_add(r.map_or(0, |x| x.count))
        .and_then(|v| v.checked_add(1))
        .ok_or_else(|| bad("Effects count"))?;
    n.eligible_count = l
        .map_or(0, |x| x.eligible_count)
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
    if left {
        n.right = middle;
        pivot.left = id;
    } else {
        n.left = middle;
        pivot.right = id;
    }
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
    if delta.abs() > 2 {
        return Err(bad("Effects AVL balance"));
    }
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
    io: &mut impl EffectsOrderStore,
    root: u64,
    parent: u64,
    id: u64,
    value: Node,
    key: &[u8],
    depth: usize,
) -> Result<(u64, bool)> {
    if depth == MAX_PATH {
        return Err(bad("Effects ordered path"));
    }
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

fn remove_min(
    io: &mut impl EffectsOrderStore,
    id: u64,
    parent: u64,
    depth: usize,
) -> Result<(u64, u64, Node)> {
    if depth == MAX_PATH {
        return Err(bad("Effects ordered path"));
    }
    let mut n = child(io, id, parent)?.ok_or_else(|| bad("Effects minimum"))?;
    if n.left == NONE {
        set_parent(io, n.right, parent)?;
        return Ok((n.right, id, n));
    }
    let (next, found, value) = remove_min(io, n.left, id, depth + 1)?;
    n.left = next;
    Ok((balance(io, id, n)?, found, value))
}

fn remove(
    io: &mut impl EffectsOrderStore,
    id: u64,
    parent: u64,
    key: &[u8],
    depth: usize,
) -> Result<(u64, bool)> {
    if id == NONE {
        return Ok((NONE, false));
    }
    if depth == MAX_PATH {
        return Err(bad("Effects ordered path"));
    }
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
enum OrderKind {
    Links,
    Inflight,
    Pending,
}
impl OrderKind {
    fn key(self, id: Option<u64>) -> Vec<u8> {
        let mut k = b"oasis7.effects.order.v1\0".to_vec();
        k.push(match self {
            Self::Links => 0,
            Self::Inflight => 1,
            Self::Pending => 2,
        });
        k.push(u8::from(id.is_some()));
        if let Some(id) = id {
            k.extend(id.to_be_bytes());
        }
        k
    }
    fn anchor(self, id: u64, payload: bool) -> Vec<u8> {
        let mut k = self.key(None);
        *k.last_mut().unwrap() = if payload { 3 } else { 2 };
        k.extend(id.to_be_bytes());
        k
    }
}

enum OrderTarget<'a, 'tx, M> {
    Execution(&'a mut ExecutionTransaction<'tx, M>),
    Bootstrap {
        roots: &'a mut RootSetV1,
        source: &'a M,
    },
}
struct OrderIo<'a, 'tx, 'io, M, R, W, C> {
    target: OrderTarget<'a, 'tx, M>,
    source: &'a R,
    sink: &'a mut W,
    ctx: &'a mut ControlPageContext<'io, C>,
    kind: OrderKind,
    _workspace: MemoryReservation,
}
impl<'a, 'tx, 'io, M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    OrderIo<'a, 'tx, 'io, M, R, W, C>
{
    fn new(
        tx: &'a mut ExecutionTransaction<'tx, M>,
        source: &'a R,
        sink: &'a mut W,
        ctx: &'a mut ControlPageContext<'io, C>,
        kind: OrderKind,
    ) -> Result<Self>
    where
        Self: Sized,
    {
        ctx.check()?;
        if !tx.uses_budget(ctx.memory) {
            return Err(bad("Effects transaction pool"));
        }
        let workspace = ctx.memory.reserve(8192, MemoryClass::Ordinary)?;
        Ok(Self {
            target: OrderTarget::Execution(tx),
            source,
            sink,
            ctx,
            kind,
            _workspace: workspace,
        })
    }
    fn bootstrap(
        roots: &'a mut RootSetV1,
        merkle: &'a M,
        source: &'a R,
        sink: &'a mut W,
        ctx: &'a mut ControlPageContext<'io, C>,
        kind: OrderKind,
    ) -> Result<Self> {
        ctx.check()?;
        if merkle.allocation_class() != Some(MemoryClass::Ordinary)
            || !merkle
                .allocation_budget()
                .is_some_and(|m| m.same_pool(ctx.memory))
        {
            return Err(bad("Effects bootstrap source/pool"));
        }
        let workspace = ctx.memory.reserve(8192, MemoryClass::Ordinary)?;
        Ok(Self {
            target: OrderTarget::Bootstrap {
                roots,
                source: merkle,
            },
            source,
            sink,
            ctx,
            kind,
            _workspace: workspace,
        })
    }
    fn state_read(&mut self, key: &[u8]) -> Result<Option<[u8; 32]>> {
        match &mut self.target {
            OrderTarget::Execution(tx) => {
                writer::state_read(tx, StateNamespaceV1::Effects, key, self.ctx)
            }
            OrderTarget::Bootstrap { roots, source } => reader::lookup(
                roots.state_root(StateNamespaceV1::Effects),
                *source,
                key,
                self.ctx,
            ),
        }
    }
    fn state_write(&mut self, key: &[u8], after: Option<[u8; 32]>) -> Result<()> {
        let before = self.state_read(key)?;
        if before == after {
            return Ok(());
        }
        match &mut self.target {
            OrderTarget::Execution(tx) => {
                tx.write(StateNamespaceV1::Effects, key, after)?;
            }
            OrderTarget::Bootstrap { roots, source } => {
                let delta = reader::build_state_delta(
                    *source,
                    roots.state_root(StateNamespaceV1::Effects).clone(),
                    vec![oasis7_formal_protocol::incremental_state::StateWriteV1 {
                        key: key.to_vec(),
                        before,
                        after,
                    }],
                    2 << 20,
                    self.ctx,
                )?;
                bootstrap::put_delta(delta.delta(), self.sink, self.ctx)?;
                roots
                    .state
                    .iter_mut()
                    .find(|r| r.namespace == StateNamespaceV1::Effects)
                    .ok_or_else(|| bad("Effects namespace"))?
                    .clone_from(&delta.delta().after);
            }
        }
        Ok(())
    }
    fn load<T: serde::de::DeserializeOwned + Serialize>(
        &mut self,
        key: &[u8],
    ) -> Result<Option<T>> {
        let Some(id) = self.state_read(key)? else {
            return Ok(None);
        };
        self.fixed(&id).map(Some)
    }
    fn fixed<T: serde::de::DeserializeOwned + Serialize>(&mut self, id: &[u8; 32]) -> Result<T> {
        let root = reader::root(self.source, id, self.ctx)?;
        let len =
            usize::try_from(root.0.logical_len).map_err(|_| bad("Effects metadata length"))?;
        if len > 512 {
            return Err(bad("Effects fixed metadata"));
        }
        let mut bytes = [0u8; 512];
        reader::range(
            self.source,
            &root,
            0,
            len as u64,
            self.ctx,
            &mut &mut bytes[..len],
        )?;
        self.ctx.preflight(&bytes[..len])?;
        let value = serde_cbor::from_slice(&bytes[..len])?;
        compare(self.ctx, &value, &bytes[..len])?;
        Ok(value)
    }
    fn save<T: Serialize>(&mut self, key: Vec<u8>, value: Option<&T>) -> Result<()> {
        self.state_read(&key)?;
        let id = value
            .map(|v| writer::small(v, self.sink, self.ctx))
            .transpose()?;
        self.state_write(&key, id)?;
        Ok(())
    }
    fn anchor(&mut self, node: Node, payload: bool) -> Result<[u8; 32]> {
        let id = self
            .state_read(&self.kind.anchor(node.id, payload))?
            .ok_or_else(|| bad("missing Effects direct ValueRoot"))?;
        if id != if payload { node.payload } else { node.key } {
            return Err(bad("Effects direct ValueRoot binding"));
        }
        Ok(id)
    }
    fn save_anchor(&mut self, id: u64, payload: bool, value: Option<[u8; 32]>) -> Result<()> {
        let key = self.kind.anchor(id, payload);
        let before = self.state_read(&key)?;
        if before == value {
            return Ok(());
        }
        self.state_write(&key, value)?;
        Ok(())
    }
    fn head(&mut self) -> Result<OrderHead> {
        let h: OrderHead = self
            .load(&self.kind.key(None))?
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
    fn find(&mut self, key: &[u8]) -> Result<Option<Node>> {
        let h = self.head()?;
        let (mut id, mut parent) = (h.root, NONE);
        for _ in 0..MAX_PATH {
            let Some(n) = child(self, id, parent)? else {
                return Ok(None);
            };
            let order = self.compare(key, n)?;
            if order == Ordering::Equal {
                return Ok(Some(n));
            }
            parent = id;
            id = if order == Ordering::Less {
                n.left
            } else {
                n.right
            };
        }
        Err(bad("Effects ordered path"))
    }
    fn put(&mut self, key: &str, payload: [u8; 32], eligible: bool) -> Result<()> {
        let mut h = self.head()?;
        let existing = self.find(key.as_bytes())?;
        if existing.is_none() && h.next == NONE {
            return Err(bad("Effects node ID exhausted"));
        }
        let id = existing.map_or(h.next, |n| n.id);
        let key_root = if let Some(n) = existing {
            self.anchor(n, false)?
        } else {
            writer::small(&key, self.sink, self.ctx)?
        };
        // A digest passed by the internal typed producer is not itself an
        // anchor. Resolve the real descriptor before linking its direct leaf.
        reader::root(self.source, &payload, self.ctx)?;
        let node = Node {
            id,
            left: NONE,
            right: NONE,
            parent: NONE,
            height: 1,
            count: 1,
            eligible_count: u64::from(eligible),
            eligible,
            key: key_root,
            key_bytes: key.len() as u64,
            payload,
        };
        let (root, added) = insert(self, h.root, NONE, id, node, key.as_bytes(), 0)?;
        h.root = root;
        if added {
            h.count = h
                .count
                .checked_add(1)
                .ok_or_else(|| bad("Effects ordered count"))?;
            h.next += 1;
        }
        self.save(self.kind.key(None), Some(&h))
    }
    fn delete(&mut self, key: &str) -> Result<bool> {
        let mut h = self.head()?;
        let (root, removed) = remove(self, h.root, NONE, key.as_bytes(), 0)?;
        h.root = root;
        if removed {
            h.count = h
                .count
                .checked_sub(1)
                .ok_or_else(|| bad("Effects ordered count"))?;
        }
        self.save(self.kind.key(None), Some(&h))?;
        Ok(removed)
    }
    fn key_root(&mut self, n: Node) -> Result<(ValueRootV1, u64)> {
        let id = self.anchor(n, false)?;
        let root = reader::root(self.source, &id, self.ctx)?;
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
        let mut encoded = [0u8; 9];
        reader::range(
            self.source,
            &root,
            0,
            header,
            self.ctx,
            &mut &mut encoded[..header as usize],
        )?;
        let (len, used) = parse_argument(&encoded[..header as usize], 3)?;
        if len != n.key_bytes || used as u64 != header {
            return Err(bad("Effects key encoding"));
        }
        Ok((root, header))
    }
    fn compare_nodes(&mut self, a: Node, b: Node) -> Result<Ordering> {
        let (ar, ah) = self.key_root(a)?;
        let (br, bh) = self.key_root(b)?;
        if matches!(self.kind, OrderKind::Links) && a.key_bytes != b.key_bytes {
            return Ok(a.key_bytes.cmp(&b.key_bytes));
        }
        let mut left = [0u8; 256];
        let mut right = [0u8; 256];
        let mut at = 0;
        let end = a.key_bytes.min(b.key_bytes);
        while at < end {
            let n = (end - at).min(256) as usize;
            self.comparison_work(n * 2)?;
            reader::range(
                self.source,
                &ar,
                ah + at,
                n as u64,
                self.ctx,
                &mut &mut left[..n],
            )?;
            reader::range(
                self.source,
                &br,
                bh + at,
                n as u64,
                self.ctx,
                &mut &mut right[..n],
            )?;
            let order = left[..n].cmp(&right[..n]);
            if order != Ordering::Equal {
                return Ok(order);
            }
            at += n as u64;
        }
        Ok(a.key_bytes.cmp(&b.key_bytes))
    }
    fn first_eligible(&mut self) -> Result<Option<Node>> {
        let head = self.head()?;
        let (mut id, mut parent) = (head.root, NONE);
        for _ in 0..MAX_PATH {
            let Some(n) = child(self, id, parent)? else {
                return Ok(None);
            };
            if n.eligible_count == 0 {
                return Ok(None);
            }
            let l = child(self, n.left, id)?;
            if l.is_some_and(|left| left.eligible_count != 0) {
                parent = id;
                id = n.left;
            } else if n.eligible {
                return Ok(Some(n));
            } else {
                let r =
                    child(self, n.right, id)?.ok_or_else(|| bad("Effects eligibility summary"))?;
                if r.eligible_count == 0 {
                    return Err(bad("Effects eligibility summary"));
                }
                parent = id;
                id = n.right;
            }
        }
        Err(bad("Effects ordered path"))
    }
    fn comparison_work(&mut self, n: usize) -> Result<()> {
        self.ctx.check()?;
        let work = self.ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
        work.bytes_remaining = work
            .bytes_remaining
            .checked_sub(n as u64)
            .ok_or(ValueTreeError::ResourceLimited("Effects key comparison"))?;
        work.visits_remaining = work
            .visits_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("Effects key comparison"))?;
        Ok(())
    }
    // Each edge is descended/popped once; only the bounded path and one prior
    // fixed node survive a callback. SMT/value lookup IO is still fully charged.
    #[cfg(test)]
    fn inorder(&mut self, visit: impl FnMut(&mut Self, Node) -> Result<()>) -> Result<u64> {
        let head = self.head()?;
        inorder(self, head, visit)
    }
}

fn inorder<S: EffectsOrderRead>(
    io: &mut S,
    head: OrderHead,
    mut visit: impl FnMut(&mut S, Node) -> Result<()>,
) -> Result<u64> {
    let mut path = [(NONE, NONE); MAX_PATH];
    let mut depth = 0;
    let (mut id, mut parent) = (head.root, NONE);
    let mut previous = None;
    let mut count = 0u64;
    while id != NONE || depth != 0 {
        while id != NONE {
            if depth == MAX_PATH {
                return Err(bad("Effects ordered path"));
            }
            let n = child(io, id, parent)?.ok_or_else(|| bad("Effects inorder node"))?;
            path[depth] = (id, parent);
            depth += 1;
            parent = id;
            id = n.left;
        }
        depth -= 1;
        let (current, expected_parent) = path[depth];
        let n = child(io, current, expected_parent)?.ok_or_else(|| bad("Effects inorder node"))?;
        let mut measured = n;
        if refresh(io, current, &mut measured)?.abs() > 1
            || measured.height != n.height
            || measured.count != n.count
            || measured.eligible_count != n.eligible_count
        {
            return Err(bad("Effects ordered summary"));
        }
        if let Some(before) = previous
            && io.compare_nodes(before, n)? != Ordering::Less
        {
            return Err(bad("Effects ordered key sequence"));
        }
        count = count
            .checked_add(1)
            .ok_or_else(|| bad("Effects traversal count"))?;
        if count > head.count {
            return Err(bad("Effects traversal count"));
        }
        visit(io, n)?;
        previous = Some(n);
        parent = current;
        id = n.right;
    }
    if count != head.count {
        return Err(bad("Effects traversal count"));
    }
    Ok(count)
}

#[cfg(test)]
#[path = "effects_order_tests.rs"]
mod tests;

impl<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    EffectsOrderRead for OrderIo<'_, '_, '_, M, R, W, C>
{
    fn read(&mut self, id: u64) -> Result<Node> {
        let n: Node = self
            .load(&self.kind.key(Some(id)))?
            .ok_or_else(|| bad("missing Effects node"))?;
        if n.id != id {
            return Err(bad("Effects node ID binding"));
        }
        self.anchor(n, false)?;
        self.anchor(n, true)?;
        Ok(n)
    }
    fn compare_nodes(&mut self, a: Node, b: Node) -> Result<Ordering> {
        OrderIo::compare_nodes(self, a, b)
    }
}

impl<M: MerkleNodeReader, R: ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    EffectsOrderStore for OrderIo<'_, '_, '_, M, R, W, C>
{
    fn write(&mut self, id: u64, value: Option<Node>) -> Result<()> {
        if let Some(n) = value {
            if n.id != id {
                return Err(bad("Effects node ID binding"));
            }
            self.save_anchor(id, false, Some(n.key))?;
            self.save_anchor(id, true, Some(n.payload))?;
        } else {
            self.save_anchor(id, false, None)?;
            self.save_anchor(id, true, None)?;
        }
        self.save(self.kind.key(Some(id)), value.as_ref())
    }
    fn compare(&mut self, incoming: &[u8], node: Node) -> Result<Ordering> {
        // Canonical CBOR text-map order is encoded length, then UTF8 bytes.
        // Inflight intentionally preserves the legacy lexical comparator.
        let (root, header) = self.key_root(node)?;
        if matches!(self.kind, OrderKind::Links) {
            let order = (incoming.len() as u64).cmp(&node.key_bytes);
            if order != Ordering::Equal {
                return Ok(order);
            }
        }
        let mut bytes = [0u8; 256];
        let common = node.key_bytes.min(incoming.len() as u64);
        let mut at = 0u64;
        while at < common {
            let n = (common - at).min(bytes.len() as u64) as usize;
            self.comparison_work(n)?;
            reader::range(
                self.source,
                &root,
                header + at,
                n as u64,
                self.ctx,
                &mut &mut bytes[..n],
            )?;
            let order = incoming[at as usize..at as usize + n].cmp(&bytes[..n]);
            if order != Ordering::Equal {
                return Ok(order);
            }
            at += n as u64;
        }
        Ok((incoming.len() as u64).cmp(&node.key_bytes))
    }
}

#[path = "effects_bootstrap.rs"]
mod owner_bootstrap;
pub use owner_bootstrap::{EffectBootstrapView, EffectOwnerMetadata, bootstrap_indexed_effects};

#[path = "effects_identity.rs"]
mod identity;

#[path = "effects_edit.rs"]
mod operations;
pub use operations::{
    EffectAppendResult, EffectDispatchResult, append_indexed_effect, dispatch_indexed_effect_front,
    read_effect_owner_metadata, read_indexed_effect_receipt_link, remove_indexed_effect_original,
    remove_indexed_effect_receipt_link, remove_indexed_effect_receipt_state,
    write_effect_owner_metadata,
};

#[path = "effects_receipt_data.rs"]
mod receipt_data;
pub use receipt_data::read_indexed_effect_original;

#[path = "effects_command_data.rs"]
mod command_data;
pub use command_data::contains_indexed_effect_reference;
#[path = "effects_command_finalize.rs"]
mod command_finalize;
pub use command_finalize::finalize_indexed_command_effects;

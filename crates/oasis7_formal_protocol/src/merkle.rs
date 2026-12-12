//! Shared fixed-depth sparse Merkle traversal. Codecs own identity and policy;
//! this layer neither grants authority nor decides whether a leaf is mutable.
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;

pub(crate) const DEPTH: usize = 256;

pub(crate) enum Node<L> {
    Branch {
        depth: usize,
        left: String,
        right: String,
    },
    Leaf(L),
}

pub(crate) trait Codec {
    type Leaf: Clone;
    const MAX_NODE_BYTES: usize;
    /// Work-only lengths for the one actual paid Business source. Defaults
    /// preserve the existing generic/state allowance contract.
    fn leaf_work_bytes(_: &Self::Leaf) -> usize {
        Self::MAX_NODE_BYTES
    }
    fn node_work_bytes(_: &Node<Self::Leaf>) -> usize {
        Self::MAX_NODE_BYTES
    }
    fn key(leaf: &Self::Leaf) -> Result<[u8; 32], String>;
    fn encode(node: Node<Self::Leaf>) -> Result<Vec<u8>, String>;
    fn decode(bytes: &[u8]) -> Result<Node<Self::Leaf>, String>;
}

/// Sources must reserve and bound allocation before loading canonical bytes.
/// Every read is also checked against the bound and its content digest here.
pub trait MerkleNodeReader {
    /// The carrier can keep a reservation/reader lease alive through decoding.
    /// Legacy adapters may continue returning their original owned Vec.
    type Node: AsRef<[u8]>;
    /// Concrete charged readers expose their class for phase-specific admission.
    fn allocation_class(&self) -> Option<oasis7_proto::memory_budget::MemoryClass> {
        None
    }
    /// Concrete IWS stores expose their exact pool for producer admission.
    /// Legacy sources retain their caller-owned workspace contract.
    fn allocation_budget(&self) -> Option<&oasis7_proto::memory_budget::MemoryBudget> {
        None
    }
    fn read_node(&self, digest: &str, max_bytes: usize) -> Result<Option<Self::Node>, String>;
}

/// Operation charging/cancellation only. The hook cannot select roots, bytes,
/// predicates or child paths, and is absent on all legacy entrypoints.
pub(crate) type WorkMeter<'m> = dyn Fn(usize) -> Result<(), String> + 'm;
fn charge(meter: Option<&WorkMeter<'_>>, bytes: usize) -> Result<(), String> {
    if let Some(meter) = meter {
        meter(bytes)?;
    }
    Ok(())
}
pub(crate) struct Updater<'a, C: Codec, R> {
    reader: &'a R,
    pub(crate) pending: BTreeMap<String, Vec<u8>>,
    parent_nodes: Option<BTreeSet<String>>,
    empty: &'a [String],
    pending_bytes: usize,
    max_pending_bytes: usize,
    codec: PhantomData<C>,
    meter: Option<&'a WorkMeter<'a>>,
    actual_paid_business_source: bool,
}

impl<'a, C: Codec, R: MerkleNodeReader> Updater<'a, C, R> {
    pub(crate) fn new(reader: &'a R, empty: &'a [String], max_pending_bytes: usize) -> Self {
        Self {
            reader,
            empty,
            pending: BTreeMap::new(),
            parent_nodes: None,
            pending_bytes: 0,
            max_pending_bytes,
            codec: PhantomData,
            meter: None,
            actual_paid_business_source: false,
        }
    }

    pub(crate) fn with_meter(mut self, meter: Option<&'a WorkMeter<'a>>) -> Self {
        self.meter = meter;
        self
    }
    /// Private fixed Business adapter only. Its reader performs actual IO
    /// admission on the same Common before returning bytes. This controls
    /// resource accounting, never hash/depth/key or source qualification.
    pub(crate) fn with_paid_source_meter(mut self, meter: &'a WorkMeter<'a>) -> Self {
        self.meter = Some(meter);
        self.actual_paid_business_source = true;
        self
    }
    fn leaf_work(&self, leaf: &C::Leaf) -> usize {
        if self.actual_paid_business_source {
            C::leaf_work_bytes(leaf)
        } else {
            C::MAX_NODE_BYTES
        }
    }
    fn pay(&self, bytes: usize) -> Result<(), String> {
        charge(self.meter, bytes)
    }
    /// Only final-new-node construction needs this set. Point readers and the
    /// historical business v1 writer must not pay for tracking old paths.
    pub(crate) fn track_parent_nodes(mut self) -> Self {
        self.parent_nodes = Some(BTreeSet::new());
        self
    }

    fn read(&mut self, digest: &str, depth: usize) -> Result<Option<Node<C::Leaf>>, String> {
        self.pay(digest.len())?;
        if digest == self.empty[depth] {
            return Ok(None);
        }
        self.pay(
            digest
                .len()
                .saturating_mul(11)
                .saturating_mul((self.pending.len() + 1).ilog2() as usize + 1),
        )?;
        if let Some(bytes) = self.pending.get(digest) {
            charge(self.meter, bytes.len())?;
            Self::decode(bytes, digest, depth, self.meter)
        } else {
            self.pay(digest.len())?;
            // Conservatively prepay the complete bounded source attempt before
            // reader IO; actual bytes below pay subsequent hash/parse work.
            self.pay(if self.actual_paid_business_source {
                0
            } else {
                C::MAX_NODE_BYTES
            })?;
            let bytes = self
                .reader
                .read_node(digest, C::MAX_NODE_BYTES)?
                .ok_or("Merkle path node missing")?;
            charge(self.meter, bytes.as_ref().len())?;
            if let Some(parent) = &self.parent_nodes {
                self.pay(
                    digest
                        .len()
                        .saturating_mul(11)
                        .saturating_mul((parent.len() + 1).ilog2() as usize + 1),
                )?;
            }
            if let Some(parent) = &mut self.parent_nodes
                && !parent.contains(digest)
            {
                charge(self.meter, digest.len())?;
                parent.insert(digest.to_owned());
            }
            Self::decode(bytes.as_ref(), digest, depth, self.meter)
        }
    }

    fn decode(
        bytes: &[u8],
        digest: &str,
        depth: usize,
        meter: Option<&WorkMeter<'_>>,
    ) -> Result<Option<Node<C::Leaf>>, String> {
        if bytes.len() > C::MAX_NODE_BYTES {
            return Err("Merkle source node byte bound".into());
        }
        charge(meter, bytes.len() + 64)?;
        if blake3::hash(bytes).to_hex().as_str() != digest {
            return Err("Merkle node content hash mismatch".into());
        }
        charge(meter, bytes.len())?;
        let node = C::decode(bytes)?;
        match &node {
            Node::Branch { depth: stored, .. } if *stored == depth && depth < DEPTH => {}
            Node::Leaf(_) if depth == DEPTH => {}
            _ => return Err("Merkle node at wrong depth".into()),
        }
        Ok(Some(node))
    }

    /// Complete fixed-root scan. The caller admits bounded DFS metadata and
    /// governs source reads and visitor work. No growing visited/node map.
    pub(crate) fn visit_leaves<E>(
        &mut self,
        root: &str,
        visit: impl FnMut(&C::Leaf) -> Result<(), E>,
    ) -> Result<u64, VisitError<E>> {
        self.visit_key_range(root, &[0; 32], &[255; 32], visit)
    }
    /// Only the opt-in paid State walk pays the additional DFS charges.
    pub(crate) fn visit_leaves_paid<E>(
        &mut self,
        root: &str,
        visit: impl FnMut(&C::Leaf) -> Result<(), E>,
    ) -> Result<u64, VisitError<E>> {
        if self.meter.is_none() {
            return Err(VisitError::Tree("paid Merkle walk requires work".into()));
        }
        self.visit_key_range_using(root, &[0; 32], &[255; 32], visit, true)
    }

    /// Inclusive authenticated key range. Prune by the path prefix before
    /// reading a child; a missing requested node remains an error. The caller
    /// admits DFS/visitor memory and governs IO/work, as for a full scan.
    pub(crate) fn visit_key_range<E>(
        &mut self,
        root: &str,
        lower: &[u8; 32],
        upper: &[u8; 32],
        visit: impl FnMut(&C::Leaf) -> Result<(), E>,
    ) -> Result<u64, VisitError<E>> {
        self.visit_key_range_using(root, lower, upper, visit, false)
    }

    fn visit_key_range_using<E>(
        &mut self,
        root: &str,
        lower: &[u8; 32],
        upper: &[u8; 32],
        mut visit: impl FnMut(&C::Leaf) -> Result<(), E>,
        paid_walk: bool,
    ) -> Result<u64, VisitError<E>> {
        if lower > upper {
            return Err(VisitError::Tree("Merkle range boundaries".into()));
        }
        type PathFrame = (String, usize, [u8; 32]);
        let dfs_work = |meter, bytes| charge(meter, bytes).map_err(VisitError::Tree);
        let dfs_meter = if paid_walk { self.meter } else { None };
        dfs_work(
            dfs_meter,
            root.len() + (DEPTH + 1) * std::mem::size_of::<PathFrame>(),
        )?;
        let mut stack: Vec<PathFrame> = Vec::with_capacity(DEPTH + 1);
        stack.push((root.to_owned(), 0usize, [0u8; 32]));
        let mut count = 0u64;
        while let Some((id, depth, path)) = stack.pop() {
            dfs_work(dfs_meter, id.len() + 3 * 32)?;
            let mut last = path;
            let byte = depth / 8;
            if byte < 32 {
                last[byte] |= 255 >> (depth % 8);
                last[byte + 1..].fill(255);
            }
            if &path > upper || &last < lower {
                continue;
            }
            let Some(node) = self.read(&id, depth).map_err(VisitError::Tree)? else {
                continue;
            };
            match node {
                Node::Branch { left, right, .. } => {
                    dfs_work(dfs_meter, 2 * std::mem::size_of::<PathFrame>())?;
                    let mut right_path = path;
                    right_path[depth / 8] |= 0x80 >> (depth % 8);
                    stack.push((right, depth + 1, right_path));
                    stack.push((left, depth + 1, path));
                }
                Node::Leaf(leaf) => {
                    dfs_work(dfs_meter, self.leaf_work(&leaf))?;
                    if C::key(&leaf).map_err(VisitError::Tree)? != path {
                        return Err(VisitError::Tree("Merkle scan key/path mismatch".into()));
                    }
                    visit(&leaf).map_err(VisitError::Visitor)?;
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| VisitError::Tree("Merkle scan leaf overflow".into()))?;
                }
            }
        }
        Ok(count)
    }

    pub(crate) fn lookup(&mut self, root: &str, key: &[u8; 32]) -> Result<Option<C::Leaf>, String> {
        self.pay(root.len())?;
        let mut current = root.to_owned();
        for depth in 0..=DEPTH {
            let Some(node) = self.read(&current, depth)? else {
                return Ok(None);
            };
            match node {
                Node::Branch { left, right, .. } => {
                    current = if key_bit(key, depth) { right } else { left };
                }
                Node::Leaf(leaf) => {
                    self.pay(self.leaf_work(&leaf))?;
                    if C::key(&leaf)? != *key {
                        return Err("Merkle key digest collision".into());
                    }
                    return Ok(Some(leaf));
                }
            }
        }
        Err("Merkle path depth".into())
    }

    pub(crate) fn insert(
        &mut self,
        root: &str,
        depth: usize,
        leaf: &C::Leaf,
    ) -> Result<(String, bool), String> {
        self.pay(self.leaf_work(leaf))?;
        let key = C::key(leaf)?;
        let (root, old) = self.replace(root, depth, &key, Some(leaf))?;
        Ok((root, old.is_none()))
    }

    /// Empty subtrees collapse to codec-defined sentinels; no sentinel objects
    /// are persisted. The 256-level update path stays on the heap.
    pub(crate) fn replace(
        &mut self,
        root: &str,
        depth: usize,
        key: &[u8; 32],
        leaf: Option<&C::Leaf>,
    ) -> Result<(String, Option<C::Leaf>), String> {
        self.pay(if self.actual_paid_business_source {
            leaf.map_or(0, C::leaf_work_bytes)
        } else {
            C::MAX_NODE_BYTES
        })?;
        if depth > DEPTH || leaf.is_some_and(|leaf| C::key(leaf).ok().as_ref() != Some(key)) {
            return Err("Merkle replacement key/depth".into());
        }
        self.pay(root.len())?;
        let mut current = root.to_owned();
        self.pay(
            (DEPTH - depth).saturating_mul(std::mem::size_of::<(usize, String, String, bool)>()),
        )?;
        let mut path = Vec::with_capacity(DEPTH - depth);
        for level in depth..DEPTH {
            self.pay(3 * 64)?;
            let (left, right) = match self.read(&current, level)? {
                Some(Node::Branch { left, right, .. }) => (left, right),
                None => (self.empty[level + 1].clone(), self.empty[level + 1].clone()),
                _ => return Err("Merkle leaf before terminal depth".into()),
            };
            let right_selected = key_bit(key, level);
            current = if right_selected {
                right.clone()
            } else {
                left.clone()
            };
            path.push((level, left, right, right_selected));
        }
        self.pay(if self.actual_paid_business_source {
            64
        } else {
            C::MAX_NODE_BYTES
        })?;
        let old = match self.read(&current, DEPTH)? {
            Some(Node::Leaf(old)) if C::key(&old)? == *key => Some(old),
            None => None,
            _ => return Err("Merkle replacement leaf mismatch".into()),
        };
        let mut digest = match leaf {
            Some(leaf) => {
                self.pay(self.leaf_work(leaf))?;
                self.store(Node::Leaf(leaf.clone()))?
            }
            None => self.empty[DEPTH].clone(),
        };
        for (level, mut left, mut right, right_selected) in path.into_iter().rev() {
            if right_selected {
                right = digest;
            } else {
                left = digest;
            }
            digest = if left == self.empty[level + 1] && right == self.empty[level + 1] {
                self.empty[level].clone()
            } else {
                self.store(Node::Branch {
                    depth: level,
                    left,
                    right,
                })?
            };
        }
        Ok((digest, old))
    }

    fn store(&mut self, node: Node<C::Leaf>) -> Result<String, String> {
        self.pay(if self.actual_paid_business_source {
            C::node_work_bytes(&node)
        } else {
            C::MAX_NODE_BYTES
        })?;
        let bytes = C::encode(node)?;
        self.pay(bytes.len() + 64)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        self.pay(
            digest
                .len()
                .saturating_mul(11)
                .saturating_mul((self.pending.len() + 1).ilog2() as usize + 1),
        )?;
        if !self.pending.contains_key(&digest) {
            let next = self
                .pending_bytes
                .checked_add(bytes.len())
                .filter(|total| *total <= self.max_pending_bytes)
                .ok_or("ResourceLimited: Merkle transaction pending bytes")?;
            self.pay(digest.len() + bytes.len())?;
            self.pending.insert(digest.clone(), bytes);
            self.pending_bytes = next;
        }
        Ok(digest)
    }

    /// Emit only final reachable nodes absent from the authenticated parent
    /// paths. Unrelated CAS hits must never affect a deterministic delta.
    pub(crate) fn final_writes(&self, root: &str) -> Result<BTreeMap<String, Vec<u8>>, String> {
        let parent_nodes = self
            .parent_nodes
            .as_ref()
            .ok_or("Merkle parent tracking not enabled")?;
        let mut result: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        self.pay(root.len() + std::mem::size_of::<(String, usize)>())?;
        let mut stack = vec![(root.to_owned(), 0)];
        while let Some((digest, depth)) = stack.pop() {
            self.pay(digest.len().saturating_mul(11).saturating_mul(
                (parent_nodes.len() + 1).ilog2() as usize
                    + (self.pending.len() + 1).ilog2() as usize
                    + (result.len() + 1).ilog2() as usize
                    + 3,
            ))?;
            if digest == self.empty[depth] || parent_nodes.contains(&digest) {
                continue;
            }
            let Some(bytes) = self.pending.get(&digest) else {
                continue;
            };
            if result.contains_key(&digest) {
                continue;
            }
            self.pay(bytes.len())?;
            match C::decode(bytes)? {
                Node::Branch {
                    depth: stored,
                    left,
                    right,
                } if stored == depth && depth < DEPTH => {
                    stack.push((left, depth + 1));
                    stack.push((right, depth + 1));
                }
                Node::Leaf(_) if depth == DEPTH => {}
                _ => return Err("Merkle final node depth".into()),
            }
            self.pay(bytes.len())?;
            result.insert(digest, bytes.clone());
        }
        Ok(result)
    }
}

fn key_bit(key: &[u8; 32], depth: usize) -> bool {
    key[depth / 8] & (0x80 >> (depth % 8)) != 0
}

pub(crate) fn build_empty_hashes<C: Codec>(empty_leaf: &[u8]) -> Result<Vec<String>, String> {
    build_empty_hashes_with_meter::<C>(empty_leaf, None)
}
pub(crate) fn build_empty_hashes_with_meter<C: Codec>(
    empty_leaf: &[u8],
    meter: Option<&WorkMeter<'_>>,
) -> Result<Vec<String>, String> {
    charge(
        meter,
        (DEPTH + 1) * std::mem::size_of::<String>() + empty_leaf.len(),
    )?;
    let mut hashes = vec![String::new(); DEPTH + 1];
    hashes[DEPTH] = blake3::hash(empty_leaf).to_hex().to_string();
    for depth in (0..DEPTH).rev() {
        charge(meter, C::MAX_NODE_BYTES + 3 * 64)?;
        hashes[depth] = blake3::hash(&C::encode(Node::Branch {
            depth,
            left: hashes[depth + 1].clone(),
            right: hashes[depth + 1].clone(),
        })?)
        .to_hex()
        .to_string();
    }
    Ok(hashes)
}

#[derive(Debug)]
pub(crate) enum VisitError<E> {
    Tree(String),
    Visitor(E),
}

#[cfg(test)]
#[path = "merkle_range_tests.rs"]
mod range_tests;
#[cfg(test)]
mod pre_read_work_tests {
    use super::*;
    use std::cell::Cell;
    struct TestCodec;
    impl Codec for TestCodec {
        type Leaf = [u8; 32];
        const MAX_NODE_BYTES: usize = 67;
        fn key(v: &Self::Leaf) -> Result<[u8; 32], String> {
            Ok(*v)
        }
        fn encode(_: Node<Self::Leaf>) -> Result<Vec<u8>, String> {
            Err("not reached".into())
        }
        fn decode(_: &[u8]) -> Result<Node<Self::Leaf>, String> {
            Err("not reached".into())
        }
    }
    struct Source(Cell<usize>);
    impl MerkleNodeReader for Source {
        type Node = Vec<u8>;
        fn read_node(&self, _: &str, _: usize) -> Result<Option<Vec<u8>>, String> {
            self.0.set(self.0.get() + 1);
            Err("physical read must not happen".into())
        }
    }
    #[test]
    fn insufficient_attempt_allowance_rejects_before_external_read() {
        let source = Source(Cell::new(0));
        let empty = vec!["0".repeat(64); DEPTH + 1];
        let attempts = Cell::new(0);
        let meter = |n| {
            if n == TestCodec::MAX_NODE_BYTES {
                attempts.set(attempts.get() + 1);
                Err("pre-read budget".into())
            } else {
                Ok(())
            }
        };
        let mut updater = Updater::<TestCodec, _>::new(&source, &empty, 0).with_meter(Some(&meter));
        assert_eq!(
            updater.lookup(&"1".repeat(64), &[0; 32]).unwrap_err(),
            "pre-read budget"
        );
        assert_eq!(source.0.get(), 0);
        assert_eq!(attempts.get(), 1);
    }
}

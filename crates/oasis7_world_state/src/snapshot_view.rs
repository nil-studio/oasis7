//! Immutable IWS root and page-source retention for asynchronous checkpoints.
//! The source must retain all pages reachable from these roots for its lifetime.
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, RootSetV1};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::ValueNodeReader;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use std::sync::Arc;

// dark: #8601
#[path = "snapshot_checkpoint_namespace_prefix.rs"]
mod checkpoint_namespace_prefix;
pub use checkpoint_namespace_prefix::{CheckpointNamespacePrefix, CheckpointNamespacePrefixWork};

enum SnapshotRoots {
    Hot(Arc<RootSetV1>),
    Bounded(Arc<ReservedValue<RootSetV1>>),
}

pub struct SnapshotView<R> {
    roots: SnapshotRoots,
    source: Arc<R>,
    // The final opaque owner outlives both preceding field references. Its
    // data is dropped before its unique reservation, including on final Clone.
    _root_owner: Option<Arc<ReservedValue<RootSetV1>>>,
}
impl<R> Clone for SnapshotView<R> {
    fn clone(&self) -> Self {
        Self {
            roots: match &self.roots {
                SnapshotRoots::Hot(roots) => SnapshotRoots::Hot(Arc::clone(roots)),
                SnapshotRoots::Bounded(roots) => SnapshotRoots::Bounded(Arc::clone(roots)),
            },
            source: Arc::clone(&self.source),
            _root_owner: self._root_owner.as_ref().map(Arc::clone),
        }
    }
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    /// The owner supplies a pinned immutable source, never a mutable live cache.
    pub fn new(roots: Arc<RootSetV1>, source: Arc<R>) -> Result<Self, ExecutionError> {
        roots.validate()?;
        Ok(Self {
            roots: SnapshotRoots::Hot(roots),
            source,
            _root_owner: None,
        })
    }
    /// Capture already paid immutable root DATA. The opaque owner binds one
    /// reservation to this exact root; it is never a caller-supplied heap claim
    /// or execution/GC qualification. The source must retain its page closure.
    pub fn new_bounded<C: FnMut() -> bool>(
        roots: Arc<ReservedValue<RootSetV1>>,
        source: Arc<R>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, ControlPageError> {
        ctx.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if source.allocation_class() != Some(MemoryClass::Ordinary)
                || !source
                    .allocation_budget()
                    .is_some_and(|pool| pool.same_pool(ctx.memory_budget()))
                || !roots.uses_budget(ctx.memory_budget())
            {
                return Err(ControlPageError::Execution(ExecutionError::Invalid(
                    "snapshot root/source pool",
                )));
            }
            // ArcInner's two counters plus alignment allowance, the complete
            // ReservedValue (including reservation), and actual child capacities.
            let mut bytes = std::mem::size_of::<ReservedValue<RootSetV1>>()
                .checked_add(2 * std::mem::size_of::<usize>())
                .and_then(|n| n.checked_add(std::mem::align_of::<ReservedValue<RootSetV1>>() - 1))
                .and_then(|n| n.checked_add(roots.world_id.capacity()))
                .ok_or(ControlPageError::Execution(ExecutionError::Invalid(
                    "snapshot root metadata overflow",
                )))?;
            for root in &roots.state {
                bytes = bytes.checked_add(root.node_root.capacity()).ok_or(
                    ControlPageError::Execution(ExecutionError::Invalid(
                        "snapshot root metadata overflow",
                    )),
                )?;
            }
            if roots.reserved_bytes() < bytes {
                return Err(ControlPageError::Execution(ExecutionError::Invalid(
                    "snapshot root metadata charge",
                )));
            }
            ctx.root_digest(&roots)?;
            Ok(Self {
                roots: SnapshotRoots::Bounded(Arc::clone(&roots)),
                source,
                _root_owner: Some(roots),
            })
        })
    }
    pub fn roots(&self) -> &RootSetV1 {
        match &self.roots {
            SnapshotRoots::Hot(roots) => roots,
            SnapshotRoots::Bounded(roots) => roots,
        }
    }
    pub fn source(&self) -> &R {
        &self.source
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
    struct EmptyPages;
    impl MerkleNodeReader for EmptyPages {
        type Node = Vec<u8>;
        fn read_node(&self, _: &str, _: usize) -> Result<Option<Vec<u8>>, String> {
            Ok(None)
        }
    }
    impl ValueNodeReader for EmptyPages {
        fn read_node(
            &self,
            _: &[u8; 32],
            _: usize,
            _: &MemoryBudget,
            _: MemoryClass,
        ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
            panic!("snapshot capture must not read pages")
        }
    }
    #[test]
    fn snapshot_clones_pin_the_same_iws_root_and_source() {
        let mut roots = Arc::new(RootSetV1::empty("snapshot".into(), [0; 32]).unwrap());
        let source = Arc::new(EmptyPages);
        let view = SnapshotView::new(roots.clone(), source.clone()).unwrap();
        let fork = view.clone();
        Arc::make_mut(&mut roots).simulation_tick = 99;
        assert_eq!(fork.roots().simulation_tick, 0);
        let (SnapshotRoots::Hot(left), SnapshotRoots::Hot(right)) = (&view.roots, &fork.roots)
        else {
            panic!("legacy constructor must keep its original root owner");
        };
        assert!(Arc::ptr_eq(left, right));
        assert_eq!(Arc::strong_count(&source), 3);
        drop(view);
        assert_eq!(fork.roots().world_id, "snapshot");
    }
}

#[cfg(test)]
#[path = "snapshot_view_bounded_tests.rs"]
mod bounded_tests;

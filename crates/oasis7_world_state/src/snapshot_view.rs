//! Immutable IWS root and page-source retention for asynchronous checkpoints.
//! The source must retain all pages reachable from these roots for its lifetime.
use oasis7_formal_protocol::incremental_execution::{ExecutionError, RootSetV1};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::ValueNodeReader;
use std::sync::Arc;

pub struct SnapshotView<R> {
    roots: Arc<RootSetV1>,
    source: Arc<R>,
}
impl<R> Clone for SnapshotView<R> {
    fn clone(&self) -> Self {
        Self {
            roots: Arc::clone(&self.roots),
            source: Arc::clone(&self.source),
        }
    }
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    /// The owner supplies a pinned immutable source, never a mutable live cache.
    pub fn new(roots: Arc<RootSetV1>, source: Arc<R>) -> Result<Self, ExecutionError> {
        roots.validate()?;
        Ok(Self { roots, source })
    }
    pub fn roots(&self) -> &RootSetV1 {
        &self.roots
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
        assert!(Arc::ptr_eq(&view.roots, &fork.roots));
        assert_eq!(Arc::strong_count(&source), 3);
        drop(view);
        assert_eq!(fork.roots().world_id, "snapshot");
    }
}

use super::*;
use oasis7_distfs_incremental::incremental_page_store::PageStoreError;
#[path = "incremental_missing_child_harness.rs"]
mod missing_harness;
use missing_harness::{MissingChildCase, run_missing_typed_child_case};

struct FactoryAuthorityMissingCase;

impl MissingChildCase for FactoryAuthorityMissingCase {
    fn seed_and_inspect(
        &self,
        store: &IncrementalPageStore,
        memory: &MemoryBudget,
    ) -> (RootSetV1, String) {
        let top = seed(&source(), store, memory);
        let mut roots = RootSetV1::empty("factory-missing-child".into(), [0x83; 32]).unwrap();
        roots.state[0] = top;
        let qualification = malformed::raw(store, memory, &roots).unwrap();
        assert_eq!(qualification.record_counts(), [1, 3]);
        let (_, _, child) = malformed::original_child(store, memory, &roots);
        (roots, child.node_root.clone())
    }

    fn qualify_recovery<M, R, F>(
        &self,
        roots: &RootSetV1,
        memory: &MemoryBudget,
        state: &M,
        values: &R,
        mut take_read_error: F,
    ) -> Result<(), ValueTreeError>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        F: FnMut() -> Option<PageStoreError>,
    {
        qualify_factory_authority_family_v1(
            roots,
            &mut WorldFieldReadContextV1 {
                root: &roots.state[0],
                state,
                values: ValueReadContext {
                    source: values,
                    memory,
                    class: MemoryClass::Recovery,
                    io: &mut logical(),
                },
                key_work: &mut SemanticKeyBudget {
                    bytes_remaining: 16 << 20,
                },
                semantic_bytes: 4096,
                record_bytes: 8192,
                take_state_error: || take_read_error().map(super::state_error),
                cancelled: || false,
            },
            &mut super::scan(),
            &mut super::scan(),
            &mut 100_000,
            4096,
        )
        .map(|_| ())
    }
}

#[test]
fn generic_complete_top_roots_do_not_prove_missing_typed_child() {
    run_missing_typed_child_case(&FactoryAuthorityMissingCase, 8);
}

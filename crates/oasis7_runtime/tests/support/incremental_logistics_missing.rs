use super::*;
use oasis7_distfs_incremental::incremental_page_store::PageStoreError;
#[path = "incremental_missing_child_harness.rs"]
mod missing_harness;
use missing_harness::{MissingChildCase, run_missing_typed_child_case};

struct LogisticsMissingCase;

impl MissingChildCase for LogisticsMissingCase {
    fn seed_and_inspect(
        &self,
        store: &IncrementalPageStore,
        memory: &MemoryBudget,
    ) -> (RootSetV1, String) {
        let roots = seed(store, memory, &source());
        let qualification = qualify(store, memory, &roots, MemoryClass::Ordinary);
        assert_eq!(qualification.record_counts(), [1, 2]);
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
        qualify_logistics_family_v1(
            roots,
            &mut LogisticsFamilyReadContextV1 {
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
                max_payload_bytes: 4096,
                outer_scan: &mut StateScanBudget {
                    nodes_remaining: 1_000_000,
                    read_bytes_remaining: 256 << 20,
                    leaves_remaining: 10_000,
                },
                take_state_error: || {
                    take_read_error()
                        .map(|_| ValueTreeError::Invalid("logistics missing child state"))
                },
                cancelled: || false,
            },
            &mut work(),
        )
        .map(|_| ())
    }
}

pub(super) fn generic_complete_top_roots_do_not_prove_missing_typed_child() {
    run_missing_typed_child_case(&LogisticsMissingCase, 7);
}

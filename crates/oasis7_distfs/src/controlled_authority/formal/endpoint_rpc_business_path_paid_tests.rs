use super::*;
use crate::controlled_authority::formal::endpoint::tests::with_minimum_history_fixture;
use oasis7_formal_protocol::controlled_authority::formal::business_index::{
    BusinessIndexDeltaV1, BusinessIndexLeafKindV1, BusinessIndexLeafV1, BusinessIndexRootV1,
    metadata_key_digest,
};
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn physically_owned_paid_index_path_preserves_exact_root_and_caller_fees() {
    with_minimum_history_fixture(|endpoint, minimum| {
        // Build a real immutable 257-node sparse path in the production Store.
        let key = "07".repeat(32);
        let mut updates = vec![
            BusinessIndexLeafV1 {
                key_digest: metadata_key_digest(),
                kind: BusinessIndexLeafKindV1::CommitMetadata,
                canonical_value: vec![1],
            },
            BusinessIndexLeafV1 {
                key_digest: key.clone(),
                kind: BusinessIndexLeafKindV1::Outcome,
                canonical_value: vec![2, 3],
            },
        ];
        updates.sort_by(|a, b| a.key_digest.cmp(&b.key_digest));
        let delta = BusinessIndexDeltaV1::build(
            BusinessIndexRootV1::empty().unwrap(),
            updates,
            &endpoint.store,
        )
        .unwrap();
        endpoint.store.persist_business_nodes(&delta.node_writes).unwrap();
        let root = delta.new;

        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let work = FormalArchiveReadWorkV1::new(5_000_000, 128 << 20).unwrap();
        let before = work.remaining_read_bytes();
        let owner = endpoint
            .sign_formal_rpc_read_response(
                "21".repeat(32),
                "22".repeat(32),
                minimum.clone(),
                &Command::BusinessIndexPath {
                    root: root.clone(),
                    key_digest: key.clone(),
                },
                Some(RpcReadBudget::new(&memory, &work, &mut || false)),
            )
            .unwrap();
        let response = owner.response();
        let Ok(Value::BusinessIndexPath(path)) = &response.body.result else {
            panic!("the real signed RPC must return the path");
        };
        assert_eq!(path.nodes.len(), BUSINESS_INDEX_DEPTH + 1);
        let leaf = path.verify(&root, &key).unwrap().unwrap();
        assert_eq!(leaf.canonical_value, vec![2, 3]);
        assert!(memory.used() > 0, "originals and copy charges remain live");
        assert!(work.remaining_read_bytes() < before);
        drop(owner);
        assert_eq!(memory.used(), 0, "all original/copy fees released");

        let tiny = FormalArchiveReadWorkV1::new(100, 0).unwrap();
        let mut no_cancel = || false;
        let error = paid_business_index_path(
            &endpoint.store,
            &root,
            &key,
            &mut RpcReadBudget::new(&memory, &tiny, &mut no_cancel),
        )
        .err()
        .expect("the physical path must not bypass the continuing meter");
        assert!(matches!(error, FormalError::Invalid(_) | FormalError::Io(_)));
        assert_eq!(memory.used(), 0);

        let mut cancelled = || true;
        assert!(
            paid_business_index_path(
                &endpoint.store,
                &root,
                &key,
                &mut RpcReadBudget::new(&memory, &work, &mut cancelled),
            )
            .is_err()
        );
        assert_eq!(memory.used(), 0);
    });
}

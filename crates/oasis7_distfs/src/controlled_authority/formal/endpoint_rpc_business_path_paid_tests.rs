use super::*;
use crate::controlled_authority::formal::endpoint::tests::with_minimum_history_fixture;
use oasis7_formal_protocol::controlled_authority::formal::business_index::{
    BusinessIndexDeltaV1, BusinessIndexLeafKindV1, BusinessIndexLeafV1, BusinessIndexRootV1,
    metadata_key_digest,
};
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn canonical_empty_business_path_requires_prepaid_sentinel_workspace() {
    with_minimum_history_fixture(|endpoint, _| {
        let root = BusinessIndexRootV1::empty().unwrap();
        let key = "07".repeat(32);
        let headers = paid_path_header_allocation().unwrap();
        let work = FormalArchiveReadWorkV1::new(2_000_000, 128 << 20).unwrap();

        // No physical nodes are present; nevertheless the canonical get and
        // verify walks both allocate empty-hash tables. The caller must admit
        // that workspace before even the first root lookup.
        let insufficient = MemoryBudget::new(headers - 1, 0).unwrap();
        let before = work.remaining_steps();
        let error = paid_business_index_path(
            &endpoint.store,
            &root,
            &key,
            &mut RpcReadBudget::new(&insufficient, &work, &mut || false),
        )
        .err()
        .expect("the sentinel-table workspace must be prepaid");
        assert!(matches!(error, FormalError::Invalid(_)));
        assert!(work.remaining_steps() < before);
        assert_eq!(insufficient.used(), 0);

        // Sufficient memory alone must not bypass the two sentinel copies.
        let exact = MemoryBudget::new(headers, 0).unwrap();
        for short_work in [
            FormalArchiveReadWorkV1::new(1, 128 << 20).unwrap(),
            FormalArchiveReadWorkV1::new(2_000_000, 128).unwrap(),
        ] {
            assert_rpc_business_path_paid_err(
                &paid_business_index_path(
                    &endpoint.store,
                    &root,
                    &key,
                    &mut RpcReadBudget::new(&exact, &short_work, &mut || false),
                ),
                "paid_business_index_path( &endpoint.store, &root, &key, &mut RpcReadB...",
            );
            assert_eq!(exact.used(), 0);
        }
        let (path, retained) = paid_business_index_path(
            &endpoint.store,
            &root,
            &key,
            &mut RpcReadBudget::new(&exact, &work, &mut || false),
        )
        .unwrap();
        assert!(path.nodes.is_empty());
        assert_eq!(exact.used(), headers);
        drop(path);
        drop(retained);
        assert_eq!(exact.used(), 0);
    });
}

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
        endpoint
            .store
            .persist_business_nodes(&delta.node_writes)
            .unwrap();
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

        // Physically read this same 257-node path with a separate caller Work
        // to measure the successful complete source + both canonical walks.
        // One byte less cannot silently execute the second legacy verify:
        // physical reads, decode, re-encode and path copies are all prepaid.
        let full = FormalArchiveReadWorkV1::new(5_000_000, 128 << 20).unwrap();
        let full_before = full.remaining_read_bytes();
        let (qualified_path, fee) = paid_business_index_path(
            &endpoint.store,
            &root,
            &key,
            &mut RpcReadBudget::new(&memory, &full, &mut || false),
        )
        .unwrap();
        assert_eq!(qualified_path.nodes.len(), BUSINESS_INDEX_DEPTH + 1);
        drop(qualified_path);
        drop(fee);
        assert_eq!(memory.used(), 0);
        let paid_bytes = full_before - full.remaining_read_bytes();
        assert!(paid_bytes > 1);
        let short = FormalArchiveReadWorkV1::new(5_000_000, paid_bytes - 1).unwrap();
        let rejected = paid_business_index_path(
            &endpoint.store,
            &root,
            &key,
            &mut RpcReadBudget::new(&memory, &short, &mut || false),
        )
        .err()
        .expect("the second canonical path traversal must be paid");
        assert!(matches!(
            rejected,
            FormalError::Invalid(_) | FormalError::Io(_)
        ));
        assert!(short.remaining_read_bytes() < paid_bytes - 1);
        assert_eq!(memory.used(), 0);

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
        assert!(matches!(
            error,
            FormalError::Invalid(_) | FormalError::Io(_)
        ));
        assert_eq!(memory.used(), 0);

        let mut cancelled = || true;
        assert_rpc_business_path_paid_err(
            &paid_business_index_path(
                &endpoint.store,
                &root,
                &key,
                &mut RpcReadBudget::new(&memory, &work, &mut cancelled),
            ),
            "paid_business_index_path( &endpoint.store, &root, &key, &mut RpcReadB...",
        );
        assert_eq!(memory.used(), 0);
    });
}

fn assert_rpc_business_path_paid_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

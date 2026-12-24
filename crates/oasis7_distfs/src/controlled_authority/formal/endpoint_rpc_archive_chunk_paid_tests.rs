use super::*;
use crate::controlled_authority::formal::endpoint::tests::with_minimum_history_fixture;
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn signed_protected_archive_chunk_pays_real_original_and_keeps_range_fee() {
    with_minimum_history_fixture(|endpoint, minimum| {
        // A real committed physical history-entry object, not a fixture-only
        // fake bytes provider or an externally asserted digest.
        let head: HistoryNode = endpoint
            .store
            .get(endpoint.store.body.head_node.as_deref().unwrap())
            .unwrap();
        let id = head.entry;
        let original = endpoint.store.raw_object(&id).unwrap().unwrap();
        assert!(original.len() > 1);
        let offset = 1_u64;
        let limit = 7_u32;
        let end = (offset as usize + limit as usize).min(original.len());
        let pool = MemoryBudget::new(128 << 20, 0).unwrap();
        let work = FormalArchiveReadWorkV1::new(2_000_000, 128 << 20).unwrap();
        let before = work.remaining_read_bytes();

        // Exercise the actual guarded, signed production RPC on the original
        // Store, retaining source and signed wire fees until response drop.
        let signed = endpoint
            .sign_formal_rpc_read_response(
                "21".repeat(32),
                "22".repeat(32),
                minimum.clone(),
                &Command::ArchiveChunk {
                    id: id.clone(),
                    offset,
                    limit,
                },
                Some(RpcReadBudget::new(&pool, &work, &mut || false)),
            )
            .unwrap();
        let Ok(Value::ArchiveChunk(Some(chunk))) = &signed.response().body.result else {
            panic!("signed protected ArchiveChunk must contain a real range");
        };
        assert_eq!(chunk.object_id, id);
        assert_eq!(chunk.total_length, original.len() as u64);
        assert_eq!(chunk.offset, offset);
        assert_eq!(chunk.bytes, original[offset as usize..end]);
        assert!(pool.used() >= original.len() + chunk.bytes.len());
        assert!(work.remaining_read_bytes() < before);
        drop(signed);
        assert_eq!(pool.used(), 0);

        // Both phases must consume the same original Work and Ordinary pool.
        // One missing read byte or caller cancellation is a fail-closed source
        // error and must not retain a provisional response or memory.
        let limited = FormalArchiveReadWorkV1::new(2_000_000, 1).unwrap();
        let mut stop = || false;
        assert_archive_chunk_paid_err(
            &paid_archive_chunk(
                &endpoint.store,
                &id,
                offset,
                limit,
                &mut RpcReadBudget::new(&pool, &limited, &mut stop),
            ),
            "paid_archive_chunk( &endpoint.store, &id, offset, limit, &mut RpcRead...",
        );
        assert_eq!(pool.used(), 0);

        let mut stop = || true;
        assert_archive_chunk_paid_err(
            &paid_archive_chunk(
                &endpoint.store,
                &id,
                offset,
                limit,
                &mut RpcReadBudget::new(&pool, &work, &mut stop),
            ),
            "paid_archive_chunk( &endpoint.store, &id, offset, limit, &mut RpcRead...",
        );
        assert_eq!(pool.used(), 0);

        assert_archive_chunk_paid_err(
            &paid_archive_chunk(
                &endpoint.store,
                &id,
                offset,
                0,
                &mut RpcReadBudget::new(&pool, &work, &mut || false),
            ),
            "paid_archive_chunk( &endpoint.store, &id, offset, 0, &mut RpcReadBudg...",
        );
        assert_eq!(pool.used(), 0);
    });
}

fn assert_archive_chunk_paid_err<T, E: std::fmt::Debug>(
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

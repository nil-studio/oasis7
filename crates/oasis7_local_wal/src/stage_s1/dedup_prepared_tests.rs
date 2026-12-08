use super::*;
fn slot(epoch: u32, seq: u64) -> DedupSlot64 {
    DedupSlot64 {
        last_seq: seq,
        session_epoch: epoch,
        outcome_code: 0,
        last_active_window: 0,
        actor_key_digest: [0; 16],
        receipt_hash: [seq as u8; 32],
    }
}
fn memory() -> MemoryBudget {
    MemoryBudget::new(MAX_SESSIONS * 64 + BUCKETS * 4 + (1 << 20), 0).unwrap()
}
#[test]
fn prepared_batch_prefix_and_colliding_sessions_install_without_fallible_publication() {
    let memory = memory();
    let mut table = DedupTable::new_paid(&memory).unwrap();
    let slots = [slot(0, 1), slot(BUCKETS as u32, 1), slot(0, 2)];
    assert_eq!(
        first_bucket(&[0; 16], 0),
        first_bucket(&[0; 16], BUCKETS as u32)
    );
    let baseline = memory.used();
    drop(
        table
            .prepare_publish_batch(&slots, &memory, &mut |_| Ok(()))
            .unwrap(),
    );
    assert!(table.slots().is_empty());
    assert_eq!(memory.used(), baseline);
    table
        .prepare_publish_batch(&slots, &memory, &mut |_| Ok(()))
        .unwrap()
        .install();
    assert_eq!(
        table.classify(&[0; 16], 0, 2),
        SequenceDecision::Cached(slot(0, 2))
    );
    assert_eq!(
        table.classify(&[0; 16], BUCKETS as u32, 1),
        SequenceDecision::Cached(slot(BUCKETS as u32, 1))
    );
    assert_eq!(memory.used(), baseline);
    drop(table);
    assert_eq!(memory.used(), 0);
}
#[test]
fn invalid_or_cancelled_prefix_never_changes_table_and_refunds_candidate() {
    let memory = memory();
    let mut table = DedupTable::new_paid(&memory).unwrap();
    let baseline = memory.used();
    for slots in [
        vec![slot(0, 1), slot(0, 3)],
        vec![slot(0, 1), slot(0, 1)],
        vec![slot(0, 0)],
    ] {
        assert!(
            table
                .prepare_publish_batch(&slots, &memory, &mut |_| Ok(()))
                .is_err()
        );
        assert!(table.slots().is_empty());
        assert_eq!(memory.used(), baseline);
    }
    let error = table
        .prepare_publish_batch(&[slot(0, 1)], &memory, &mut |_| {
            Err(std::io::Error::other("original work stop"))
        })
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "original work stop");
    assert!(table.slots().is_empty());
    assert_eq!(memory.used(), baseline);
}
#[test]
fn candidate_memory_n_minus_one_and_n_admission() {
    let base = MAX_SESSIONS * 64 + BUCKETS * 4;
    let output = std::mem::size_of::<PreparedUpdate>();
    for available in [base + output - 1, base + output] {
        let memory = MemoryBudget::new(available, 0).unwrap();
        let mut table = DedupTable::new_paid(&memory).unwrap();
        let result = table.prepare_publish_batch(&[slot(0, 1)], &memory, &mut |_| Ok(()));
        if available == base + output {
            result.unwrap().install();
            assert_eq!(table.slots().len(), 1);
        } else {
            assert!(result.is_err());
            drop(result);
            assert!(table.slots().is_empty());
        }
        assert_eq!(memory.used(), base);
        drop(table);
        assert_eq!(memory.used(), 0);
    }
}

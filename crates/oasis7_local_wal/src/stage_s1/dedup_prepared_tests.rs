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
            .prepare_publish_batch(&slots, &memory, &mut |_, _| Ok(()))
            .unwrap(),
    );
    assert!(table.slots().is_empty());
    assert_eq!(memory.used(), baseline);
    table
        .prepare_publish_batch(&slots, &memory, &mut |_, _| Ok(()))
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
        assert_dedup_prepared_err(
            &table.prepare_publish_batch(&slots, &memory, &mut |_, _| Ok(())),
            "table .prepare_publish_batch(&slots, &memory, &mut |_, _| Ok(()))",
        );
        assert!(table.slots().is_empty());
        assert_eq!(memory.used(), baseline);
    }
    let error = table
        .prepare_publish_batch(&[slot(0, 1)], &memory, &mut |_, _| {
            Err(std::io::Error::other("original work stop"))
        })
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "original work stop");
    assert!(table.slots().is_empty());
    assert_eq!(memory.used(), baseline);
}

#[test]
fn prepared_publication_requires_the_table_owning_memory_pool_before_work() {
    let owner = memory();
    let foreign = memory();
    let mut table = DedupTable::new_paid(&owner).unwrap();
    let slots = [slot(1, 1)];
    let baseline = owner.used();
    for input in [&slots[..0], &slots[..]] {
        assert_dedup_prepared_err(
            &table.prepare_publish_batch(input, &foreign, &mut |_, _| {
                panic!("a foreign pool must be refused before probing the table")
            }),
            "table .prepare_publish_batch(input, &foreign, &mut |_, _| { panic!(\"a...",
        );
        assert!(table.slots().is_empty());
        assert_eq!(foreign.used(), 0);
        assert_eq!(owner.used(), baseline);
    }
    table
        .prepare_publish_batch(&slots, &owner, &mut |_, _| Ok(()))
        .unwrap()
        .install();
    assert_eq!(table.slots(), slots);
    assert_eq!(owner.used(), baseline);
}
#[test]
fn candidate_memory_n_minus_one_and_n_admission() {
    let base = MAX_SESSIONS * 64 + BUCKETS * 4;
    let output = std::mem::size_of::<PreparedUpdate>();
    for available in [base + output - 1, base + output] {
        let memory = MemoryBudget::new(available, 0).unwrap();
        let mut table = DedupTable::new_paid(&memory).unwrap();
        let result = table.prepare_publish_batch(&[slot(0, 1)], &memory, &mut |_, _| Ok(()));
        if available == base + output {
            result.unwrap().install();
            assert_eq!(table.slots().len(), 1);
        } else {
            assert_dedup_prepared_err(&result, "result");
            drop(result);
            assert!(table.slots().is_empty());
        }
        assert_eq!(memory.used(), base);
        drop(table);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn colliding_cold_lookup_debits_each_actual_probe_and_stops_on_original_work_error() {
    let memory = memory();
    let mut table = DedupTable::new_paid(&memory).unwrap();
    let slots: Vec<_> = (0..8).map(|i| slot(i * BUCKETS as u32, 1)).collect();
    table
        .prepare_publish_batch(&slots, &memory, &mut |_, _| Ok(()))
        .unwrap()
        .install();
    let baseline = memory.used();
    let mut calls = 0;
    let error = table
        .classify_metered(&[0; 16], 8 * BUCKETS as u32, 1, &mut |_, _| {
            calls += 1;
            if calls == 3 {
                Err(std::io::Error::other("probe work stop"))
            } else {
                Ok(())
            }
        })
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "probe work stop");
    assert_eq!(calls, 3);
    calls = 0;
    assert_eq!(
        table
            .classify_metered(&[0; 16], 8 * BUCKETS as u32, 1, &mut |_, _| {
                calls += 1;
                Ok(())
            })
            .unwrap(),
        SequenceDecision::Execute
    );
    assert_eq!(calls, 10);
    let last = slots[7];
    calls = 0;
    assert_eq!(
        table
            .lookup_metered(&last.actor_key_digest, last.session_epoch, &mut |_, _| {
                calls += 1;
                Ok(())
            })
            .unwrap(),
        Some(last)
    );
    assert_eq!(calls, 9);
    calls = 0;
    assert_dedup_prepared_err(
        &table.lookup_metered(&[0; 16], 8 * BUCKETS as u32, &mut |_, _| {
            calls += 1;
            if calls == 10 {
                Err(std::io::Error::other("cancel"))
            } else {
                Ok(())
            }
        }),
        "table .lookup_metered(&[0; 16], 8 * BUCKETS as u32, &mut |_, _| { cal...",
    );
    assert_eq!(calls, 10);
    assert_eq!(
        table
            .lookup_metered(&[0; 16], 8 * BUCKETS as u32, &mut |_, _| Ok(()))
            .unwrap(),
        None
    );
    assert_eq!(memory.used(), baseline);
    assert_eq!(table.slots().len(), 8);
}

#[test]
fn capacity_preflight_counts_new_streams_across_the_complete_batch() {
    let pool = memory();
    let mut table = DedupTable::new_paid(&pool).unwrap();
    for epoch in 0..(MAX_SESSIONS - 1) as u32 {
        table.publish(slot(epoch, 1)).unwrap();
    }
    let baseline = pool.used();
    let last = MAX_SESSIONS as u32;
    let key = |s: &DedupSlot64| (s.actor_key_digest, s.session_epoch, s.last_seq);
    let a = slot(last, 1);
    let b = slot(last + BUCKETS as u32, 1);
    for one in [a, b] {
        table
            .preflight_sequences(&[one], key, &pool, &mut |_, _| Ok(()))
            .unwrap();
    }
    let too_many = [a, slot(0, 2), b];
    assert_dedup_prepared_err(
        &table.preflight_sequences(&too_many, key, &pool, &mut |_, _| Ok(())),
        "table .preflight_sequences(&too_many, key, &pool, &mut |_, _| Ok(()))",
    );
    assert_dedup_prepared_err(
        &table.prepare_publish_batch(&too_many, &pool, &mut |_, _| Ok(())),
        "table .prepare_publish_batch(&too_many, &pool, &mut |_, _| Ok(()))",
    );
    let fits = [a, slot(0, 2), slot(last, 2)];
    assert_dedup_prepared_err(
        &table.preflight_sequences(&fits, key, &pool, &mut |_, _| {
            Err(std::io::Error::other("cancel"))
        }),
        "table .preflight_sequences(&fits, key, &pool, &mut |_, _| Err(std::io...",
    );
    table
        .preflight_sequences(&fits, key, &pool, &mut |_, _| Ok(()))
        .unwrap();
    assert_eq!(table.slots().len(), MAX_SESSIONS - 1);
    assert_eq!(table.classify(&[0; 16], last, 1), SequenceDecision::Execute);
    assert_eq!(pool.used(), baseline);
}

fn assert_dedup_prepared_err<T, E: std::fmt::Debug>(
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

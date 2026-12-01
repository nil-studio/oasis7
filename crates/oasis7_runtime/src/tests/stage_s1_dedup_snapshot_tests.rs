use crate::stage_s1::dedup_table::*;
fn slot(seq: u64) -> DedupSlot64 {
    DedupSlot64 {
        last_seq: seq,
        session_epoch: 1,
        outcome_code: 0,
        last_active_window: 0,
        actor_key_digest: [1; 16],
        receipt_hash: [seq as u8; 32],
    }
}
#[test]
fn stage_s1_continuous_durable_watermark() {
    let mut table = DedupTable::new();
    assert_eq!(
        table.classify(&[1; 16], 1, 2),
        SequenceDecision::GapDetected { expected: 1 }
    );
    for seq in 1..=40 {
        table.publish(slot(seq)).unwrap();
    }
    let mut expired = slot(41);
    expired.outcome_code = 1;
    table.publish(expired).unwrap();
    assert_eq!(
        table.classify(&[1; 16], 1, 41),
        SequenceDecision::Cached(expired)
    );
    table.publish(slot(42)).unwrap();
    assert!(matches!(
        table.publish(slot(42)),
        Err(SequenceDecision::Cached(_))
    ));
    assert_eq!(
        table.classify(&[1; 16], 1, 41),
        SequenceDecision::StaleSequence
    );
    assert_eq!(table.classify(&[1; 16], 2, 1), SequenceDecision::Execute);
}
#[test]
fn stage_s1_memory_and_capacity() {
    assert_eq!(std::mem::size_of::<DedupSlot64>(), 64);
    let mut table = DedupTable::new();
    for id in 0u64..200_000 {
        let mut s = slot(1);
        s.actor_key_digest[..8].copy_from_slice(&id.to_le_bytes());
        table.publish(s).unwrap();
    }
    let mut extra = slot(1);
    extra.actor_key_digest = [255; 16];
    assert_eq!(
        table.classify(&extra.actor_key_digest, extra.session_epoch, 1),
        SequenceDecision::Exhausted
    );
    assert_eq!(table.publish(extra), Err(SequenceDecision::Exhausted));
    assert!(table.allocated_bytes() < 16 * 1024 * 1024);
}

#[test]
fn stage_s1_restore_preserves_expired_outcome_and_rejects_duplicates() {
    let mut expired = slot(41);
    expired.outcome_code = 1;
    let restored = DedupTable::restore(&[expired]).unwrap();
    assert_eq!(
        restored.classify(&[1; 16], 1, 41),
        SequenceDecision::Cached(expired)
    );
    assert_eq!(
        restored.classify(&[1; 16], 1, 42),
        SequenceDecision::Execute
    );
    assert!(DedupTable::restore(&[expired, expired]).is_err());
}

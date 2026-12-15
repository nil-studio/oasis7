//! Shared failure checks for each concrete catalog fixture.
use super::decode_paid_consensus_catalog_v1;
use oasis7_proto::{
    budgeted_cbor::DecodeError,
    memory_budget::{MemoryBudget, MemoryClass, ReservedValue},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;

const LIMIT: usize = 16 << 20;

pub(crate) fn pool() -> MemoryBudget {
    MemoryBudget::new(LIMIT, 0).unwrap()
}

pub(crate) fn assert_refunds(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    allowance: &CanonicalCborWorkV1,
    maximum: usize,
) {
    // Independent replays leave the caller's continuous producer/consumer
    // allowance untouched. The same raw allocation survives every attempt.
    let fresh = || CanonicalCborWorkV1 { ..*allowance };
    let baseline = raw.reserved_bytes();
    assert_eq!(memory.used(), baseline);
    let blocker = memory
        .reserve(LIMIT - baseline, MemoryClass::Ordinary)
        .unwrap();
    let mut denied = fresh();
    assert!(matches!(
        decode_paid_consensus_catalog_v1(raw, memory, &mut denied, &mut || false, maximum),
        Err(DecodeError::Pool(_))
    ));
    assert!(denied.bytes_remaining < allowance.bytes_remaining);
    assert_eq!(memory.used(), LIMIT);
    drop(blocker);
    assert_eq!(memory.used(), baseline);

    let mut measured = fresh();
    let mut polls = 0usize;
    let typed = decode_paid_consensus_catalog_v1(
        raw,
        memory,
        &mut measured,
        &mut || {
            polls += 1;
            false
        },
        maximum,
    )
    .unwrap();
    assert_eq!(memory.used(), baseline + typed.reserved_bytes());
    drop(typed);
    assert_eq!(memory.used(), baseline);

    let mut short = fresh();
    short.bytes_remaining = allowance.bytes_remaining - measured.bytes_remaining - 1;
    assert!(matches!(
        decode_paid_consensus_catalog_v1(raw, memory, &mut short, &mut || false, maximum),
        Err(DecodeError::Work)
    ));
    assert_eq!(memory.used(), baseline);

    // Cancel after canonical comparison, before publishing the typed owner.
    assert!(polls > 0);
    let mut seen = 0usize;
    let mut cancelled = fresh();
    assert!(matches!(
        decode_paid_consensus_catalog_v1(
            raw,
            memory,
            &mut cancelled,
            &mut || {
                seen += 1;
                seen == polls
            },
            maximum
        ),
        Err(DecodeError::Cancelled)
    ));
    assert_eq!(cancelled.bytes_remaining, measured.bytes_remaining);
    assert_eq!(memory.used(), baseline);
}

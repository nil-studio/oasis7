use super::super::tests::{Fixture, charged, physical_io};
use super::*;

#[test]
fn state_read_memo_reuses_real_pages_and_keeps_live_reader_charged() {
    let fixture = Fixture::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store =
        IncrementalPageStore::create(&fixture.store(), memory.clone(), PageCompression::Raw)
            .unwrap();
    let bytes = charged(&memory, vec![17; 1024]);
    let id = *blake3::hash(&bytes).as_bytes();
    let name = hex::encode(id);
    let cancelled = AtomicBool::new(false);
    store
        .put_page(id, &bytes, &mut physical_io(), &cancelled)
        .unwrap();
    drop(bytes);
    let baseline = memory.used();
    let session = store
        .state_session(physical_io(), MemoryClass::Ordinary)
        .unwrap()
        .with_read_memo(2, 16 << 10)
        .unwrap();
    let first = session.read_node(&name, 1024).unwrap().unwrap();
    let after_read = session.remaining_io().unwrap();
    let held = first.0.reserved_bytes();
    let second = session.read_node(&name, 1024).unwrap().unwrap();
    assert_eq!(second.as_ref(), &[17; 1024]);
    let after_hit = session.remaining_io().unwrap();
    assert_eq!(after_hit.reads_remaining, after_read.reads_remaining);
    assert_eq!(
        after_hit.read_bytes_remaining,
        after_read.read_bytes_remaining
    );
    let stats = session.read_memo_stats().unwrap().unwrap();
    assert_eq!((stats.entries, stats.hits, stats.misses), (1, 1, 1));
    drop(second);
    drop(session);
    assert_eq!(memory.used(), baseline + held);
    drop(first);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn state_read_memo_preserves_bounds_cancellation_and_finite_capacity() {
    let fixture = Fixture::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store =
        IncrementalPageStore::create(&fixture.store(), memory.clone(), PageCompression::Raw)
            .unwrap();
    let stop = AtomicBool::new(false);
    let mut names = vec![];
    for value in [17, 29] {
        let bytes = charged(&memory, vec![value; 1024]);
        let id = *blake3::hash(&bytes).as_bytes();
        store
            .put_page(id, &bytes, &mut physical_io(), &stop)
            .unwrap();
        names.push(hex::encode(id));
    }
    let session = store
        .state_session(physical_io(), MemoryClass::Ordinary)
        .unwrap()
        .with_read_memo(1, 16 << 10)
        .unwrap();
    drop(session.read_node(&names[0], 1024).unwrap());
    for _ in 0..2 {
        drop(session.read_node(&names[1], 1024).unwrap());
    }
    assert_eq!(session.read_memo_stats().unwrap().unwrap().entries, 1);
    assert_state_read_memo_err(
        &session.read_node(&names[0], 1),
        "cached bytes cannot bypass a tighter request",
    );
    assert!(session.take_read_error().is_some());
    session.cancelled.store(true, Ordering::Release);
    assert_state_read_memo_err(
        &session.read_node(&names[0], 1024),
        "session.read_node(&names[0], 1024)",
    );
    assert!(matches!(
        session.take_read_error(),
        Some(PageStoreError::Cancelled)
    ));
    assert_state_read_memo_err(
        &store
            .state_session(physical_io(), MemoryClass::Ordinary)
            .unwrap()
            .with_read_memo(usize::MAX, 16 << 10),
        "store .state_session(physical_io(), MemoryClass::Ordinary) .unwrap() ...",
    );
}

#[test]
fn caller_cancellation_invalidates_memo_hit_before_avoiding_physical_io() {
    let fixture = Fixture::new();
    let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
    let store =
        IncrementalPageStore::create(&fixture.store(), memory.clone(), PageCompression::Raw)
            .unwrap();
    let bytes = charged(&memory, vec![31; 1024]);
    let id = *blake3::hash(&bytes).as_bytes();
    let name = hex::encode(id);
    let caller = AtomicBool::new(false);
    store
        .put_page(id, &bytes, &mut physical_io(), &caller)
        .unwrap();
    drop(bytes);
    let session = store
        .state_session_with_cancelled(physical_io(), MemoryClass::Ordinary, &caller)
        .unwrap()
        .with_read_memo(2, 16 << 10)
        .unwrap();
    assert!(session.read_node(&name, 1024).unwrap().is_some());
    let after_first = session.remaining_io().unwrap();
    caller.store(true, Ordering::Release);
    assert_state_read_memo_err(
        &session.read_node(&name, 1024),
        "session.read_node(&name, 1024)",
    );
    assert!(matches!(
        session.take_read_error(),
        Some(PageStoreError::Cancelled)
    ));
    caller.store(false, Ordering::Release);
    assert!(session.read_node(&name, 1024).unwrap().is_some());
    let after_hit = session.remaining_io().unwrap();
    assert_eq!(after_hit.reads_remaining, after_first.reads_remaining);
    assert_eq!(
        after_hit.read_bytes_remaining,
        after_first.read_bytes_remaining
    );
    let stats = session.read_memo_stats().unwrap().unwrap();
    assert_eq!((stats.hits, stats.misses), (1, 1));
}

fn assert_state_read_memo_err<T, E: std::fmt::Debug>(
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

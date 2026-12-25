use super::*;
use crate::{
    control_page_cbor::tests as pages,
    events::{CausedBy, DomainEvent},
    world_event::{WorldEvent, WorldEventBody},
};

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 128 << 20,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 1024,
    }
}

#[test]
fn world_event_reader_preserves_all_208_legacy_domain_values_and_row_ownership() {
    let originals: Vec<DomainEvent> = serde_json::from_str(include_str!(
        "../../../oasis7_world_state_records/src/events/domain_event/serialization_fixtures/domain-event-all-variants-v1.json"
    ))
    .unwrap();
    assert_eq!(originals.len(), 208);
    for (index, body) in originals.into_iter().enumerate() {
        let original = WorldEvent {
            id: index as u64 + 1,
            time: 41,
            caused_by: Some(CausedBy::Action(99)),
            body: WorldEventBody::Domain(body),
        };
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = pages::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
        let raw = ctx.canonical_bytes(&original, 1 << 20).unwrap();
        let decoded = ctx.decode_world_event_original(&raw, 4 << 20).unwrap();
        assert_eq!(decoded.value(), &original, "legacy event {index}");
        drop(raw);
        drop(ctx);
        assert!(memory.used() >= size_of::<WorldEvent>());
        let backing = memory
            .reserve(size_of::<WorldEvent>(), MemoryClass::Ordinary)
            .unwrap();
        let mut journal = Vec::with_capacity(1);
        let mut row_fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        decoded.append_into(&mut journal, &mut row_fee).unwrap();
        assert_eq!(journal.as_slice(), &[original]);
        assert!(row_fee.bytes() >= size_of::<WorldEvent>());
        drop(journal);
        drop(row_fee);
        drop(backing);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn typed_map_decode_bounds_its_work_and_keeps_the_full_canonical_check() {
    let original: BTreeMap<String, String> = (0..1024)
        .map(|i| (format!("{}{i:08}", "p".repeat(64)), "value".into()))
        .collect();
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&original).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = pages::io();
    let mut bounded_work = work();
    bounded_work.max_map_keys = 1024;
    bounded_work.max_key_bytes = 128;
    // The unchanged generic canonical sorter admits 16*n*n comparisons.
    // Keep its complete check on this same context, with a finite virtual
    // allowance separate from the decoder's measured one-million ceiling.
    bounded_work.visits_remaining = 100_000_000;
    bounded_work.bytes_remaining = 1 << 36;
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, bounded_work, 10_000, || false).unwrap();
    // The reviewed root callback observes the actual typed phase, before
    // canonical comparison consumes the same work. The accessor is read-only.
    fn build(frame: &mut DecodeFrame<'_, '_>, span: Span) -> FrameResult<BTreeMap<String, String>> {
        let value = BTreeMap::<String, String>::read(frame, span, 0)?;
        assert!(100_000_000 - frame.remaining_visits() < 1_000_000);
        Ok(value)
    }
    let decoded = ctx
        .run(|ctx| {
            qualify_allocations()?;
            let cancelled = &ctx.0.cancelled;
            decode_budgeted_cbor_root(
                &bytes,
                ctx.0.memory,
                ctx.0.work.as_mut().ok_or(ControlPageError::Poisoned)?,
                &mut || (cancelled.borrow_mut())(),
                4 << 20,
                build,
            )
            .map(PaidValue::retain)
            .map_err(frame_error)
        })
        .unwrap();
    assert_eq!(&*decoded, &original);
    drop(decoded);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn world_event_reader_failure_and_append_rejection_release_the_complete_graph() {
    let original = <WorldEvent as Fixture>::fixture();
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&original).unwrap();
    for mode in 0..5 {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = pages::io();
        let mut limits = work();
        if mode == 1 {
            limits.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, limits, 10_000, || mode == 2).unwrap();
        if mode < 3 {
            let bound = if mode == 0 { 0 } else { 1 << 20 };
            assert_action_reader_world_event_err(
                &ctx.decode_world_event_original(&bytes, bound),
                "ctx.decode_world_event_original(&bytes, bound)",
            );
            assert!(ctx.is_poisoned());
        } else {
            let event = ctx.decode_world_event_original(&bytes, 1 << 20).unwrap();
            let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
            let mut row = if mode == 4 {
                foreign.reserve(0, MemoryClass::Ordinary).unwrap()
            } else {
                memory.reserve(0, MemoryClass::Ordinary).unwrap()
            };
            let mut target = if mode == 4 {
                Vec::with_capacity(1)
            } else {
                Vec::new()
            };
            assert_action_reader_world_event_err(
                &event.append_into(&mut target, &mut row),
                "event.append_into(&mut target, &mut row)",
            );
            assert!(target.is_empty());
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut io = pages::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
        let _event = ctx.decode_world_event_original(&bytes, 1 << 20).unwrap();
        panic!("after an owned WorldEvent");
    }));
    assert_action_reader_world_event_err(&result, "result");
    assert_eq!(memory.used(), 0);
}

#[test]
fn world_event_reader_real_memory_failure_and_decimal_source_domain() {
    let original = <WorldEvent as Fixture>::fixture();
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&original).unwrap();
    let memory = MemoryBudget::new(1024 + size_of::<WorldEvent>() - 1, 0).unwrap();
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
    assert!(matches!(
        ctx.decode_world_event_original(&bytes, 1 << 20),
        Err(ControlPageError::Value(ValueTreeError::Memory(_)))
    ));
    drop(ctx);
    assert_eq!(memory.used(), 0);
    for text in [
        "0",
        "1",
        "18446744073709551615",
        "00",
        "+1",
        "-0",
        "",
        "1e2",
        "18446744073709551616",
    ] {
        let expected = serde_json::from_value::<oasis7_agent_api::game::DecimalU64>(
            serde_json::Value::String(text.into()),
        );
        let raw = oasis7_wasm_abi::encode_canonical_cbor(&text).unwrap();
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = pages::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
        let result = ctx.run(|ctx| {
            decode_typed_owned::<oasis7_agent_api::game::DecimalU64, _>(&raw, ctx, 1024)
        });
        assert_eq!(result.is_ok(), expected.is_ok(), "decimal {text:?}");
        if let (Ok(value), Ok(wanted)) = (result, expected) {
            assert_eq!(value.value(), &wanted);
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

fn nested_event() -> WorldEvent {
    let mut payload = serde_json::Value::String("深".repeat(512));
    for _ in 0..8 {
        payload = serde_json::Value::Array(vec![payload]);
    }
    WorldEvent {
        id: 17,
        time: 41,
        caused_by: Some(CausedBy::Action(99)),
        body: WorldEventBody::ModuleEmitted(oasis7_wasm_abi::ModuleEmitEvent {
            module_id: "real-module".into(),
            trace_id: "real-trace".into(),
            kind: "nested-data".into(),
            payload,
        }),
    }
}

#[test]
fn world_event_consumer_depth_has_an_exact_relative_boundary() {
    let original = nested_event();
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&original).unwrap();
    let attempt = |depth, offset| {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = pages::io();
        let mut limits = work();
        limits.max_depth = depth;
        let mut ctx = ControlPageContext::new(&memory, &mut io, limits, 10_000, || false).unwrap();
        let result = ctx.decode_world_event_original_at_depth(&bytes, 4 << 20, offset);
        let accepted = result.is_ok();
        match &result {
            Ok(value) => assert_eq!(value.value(), &original),
            Err(_) => assert!(ctx.is_poisoned()),
        }
        assert_eq!(ctx.work.as_ref().unwrap().max_depth, depth);
        drop(result);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        accepted
    };
    // Independent finite contexts locate the actual combined preflight,
    // generated reader and canonical comparison boundary for this original.
    let minimum = (0..=64).find(|&depth| attempt(depth, 0)).unwrap();
    assert!((8..64).contains(&minimum));
    assert!(!attempt(minimum, 1));
    assert!(attempt(minimum + 1, 1));
    assert!(!attempt(minimum + 1, 2));
}

#[test]
fn world_event_depth_scope_keeps_remaining_work_and_restores_the_caller_limit() {
    let original = nested_event();
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&original).unwrap();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
    let visits = ctx.work.as_ref().unwrap().visits_remaining;
    let charged_bytes = ctx.work.as_ref().unwrap().bytes_remaining;
    let first = ctx
        .decode_world_event_original_at_depth(&bytes, 4 << 20, 1)
        .unwrap();
    let after_visits = ctx.work.as_ref().unwrap().visits_remaining;
    let after_bytes = ctx.work.as_ref().unwrap().bytes_remaining;
    assert!(after_visits < visits);
    assert!(after_bytes < charged_bytes);
    ctx.charge_work_at_depth(0, 0, 64).unwrap();
    let second = ctx.decode_world_event_original(&bytes, 4 << 20).unwrap();
    assert_eq!(first.value(), second.value());
    assert!(ctx.work.as_ref().unwrap().visits_remaining < after_visits);
    assert!(ctx.work.as_ref().unwrap().bytes_remaining < after_bytes);
    let before = memory.used();
    let visits = ctx.work.as_ref().unwrap().visits_remaining;
    let charged_bytes = ctx.work.as_ref().unwrap().bytes_remaining;
    assert!(matches!(
        ctx.decode_world_event_original_at_depth(&[], 4 << 20, usize::MAX),
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
            "WorldEvent consumer depth"
        )))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(ctx.work.as_ref().unwrap().max_depth, 64);
    assert_eq!(ctx.work.as_ref().unwrap().visits_remaining, visits);
    assert_eq!(ctx.work.as_ref().unwrap().bytes_remaining, charged_bytes);
    assert_eq!(memory.used(), before);
    drop(ctx);
    assert_eq!(first.value(), &original);
    drop(first);
    drop(second);
    assert_eq!(memory.used(), 0);
}

#[test]
fn world_event_depth_scope_cancellation_and_panic_release_the_owned_graph() {
    use std::cell::Cell;
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&nested_event()).unwrap();
    for panic in [false, true] {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = pages::io();
        let hit = Cell::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || {
            if memory.used() > size_of::<WorldEvent>() + 2048 {
                hit.set(true);
                assert!(!panic, "after actual typed graph allocation");
                true
            } else {
                false
            }
        })
        .unwrap();
        let baseline = memory.used();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.decode_world_event_original_at_depth(&bytes, 4 << 20, 1)
        }));
        assert!(hit.get(), "cancellation observes an actual owned graph");
        if panic {
            assert_action_reader_world_event_err(&result, "result");
        } else {
            let error = match result {
                Ok(Err(error)) => error,
                Ok(Ok(_)) => panic!("cancellation unexpectedly accepted an event"),
                Err(_) => panic!("cancellation unexpectedly unwound"),
            };
            eprintln!("actual owned-phase cancellation: {error:?}");
            assert!(
                matches!(
                    error,
                    ControlPageError::Value(ValueTreeError::Cancelled)
                        | ControlPageError::Canonical(CanonicalCborStreamError::Cancelled)
                ),
                "{error:?}"
            );
        }
        assert!(ctx.is_poisoned());
        // A canonical panic may consume work; never recreate its counter.
        if let Some(work) = &ctx.work {
            assert_eq!(work.max_depth, 64);
        }
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

fn assert_action_reader_world_event_err<T, E: std::fmt::Debug>(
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

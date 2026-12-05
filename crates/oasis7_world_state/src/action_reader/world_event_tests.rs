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
        "../events/domain_event/serialization_fixtures/domain-event-all-variants-v1.json"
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
    let decoded = ctx
        .run(|ctx| {
            qualify_allocations()?;
            let start = ctx.work.as_ref().unwrap().visits_remaining;
            ctx.preflight(&bytes)?;
            let fee =
                memory.reserve(size_of::<BTreeMap<String, String>>(), MemoryClass::Ordinary)?;
            let mut decoder = Decoder {
                bytes: &bytes,
                ctx,
                fee,
                maximum: 4 << 20,
            };
            let value = BTreeMap::<String, String>::read(
                &mut decoder,
                Span {
                    start: 0,
                    end: bytes.len(),
                },
                0,
            )?;
            assert!(start - decoder.ctx.work.as_ref().unwrap().visits_remaining < 1_000_000);
            // No work reset: the actual original comparison still runs to completion.
            compare(decoder.ctx, &value, &bytes)?;
            Ok(decoder.fee.retain(value))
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
            assert!(ctx.decode_world_event_original(&bytes, bound).is_err());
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
            assert!(event.append_into(&mut target, &mut row).is_err());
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
    assert!(result.is_err());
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

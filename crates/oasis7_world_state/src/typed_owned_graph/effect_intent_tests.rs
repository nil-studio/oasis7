use super::*;
use crate::{
    effect::{EffectIntent, EffectOrigin},
    world_event::{WorldEvent, WorldEventBody},
};
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}
fn parts(params: &serde_json::Value, index: usize) -> EffectIntentParts<'_> {
    EffectIntentParts {
        birth_era: &Some(7),
        intent_id: "i",
        kind: "k",
        params,
        cap_ref: "c",
        origin: match index {
            0 => EffectOriginParts::Reducer { name: "reducer" },
            1 => EffectOriginParts::Plan { name: "plan" },
            2 => EffectOriginParts::Module {
                module_id: "module",
            },
            3 => EffectOriginParts::System,
            _ => panic!("origin index"),
        },
    }
}
fn oracle(index: usize) -> EffectIntent {
    EffectIntent {
        birth_era: Some(7),
        intent_id: "i".into(),
        kind: "k".into(),
        params: serde_json::Value::String("payload".into()),
        cap_ref: "c".into(),
        origin: match index {
            0 => EffectOrigin::Reducer {
                name: "reducer".into(),
            },
            1 => EffectOrigin::Plan {
                name: "plan".into(),
            },
            2 => EffectOrigin::Module {
                module_id: "module".into(),
            },
            3 => EffectOrigin::System,
            _ => panic!("origin index"),
        },
    }
}
fn bytes(index: usize) -> usize {
    // The root already contains every inline field including EffectOrigin.
    size_of::<EffectIntent>() + 1 + 1 + 7 + 1 + [7, 4, 6, 0][index]
}
fn meta() -> TickEventMeta<'static> {
    TickEventMeta {
        id: 31,
        time: 47,
        caused_by: None,
    }
}
#[test]
fn effect_intent_four_origins_literal_oracle_and_exact_initial_budget() {
    for index in 0..4 {
        let n = bytes(index);
        for allowance in [0, n - 1, n] {
            let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let source = serde_json::Value::String("payload".into());
            let result = ctx.construct_tick_effect_intent(parts(&source, index), n);
            if allowance < n {
                assert!(result.is_err(), "origin={index} allowance={allowance}");
                assert!(ctx.is_poisoned());
                assert_eq!(memory.used(), 1024);
            } else {
                let owned = result.unwrap();
                assert_eq!(owned.intent(), &oracle(index));
                drop(source);
                drop(ctx);
                assert_eq!(memory.used(), n);
                assert_eq!(
                    owned.intent().params,
                    serde_json::Value::String("payload".into())
                );
                drop(owned);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}
#[test]
fn effect_intent_borrowed_graph_spare_capacity_is_not_copied_or_adopted() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut original = oracle(2);
    original.intent_id.reserve(1000);
    if let serde_json::Value::String(value) = &mut original.params {
        value.reserve(2048);
    }
    let baseline = memory.used();
    let owned = ctx
        .construct_tick_effect_intent(EffectIntentParts::borrow_fields(&original), bytes(2))
        .unwrap();
    assert_eq!(memory.used(), baseline + bytes(2));
    assert_eq!(owned.intent(), &oracle(2));
    assert_eq!(owned.intent().intent_id.capacity(), 1);
    if let serde_json::Value::String(value) = &owned.intent().params {
        assert_eq!(value.capacity(), 7);
    }
    drop(original);
    drop(owned);
    assert_eq!(memory.used(), baseline);
}
#[test]
fn effect_intent_work_depth_maximum_cancel_and_unwind_release_destination() {
    for mode in 0..5 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut limits = work();
        if mode == 0 {
            limits.visits_remaining = 0;
        }
        if mode == 1 {
            limits.bytes_remaining = 0;
        }
        if mode == 2 {
            limits.max_depth = 1;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, limits, 100_000, move || mode == 3).unwrap();
        let baseline = memory.used();
        let source = serde_json::Value::String("payload".into());
        assert!(
            ctx.construct_tick_effect_intent(
                parts(&source, 2),
                if mode == 4 { bytes(2) - 1 } else { bytes(2) }
            )
            .is_err()
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let source = serde_json::Value::String("payload".into());
            let _owned = ctx
                .construct_tick_effect_intent(parts(&source, 3), bytes(3))
                .unwrap();
            panic!("drop funded intent");
        }))
        .is_err()
    );
    assert_eq!(memory.used(), baseline);
}
#[test]
fn effect_queued_copies_paid_intent_before_source_release_and_merges_same_pool() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    let source = serde_json::Value::String("payload".into());
    let owned = ctx
        .construct_tick_effect_intent(parts(&source, 2), bytes(2))
        .unwrap();
    let event_n = size_of::<WorldEvent>() + bytes(2) - size_of::<EffectIntent>();
    let event = ctx
        .construct_tick_event_parts(
            meta(),
            WorldEventBodyParts::EffectQueued(EffectIntentParts::borrow_fields(owned.intent())),
            event_n,
        )
        .unwrap();
    assert_eq!(memory.used(), baseline + bytes(2) + event_n);
    assert_eq!(
        event.value(),
        &WorldEvent {
            id: 31,
            time: 47,
            caused_by: None,
            body: WorldEventBody::EffectQueued(oracle(2))
        }
    );
    drop(owned);
    assert_eq!(memory.used(), baseline + event_n);
    // The queue owns its buffer and moved event before either charge returns.
    let mut aggregate = memory
        .reserve(size_of::<WorldEvent>(), MemoryClass::Ordinary)
        .unwrap();
    let mut events = Vec::with_capacity(1);
    event.append_into(&mut events, &mut aggregate).unwrap();
    drop(ctx);
    assert_eq!(memory.used(), size_of::<WorldEvent>() + event_n);
    assert_eq!(events.len(), 1);
    drop(events);
    drop(aggregate);
    assert_eq!(memory.used(), 0);
}
#[test]
fn effect_queued_destination_rejection_keeps_real_intent_owner_funded() {
    for maximum in [
        0,
        size_of::<WorldEvent>() + bytes(2) - size_of::<EffectIntent>() - 1,
    ] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let source = serde_json::Value::String("payload".into());
        let owned = ctx
            .construct_tick_effect_intent(parts(&source, 2), bytes(2))
            .unwrap();
        let before = memory.used();
        assert!(
            ctx.construct_tick_event_parts(
                meta(),
                WorldEventBodyParts::EffectQueued(EffectIntentParts::borrow_fields(owned.intent())),
                maximum
            )
            .is_err()
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), before);
        assert_eq!(owned.intent(), &oracle(2));
        drop(ctx);
        assert_eq!(memory.used(), bytes(2));
        drop(owned);
        assert_eq!(memory.used(), 0);
    }
}

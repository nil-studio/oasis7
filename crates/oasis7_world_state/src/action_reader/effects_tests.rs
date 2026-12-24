use super::*;
use crate::capability_authorization::CapabilityEffectReceiptLink;
use crate::effect::{EffectIntent, EffectOrigin};

fn effect(origin: EffectOrigin) -> EffectIntent {
    EffectIntent {
        birth_era: Some(7),
        intent_id: "intent-8".into(),
        kind: "publish".into(),
        params: serde_json::json!({"nested":[{"text":"x".repeat(4096)}, 1.25, null]}),
        cap_ref: "grant".into(),
        origin,
    }
}
#[test]
fn effect_origins_and_legacy_default_use_the_same_paid_canonical_decoder() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    for origin in [
        EffectOrigin::Reducer {
            name: "reducer".into(),
        },
        EffectOrigin::Plan {
            name: "plan".into(),
        },
        EffectOrigin::Module {
            module_id: "module".into(),
        },
        EffectOrigin::System,
    ] {
        let wanted = effect(origin);
        let raw = original(&wanted);
        let mut io = pages::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || false).unwrap();
        let baseline = memory.used();
        let paid = decode_effect_owned(&raw, &mut ctx, 1 << 20).unwrap();
        assert_eq!(paid.value(), &wanted);
        assert!(memory.used() > baseline + size_of::<EffectIntent>());
        let retained = paid.retain();
        assert!(retained.uses_budget(&memory));
        drop(retained);
        assert_eq!(memory.used(), baseline);
        let mut legacy = wanted;
        legacy.birth_era = None;
        let legacy_raw = original(&legacy);
        assert!(!legacy_raw.windows(9).any(|v| v == b"birth_era"));
        assert_eq!(
            decode_effect_owned(&legacy_raw, &mut ctx, 1 << 20)
                .unwrap()
                .value(),
            &legacy
        );
    }
    assert_eq!(memory.used(), 0);
}
#[test]
fn effect_snapshot_checks_family_root_pool_slot_and_preserves_original() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let snapshot = view(
        VecDeque::from([envelope(
            oasis7_agent_api::world_action::Action::BodyAction {
                agent_id: "a".into(),
                kind: "body".into(),
                payload: serde_json::Value::Null,
            },
        )]),
        &memory,
    );
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || false).unwrap();
    let page = snapshot
        .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut ctx)
        .unwrap();
    let wanted = pages::effects(1, 4).pop_front().unwrap();
    let value = snapshot
        .read_effect_original(&page, 0, 1 << 20, &mut ctx)
        .unwrap();
    assert_eq!(&*value, &wanted);
    drop(value);
    let actions = snapshot
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut ctx)
        .unwrap();
    drop(ctx);
    for (selected, slot, max) in [
        (&actions, 0, 4096),
        (&page, page.record_count(), 4096),
        (&page, 0, 0),
    ] {
        let mut io = pages::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || false).unwrap();
        let before = memory.used();
        assert_action_reader_effects_err(
            &snapshot.read_effect_original(selected, slot, max, &mut ctx),
            "snapshot .read_effect_original(selected, slot, max, &mut ctx)",
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), before);
    }
    let other = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&other, &mut io, work(), 100, || false).unwrap();
    assert_action_reader_effects_err(
        &snapshot.read_effect_original(&page, 0, 4096, &mut ctx),
        "snapshot .read_effect_original(&page, 0, 4096, &mut ctx)",
    );
    assert_eq!(other.used(), 1024);
    drop(ctx);
    drop(page);
    drop(actions);
    drop(snapshot);
    assert_eq!(memory.used(), 0);
}
#[test]
fn value_roots_decode_effect_and_long_link_with_retained_fees() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut source = pages::Pages::new(&memory);
    let mut io = pages::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || false).unwrap();
    let effect = effect(EffectOrigin::System);
    let link = CapabilityEffectReceiptLink {
        authorization_receipt_id: "receipt".repeat(4096),
    };
    let effect_root = writer::small(&effect, &mut source, &mut ctx).unwrap();
    let link_root = writer::small(&link, &mut source, &mut ctx).unwrap();
    let before = memory.used();
    let paid = reader::read_effect_value_owned(&source, &effect_root, &mut ctx, 1 << 20).unwrap();
    assert_eq!(paid.value(), &effect);
    let mut values = Vec::with_capacity(1);
    let mut fee = memory
        .reserve(size_of::<EffectIntent>(), MemoryClass::Ordinary)
        .unwrap();
    paid.append(&mut values, &mut fee).unwrap();
    assert_eq!(values, [effect]);
    drop(values);
    drop(fee);
    assert_eq!(memory.used(), before);
    let paid = reader::read_link_value_owned(&source, &link_root, &mut ctx, 1 << 20).unwrap();
    assert_eq!(paid.value(), &link);
    let held = paid.retain();
    assert!(held.uses_budget(&memory));
    assert!(
        memory.used()
            >= before
                + size_of::<CapabilityEffectReceiptLink>()
                + link.authorization_receipt_id.len()
    );
    drop(held);
    assert_eq!(memory.used(), before);
    drop(ctx);
    drop(source);
    assert_eq!(memory.used(), 0);
}
#[test]
fn effect_and_link_partial_errors_and_unwind_drop_children_before_refunding() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let raw = original(&effect(EffectOrigin::System));
    let link = original(&CapabilityEffectReceiptLink {
        authorization_receipt_id: "x".repeat(8192),
    });
    for is_link in [false, true] {
        let bytes = if is_link { &link } else { &raw };
        for bound in [0, 64, 512] {
            let mut io = pages::io();
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || false).unwrap();
            let baseline = memory.used();
            let failed = ctx.run(|ctx| {
                if is_link {
                    decode_link_owned(bytes, ctx, bound).map(drop)
                } else {
                    decode_effect_owned(bytes, ctx, bound).map(drop)
                }
            });
            assert_action_reader_effects_err(&failed, "failed");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), baseline);
        }
        let baseline = memory.used();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut io = pages::io();
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || false).unwrap();
            if is_link {
                let _paid = decode_link_owned(bytes, &mut ctx, 1 << 20).unwrap();
                panic!("after paid link");
            } else {
                let _paid = decode_effect_owned(bytes, &mut ctx, 1 << 20).unwrap();
                panic!("after paid effect");
            }
        }));
        assert_action_reader_effects_err(&result, "result");
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

fn assert_action_reader_effects_err<T, E: std::fmt::Debug>(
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

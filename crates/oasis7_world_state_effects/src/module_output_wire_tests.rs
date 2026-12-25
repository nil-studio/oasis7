//! Independent legacy-wire fixtures. The original codec remains the oracle.
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleEmit, ModuleOutput, ModuleTickLifecycleDirective};

fn allowance() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 128 << 20,
        max_depth: 128,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn no_io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn effect_wire(params: Vec<u8>, kind: Vec<u8>, cap: Vec<u8>) -> Vec<u8> {
    let effect = map(
        &[("kind", kind), ("params", params), ("cap_ref", cap)],
        false,
    );
    let mut effects = vec![0x81];
    effects.extend(effect);
    map(&[("effects", effects), ("output_bytes", vec![0])], false)
}

#[test]
fn module_output_wire_paid_byte_strings_and_duplicate_json_release_old_graph() {
    let bytes = effect_wire(
        vec![0xa1, 0x61, b'k', 0x61, b'v'],
        vec![0x43, b'k', b'i', b'n'],
        vec![0x43, b'c', b'a', b'p'],
    );
    let mut duplicates = vec![0xa2, 0x61, b'k'];
    duplicates.extend(text(&"old graph".repeat(1024)));
    duplicates.extend([0x61, b'k', 0]);
    let duplicate = effect_wire(duplicates, text("kind"), text("cap"));
    let only_final = effect_wire(vec![0xa1, 0x61, b'k', 0], text("kind"), text("cap"));
    let mut final_fees = Vec::new();
    for raw in [bytes, duplicate, only_final] {
        let mut original = serde_cbor::from_slice::<ModuleOutput>(&raw).unwrap();
        original.output_bytes = raw.len() as u64;
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
        let paid = ctx
            .try_decode_module_output_wire(&raw, 1 << 20)
            .unwrap()
            .unwrap();
        assert_eq!(paid.output(), &original);
        final_fees.push(paid.reserved_owned_bytes());
        drop(ctx);
        assert_eq!(memory.used(), paid.reserved_owned_bytes());
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
    assert_eq!(
        final_fees[1], final_fees[2],
        "replaced JSON graph must not stay charged"
    );
}

#[test]
fn module_output_wire_paid_cancellation_is_sticky_and_releases_partial_graph() {
    use std::cell::Cell;
    let raw = effect_wire(
        serde_cbor::to_vec(&serde_json::json!({"long":"x".repeat(8193),"array":[1,2,3]})).unwrap(),
        text("kind"),
        text("cap"),
    );
    let run = |cutoff: usize| {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let polls = Cell::new(0);
        let armed = Cell::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance(), 1000, || {
            if !armed.get() {
                return false;
            }
            polls.set(polls.get() + 1);
            polls.get() >= cutoff
        })
        .unwrap();
        let baseline = memory.used();
        armed.set(true);
        match ctx.try_decode_module_output_wire(&raw, 1 << 20) {
            Ok(Some(value)) if cutoff == usize::MAX => drop(value),
            Err(error @ ControlPageError::Value(ValueTreeError::Cancelled)) => {
                assert!(ctx.is_poisoned());
                assert_eq!(memory.used(), baseline);
                drop(ctx);
                assert_eq!(
                    memory.used(),
                    0,
                    "holding the original cancellation must retain no graph"
                );
                assert!(matches!(
                    error,
                    ControlPageError::Value(ValueTreeError::Cancelled)
                ));
                return polls.get();
            }
            _ => panic!("expected original cancellation cause"),
        }
        assert!(!ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        polls.get()
    };
    let total = run(usize::MAX);
    assert!(total > 4);
    for cutoff in [1, total / 2, total] {
        assert_eq!(run(cutoff), cutoff);
    }
}

#[test]
fn module_output_wire_paid_internal_tag_key_shapes_follow_original_variant() {
    for mode in ["suspend", "wake_after_ticks"] {
        for tag_first in [false, true] {
            for key in [
                text("unused"),
                vec![0x41, b'x'],
                vec![0],
                vec![0x20],
                vec![0xf4],
                vec![0xf6],
                vec![0x80],
                vec![0xa0],
            ] {
                let mut lifecycle = vec![0xbf];
                if tag_first {
                    lifecycle.extend(text("mode"));
                    lifecycle.extend(text(mode));
                }
                lifecycle.extend(&key);
                lifecycle.push(0);
                lifecycle.extend(text("ticks"));
                lifecycle.push(7);
                if !tag_first {
                    lifecycle.extend(text("mode"));
                    lifecycle.extend(text(mode));
                }
                lifecycle.push(0xff);
                let raw = map(
                    &[("output_bytes", vec![0]), ("tick_lifecycle", lifecycle)],
                    false,
                );
                let old = serde_cbor::from_slice::<ModuleOutput>(&raw);
                let memory = MemoryBudget::new(8 << 20, 0).unwrap();
                let mut io = no_io();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
                let actual = ctx.try_decode_module_output_wire(&raw, 1 << 20).unwrap();
                assert_eq!(
                    old.is_ok(),
                    actual.is_some(),
                    "{mode}, tag_first={tag_first}, key={key:x?}"
                );
                if let (Ok(mut old), Some(actual)) = (old, actual) {
                    old.output_bytes = raw.len() as u64;
                    assert_eq!(actual.output(), &old);
                }
                assert!(!ctx.is_poisoned());
                drop(ctx);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}

#[test]
fn module_output_wire_paid_tag_depth_is_bounded_but_string_chunks_are_not_extra_levels() {
    for (unknown, accepted) in [
        (vec![0xc0, 0], false),
        (vec![0x7f, 0x61, b'x', 0xff], true),
        (vec![0x5f, 0x41, 1, 0xff], true),
    ] {
        let raw = with_unknown(unknown);
        assert!(serde_cbor::from_slice::<ModuleOutput>(&raw).is_ok());
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let mut work = allowance();
        work.max_depth = 1;
        let mut ctx = ControlPageContext::new(&memory, &mut io, work, 1000, || false).unwrap();
        match ctx.try_decode_module_output_wire(&raw, 1 << 20) {
            Ok(Some(value)) if accepted => drop(value),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                "control consumer depth",
            ))) if !accepted => {
                assert!(ctx.is_poisoned());
            }
            _ => panic!("incorrect hidden tag/chunk depth admission"),
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn module_output_wire_paid_unit_variant_sequence_tail_matches_original_codec() {
    for (indefinite, extra) in [
        (false, None),
        (false, Some(vec![0])),
        (true, None),
        (
            true,
            Some(vec![0x9f, 0xc0, 0, 0xbf, 0x61, b'x', 0xf6, 0xff, 0xff]),
        ),
    ] {
        let mut lifecycle = vec![if indefinite {
            0x9f
        } else {
            0x81 + u8::from(extra.is_some())
        }];
        lifecycle.extend(text("suspend"));
        let accepted = extra.is_none();
        if let Some(extra) = extra {
            lifecycle.extend(extra);
        }
        if indefinite {
            lifecycle.push(0xff);
        }
        let raw = map(
            &[("output_bytes", vec![0]), ("tick_lifecycle", lifecycle)],
            false,
        );
        let old = serde_cbor::from_slice::<ModuleOutput>(&raw);
        assert_eq!(old.is_ok(), accepted);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
        let paid = ctx.try_decode_module_output_wire(&raw, 1 << 20).unwrap();
        assert_eq!(paid.is_some(), accepted);
        if let (Ok(mut old), Some(paid)) = (old, paid) {
            assert_eq!(
                old.tick_lifecycle,
                Some(ModuleTickLifecycleDirective::Suspend)
            );
            old.output_bytes = raw.len() as u64;
            assert_eq!(paid.output(), &old);
            drop(ctx);
            assert_eq!(memory.used(), paid.reserved_owned_bytes());
            drop(paid);
        } else {
            assert!(!ctx.is_poisoned());
            drop(ctx);
        }
        assert_eq!(memory.used(), 0);
    }
    for extra in [false, true] {
        let mut lifecycle = vec![if extra { 0x83 } else { 0x82 }];
        lifecycle.extend(text("wake_after_ticks"));
        lifecycle.push(7);
        if extra {
            lifecycle.push(0);
        }
        let raw = map(
            &[("output_bytes", vec![0]), ("tick_lifecycle", lifecycle)],
            false,
        );
        let old = serde_cbor::from_slice::<ModuleOutput>(&raw);
        assert_eq!(old.is_ok(), !extra);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
        let paid = ctx.try_decode_module_output_wire(&raw, 1 << 20).unwrap();
        assert_eq!(paid.is_some(), !extra);
        if let Some(paid) = paid {
            assert_eq!(
                paid.output().tick_lifecycle,
                Some(ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 7 })
            );
        }
        assert!(!ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn module_output_wire_paid_values_and_malformed_recovery_match_original_codec() {
    for (name, raw, _) in wire_cases() {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
        let baseline = memory.used();
        let old = serde_cbor::from_slice::<ModuleOutput>(&raw);
        let actual = ctx.try_decode_module_output_wire(&raw, 1 << 20).unwrap();
        match (old, actual) {
            (Ok(mut old), Some(actual)) => {
                old.output_bytes = raw.len() as u64;
                assert_eq!(actual.output(), &old, "{name}");
                assert_eq!(
                    serde_cbor::to_vec(actual.output()).unwrap(),
                    serde_cbor::to_vec(&old).unwrap(),
                    "{name}"
                );
                assert!(actual.reserved_owned_bytes() > 0);
                assert!(memory.used() > baseline);
                drop(actual);
            }
            (Err(_), None) => {
                assert!(!ctx.is_poisoned(), "malformed guest output: {name}");
                let valid = serde_cbor::to_vec(&output()).unwrap();
                assert!(
                    ctx.try_decode_module_output_wire(&valid, 1 << 20)
                        .unwrap()
                        .is_some()
                );
            }
            (old, actual) => panic!(
                "wire success-domain mismatch {name}: old={old:?}, paid={}",
                actual.is_some()
            ),
        }
        assert_eq!(memory.used(), baseline, "{name}");
        drop(ctx);
        assert_eq!(memory.used(), 0, "{name}");
    }
}

#[test]
fn module_output_wire_paid_graph_outlives_context_and_owned_limit_is_exact() {
    let raw = serde_cbor::to_vec(&output()).unwrap();
    let decode = |maximum| {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
        let succeeded = match ctx.try_decode_module_output_wire(&raw, maximum) {
            Ok(Some(paid)) => {
                let bytes = paid.reserved_owned_bytes();
                drop(ctx);
                assert_eq!(memory.used(), bytes);
                assert_eq!(paid.output().effects[0].kind, "effect-λ");
                drop(paid);
                true
            }
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_))) => {
                assert!(ctx.is_poisoned());
                drop(ctx);
                false
            }
            _ => panic!("unexpected owned admission result"),
        };
        assert_eq!(memory.used(), 0);
        succeeded
    };
    let (mut low, mut high) = (0, 1 << 20);
    assert!(decode(high));
    while low < high {
        let middle = low + (high - low) / 2;
        if decode(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    assert!(low > 0);
    assert!(decode(low));
    assert!(!decode(low - 1));
}

fn output() -> ModuleOutput {
    ModuleOutput {
        new_state: Some(vec![0, 128, 255]),
        effects: vec![ModuleEffectIntent {
            kind: "effect-λ".into(),
            params: serde_json::json!({"nested":[null,true,-0.0,1.5],"text":"原件"}),
            cap_ref: "cap".into(),
            cap_slot: Some("slot".into()),
        }],
        emits: vec![ModuleEmit {
            kind: "event".into(),
            payload: serde_json::json!({"body":"same original"}),
        }],
        tick_lifecycle: Some(ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 7 }),
        output_bytes: 41,
    }
}

fn text(value: &str) -> Vec<u8> {
    serde_cbor::to_vec(&value).unwrap()
}

// Raw entries deliberately retain order and duplicates, unlike a Value map.
fn map(entries: &[(&str, Vec<u8>)], indefinite: bool) -> Vec<u8> {
    assert!(entries.len() < 24);
    let mut raw = vec![if indefinite {
        0xbf
    } else {
        0xa0 | entries.len() as u8
    }];
    for (key, value) in entries {
        raw.extend(text(key));
        raw.extend(value);
    }
    if indefinite {
        raw.push(0xff);
    }
    raw
}

fn with_unknown(value: Vec<u8>) -> Vec<u8> {
    map(&[("output_bytes", vec![0]), ("unused", value)], true)
}

fn wire_cases() -> Vec<(&'static str, Vec<u8>, bool)> {
    let sample = output();
    let mut packed_sample = sample.clone();
    packed_sample.tick_lifecycle = None;
    let mut sequence = vec![0x85];
    sequence.extend(serde_cbor::to_vec(&sample.new_state).unwrap());
    sequence.extend(serde_cbor::to_vec(&sample.effects).unwrap());
    sequence.extend(serde_cbor::to_vec(&sample.emits).unwrap());
    sequence.extend(serde_cbor::to_vec(&sample.tick_lifecycle).unwrap());
    sequence.extend(serde_cbor::to_vec(&sample.output_bytes).unwrap());
    let mut trailing = serde_cbor::to_vec(&sample).unwrap();
    trailing.push(0);
    vec![
        ("SDK named", serde_cbor::to_vec(&sample).unwrap(), true),
        (
            "JSON byte string key",
            effect_wire(
                vec![0xa1, 0x41, b'k', 0x61, b'v'],
                text("kind"),
                text("cap"),
            ),
            false,
        ),
        (
            "packed",
            serde_cbor::ser::to_vec_packed(&packed_sample).unwrap(),
            true,
        ),
        (
            "packed internally tagged lifecycle",
            serde_cbor::ser::to_vec_packed(&sample).unwrap(),
            false,
        ),
        ("struct sequence", sequence, true),
        ("defaults", map(&[("output_bytes", vec![0])], false), true),
        (
            "nonminimal integer",
            map(
                &[("output_bytes", vec![0x1b, 0, 0, 0, 0, 0, 0, 0, 0])],
                false,
            ),
            true,
        ),
        (
            "indefinite map",
            map(&[("output_bytes", vec![0])], true),
            true,
        ),
        (
            "unknown indefinite text",
            with_unknown(vec![0x7f, 0x61, b'x', 0x61, b'y', 0xff]),
            true,
        ),
        (
            "unknown indefinite bytes",
            with_unknown(vec![0x5f, 0x41, 1, 0x41, 2, 0xff]),
            true,
        ),
        (
            "unknown indefinite array",
            with_unknown(vec![0x9f, 0, 1, 0xff]),
            true,
        ),
        ("transparent tag", with_unknown(vec![0xc0, 0]), true),
        (
            "duplicate known",
            map(
                &[("output_bytes", vec![0]), ("output_bytes", vec![1])],
                false,
            ),
            false,
        ),
        ("missing required output bytes", vec![0xa0], false),
        (
            "negative output bytes",
            map(&[("output_bytes", vec![0x20])], false),
            false,
        ),
        (
            "float output bytes",
            map(&[("output_bytes", vec![0xf9, 0, 0])], false),
            false,
        ),
        ("trailing", trailing, false),
        (
            "huge array hint",
            with_unknown(vec![0x9b, 255, 255, 255, 255, 255, 255, 255, 255]),
            false,
        ),
        (
            "huge map hint",
            with_unknown(vec![0xbb, 255, 255, 255, 255, 255, 255, 255, 255]),
            false,
        ),
    ]
}

#[test]
fn module_output_wire_original_codec_forms_are_independent_oracles() {
    for (name, raw, expected) in wire_cases() {
        let actual = serde_cbor::from_slice::<ModuleOutput>(&raw);
        assert_eq!(actual.is_ok(), expected, "{name}: {actual:?}");
    }
    let sample = output();
    assert_eq!(
        serde_cbor::from_slice::<ModuleOutput>(&serde_cbor::to_vec(&sample).unwrap()).unwrap(),
        sample
    );
    let mut packed = sample;
    packed.tick_lifecycle = None;
    assert_eq!(
        serde_cbor::from_slice::<ModuleOutput>(&serde_cbor::ser::to_vec_packed(&packed).unwrap())
            .unwrap(),
        packed
    );
}

#[test]
fn module_output_wire_original_lifecycle_ignores_inactive_fields() {
    for (mode, ticks, expected) in [
        (
            "suspend",
            vec![0x9f, 0xbf, 0xff, 0xff],
            ModuleTickLifecycleDirective::Suspend,
        ),
        (
            "wake_after_ticks",
            vec![7],
            ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 7 },
        ),
    ] {
        let lifecycle = map(
            &[
                ("mode", text(mode)),
                ("ticks", ticks),
                ("unknown", vec![0xc0, 0]),
            ],
            true,
        );
        let raw = map(
            &[("tick_lifecycle", lifecycle), ("output_bytes", vec![0])],
            true,
        );
        assert_eq!(
            serde_cbor::from_slice::<ModuleOutput>(&raw)
                .unwrap()
                .tick_lifecycle,
            Some(expected)
        );
    }
}

#[test]
fn module_output_wire_original_float_and_unknown_depth_boundaries() {
    let mut floats = vec![
        ("negative zero", vec![0xf9, 0x80, 0], true),
        ("half finite", vec![0xf9, 0x3e, 0], true),
        ("infinity", vec![0xf9, 0x7c, 0], false),
        ("negative infinity", vec![0xf9, 0xfc, 0], false),
        ("NaN", vec![0xf9, 0x7e, 0], false),
    ];
    for (name, value, finite) in [
        ("negative zero", -0.0_f64, true),
        ("half finite", 1.5_f64, true),
        ("infinity", f64::INFINITY, false),
        ("negative infinity", f64::NEG_INFINITY, false),
        ("NaN", f64::NAN, false),
    ] {
        let mut single = vec![0xfa];
        single.extend((value as f32).to_bits().to_be_bytes());
        floats.push((name, single, finite));
        let mut double = vec![0xfb];
        double.extend(value.to_bits().to_be_bytes());
        floats.push((name, double, finite));
    }
    for (name, value, finite) in floats {
        let emit = map(&[("kind", text(name)), ("payload", value)], false);
        let mut emits = vec![0x81];
        emits.extend(emit);
        let raw = map(&[("output_bytes", vec![0]), ("emits", emits)], false);
        let decoded = serde_cbor::from_slice::<ModuleOutput>(&raw).unwrap();
        if finite {
            let actual = decoded.emits[0].payload.as_f64().unwrap();
            assert_eq!(
                actual.to_bits(),
                if name == "negative zero" {
                    (-0.0_f64).to_bits()
                } else {
                    1.5_f64.to_bits()
                }
            );
        } else {
            assert!(decoded.emits[0].payload.is_null(), "{name}");
        }
    }
    for (depth, accepted) in [(126, true), (127, false)] {
        for prefix in [0x81, 0xc0] {
            let mut value = vec![prefix; depth];
            value.push(0);
            let raw = with_unknown(value);
            assert_eq!(
                serde_cbor::from_slice::<ModuleOutput>(&raw).is_ok(),
                accepted,
                "outer map plus {depth} levels of {prefix:x}"
            );
        }
    }
    // A chunk is not an extra recursive serde container. At the same wire
    // boundary, indefinite string chunks remain accepted by the old codec.
    for value in [vec![0x7f, 0x61, b'x', 0xff], vec![0x5f, 0x41, 1, 0xff]] {
        let mut nested = vec![0x81; 126];
        nested.extend(value);
        assert!(serde_cbor::from_slice::<ModuleOutput>(&with_unknown(nested)).is_ok());
    }
}

#[test]
fn module_output_wire_truncated_lengths_remain_malformed_without_poison() {
    for header in [0x5b, 0x7b] {
        for indefinite in [false, true] {
            for payload in [vec![], vec![b'x'; 3]] {
                let mut value = vec![];
                if indefinite {
                    value.push(if header == 0x5b { 0x5f } else { 0x7f });
                }
                value.push(header);
                value.extend(0x1_0000_0000u64.to_be_bytes());
                value.extend(payload);
                let raw = map(&[("output_bytes", vec![0]), ("unknown", value)], false);
                assert_module_output_wire_err(
                    &serde_cbor::from_slice::<ModuleOutput>(&raw),
                    "serde_cbor::from_slice::<ModuleOutput>(&raw)",
                );
                let memory = MemoryBudget::new(8 << 20, 0).unwrap();
                let mut io = no_io();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
                assert!(
                    matches!(ctx.try_decode_module_output_wire(&raw, 1 << 20), Ok(None)),
                    "declared length is not executed work"
                );
                assert!(!ctx.is_poisoned());
                drop(ctx);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}

#[test]
fn module_output_wire_internal_content_rejects_i128_recursively_like_serde() {
    let mut integer = vec![0x3b];
    integer.extend((i64::MAX as u64 + 1).to_be_bytes());
    let mut array = vec![0x81];
    array.extend(&integer);
    let nested = map(&[("nested", integer.clone())], false);
    let mut bad_key = vec![0xa1];
    bad_key.extend(&integer);
    bad_key.push(0);
    for value in [integer.clone(), array, nested, bad_key] {
        for name in ["ticks", "unknown"] {
            for tag_first in [false, true] {
                let tag = ("mode", text("suspend"));
                let content = (name, value.clone());
                let lifecycle = if tag_first {
                    map(&[tag, content], false)
                } else {
                    map(&[content, tag], false)
                };
                let raw = map(
                    &[("output_bytes", vec![0]), ("tick_lifecycle", lifecycle)],
                    false,
                );
                assert_module_output_wire_err(
                    &serde_cbor::from_slice::<ModuleOutput>(&raw),
                    "serde_cbor::from_slice::<ModuleOutput>(&raw)",
                );
                let memory = MemoryBudget::new(8 << 20, 0).unwrap();
                let mut io = no_io();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
                assert!(
                    matches!(ctx.try_decode_module_output_wire(&raw, 1 << 20), Ok(None)),
                    "inactive internal content must keep the original rejection"
                );
                assert!(!ctx.is_poisoned());
                drop(ctx);
                assert_eq!(memory.used(), 0);
            }
        }
    }
    // Non-tag lifecycle keys are also collected through Serde Content.
    for nested in [false, true] {
        let mut lifecycle = vec![0xa2];
        lifecycle.extend(text("mode"));
        lifecycle.extend(text("suspend"));
        if nested {
            lifecycle.push(0x81);
        }
        lifecycle.extend(&integer);
        lifecycle.push(0);
        let raw = map(
            &[("output_bytes", vec![0]), ("tick_lifecycle", lifecycle)],
            false,
        );
        assert_module_output_wire_err(
            &serde_cbor::from_slice::<ModuleOutput>(&raw),
            "serde_cbor::from_slice::<ModuleOutput>(&raw)",
        );
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = no_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
        assert!(matches!(
            ctx.try_decode_module_output_wire(&raw, 1 << 20),
            Ok(None)
        ));
        assert!(!ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    // A top-level unknown field uses IgnoredAny, not internal Content.
    let raw = map(&[("output_bytes", vec![0]), ("unknown", integer)], false);
    assert!(serde_cbor::from_slice::<ModuleOutput>(&raw).is_ok());
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = no_io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, allowance(), 1000, || false).unwrap();
    assert!(
        ctx.try_decode_module_output_wire(&raw, 1 << 20)
            .unwrap()
            .is_some()
    );
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

fn assert_module_output_wire_err<T, E: std::fmt::Debug>(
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

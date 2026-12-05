//! Independent legacy-wire fixtures. The original codec remains the oracle.
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleEmit, ModuleOutput, ModuleTickLifecycleDirective};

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

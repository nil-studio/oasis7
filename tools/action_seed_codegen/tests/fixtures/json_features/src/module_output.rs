//! Exercise the raw guest reader under this fixture's actual unified features.
use super::*;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleOutput};

pub(super) fn exercise_contract(unsupported: bool) {
    let empty = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let mut regular = empty.clone();
    regular.new_state = Some(vec![1, 2, 3]);
    regular.effects.push(ModuleEffectIntent {
        kind: "network.send".into(),
        cap_ref: "cap".into(),
        cap_slot: Some("slot".into()),
        params: serde_json::json!({"nested":[true,-0.0,{"text":"é🙂"}]}),
    });
    let mut private = regular.clone();
    let mut object = serde_json::Map::new();
    object.insert(
        "$serde_json::private::RawValue".into(),
        serde_json::Value::String("{\"amount\":1.25,\"nested\":[\"é\",-0.0]}".into()),
    );
    private.effects[0].params = object.into();
    let samples = [
        Vec::new(),
        b"\xa1\x6coutput_bytes\x00".to_vec(),
        serde_cbor::to_vec(&regular).unwrap(),
        serde_cbor::to_vec(&private).unwrap(),
    ];
    for (index, raw) in samples.iter().enumerate() {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut allowance = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut allowance, work(), 100_000_000, || false)
                .unwrap();
        let before = memory.used();
        let result = ctx.try_decode_module_output_wire(raw, 1 << 20);
        if unsupported {
            assert!(matches!(
                result,
                Err(ControlPageError::Invalid(
                    "unsupported Action allocation contract"
                ))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
            drop(ctx);
            assert_eq!(memory.used(), 0);
            continue;
        }
        if index == 0 {
            assert!(result.unwrap().is_none());
            assert!(!ctx.is_poisoned());
            assert_eq!(memory.used(), before);
            let valid = serde_cbor::to_vec(&empty).unwrap();
            let paid = ctx
                .try_decode_module_output_wire(&valid, 1 << 20)
                .unwrap()
                .unwrap();
            let mut expected = empty.clone();
            expected.output_bytes = valid.len() as u64;
            assert_eq!(paid.output(), &expected);
            drop(ctx);
            assert_eq!(memory.used(), paid.reserved_owned_bytes());
            drop(paid);
            assert_eq!(memory.used(), 0);
            continue;
        }
        if index == 3 && cfg!(all(feature = "raw", feature = "float_roundtrip")) {
            assert!(matches!(
                result,
                Err(ControlPageError::Invalid(
                    "unsupported ModuleOutput raw JSON float_roundtrip"
                ))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
            drop(ctx);
            assert_eq!(memory.used(), 0);
            continue;
        }
        let paid = result.unwrap().unwrap();
        let mut expected: ModuleOutput = serde_cbor::from_slice(raw).unwrap();
        expected.output_bytes = raw.len() as u64;
        assert_eq!(paid.output(), &expected);
        assert_eq!(
            serde_cbor::to_vec(paid.output()).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );
        drop(ctx);
        assert_eq!(memory.used(), paid.reserved_owned_bytes());
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
    if !unsupported && !cfg!(feature = "float_roundtrip") {
        paired_raw_contract(&regular);
    }
}

// One aggregate oracle, consumed by the existing exact fixture test. It uses
// actual serde-CBOR/Value semantics under each unified dependency feature set.
fn paired_raw_contract(template: &ModuleOutput) {
    const TOKEN: &str = "$serde_json::private::RawValue";
    let json = serde_json::to_string(&serde_json::json!({
        "large": "escaped\n原件".repeat(1024), "nested": [true, -0.0, {"n": 1.25}]
    }))
    .unwrap();
    let wire = |text: &str, nonfirst: bool| {
        let mut object = serde_json::Map::new();
        if nonfirst {
            object.insert("!before-private-key".into(), true.into());
        }
        object.insert(TOKEN.into(), serde_json::Value::String(text.into()));
        let mut value = template.clone();
        value.effects[0].params = object.into();
        serde_cbor::to_vec(&value).unwrap()
    };
    let raw = wire(&json, false);
    let mut siblings = template.clone();
    siblings.effects[0].params = serde_json::json!([
        { TOKEN: "1" },
        { TOKEN: "2" },
    ]);
    let siblings_wire = serde_cbor::to_vec(&siblings).unwrap();
    for candidate in [
        &raw,
        &wire(&json, true),
        &wire("{\"partial\":[1,", false),
        &wire("{} true", false),
        &wire(" null", false),
        &wire("null\n", false),
        &wire("{\"$serde_json::private::RawValue\":\"1\"}", false),
        &wire("[{\"\\u0024serde_json::private::RawValue\":\"1\"}]", false),
        &wire("{\"a\":1,\"$serde_json::private::RawValue\":\"2\"}", false),
        &siblings_wire,
    ] {
        let original = serde_cbor::from_slice::<ModuleOutput>(candidate);
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000_000, || false).unwrap();
        let baseline = memory.used();
        let actual = ctx
            .try_decode_module_output_wire(candidate, 4 << 20)
            .unwrap();
        match (original, actual) {
            (Ok(mut original), Some(actual)) => {
                original.output_bytes = candidate.len() as u64;
                assert_eq!(actual.output(), &original);
                assert_eq!(
                    serde_cbor::to_vec(actual.output()).unwrap(),
                    serde_cbor::to_vec(&original).unwrap()
                );
                drop(ctx);
                assert_eq!(memory.used(), actual.reserved_owned_bytes());
                drop(actual);
            }
            (Err(_), None) => {
                assert!(!ctx.is_poisoned());
                assert_eq!(memory.used(), baseline);
                assert!(
                    ctx.try_decode_module_output_wire(b"\xa1\x6coutput_bytes\x00", 4096)
                        .unwrap()
                        .is_some()
                );
                drop(ctx);
            }
            _ => panic!("raw private-key success domain differs from the original codec"),
        }
        assert_eq!(memory.used(), 0);
    }
    let mut original: ModuleOutput = serde_cbor::from_slice(&raw).unwrap();
    original.output_bytes = raw.len() as u64;
    let attempt = |maximum| {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000_000, || false).unwrap();
        let accepted = match ctx.try_decode_module_output_wire(&raw, maximum) {
            Ok(Some(actual)) => {
                assert_eq!(
                    serde_cbor::to_vec(actual.output()).unwrap(),
                    serde_cbor::to_vec(&original).unwrap()
                );
                let retained = actual.reserved_owned_bytes();
                drop(ctx);
                assert_eq!(memory.used(), retained);
                drop(actual);
                true
            }
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                "ModuleOutput allocation",
            ))) => {
                assert!(ctx.is_poisoned());
                drop(ctx);
                false
            }
            _ => panic!("unexpected owned-graph admission result"),
        };
        assert_eq!(memory.used(), 0);
        accepted
    };
    let (mut low, mut high) = (0, 4 << 20);
    assert!(attempt(high));
    while low < high {
        let middle = low + (high - low) / 2;
        if attempt(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    assert!(low > 0);
    assert!(attempt(low));
    assert!(!attempt(low - 1));
}

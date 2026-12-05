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
}

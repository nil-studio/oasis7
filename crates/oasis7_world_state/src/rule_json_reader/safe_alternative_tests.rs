use super::*;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use serde_json::json;
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 1 << 28,
        max_depth: 128,
        max_map_keys: 4096,
        max_key_bytes: 1 << 20,
    }
}
fn source(operation: Value) -> Value {
    json!({"api_rev":1,"client_operation_id":"op","world_id":"world","genesis_digest":"digest","branch_id":"branch","reorg_epoch":0,"agent_id":"actor","owner_binding":"binding","owner_generation":1,"operation":operation})
}
#[test]
fn safe_alternative_json_matches_original_all_operations_and_invalid_shapes() {
    let operations = [
        json!({"operation":"propose","data":{"request_id":"r","original":{"goal":"move","waypoints":[{"x_cm":1,"y_cm":2,"z_cm":3}]},"valid_until_tick":9}}),
        json!({"operation":"reevaluate","data":{"request_id":"r","valid_until_tick":9}}),
        json!({"operation":"confirm","data":{"request_id":"r","generation":1,"candidate_id":"c","candidate_digest":"d","confirmation_id":"f","valid_until_tick":9}}),
        json!({"operation":"execute","data":{"request_id":"r","authorization_id":"a","execution_id":"e"}}),
        json!({"operation":"cancel","data":{"request_id":"r"}}),
        json!({"operation":"read","data":{"request_id":"r"}}),
    ];
    let mut cases = Vec::new();
    for operation in operations {
        let value = source(operation);
        cases.push(value.clone());
        let mut unknown = value.clone();
        unknown["zz_unknown"] = json!(0);
        cases.push(unknown);
        let mut bad_number = value.clone();
        bad_number["api_rev"] = json!(-1);
        cases.push(bad_number);
        let mut wrong = value.clone();
        wrong["operation"]["data"]["request_id"] = json!([1]);
        cases.push(wrong);
    }
    cases.extend([
        Value::Null,
        json!([]),
        source(json!({"operation":"unknown","data":{}})),
    ]);
    for value in cases {
        let expected = serde_json::from_value::<SafeAlternativeCommandV1>(value.clone());
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        match (
            expected,
            ctx.decode_tick_safe_alternative_command(&value, 1 << 20),
        ) {
            (Ok(expected), Ok(actual)) => assert_eq!(actual.command(), &expected),
            (Err(expected), Err(TickRuleDecodeFailure::Invalid(actual))) => {
                assert_eq!(actual.error().to_string(), expected.to_string());
                assert_eq!(actual.error().classify(), expected.classify());
                assert_eq!(
                    (actual.error().line(), actual.error().column()),
                    (expected.line(), expected.column())
                );
            }
            (expected, actual) => panic!("oracle mismatch {value:?}: {expected:?} {actual:?}"),
        }
        assert!(!ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn safe_alternative_root_limit_and_cancel_are_typed_control() {
    for mode in 0..3 {
        let value = source(json!({"operation":"read","data":{"request_id":"r"}}));
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || mode == 2).unwrap();
        let maximum = if mode == 0 {
            0
        } else {
            std::mem::size_of::<SafeAlternativeCommandV1>() - 1
        };
        assert!(matches!(
            ctx.decode_tick_safe_alternative_command(&value, maximum),
            Err(TickRuleDecodeFailure::Control(_))
        ));
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn safe_alternative_requires_the_exact_command_graph_budget() {
    let input = source(json!({"operation":"read","data":{"request_id":"r"}}));
    let exact = std::mem::size_of::<SafeAlternativeCommandV1>()
        + ["op", "world", "digest", "branch", "actor", "binding", "r"]
            .iter()
            .map(|text| text.len())
            .sum::<usize>();
    for limit in [exact - 1, exact] {
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let result = ctx.decode_tick_safe_alternative_command(&input, limit);
        if limit == exact {
            let owned = result.unwrap();
            assert_eq!(owned.reserved_owned_bytes(), exact);
            assert!(owned.uses_budget(&memory));
            assert_eq!(memory.used(), baseline + exact);
        } else {
            assert!(matches!(result, Err(TickRuleDecodeFailure::Control(_))));
            assert!(ctx.is_poisoned());
        }
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn safe_alternative_destination_and_original_error_hold_funding_after_context_drop() {
    for invalid in [false, true] {
        let mut value = source(json!({"operation":"read","data":{"request_id":"r"}}));
        if invalid {
            value["api_rev"] = json!("bad");
        }
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let held = ctx.decode_tick_safe_alternative_command(&value, 1 << 20);
        assert!(!matches!(held, Err(TickRuleDecodeFailure::Control(_))));
        let retained = match &held {
            Ok(value) => value.reserved_owned_bytes(),
            Err(TickRuleDecodeFailure::Invalid(error)) => error.reserved_owned_bytes(),
            _ => unreachable!(),
        };
        drop(ctx);
        drop(value);
        assert_eq!(memory.used(), retained);
        drop(held);
        assert_eq!(memory.used(), 0);
    }
}

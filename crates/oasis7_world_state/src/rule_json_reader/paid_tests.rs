//! Concrete paid Rule consumer: the source is the real paid ModuleOutput emit.
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::rules::{RuleDecision, TickRuleDecodeFailure};
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{CanonicalCborWorkV1, ModuleEmit, ModuleOutput};
use serde_json::{Value, json};

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 32,
        max_depth: 128,
        max_map_keys: 4096,
        max_key_bytes: 1 << 20,
    }
}
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn raw(value: Value) -> Vec<u8> {
    serde_cbor::to_vec(&ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![ModuleEmit {
            kind: "rule_decision".into(),
            payload: value,
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap()
}
fn decision(action: Value) -> Value {
    json!({"action_id": 7, "verdict":"modify", "override_action":action})
}
fn same_error(expected: &serde_json::Error, actual: &serde_json::Error) {
    assert_eq!(actual.to_string(), expected.to_string());
    assert_eq!(actual.classify(), expected.classify());
    assert_eq!(
        (actual.line(), actual.column()),
        (expected.line(), expected.column())
    );
}

#[test]
fn paid_rule_real_emit_all_92_actions_owned_graph_survives_source_and_context() {
    let mut actions: Vec<Value> = serde_json::from_str(include_str!(
        "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
    )).unwrap();
    let rotations: Value = serde_json::from_str(include_str!(
        "../../../oasis7_agent_api/src/world_action/test_data/action_serde_v2_rotation.json"
    ))
    .unwrap();
    for sample in rotations["samples"].as_array().unwrap() {
        actions.push(serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap());
    }
    assert_eq!(actions.len(), 92);
    for action in actions {
        let source = decision(action);
        let expected = serde_json::from_value::<RuleDecision>(source.clone()).unwrap();
        let encoded = raw(source);
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
        let output = ctx
            .try_decode_module_output_wire(&encoded, 8 << 20)
            .unwrap()
            .unwrap();
        let paid = ctx
            .decode_tick_rule_decision(&output.output().emits[0].payload, 8 << 20)
            .unwrap();
        assert_eq!(paid.decision(), &expected);
        assert_eq!(
            serde_json::to_string(paid.decision()).unwrap(),
            serde_json::to_string(&expected).unwrap()
        );
        drop(output);
        drop(ctx);
        assert_eq!(memory.used(), paid.reserved_owned_bytes());
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_rule_original_error_late_ownership_and_zero_owned_limit() {
    for source in [
        json!({"action_id":7,"verdict":"not-a-verdict"}),
        decision(json!({"type":"MoveAgent","data":{"agent_id":"a".repeat(4096),"to":[1]}})),
    ] {
        let encoded = raw(source);
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
        let output = ctx
            .try_decode_module_output_wire(&encoded, 8 << 20)
            .unwrap()
            .unwrap();
        let actual_source = &output.output().emits[0].payload;
        let old = serde_json::from_value::<RuleDecision>(actual_source.clone());
        match (old, ctx.decode_tick_rule_decision(actual_source, 8 << 20)) {
            (Err(expected), Err(TickRuleDecodeFailure::Invalid(actual))) => {
                same_error(&expected, actual.error());
                assert!(!ctx.is_poisoned());
                drop(output);
                drop(ctx);
                assert_eq!(memory.used(), actual.reserved_owned_bytes());
                drop(actual);
                assert_eq!(memory.used(), 0);
            }
            (Ok(expected), Ok(actual)) => assert_eq!(actual.decision(), &expected),
            (expected, actual) => panic!("paired domain: old={expected:?}, paid={actual:?}"),
        }
    }
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
    let source = json!({"action_id":7,"verdict":"allow"});
    assert!(matches!(
        ctx.decode_tick_rule_decision(&source, 0),
        Err(TickRuleDecodeFailure::Control(ControlPageError::Value(
            ValueTreeError::ResourceLimited("rule destination allocation")
        )))
    ));
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_rule_value_raw_private_direct_and_content_original_oracles() {
    use crate::control_page_cbor::{RuleJsonValueFailure, read_rule_json_value};
    use oasis7_proto::memory_budget::MemoryClass;
    use serde::Deserialize;
    let deeply_nested = format!("{}0{}", "[".repeat(128), "]".repeat(128));
    let over_nested = format!("{}0{}", "[".repeat(129), "]".repeat(129));
    let inputs = vec![
        json!({"$serde_json::private::RawValue":"{\"k\":[1,2,3]}"}),
        json!({"$serde_json::private::RawValue":"["}),
        json!({"$serde_json::private::RawValue":false}),
        json!({"$serde_json::private::RawValue":"1 trailing"}),
        json!({"$serde_json::private::RawValue":"\"nested text\""}),
        json!({"$serde_json::private::RawValue":" [1]"}),
        json!({"$serde_json::private::RawValue":"[1] "}),
        // RawValue checks whitespace before parsing the malformed JSON body.
        json!({"$serde_json::private::RawValue":" [,"}),
        // Syntax before a later RawValue token keeps the syntax error first.
        json!({"$serde_json::private::RawValue":"[? , {\"$serde_json::private::RawValue\":\"0\"}]"}),
        // A nested RawValue is reported before trailing garbage is examined.
        json!({"$serde_json::private::RawValue":"[{\"$serde_json::private::RawValue\":\"0\"}] garbage"}),
        json!({"$serde_json::private::RawValue":deeply_nested}),
        json!({"$serde_json::private::RawValue":over_nested}),
        json!({"nested":{},"other":[]}),
    ];
    for input in inputs {
        for buffered in [false, true] {
            let memory = MemoryBudget::new(32 << 20, 0).unwrap();
            let mut quota = io();
            let mut allowance = work();
            // Let the pinned serde_json recursion limit, rather than the
            // independent control depth limit, decide the deep raw case.
            allowance.max_depth = 512;
            let mut ctx =
                ControlPageContext::new(&memory, &mut quota, allowance, 100_000, || false).unwrap();
            // Physical Value::clone is a real, separately admitted source
            // producer. It intentionally does not deserialize/consume a magic
            // first key before the leaf under test can observe it.
            let bytes =
                ctx.tick_json_clone_allocation(&input, 0).unwrap() + std::mem::size_of::<Value>();
            let source = memory
                .reserve(bytes, MemoryClass::Ordinary)
                .unwrap()
                .retain(input.clone());
            let expected = if buffered {
                Value::deserialize(super::content::Borrowed(&source))
            } else {
                Value::deserialize(&*source)
            };
            let actual = if buffered {
                read_rule_json_value(
                    &mut ctx,
                    super::content::Borrowed(&source),
                    &source,
                    0,
                    8 << 20,
                )
            } else {
                read_rule_json_value(&mut ctx, &*source, &source, 0, 8 << 20)
            };
            let mut target_fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
            match (expected, actual) {
                (Ok(expected), Ok(actual)) => {
                    let actual = actual
                        .append_to(&mut target_fee)
                        .unwrap_or_else(|_| panic!("same-pool transfer"));
                    assert_eq!(actual, expected);
                    assert_eq!(
                        serde_json::to_string(&actual).unwrap(),
                        serde_json::to_string(&expected).unwrap()
                    );
                    drop(source);
                    drop(ctx);
                    assert_eq!(memory.used(), target_fee.bytes());
                    drop(actual);
                    drop(target_fee);
                }
                (Err(expected), Err(RuleJsonValueFailure::Invalid { error, fee })) => {
                    same_error(&expected, &error);
                    drop(source);
                    drop(ctx);
                    assert_eq!(memory.used(), fee.bytes());
                    drop(error);
                    drop(fee);
                    drop(target_fee);
                }
                (expected, _) => {
                    panic!("Value domain mismatch buffered={buffered}: expected={expected:?}")
                }
            }
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn paid_rule_repeated_set_candidates_do_not_accumulate_owned_credit() {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../../../fixtures/action_serde_v2/world_rule_direct.json"
    ))
    .unwrap();
    let mut action: Value = fixtures["samples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| serde_json::from_str::<Value>(s["wire_json"].as_str().unwrap()).unwrap())
        .find(|a| a["data"]["command"]["kind"] == "AuthorizeSupply")
        .unwrap();
    let key = "beneficiary".repeat(512);
    let mut retained = None;
    for duplicates in [2usize, 128] {
        action["data"]["command"]["data"]["beneficiaries"] = Value::Array(
            (0..duplicates)
                .map(|_| Value::String(key.clone()))
                .collect(),
        );
        let source = decision(action.clone());
        let expected = serde_json::from_value::<RuleDecision>(source.clone()).unwrap();
        let encoded = raw(source);
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
        let output = ctx
            .try_decode_module_output_wire(&encoded, 8 << 20)
            .unwrap()
            .unwrap();
        // Two candidates can overlap physically. Later duplicate candidates
        // must reuse that peak rather than accumulating all previous fees.
        let maximum = retained.map_or(8 << 20, |n| n + 2 * key.len());
        let paid = ctx
            .decode_tick_rule_decision(&output.output().emits[0].payload, maximum)
            .unwrap();
        assert_eq!(paid.decision(), &expected);
        match retained {
            Some(bytes) => assert_eq!(paid.reserved_owned_bytes(), bytes),
            None => retained = Some(paid.reserved_owned_bytes()),
        }
        drop(output);
        drop(ctx);
        assert_eq!(memory.used(), paid.reserved_owned_bytes());
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_rule_material_and_empty_trees_final_owned_limit_is_not_temporary_sum() {
    let sources = [
        decision(json!({"type":"MoveAgent","data":{"agent_id":"moving", "to":[1,2,3]}})),
        decision(json!({"type":"TransferMaterial","data":{
            "requester_agent_id":"a", "from_ledger":"world", "to_ledger":"agent:receiver",
            "kind":"iron", "amount":1, "distance_km":2
        }})),
        decision(json!({"type":"WorldServiceIntent","data":{"request":{}}})),
    ];
    for source in sources {
        let expected = serde_json::from_value::<RuleDecision>(source.clone()).unwrap();
        let mut retained = None;
        for _ in 0..2 {
            let encoded = raw(source.clone());
            let memory = MemoryBudget::new(16 << 20, 0).unwrap();
            let mut quota = io();
            let mut ctx =
                ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
            let output = ctx
                .try_decode_module_output_wire(&encoded, 8 << 20)
                .unwrap()
                .unwrap();
            let paid = ctx
                .decode_tick_rule_decision(
                    &output.output().emits[0].payload,
                    retained.unwrap_or(8 << 20),
                )
                .unwrap();
            assert_eq!(paid.decision(), &expected);
            retained = Some(paid.reserved_owned_bytes());
            drop(output);
            drop(ctx);
            assert_eq!(memory.used(), paid.reserved_owned_bytes());
            drop(paid);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn paid_rule_fixed_array_temporary_vec_is_released_before_retained_credit() {
    use super::{Input, Read, Seed};
    let source = json!(["one", "two"]);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
    let before = memory.used();
    let diagnostic = super::diagnostics::prepare(&source, &mut ctx).unwrap();
    let root = std::mem::size_of::<RuleDecision>();
    let budget = super::allocation::Budget::new(&mut ctx, root + 6).unwrap();
    let output = <Seed<[String; 2]> as Read>::read(Input {
        value: &source,
        content: false,
        offset: 0,
        policy: Some(&budget),
        depth: 0,
    })
    .unwrap();
    assert_eq!(output, ["one", "two"]);
    let state = budget.0.into_inner();
    // Only two String allocations remain. The constructor's temporary Vec
    // backing is neither in the retained sum nor alive under a detached fee.
    assert_eq!(state.fee.bytes(), root + 6);
    drop(diagnostic);
    drop(output);
    drop(state.fee);
    assert_eq!(memory.used(), before);
    drop(ctx);
    assert_eq!(memory.used(), 0);

    // The scalar result keeps neither DecimalU64's input String nor its
    // canonical u64 formatting temporary. Keep the graph limit at root only.
    for text in ["0", "18446744073709551615"] {
        let source = Value::String(text.into());
        let expected: oasis7_agent_api::game::DecimalU64 =
            serde_json::from_value(source.clone()).unwrap();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
        let before = memory.used();
        let diagnostic = super::diagnostics::prepare(&source, &mut ctx).unwrap();
        let budget = super::allocation::Budget::new(&mut ctx, root).unwrap();
        let actual = <Seed<oasis7_agent_api::game::DecimalU64> as Read>::read(Input {
            value: &source,
            content: false,
            offset: 0,
            policy: Some(&budget),
            depth: 0,
        })
        .unwrap();
        assert_eq!(actual, expected);
        let state = budget.0.into_inner();
        assert_eq!(state.fee.bytes(), root);
        drop(diagnostic);
        drop(state.fee);
        assert_eq!(memory.used(), before);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_rule_allow_default_empty_cost_uses_only_fresh_backing() {
    let source = json!({"action_id":7, "verdict":"allow"});
    let expected = serde_json::from_value::<RuleDecision>(source.clone()).unwrap();
    let encoded = raw(source);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
    let output = ctx
        .try_decode_module_output_wire(&encoded, 1 << 18)
        .unwrap()
        .unwrap();
    let paid = ctx
        .decode_tick_rule_decision(
            &output.output().emits[0].payload,
            std::mem::size_of::<RuleDecision>(),
        )
        .unwrap();
    assert_eq!(paid.decision(), &expected);
    assert_eq!(
        paid.reserved_owned_bytes(),
        std::mem::size_of::<RuleDecision>()
    );
    drop(output);
    drop(ctx);
    assert_eq!(memory.used(), paid.reserved_owned_bytes());
    drop(paid);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_rule_fatal_memory_cancel_and_panic_keep_original_context_and_source() {
    use oasis7_proto::memory_budget::MemoryClass;
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
    };
    for mode in 0..3 {
        let source = decision(json!({"type":"QueryObservation","data":{"agent_id":"a"}}));
        let encoded = raw(source);
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = io();
        let armed = Cell::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, || {
            if armed.get() && mode == 2 {
                panic!("paid Rule cancellation probe");
            }
            armed.get()
        })
        .unwrap();
        let output = ctx
            .try_decode_module_output_wire(&encoded, 1 << 18)
            .unwrap()
            .unwrap();
        let blocker = if mode == 0 {
            Some(
                memory
                    .reserve((1 << 20) - memory.used() - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            armed.set(true);
            None
        };
        if mode == 2 {
            assert!(
                catch_unwind(AssertUnwindSafe(|| ctx.decode_tick_rule_decision(
                    &output.output().emits[0].payload,
                    1 << 18
                )))
                .is_err()
            );
        } else {
            let failure = ctx.decode_tick_rule_decision(&output.output().emits[0].payload, 1 << 18);
            match (mode, failure) {
                (
                    0,
                    Err(TickRuleDecodeFailure::Control(ControlPageError::Value(
                        ValueTreeError::Memory(_),
                    ))),
                ) => {}
                (
                    1,
                    Err(TickRuleDecodeFailure::Control(ControlPageError::Value(
                        ValueTreeError::Cancelled,
                    ))),
                ) => {}
                (_, actual) => panic!("wrong first cause mode={mode}: {actual:?}"),
            }
        }
        assert!(ctx.is_poisoned());
        drop(blocker);
        drop(ctx);
        assert_eq!(memory.used(), output.reserved_owned_bytes());
        drop(output);
        assert_eq!(memory.used(), 0);
    }
}

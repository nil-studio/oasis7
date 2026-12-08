use super::*;
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryBudget, requested_btree_bytes};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use serde_json::Value;
use std::cell::Cell;

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn work(visits: u64, bytes: u64, depth: usize) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: visits,
        bytes_remaining: bytes,
        max_depth: depth,
        max_map_keys: 0,
        max_key_bytes: 0,
    }
}

#[test]
fn json_clone_measures_destination_lengths_without_reserving_memory() {
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64, 64, 8), 0, || false).unwrap();
    let mut item = String::with_capacity(256);
    item.push_str("你好");
    let mut values = Vec::with_capacity(16);
    values.push(Value::String(item));
    let mut object = serde_json::Map::new();
    object.insert("v".into(), Value::Array(values));
    let before = memory.used();
    assert_eq!(
        ctx.tick_json_clone_allocation(&Value::Object(object), 0)
            .unwrap(),
        requested_btree_bytes::<String, Value>(1).unwrap() + 1 + size_of::<Value>() + "你好".len()
    );
    assert_eq!(memory.used(), before);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn clone_and_retained_account_for_different_container_backing() {
    let memory = MemoryBudget::new(2048, 0).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(100, 100, 8), 0, || false).unwrap();
    let mut source = Vec::with_capacity(5);
    source.push(String::with_capacity(20));
    let mut measure = Work {
        ctx: &mut ctx,
        fresh_empty_trees: false,
    };
    assert_eq!(
        children::<false, _, _>(&source, &mut measure, 0).unwrap(),
        size_of::<String>()
    );
    assert_eq!(
        children::<true, _, _>(&source, &mut measure, 0).unwrap(),
        source.capacity() * size_of::<String>() + source[0].capacity()
    );
    let tree = BTreeMap::<u32, u64>::new();
    assert_eq!(children::<false, _, _>(&tree, &mut measure, 0).unwrap(), 0);
    assert_eq!(
        children::<true, _, _>(&tree, &mut measure, 0).unwrap(),
        requested_btree_bytes::<u32, u64>(1).unwrap()
    );
    measure.fresh_empty_trees = true;
    assert_eq!(children::<true, _, _>(&tree, &mut measure, 0).unwrap(), 0);
}

#[test]
fn json_clone_exact_work_limit_succeeds_and_each_shortfall_latches() {
    let source = Value::Array(vec![Value::String("abc".into())]);
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(5, 3, 3), 0, || false).unwrap();
    assert_eq!(
        ctx.tick_json_clone_allocation(&source, 0).unwrap(),
        size_of::<Value>() + 3
    );
    drop(ctx);

    for (limit, expected) in [
        (work(4, 3, 3), "control consumer visits"),
        (work(5, 2, 3), "control consumer bytes"),
        (work(5, 3, 2), "control consumer depth"),
    ] {
        let mut ctx = ControlPageContext::new(&memory, &mut io, limit, 0, || false).unwrap();
        let before = memory.used();
        assert!(matches!(
            ctx.tick_json_clone_allocation(&source, 0),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(reason))) if reason == expected
        ));
        assert!(matches!(
            ctx.tick_json_clone_allocation(&Value::Null, 0),
            Err(ControlPageError::Poisoned)
        ));
        assert_eq!(memory.used(), before);
    }
}

#[test]
fn json_clone_cancellation_during_nested_measurement_latches() {
    let memory = MemoryBudget::new(2048, 0).unwrap();
    let mut io = quota();
    let checks = Cell::new(0);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(100, 100, 8), 0, || {
        checks.set(checks.get() + 1);
        checks.get() >= 8
    })
    .unwrap();
    let before = memory.used();
    assert!(matches!(
        ctx.tick_json_clone_allocation(&Value::Array(vec![Value::String("abc".into())]), 0),
        Err(ControlPageError::Value(ValueTreeError::Cancelled))
    ));
    assert_eq!(checks.get(), 8);
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), before);
}

#[test]
fn nested_json_at_integer_maximum_depth_fails_without_panicking() {
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(100, 100, usize::MAX), 0, || false).unwrap();
    assert!(matches!(
        ctx.tick_json_clone_allocation(&Value::Array(vec![Value::Null]), usize::MAX),
        Err(ControlPageError::Invalid("typed owned graph size"))
    ));
    assert!(ctx.is_poisoned());
}

#[test]
fn generated_action_funds_the_exact_copy_and_retains_it_after_context_drop() {
    use crate::events::Action;

    let mut id = String::with_capacity(128);
    id.push_str("funded-界");
    let bytes = size_of::<Action>() + id.len();
    let action = Action::QueryObservation { agent_id: id };
    for allowance in [0, bytes - 1, bytes] {
        let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(2, 10, 1), 0, || false).unwrap();
        let result = ctx.clone_tick_action_graph(&action, bytes);
        if allowance < bytes {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
            continue;
        }
        let owned = result.unwrap();
        drop(ctx);
        assert_eq!(owned.value(), &action);
        assert_eq!(memory.used(), bytes);
        drop(owned);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn generated_action_short_work_and_clone_ceiling_fail_before_payment() {
    use crate::events::Action;

    let action = Action::QueryObservation {
        agent_id: "abcd".into(),
    };
    let bytes = size_of::<Action>() + 4;
    let memory = MemoryBudget::new(2048, 0).unwrap();
    let mut io = quota();

    for (limit, maximum, expected) in [
        (work(1, 4, 1), bytes, "control consumer visits"),
        (work(2, 3, 1), bytes, "control consumer bytes"),
        (work(2, 4, 1), bytes - 1, "typed owned graph allocation"),
    ] {
        let mut ctx = ControlPageContext::new(&memory, &mut io, limit, 0, || false).unwrap();
        assert!(matches!(
            ctx.clone_action_graph(&action, maximum),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(reason))) if reason == expected
        ));
        assert!(matches!(
            ctx.clone_action_graph(&action, bytes),
            Err(ControlPageError::Poisoned)
        ));
        assert_eq!(memory.used(), 1024);
    }
}

#[test]
fn pricing_preserves_envelope_provenance_and_override_clears_it() {
    use crate::events::{Action, ActionEnvelope};

    let source: ActionEnvelope = serde_json::from_value(serde_json::json!({
        "id": 73,
        "action": Action::QueryObservation { agent_id: "original".into() },
        "governance_authorization": {
            "schema_version": 1, "world_id": "world-β", "chain_id": "chain",
            "genesis_digest": "a".repeat(64), "parent_position": 19,
            "parent_record_id": "parent", "parent_state_root": "b".repeat(64),
            "policy_digest": "c".repeat(64), "controller_account_id": "controller",
            "nonce": 23, "valid_from_position": 17, "valid_through_position": 29,
            "signatures": {"signer": "signed-界"}
        },
        "committed_recipe_origin": {
            "submission": {
                "verified_player_id": "player", "public_key": "d".repeat(64),
                "auth_nonce": 31, "hosted_registration_nonce": "registration",
                "requester_agent_id": "agent", "factory_id": "factory", "recipe_id": "recipe"
            },
            "consensus_action_id": 37, "consensus_submitter_player_id": "player",
            "action_payload_hash": "e".repeat(64), "committed_height": 41,
            "action_root": "f".repeat(64)
        }
    }))
    .unwrap();
    let action = Action::QueryObservation {
        agent_id: "pricing-界".into(),
    };
    let mut expected = source.clone();
    expected.action = action.clone();
    let memory = MemoryBudget::new(16 << 10, 0).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(500, 4096, 16), 0, || false).unwrap();
    let pricing = ctx
        .clone_pricing_action_envelope(&source, &action, usize::MAX)
        .unwrap();
    let override_clone = ctx
        .clone_override_action_envelope(&action, 91, usize::MAX)
        .unwrap();
    assert!(pricing.uses_budget(&memory));
    assert!(override_clone.uses_budget(&memory));
    drop(ctx);
    assert_eq!(pricing.envelope(), &expected);
    assert_eq!(
        override_clone.envelope(),
        &ActionEnvelope {
            id: 91,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        }
    );
    assert!(memory.used() > 2 * size_of::<ActionEnvelope>());
    drop((pricing, override_clone));
    assert_eq!(memory.used(), 0);
}

#[test]
fn generated_domain_event_clone_keeps_nested_mailbox_notes_funded() {
    use crate::events::DomainEvent;

    let source = DomainEvent::ActionAccepted {
        action_id: 3,
        action_kind: "query".into(),
        actor_id: "agent".into(),
        eta_ticks: 0,
        notes: vec!["one".into(), "二".into()],
    };
    let bytes = size_of::<DomainEvent>() + 2 * size_of::<String>() + 10 + 3 + "二".len();
    let memory = MemoryBudget::new(1024 + bytes, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(50, 50, 8), 0, || false).unwrap();
    let owned = ctx.clone_tick_domain_event_graph(&source, bytes).unwrap();
    drop(ctx);
    assert_eq!(
        serde_json::to_value(owned.value()).unwrap(),
        serde_json::to_value(&source).unwrap()
    );
    assert_eq!(memory.used(), bytes);
    drop(owned);
    assert_eq!(memory.used(), 0);
}

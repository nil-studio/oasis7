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

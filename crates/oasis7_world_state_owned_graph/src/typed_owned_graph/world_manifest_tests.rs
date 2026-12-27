use super::*;
use crate::manifest::Manifest;
use oasis7_proto::memory_budget::MemoryBudget;

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}
fn manifest() -> Manifest {
    Manifest {
        version: 73,
        content: serde_json::Value::String("configuration".into()),
    }
}

#[test]
fn world_manifest_clone_and_parts_exact_budget_keep_complete_source_graph() {
    // Independent layout oracle: inline Manifest already contains Value;
    // its sole dynamic allocation is the string backing copied at its length.
    let n = size_of::<Manifest>() + "configuration".len();
    for parts in [false, true] {
        for available in [0, n - 1, n] {
            let memory = MemoryBudget::new(1024 + available, 0).unwrap();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
            let mut source = manifest();
            if let serde_json::Value::String(text) = &mut source.content {
                text.reserve(4096);
            }
            let result = if parts {
                ctx.construct_tick_world_manifest(ManifestParts::borrow_fields(&source), n)
            } else {
                ctx.clone_tick_world_manifest_graph(&source, n)
            };
            if available < n {
                assert_world_manifest_err(&result, "result");
                assert!(ctx.is_poisoned());
                assert_eq!(memory.used(), 1024);
            } else {
                let owned = result.unwrap();
                assert_eq!(owned.value(), &manifest());
                assert!(owned.uses_budget(&memory));
                drop(source);
                drop(ctx);
                assert_eq!(memory.used(), n);
                drop(owned);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}

#[test]
fn world_manifest_transfer_requires_empty_same_pool_slot_and_keeps_fee() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
    let source = manifest();
    let mut slot = None;
    let mut wrong = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    let owned = ctx
        .clone_tick_world_manifest_graph(&source, 1 << 19)
        .unwrap();
    assert_world_manifest_err(
        &owned.prepare_into_slot(&mut slot, &mut wrong),
        "owned.prepare_into_slot(&mut slot, &mut wrong)",
    );
    assert!(slot.is_none());
    assert_eq!(memory.used(), 1024);
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    slot = Some(manifest());
    let owned = ctx
        .clone_tick_world_manifest_graph(&source, 1 << 19)
        .unwrap();
    assert_world_manifest_err(
        &owned.prepare_into_slot(&mut slot, &mut fee),
        "owned.prepare_into_slot(&mut slot, &mut fee)",
    );
    assert_eq!(slot.as_ref(), Some(&source));
    assert_eq!(memory.used(), 1024);
    drop(slot.take());
    let owned = ctx
        .clone_tick_world_manifest_graph(&source, 1 << 19)
        .unwrap();
    owned.prepare_into_slot(&mut slot, &mut fee).unwrap();
    drop(source);
    drop(ctx);
    assert_eq!(slot.as_ref(), Some(&manifest()));
    assert_eq!(memory.used(), size_of::<Manifest>() + "configuration".len());
    drop(slot);
    drop(fee);
    assert_eq!(memory.used(), 0);
}

#[test]
fn concrete_manifest_canonical_reader_retains_a_paid_copy() {
    let source = manifest();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let original = ctx.canonical_bytes(&source, 1 << 19).unwrap();
    let owned = ctx.decode_tick_world_manifest(&original, 1 << 19).unwrap();
    assert_eq!(owned.value(), &source);
    drop(original);
    drop(ctx);
    assert_eq!(memory.used(), owned.fee.bytes());
    drop(owned);
    assert_eq!(memory.used(), 0);
}

#[test]
fn world_manifest_drop_source_visits_real_capacity_without_minting_fee() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut q = quota();
    let mut source = manifest();
    if let serde_json::Value::String(text) = &mut source.content {
        text.reserve(4096);
    }
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
    ctx.visit_tick_world_manifest_drop_source(&source, 0)
        .unwrap();
    assert_eq!(memory.used(), 1024);
    drop(ctx);
    let mut exhausted = work();
    exhausted.visits_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut q, exhausted, 100000, || false).unwrap();
    assert_world_manifest_err(
        &ctx.visit_tick_world_manifest_drop_source(&source, 0),
        "ctx.visit_tick_world_manifest_drop_source(&source, 0)",
    );
    assert!(ctx.is_poisoned());
    assert_eq!(source, manifest());
    assert_eq!(memory.used(), 1024);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

fn assert_world_manifest_err<T, E: std::fmt::Debug>(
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

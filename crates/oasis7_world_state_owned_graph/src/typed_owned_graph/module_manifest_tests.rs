use super::*;
use oasis7_wasm_abi::{
    ModuleAbiContract, ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, ModuleSubscription,
};
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}
fn source() -> ModuleManifest {
    ModuleManifest {
        module_id: "module".into(),
        name: "Module".into(),
        version: "1".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Rule,
        wasm_hash: "hash".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![],
        required_caps: vec!["read".into()],
        abi_contract: ModuleAbiContract::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    }
}
fn clone_bytes() -> usize {
    size_of::<ModuleManifest>() + 30 + 2 * size_of::<String>()
}
#[test]
fn manifest_clone_exact_n_ignores_source_spare_capacity_and_retains_fee() {
    let n = clone_bytes();
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let mut original = source();
        original.module_id.reserve(2048);
        original.exports.reserve(128);
        original.exports[0].reserve(1024);
        let result = ctx.clone_tick_module_manifest_graph(&original, n);
        if available < n {
            assert_module_manifest_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owned = result.unwrap();
            assert_eq!(owned.manifest(), &source());
            assert_eq!(owned.manifest().module_id.capacity(), "module".len());
            assert_eq!(owned.manifest().exports.capacity(), 1);
            drop(original);
            drop(ctx);
            assert_eq!(memory.used(), n);
            assert_eq!(owned.manifest().exports[0], "run");
            drop(owned);
            assert_eq!(memory.used(), 0);
        }
    }
}
#[test]
fn concrete_manifest_visits_charge_existing_graph_without_new_memory_or_mint() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let n = clone_bytes();
    let owned = {
        let mut foreign_io = quota();
        let mut foreign_ctx =
            ControlPageContext::new(&foreign, &mut foreign_io, work(), 100_000, || false).unwrap();
        foreign_ctx
            .clone_tick_module_manifest_graph(&source(), n)
            .unwrap()
    };
    let world = crate::manifest::Manifest {
        version: 3,
        content: serde_json::json!({"nested": ["text", {}]}),
    };
    let before = memory.used();
    ctx.visit_tick_world_manifest_hash_source(&world, 0)
        .unwrap();
    ctx.visit_tick_module_manifest_hash_source(owned.manifest(), 0)
        .unwrap();
    assert_eq!(memory.used(), before);
    assert_eq!(foreign.used(), n);
    let copied = ctx
        .clone_tick_module_manifest_graph(owned.manifest(), n)
        .unwrap();
    assert_eq!(memory.used(), before + n);
    assert_eq!(foreign.used(), n);
    drop(owned);
    assert_eq!(foreign.used(), 0);
    assert_eq!(copied.manifest(), &source());
    drop(copied);
    assert_eq!(memory.used(), 1024);
}
#[test]
fn both_hash_sources_enforce_actual_nested_depth_work_and_cancellation() {
    for world_source in [false, true] {
        for mode in 0..5 {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut limits = work();
            if mode == 0 {
                limits.visits_remaining = 0;
            }
            if mode == 1 {
                limits.bytes_remaining = 0;
            }
            if mode == 2 {
                limits.max_depth = 2;
            }
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, limits, 100_000, move || mode == 3)
                    .unwrap();
            let world = crate::manifest::Manifest {
                version: 3,
                content: serde_json::json!([[[["deep"]]]]),
            };
            let mut module = source();
            module.subscriptions.push(ModuleSubscription {
                event_kinds: vec![],
                action_kinds: vec![],
                stage: None,
                filters: Some(serde_json::json!([[[["deep"]]]])),
            });
            let before = memory.used();
            let depth = if mode == 4 { 65 } else { 0 };
            let result = if world_source {
                ctx.visit_tick_world_manifest_hash_source(&world, depth)
            } else {
                ctx.visit_tick_module_manifest_hash_source(&module, depth)
            };
            assert_module_manifest_err(&result, format!("world={world_source} mode={mode}"));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
            assert_module_manifest_err(
                &ctx.visit_tick_module_manifest_hash_source(&module, 0),
                "ctx.visit_tick_module_manifest_hash_source(&module, 0)",
            );
        }
    }
}
#[test]
fn manifest_clone_maximum_and_unwind_release_only_destination_pool() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    assert_module_manifest_err(
        &ctx.clone_tick_module_manifest_graph(&source(), clone_bytes() - 1),
        "ctx.clone_tick_module_manifest_graph(&source(), clone_bytes() - 1)",
    );
    assert_eq!(memory.used(), before);
    drop(ctx);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    assert_module_manifest_err(
        &std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _owned = ctx
                .clone_tick_module_manifest_graph(&source(), clone_bytes())
                .unwrap();
            assert_eq!(memory.used(), before + clone_bytes());
            panic!("drop paid module manifest");
        })),
        "std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let _owned...",
    );
    assert_eq!(memory.used(), before);
}

fn assert_module_manifest_err<T, E: std::fmt::Debug>(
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

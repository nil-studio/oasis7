use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::ModuleVmFailureView;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleArtifact, ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::sync::{Arc, atomic::AtomicBool};

fn owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 100_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
macro_rules! fixture {
    ($world:expr; $memory:ident,$pages:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$backend:ident,$stage:ident; $cancel:expr) => {
        let $memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let $pages = pages(&$memory);
        let $owner = owner($world, &$pages);
        let mut quota = quota();
        let mut $ctx =
            ControlPageContext::new(&$memory, &mut quota, work(), 1_000_000, $cancel).unwrap();
        let mut $tx = ExecutionTransaction::begin(
            parent($owner.roots().clone()),
            [8; 32],
            &$pages,
            &$memory,
            limits(),
        )
        .unwrap();
        let mut $sink = $pages.clone();
        let $backend =
            IndexedCommandControl::new(&mut $tx, &$pages, &mut $sink, &mut $ctx, 8192, 1 << 20)
                .unwrap();
        let $stage = TrustedCommandStage::new_indexed(owner_world(&$owner), &$backend).unwrap();
    };
}
macro_rules! finish {
    ($memory:ident,$pages:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$backend:ident,$stage:ident) => {
        drop($stage);
        drop($backend);
        drop($tx);
        drop($ctx);
        drop($owner);
        drop($sink);
        drop($pages);
        assert_eq!($memory.used(), 0);
    };
}
fn manifest(hash: &str) -> ModuleManifest {
    ModuleManifest {
        module_id: "manifest-id".into(),
        name: "module".into(),
        version: "1".into(),
        kind: oasis7_wasm_abi::ModuleKind::Pure,
        role: Default::default(),
        wasm_hash: hash.into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    }
}
fn artifact(hash: &str) -> ModuleArtifact {
    ModuleArtifact {
        wasm_hash: hash.into(),
        bytes: Arc::from(&[1, 2, 3][..]),
    }
}
fn worker<'a>(cancelled: &'a AtomicBool) -> RawCommandWorker<'a> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(std::path::Path::new(
            "/missing-not-invoked-worker",
        )),
        limits: WorkerLimitsV1 {
            address_space_bytes: 1 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: 1 << 20,
    }
}

#[test]
fn ordinary_request_refreshes_lru_command_preserves_and_latest_artifact_is_explicit() {
    let mut world = World::new();
    world.module_cache.set_max_cached_modules(2);
    world.module_cache.insert(artifact("a"));
    world.module_cache.insert(artifact("b"));
    let mut expected = world.module_cache.clone();
    let mut latest = World::new();
    latest
        .module_artifact_bytes
        .insert("c".into(), Arc::from(vec![3u8; 8193]));
    fixture!(world; memory,pages,owner,ctx,tx,sink,backend,stage; || false);
    let mut stage = stage;
    let mut input = Vec::with_capacity(64 << 10);
    input.extend_from_slice(&[4, 5, 6]);
    for (hash, recency) in [
        ("a", CacheRecency::Refresh),
        ("b", CacheRecency::Preserve),
        ("c", CacheRecency::Refresh),
    ] {
        let manifest = manifest(hash);
        let prepared = stage
            .prepare_indexed_module_request(
                &backend,
                IndexedModuleRequestInput {
                    manifest: &manifest,
                    module_id: "actual-instance",
                    trace_id: "trace",
                    bytes: &input,
                },
                ModuleReadView::base(&latest),
                recency,
            )
            .unwrap();
        let request = prepared.request().unwrap();
        assert_eq!(request.module_id, "actual-instance");
        assert_ne!(request.module_id, manifest.module_id);
        assert_eq!(request.input, vec![4, 5, 6]);
        assert_eq!(request.input.capacity(), 3);
        if hash == "c" {
            assert_eq!(request.wasm_bytes.len(), 8193);
            assert!(
                Arc::ptr_eq(
                    &request.wasm_bytes,
                    latest.module_artifact_bytes.get("c").unwrap()
                ),
                "Base Shared must clone the original Arc rather than copy its bytes"
            );
        } else {
            assert_eq!(request.wasm_bytes.as_ref(), &[1, 2, 3]);
        }
        drop(prepared); // the request's Arc cannot escape its Stage backing owner
        match hash {
            "a" => {
                expected.get("a").unwrap();
            }
            "b" => {}
            "c" => expected.insert(ModuleArtifact {
                wasm_hash: "c".into(),
                bytes: Arc::clone(latest.module_artifact_bytes.get("c").unwrap()),
            }),
            _ => unreachable!(),
        }
        assert_eq!(stage.module_cache, expected);
    }
    let mut hit_baseline = None;
    for _ in 0..12 {
        let manifest = manifest("c");
        let prepared = stage
            .prepare_indexed_module_request(
                &backend,
                IndexedModuleRequestInput {
                    manifest: &manifest,
                    module_id: "actual-instance",
                    trace_id: "trace",
                    bytes: &input,
                },
                ModuleReadView::base(&latest),
                CacheRecency::Refresh,
            )
            .unwrap();
        assert_eq!(prepared.request().unwrap().wasm_hash, "c");
        drop(prepared);
        let used = memory.used();
        if let Some(previous) = hit_baseline {
            assert_eq!(used, previous);
        }
        hit_baseline = Some(used);
    }
    assert!(!stage.base.module_artifact_bytes.contains_key("c"));
    assert!(stage.module_cache.peek("c").is_some());
    let old_backing = Arc::downgrade(latest.module_artifact_bytes.get("c").unwrap());
    for hash in ["d", "e"] {
        latest
            .module_artifact_bytes
            .insert(hash.into(), artifact(hash).bytes);
        let manifest = manifest(hash);
        let prepared = stage
            .prepare_indexed_module_request(
                &backend,
                IndexedModuleRequestInput {
                    manifest: &manifest,
                    module_id: "actual-instance",
                    trace_id: "trace",
                    bytes: &input,
                },
                ModuleReadView::base(&latest),
                CacheRecency::Refresh,
            )
            .unwrap();
        assert!(prepared.request().is_some());
        drop(prepared);
    }
    drop(latest.module_artifact_bytes.remove("c"));
    drop(expected);
    assert!(stage.module_cache.peek("c").is_none());
    assert!(
        stage
            .module_cache_additions
            .iter()
            .any(|value| value.wasm_hash == "c")
    );
    assert!(old_backing.upgrade().is_some());
    assert!(
        stage.indexed_seed_fees.as_ref().unwrap().cache.bytes()
            >= super::super::indexed_memory::artifact_backing_bytes(8193).unwrap()
    );
    drop(old_backing);
    drop(input);
    drop(latest);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn ordinary_missing_artifact_preserves_hot_vm_detail_and_owner_without_poison() {
    struct MustNotCall;
    impl ModuleSandbox for MustNotCall {
        fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            panic!("missing artifact must fail before provider invocation")
        }
    }
    let manifest = manifest("missing-原始\n\"");
    let original = World::new();
    let mut hot = TrustedCommandStage::new(&original).unwrap();
    let expected = hot
        .call_module_raw("instance", "trace", vec![1], &manifest, &mut MustNotCall)
        .unwrap_err();
    let mut world = World::new();
    // This base artifact must NOT silently substitute for an absent latest map.
    world
        .module_artifact_bytes
        .insert(manifest.wasm_hash.clone(), Arc::from(&[1, 2, 3][..]));
    fixture!(world; memory,pages,owner,ctx,tx,sink,backend,stage; || false);
    let mut stage = stage;
    let cancelled = AtomicBool::new(false);
    let next = stage.next_event_id();
    let result = stage.call_indexed_ordinary_module_raw(
        &backend,
        OrdinaryRawModuleInput {
            module_id: "instance",
            trace_id: "trace",
            bytes: &[1],
            manifest: &manifest,
        },
        ModuleReadView::base(&World::new()),
        &worker(&cancelled),
    );
    let Err(ModuleCallFailureForTarget::Vm(failure)) = result else {
        panic!("expected original missing-artifact VM outcome");
    };
    assert_eq!(failure.failure(), &expected);
    assert!(!backend.has_failure());
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(stage.next_event_id(), next);
    assert!(stage.events.is_empty());
    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert!(memory.used() > 0); // the funded VM is the only remaining owner
    drop(failure);
    assert_eq!(memory.used(), 0);
}

#[test]
fn ordinary_request_memory_and_cancel_restore_typed_fatal_before_worker() {
    for mode in 0..2 {
        let stop = std::cell::Cell::new(false);
        fixture!(World::new(); memory,pages,owner,ctx,tx,sink,backend,stage; || stop.get());
        let mut stage = stage;
        let filler = if mode == 0 {
            Some(
                memory
                    .reserve((256 << 20) - memory.used() - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            stop.set(true);
            None
        };
        let manifest = manifest("absent");
        let cancelled = AtomicBool::new(false);
        let next = stage.next_event_id();
        let result = stage.call_indexed_ordinary_module_raw(
            &backend,
            OrdinaryRawModuleInput {
                module_id: "instance",
                trace_id: "trace",
                bytes: &[],
                manifest: &manifest,
            },
            ModuleReadView::base(&World::new()),
            &worker(&cancelled),
        );
        if mode == 0 {
            assert!(matches!(
                &result,
                Err(ModuleCallFailureForTarget::Fatal(
                    PagedActionError::Execution(
                        oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
                    )
                ))
            ));
        } else {
            assert!(matches!(
                &result,
                Err(ModuleCallFailureForTarget::Fatal(PagedActionError::Page(
                    ControlPageError::Value(
                        oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                    )
                )))
            ));
        }
        assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        assert_eq!(stage.next_event_id(), next);
        assert!(stage.events.is_empty());
        drop(result);
        drop(filler);
        finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
    }
}

#[test]
fn ordinary_raw_rejects_hot_stage_with_sticky_real_control_cause() {
    fixture!(World::new(); memory,pages,owner,ctx,tx,sink,backend,stage; || false);
    let hot_world = World::new();
    let mut hot = TrustedCommandStage::new(&hot_world).unwrap();
    let manifest = manifest("hash");
    let cancelled = AtomicBool::new(false);
    let result = hot.call_indexed_ordinary_module_raw(
        &backend,
        OrdinaryRawModuleInput {
            module_id: "instance",
            trace_id: "trace",
            bytes: &[],
            manifest: &manifest,
        },
        ModuleReadView::base(&World::new()),
        &worker(&cancelled),
    );
    assert!(matches!(
        &result,
        Err(ModuleCallFailureForTarget::Fatal(PagedActionError::Page(
            ControlPageError::Invalid("ordinary raw Stage is not indexed")
        )))
    ));
    assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(stage.next_event_id(), owner_world(&owner).next_event_id);
    drop(result);
    drop(hot);
    drop(hot_world);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

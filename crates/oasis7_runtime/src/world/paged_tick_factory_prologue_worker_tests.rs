//! Actual Linux provider plus the original Hot Wasmtime oracle, run by CI.
use super::*;
use crate::world::paged_actions::raw_command_worker_tests::{binary, install};
use crate::world::paged_actions::tests::bootstrap_at_world_time as bootstrap;
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry, ModuleRole,
    ModuleSubscription, ModuleSubscriptionStage,
};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};

fn state_sensitive_artifact(first: &[u8], second: &[u8]) -> Vec<u8> {
    let output = |state: &[u8]| {
        serde_cbor::to_vec(&ModuleOutput {
            new_state: Some(state.to_vec()),
            effects: Vec::new(),
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 0,
        })
        .unwrap()
    };
    let first_output = output(first);
    let second_output = output(second);
    let marker = serde_cbor::to_vec(&first.to_vec()).unwrap();
    let escape = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|b| format!("\\{b:02x}"))
            .collect::<String>()
    };
    let first_byte = marker[0];
    let comparisons = marker.iter().enumerate().skip(1).map(|(offset, byte)| format!(
        "local.get $p local.get $i i32.add i32.const {offset} i32.add i32.load8_u i32.const {byte} i32.eq i32.and"
    )).collect::<Vec<_>>().join("\n");
    // Choose through the real encoded SDK state, not a host-side invocation
    // counter. Both executors run exactly these original artifact bytes.
    format!(
        r#"(module (memory (export "memory") 1 1)
        (data (i32.const 16) "{}") (data (i32.const 8192) "{}")
        (func (export "alloc") (param i32) (result i32) i32.const 32768)
        (func (export "reduce") (param $p i32) (param $n i32) (result i32 i32)
            (local $i i32) (local $found i32)
            block $done loop $scan
                local.get $i i32.const {} i32.add local.get $n i32.gt_u br_if $done
                local.get $p local.get $i i32.add i32.load8_u i32.const {first_byte} i32.eq
                if i32.const 1 {comparisons}
                    if i32.const 1 local.set $found br $done end
                end
                local.get $i i32.const 1 i32.add local.set $i br $scan
            end end
            local.get $found if (result i32 i32)
                i32.const 8192 i32.const {}
            else i32.const 16 i32.const {} end))"#,
        escape(&first_output),
        escape(&second_output),
        marker.len(),
        second_output.len(),
        first_output.len(),
    )
    .into_bytes()
}

#[test]
fn real_linux_factory_routes_observe_latest_reducer_state_and_match_hot_suffix_order() {
    let (source, length) = binary();
    // Explicit provider fixture budget; no claim of the #8021 512MiB envelope.
    let memory = MemoryBudget::new((1024usize << 20) + length + 4096, 0).unwrap();
    let installed = install(source, length, &memory);
    let p = pages(&memory);
    let first: Vec<u8> = (1..=16).collect();
    let second = vec![113, 127];
    let artifact = state_sensitive_artifact(&first, &second);
    let hash = crate::util::sha256_hex(&artifact);
    let mut world = World::new();
    world.state.time = 7;
    world.state.factories = BTreeMap::from([
        ("factory-a".into(), factory("factory-a", 700_000)),
        ("factory-b".into(), factory("factory-b", 600_000)),
    ]);
    world
        .register_module_artifact(hash.clone(), &artifact)
        .unwrap();
    let manifest = ModuleManifest {
        module_id: "factory-state-observer".into(),
        name: "Factory observer".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: hash.clone(),
        interface_version: "wasm-1".into(),
        exports: vec!["reduce".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec!["*".into()],
            action_kinds: Vec::new(),
            stage: Some(ModuleSubscriptionStage::PostEvent),
            filters: None,
        }],
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        artifact_identity: Some(crate::tests::signed_test_artifact_identity(&hash)),
        // This artifact declares one initial/maximum guest page. Zero in
        // ModuleLimits is a real zero StoreLimits bound, not the host default.
        limits: ModuleLimits {
            max_mem_bytes: 65_536,
            max_gas: 10_000_000,
            max_output_bytes: 1 << 20,
            ..ModuleLimits::default()
        },
    };
    world
        .module_registry
        .active
        .insert(manifest.module_id.clone(), manifest.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
    let owner = bootstrap(world, &p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    drop(ctx);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    let originals = hot.process_factory_depreciation().unwrap();
    assert_eq!(originals.len(), 2);
    let mut oracle = WasmExecutor::new(WasmExecutorConfig {
        max_mem_bytes: 65_536,
        max_fuel: 10_000_000,
        max_output_bytes: 1 << 20,
        ..WasmExecutorConfig::default()
    })
    .unwrap();
    for event in &originals {
        assert_eq!(hot.route_event_to_modules(event, &mut oracle).unwrap(), 1);
    }
    assert_eq!(hot.state.module_states["factory-state-observer"], second);
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::SealedFd(&installed.file),
        limits: WorkerLimitsV1 {
            // Fixture allowance, not a 512MiB production qualification.
            address_space_bytes: 768 << 20,
            max_request_bytes: 4 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 10_000,
        },
        cancelled: &cancelled,
        maximum_owned: 8 << 20,
    };
    assert_eq!(
        frame
            .run_factory_depreciation_prologue(&mut worker, 8 << 20)
            .unwrap_or_else(|_| panic!("real factory prologue")),
        2
    );
    let stage = frame.commands.stage.as_ref().unwrap();
    assert_eq!(
        stage.indexed_events_for_test(),
        hot.journal.events.as_slice()
    );
    assert_eq!(&stage.indexed_events_for_test()[..2], originals.as_slice());
    assert_eq!(
        stage
            .borrowed_module_state("factory-state-observer")
            .unwrap(),
        Some(second.as_slice())
    );
    let root = super::super::super::state_root::prefix_state_root(
        &owner.state().world,
        stage,
        super::super::super::state_root::TickRootRows {
            agents: &frame.agents,
            materials: &frame.materials,
            factories: &frame.factories,
            modules: &frame.modules,
            governance: &frame.governance,
            maximum_projection: 8 << 20,
        },
        frame.clock,
        &control,
    )
    .unwrap();
    assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
    assert!(owner.state().world.state.module_states.is_empty());
    assert_eq!(
        owner.state().world.state.factories["factory-a"].durability_ppm,
        700_000
    );
    assert_eq!(owner.state().world.state.time, 7);
    assert!(owner.state().world.journal.events.is_empty());
}

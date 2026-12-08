//! Whole ordinary factory prologue against the original Hot producer/router.
use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::capability_authorization_command_stage::ModuleVmFailureView;
use crate::world::paged_actions::tests::{
    bootstrap_at_world_time as bootstrap, limits, pages, parent, quota, work,
};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

struct MustNotCall;
impl ModuleSandbox for MustNotCall {
    fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        panic!("empty registry must not call a provider");
    }
}

fn factory(id: &str, durability: i64) -> oasis7_world_state::state::FactoryState {
    oasis7_world_state::state::FactoryState {
        factory_id: id.into(),
        site_id: "site".into(),
        builder_agent_id: "builder".into(),
        spec: oasis7_wasm_abi::FactoryModuleSpec {
            factory_id: id.into(),
            display_name: "Factory".into(),
            tier: 1,
            tags: Vec::new(),
            build_cost: Vec::new(),
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots: 1,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        input_ledger: crate::MaterialLedgerId::world(),
        output_ledger: crate::MaterialLedgerId::world(),
        durability_ppm: durability,
        production: crate::FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at: 1,
    }
}

#[test]
fn whole_factory_prologue_matches_hot_snapshot_order_fields_events_and_prefix_root() {
    for empty in [false, true] {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let p = pages(&memory);
        let mut world = World::new();
        world.state.time = 7;
        world.state.materials = BTreeMap::from([("ore".into(), 3)]);
        world.state.material_ledgers.clear();
        if !empty {
            // Two entries target the same embedded ID with distinct snapshot
            // values. The original stable order is the outer BTree order;
            // publication must not change later prepared previous values.
            world.state.factories = BTreeMap::from([
                ("a-embedded".into(), factory("z-embedded", 700_000)),
                ("left".into(), factory("target", 600_000)),
                ("right".into(), factory("target", 500_000)),
                ("target".into(), factory("self", 400_000)),
                ("z-outer".into(), factory("a-embedded", 800_000)),
            ]);
        }
        let owner = bootstrap(world, &p);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap();
        drop(ctx);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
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
        let mut frame =
            TickFrame::begin(&owner, &control).unwrap_or_else(|error| panic!("begin: {error:?}"));
        let mut hot = owner.state().world.clone();
        hot.state.time = frame.clock.time();
        let originals = hot.process_factory_depreciation().unwrap();
        let mut expected_invoked = 0;
        for event in originals {
            expected_invoked += hot
                .route_event_to_modules(&event, &mut MustNotCall)
                .unwrap();
        }
        let cancelled = AtomicBool::new(false);
        let mut worker = RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(Path::new("not-called-factory-worker")),
            limits: WorkerLimitsV1 {
                address_space_bytes: 1 << 20,
                max_request_bytes: 1 << 20,
                max_output_bytes: 1 << 20,
                wall_time_ms: 1000,
            },
            cancelled: &cancelled,
            maximum_owned: 8 << 20,
        };
        let actual = frame
            .run_factory_depreciation_prologue(&mut worker, 8 << 20)
            .unwrap_or_else(|_| panic!("factory prologue"));
        assert_eq!(actual, expected_invoked);
        assert!(matches!(
            frame.factory_prologue,
            FactoryPrologueState::Complete
        ));
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(
            stage.indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        control.with_io(|_, _, _, ctx| {
            for key in owner.state().world.state.factories.keys() {
                assert_eq!(
                    frame
                        .factories
                        .read(key, ctx)
                        .unwrap()
                        .unwrap()
                        .durability_ppm(),
                    hot.state.factories[key].durability_ppm,
                );
            }
            assert_eq!(frame.materials.compatibility(), &hot.state.materials);
            assert_eq!(
                frame.materials.world(ctx).unwrap(),
                hot.state
                    .material_ledgers
                    .get(&crate::MaterialLedgerId::world()),
            );
        });
        let root = super::super::state_root::prefix_state_root(
            &owner.state().world,
            stage,
            super::super::state_root::TickRootRows {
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
        assert_eq!(owner.state().world.state.time, 7);
        assert!(owner.state().world.journal.events.is_empty());
        assert!(owner.state().world.state.material_ledgers.is_empty());
        if !empty {
            assert_eq!(
                owner.state().world.state.factories["target"].durability_ppm,
                400_000
            );
        }
        let published = stage.indexed_events_for_test().len();
        assert!(
            frame
                .run_factory_depreciation_prologue(&mut worker, 8 << 20)
                .is_err()
        );
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test()
                .len(),
            published
        );
        control.with_io(|tx, _, _, ctx| {
            assert!(ctx.is_poisoned());
            assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
        });
    }
}

#[test]
fn actual_front_reader_prevents_late_factory_prologue() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = bootstrap(World::new(), &p);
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
    let mut frame =
        TickFrame::begin(&owner, &control).unwrap_or_else(|error| panic!("begin: {error:?}"));
    assert!(frame.next_front(8 << 20).unwrap().is_none());
    assert!(frame.front_started);
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("not-called-late-prologue")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 1 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: 8 << 20,
    };
    assert!(
        frame
            .run_factory_depreciation_prologue(&mut worker, 8 << 20)
            .is_err()
    );
    assert!(
        frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .indexed_events_for_test()
            .is_empty()
    );
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
    });
}

#[test]
fn first_route_failure_keeps_the_complete_published_batch_private_and_preserves_hot_audit_data() {
    use oasis7_wasm_abi::{
        ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry, ModuleRole,
        ModuleSubscription,
    };
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.state.time = 7;
    world.state.factories = BTreeMap::from([
        ("factory-a".into(), factory("factory-a", 700_000)),
        ("factory-b".into(), factory("factory-b", 600_000)),
    ]);
    let manifest = ModuleManifest {
        module_id: "depreciation-rule".into(),
        name: "depreciation-rule".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: "missing-depreciation-artifact".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["reduce".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec!["*".into()],
            action_kinds: Vec::new(),
            stage: None,
            filters: None,
        }],
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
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
    let original_owner_state = serde_cbor::to_vec(&owner.state().world.state).unwrap();
    let original_owner_roots = owner.roots().clone();
    let mut frame =
        TickFrame::begin(&owner, &control).unwrap_or_else(|error| panic!("begin: {error:?}"));
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    let original_events = hot.process_factory_depreciation().unwrap();
    assert_eq!(original_events.len(), 2);
    // The actual Hot staged call has no failure suffix; its outer route
    // boundary discards that candidate and publishes one failure audit. This
    // loader failure precedes input decoding and never enters the sandbox.
    let hot_route_base = hot.clone();
    let mut hot_candidate =
        crate::world::capability_authorization_command_stage::TrustedCommandStage::new(
            &hot_route_base,
        )
        .unwrap();
    let record = &hot_route_base.module_registry.records
        [&ModuleRegistry::record_key("depreciation-rule", "1")];
    let candidate_failure = hot_candidate.execute_module_call_with_manifest_and_state_key(
        "depreciation-rule",
        "depreciation-rule",
        &record.manifest,
        format!("event-{}-depreciation-rule", original_events[0].id),
        Vec::new(),
        &mut MustNotCall,
    );
    assert!(matches!(
        &candidate_failure,
        Err(crate::WorldError::ModuleCallFailed { .. })
    ));
    assert!(hot_candidate.indexed_events_for_test().is_empty());
    let expected_error = hot.route_event_to_modules(&original_events[0], &mut MustNotCall);
    assert!(matches!(
        &expected_error,
        Err(crate::WorldError::ModuleCallFailed { .. })
    ));
    assert_eq!(
        candidate_failure.as_ref().err(),
        expected_error.as_ref().err()
    );
    let expected_audit = hot.journal.events.last().unwrap();
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("not-called-missing-artifact")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 1 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: 8 << 20,
    };
    let failure = match frame.run_factory_depreciation_prologue(&mut worker, 8 << 20) {
        Err(EventRouteFailure::Vm(failure)) => failure,
        _ => panic!("original missing-artifact VM failure must survive whole prologue"),
    };
    assert_eq!(failure.audit.value(), expected_audit);
    let crate::WorldEventBody::ModuleCallFailed(expected_failure) = &expected_audit.body else {
        panic!("Hot audit failure");
    };
    assert_eq!(failure.error.failure(), expected_failure);
    assert!(matches!(
        frame.factory_prologue,
        FactoryPrologueState::Running
    ));
    let private_events = frame
        .commands
        .stage
        .as_ref()
        .unwrap()
        .indexed_events_for_test();
    assert_eq!(
        &private_events[..original_events.len()],
        original_events.as_slice()
    );
    assert_eq!(private_events.len(), original_events.len() + 1);
    // PaidTarget preserves the same interpreter's VM failure audit in its
    // failed private Stage. This is not installed into the canonical owner.
    // In this first-call/no-output fixture it equals Hot's outer full journal.
    assert_eq!(private_events, hot.journal.events.as_slice());
    assert_eq!(private_events.last(), Some(expected_audit));
    let mut probe_q = quota();
    let mut probe =
        ControlPageContext::new(&memory, &mut probe_q, work(), 1_000_000, || false).unwrap();
    for key in ["factory-a", "factory-b"] {
        assert_eq!(
            frame
                .factories
                .read(key, &mut probe)
                .unwrap()
                .unwrap()
                .durability_ppm(),
            hot.state.factories[key].durability_ppm
        );
    }
    assert_eq!(
        owner.state().world.state.factories["factory-a"].durability_ppm,
        700_000
    );
    assert_eq!(
        owner.state().world.state.factories["factory-b"].durability_ppm,
        600_000
    );
    assert_eq!(owner.state().world.state.time, 7);
    assert!(owner.state().world.journal.events.is_empty());
    assert_eq!(
        serde_cbor::to_vec(&owner.state().world.state).unwrap(),
        original_owner_state
    );
    assert_eq!(owner.roots(), &original_owner_roots);
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
    });
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "paged_tick_factory_prologue_worker_tests.rs"]
mod linux_worker;

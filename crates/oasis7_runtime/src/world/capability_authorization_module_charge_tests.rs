use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::ModuleVmFailureView;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageContext;
fn world(data: i64, electricity: i64) -> World {
    let mut world = World::new();
    let mut cell = crate::agent_cell::AgentCell::new(
        crate::agent_state::AgentState::new("payer", GeoPos::new(0, 0, 0)),
        0,
    );
    cell.state
        .resources
        .amounts
        .insert(ResourceKind::Data, data);
    cell.state
        .resources
        .amounts
        .insert(ResourceKind::Electricity, electricity);
    world.state.agents.insert("payer".into(), cell);
    world
        .state
        .module_artifact_owners
        .insert("hash".into(), "payer".into());
    world
        .state
        .resources
        .insert(ResourceKind::Data, i64::MAX - 1);
    world.state.resources.insert(ResourceKind::Electricity, -5);
    world
}
fn manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "manifest-id".into(),
        name: "module".into(),
        version: "1".into(),
        kind: crate::ModuleKind::Reducer,
        role: Default::default(),
        wasm_hash: "hash".into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    }
}
fn output() -> ModuleOutput {
    ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    }
}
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
        let mut $stage = TrustedCommandStage::new_indexed(owner_world(&$owner), &$backend).unwrap();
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
#[test]
fn ordinary_charge_matches_both_hot_producers_and_original_event_fields() {
    let original = world(30, 20);
    let mut hot = original.clone();
    let mut hot_stage = TrustedCommandStage::new(&original).unwrap();
    let manifest = manifest();
    let mut output = output();
    output.new_state = Some(vec![]);
    output.effects = vec![
        oasis7_wasm_abi::ModuleEffectIntent {
            kind: "k".into(),
            params: serde_json::Value::Null,
            cap_ref: "c".into(),
            cap_slot: None
        };
        2
    ];
    output.emits = vec![oasis7_wasm_abi::ModuleEmit {
        kind: "e".into(),
        payload: serde_json::Value::Null,
    }];
    output.output_bytes = 1024;
    hot.try_charge_module_runtime("instance", "trace", &manifest, 1025, &output)
        .unwrap();
    hot_stage
        .try_charge_module_runtime("instance", "trace", &manifest, 1025, &output)
        .unwrap();
    let treasury = original.state.resources.clone();
    let stock = original.state.agents["payer"].state.resources.clone();
    fixture!(original.clone(); memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    stage
        .try_charge_indexed_ordinary_module(
            &backend,
            OrdinaryRuntimeCharge {
                module_id: "instance",
                trace_id: "trace",
                manifest: &manifest,
                input_bytes: 1025,
                output: &output,
            },
            RuntimeChargeSources {
                modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(&owner.state().world),
                treasury: &treasury,
            },
            |id| {
                backend
                    .with_control(|_, _, _, ctx| {
                        ctx.charge_work(24, (id.len() * 48) as u64)?;
                        Ok(Some(&stock))
                    })
                    .map_err(PagedActionError::from)
            },
            1 << 20,
        )
        .unwrap_or_else(|_| panic!("paid actual charge"));
    assert_eq!(stage.events, hot_stage.events);
    assert_eq!(
        stage.events.as_slice(),
        &hot.journal.events[original.journal.events.len()..]
    );
    assert_eq!(stage.events.len(), 1);
    let patch = &stage.agent_resource_updates["payer"];
    assert_eq!(patch.resources, hot.state.agents["payer"].state.resources);
    assert_eq!(patch.last_active, hot.state.agents["payer"].last_active);
    for (kind, amount) in &stage.resource_updates {
        assert_eq!(Some(amount), hot.state.resources.get(kind));
    }
    assert_eq!(patch.resources.get(ResourceKind::Data), 22);
    assert_eq!(patch.resources.get(ResourceKind::Electricity), 15);
    assert_eq!(stage.resource_updates[&ResourceKind::Data], i64::MAX);
    assert_eq!(
        stage.indexed_resource_patch_bytes,
        resource_patch_bytes("payer").unwrap()
    );
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}
#[test]
fn ordinary_charge_latest_patch_insufficient_is_vm_data_and_empty_sources_skip() {
    let original = world(1, 2);
    let treasury = original.state.resources.clone();
    let stock = original.state.agents["payer"].state.resources.clone();
    let manifest = manifest();
    let output = output();
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    for _ in 0..2 {
        stage
            .try_charge_indexed_ordinary_module(
                &backend,
                OrdinaryRuntimeCharge {
                    module_id: "instance",
                    trace_id: "trace",
                    manifest: &manifest,
                    input_bytes: 0,
                    output: &output,
                },
                RuntimeChargeSources {
                    modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(&owner.state().world),
                    treasury: &treasury,
                },
                |_| Ok(Some(&stock)),
                1 << 20,
            )
            .unwrap_or_else(|_| panic!("latest charge"));
    }
    let next = stage.next_event_id();
    let events = stage.events.len();
    let result = stage.try_charge_indexed_ordinary_module(
        &backend,
        OrdinaryRuntimeCharge {
            module_id: "instance",
            trace_id: "trace",
            manifest: &manifest,
            input_bytes: 0,
            output: &output,
        },
        RuntimeChargeSources {
            modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(&owner.state().world),
            treasury: &treasury,
        },
        |_| Ok(Some(&stock)),
        1 << 20,
    );
    let Err(ModuleCallFailureForTarget::Vm(failure)) = result else {
        panic!("expected paid insufficient VM");
    };
    assert_eq!(
        failure.failure().detail,
        "module runtime fee insufficient payer=payer data 1/0 electricity 0/1"
    );
    assert_eq!(stage.next_event_id(), next);
    assert_eq!(stage.events.len(), events);
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    for missing_agent in [false, true] {
        let mut source_world = owner.state().world.clone();
        if !missing_agent {
            source_world.state.module_artifact_owners.clear();
        }
        stage
            .try_charge_indexed_ordinary_module(
                &backend,
                OrdinaryRuntimeCharge {
                    module_id: "instance",
                    trace_id: "trace",
                    manifest: &manifest,
                    input_bytes: 0,
                    output: &output,
                },
                RuntimeChargeSources {
                    modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(&source_world),
                    treasury: &treasury,
                },
                |_| Ok(None),
                1 << 20,
            )
            .unwrap_or_else(|_| panic!("unowned module skips charge"));
    }
    assert_eq!(stage.events.len(), events);
    stage
        .invalidate_indexed_runtime_resource_patch(&backend, "payer")
        .unwrap();
    assert_eq!(stage.indexed_resource_patch_bytes, 0);
    assert!(!stage.agent_resource_updates.contains_key("payer"));
    let fresh = ResourceStock {
        amounts: BTreeMap::from([(ResourceKind::Data, 1), (ResourceKind::Electricity, 9)]),
    };
    stage
        .try_charge_indexed_ordinary_module(
            &backend,
            OrdinaryRuntimeCharge {
                module_id: "instance",
                trace_id: "new-registration",
                manifest: &manifest,
                input_bytes: 0,
                output: &output,
            },
            RuntimeChargeSources {
                modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(&owner.state().world),
                treasury: &treasury,
            },
            |_| Ok(Some(&fresh)),
            1 << 20,
        )
        .unwrap_or_else(|_| panic!("accepted registration must replace old resource patch"));
    assert_eq!(
        stage.agent_resource_updates["payer"]
            .resources
            .get(ResourceKind::Electricity),
        8
    );
    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert!(memory.used() > 0);
    drop(failure);
    assert_eq!(memory.used(), 0);
}
#[test]
fn ordinary_charge_resource_or_cancel_failure_never_installs_fields_or_event() {
    for mode in 0..2 {
        let original = world(10, 10);
        let treasury = original.state.resources.clone();
        let stock = original.state.agents["payer"].state.resources.clone();
        let manifest = manifest();
        let output = output();
        let stop = std::cell::Cell::new(false);
        fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||stop.get());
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
        let next = stage.next_event_id();
        let result = stage.try_charge_indexed_ordinary_module(
            &backend,
            OrdinaryRuntimeCharge {
                module_id: "instance",
                trace_id: "trace",
                manifest: &manifest,
                input_bytes: 0,
                output: &output,
            },
            RuntimeChargeSources {
                modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(&owner.state().world),
                treasury: &treasury,
            },
            |_| Ok(Some(&stock)),
            1 << 20,
        );
        if mode == 0 {
            assert!(matches!(
                &result,
                Err(ModuleCallFailureForTarget::Fatal(PagedActionError::Page(
                    ControlPageError::Value(
                        oasis7_formal_protocol::incremental_value::ValueTreeError::Memory(_)
                    )
                )))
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
        assert!(stage.agent_resource_updates.is_empty());
        assert!(stage.resource_updates.is_empty());
        assert_eq!(stage.indexed_resource_patch_bytes, 0);
        drop(result);
        drop(filler);
        finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
    }
}
#[test]
fn runtime_charge_plan_and_shared_sequential_kernel_keep_same_kind_atomic_boundary() {
    let output = output();
    assert!(matches!(
        plan_runtime_charge(None, 0, &output),
        RuntimeChargeDecision::Skip
    ));
    let payer = RuntimeChargePayer {
        id: "payer",
        compute: -1,
        electricity: 10,
    };
    assert!(matches!(
        plan_runtime_charge(Some(payer), 0, &output),
        RuntimeChargeDecision::Insufficient(_)
    ));
    for amount in [4, 5] {
        let original = ResourceStock {
            amounts: BTreeMap::from([(ResourceKind::Data, amount)]),
        };
        let mut provisional = original.clone();
        let charge = ModuleRuntimeChargeEvent {
            module_id: "m".into(),
            trace_id: "t".into(),
            payer_agent_id: "payer".into(),
            compute_fee_kind: ResourceKind::Data,
            compute_fee_amount: 2,
            electricity_fee_kind: ResourceKind::Data,
            electricity_fee_amount: 3,
            input_bytes: 0,
            output_bytes: 0,
            effect_count: 0,
            emit_count: 0,
        };
        let result = incremental_module_fee::prepare_balances(&charge, &mut provisional, |_| {
            Some(i64::MAX - 1)
        });
        if amount == 4 {
            assert!(result.is_err());
            assert_eq!(original.get(ResourceKind::Data), 4);
        } else {
            assert_eq!(provisional.get(ResourceKind::Data), 0);
            assert_eq!(result.unwrap()[&ResourceKind::Data], i64::MAX);
        }
    }
}

#[test]
fn indexed_charge_event_then_ordinary_charge_share_counter_and_latest_stock() {
    let original = world(10, 10);
    let treasury = original.state.resources.clone();
    let stock = original.state.agents["payer"].state.resources.clone();
    let manifest = manifest();
    let output = output();
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    let (id, _, _) = World::preview_next_event_id(stage.next_event_id, stage.next_event_id_era);
    let event = backend
        .with_io(|_, _, _, ctx| {
            ctx.construct_tick_event_parts(
                TickEventMeta {
                    id,
                    time: stage.now,
                    caused_by: None,
                },
                WorldEventBodyParts::ModuleRuntimeCharged(ModuleRuntimeChargeEventParts {
                    module_id: "instance",
                    trace_id: "prior-event",
                    payer_agent_id: "payer",
                    compute_fee_kind: &ResourceKind::Data,
                    compute_fee_amount: 2,
                    electricity_fee_kind: &ResourceKind::Electricity,
                    electricity_fee_amount: 3,
                    input_bytes: 0,
                    output_bytes: 0,
                    effect_count: 0,
                    emit_count: 0,
                }),
                1 << 20,
            )
        })
        .unwrap();
    stage.append_indexed_module_event(&backend, event).unwrap();
    let before = stage.indexed_resource_patch_bytes;
    assert_eq!(before, resource_patch_bytes("payer").unwrap());
    stage
        .try_charge_indexed_ordinary_module(
            &backend,
            OrdinaryRuntimeCharge {
                module_id: "instance",
                trace_id: "ordinary",
                manifest: &manifest,
                input_bytes: 0,
                output: &output,
            },
            RuntimeChargeSources {
                modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(&owner.state().world),
                treasury: &treasury,
            },
            |_| Ok(Some(&stock)),
            1 << 20,
        )
        .unwrap_or_else(|_| panic!("ordinary must consume old indexed latest patch"));
    assert_eq!(stage.indexed_resource_patch_bytes, before);
    assert_eq!(
        stage.agent_resource_updates["payer"]
            .resources
            .get(ResourceKind::Data),
        8
    );
    assert_eq!(
        stage.agent_resource_updates["payer"]
            .resources
            .get(ResourceKind::Electricity),
        6
    );
    assert_eq!(stage.events.len(), 2);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

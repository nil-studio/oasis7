use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::ModuleBusinessFailureView;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::ModuleRecord;

fn legacy(world: &World) -> Result<Vec<ActiveModuleInvocation>, WorldError> {
    let mut invocations = Vec::new();
    let mut module_ids_with_instances = BTreeSet::new();

    for instance in world.state.module_instances.values() {
        module_ids_with_instances.insert(instance.module_id.clone());
    }

    let mut instance_ids: Vec<String> = world.state.module_instances.keys().cloned().collect();
    instance_ids.sort();
    for instance_id in instance_ids {
        let Some(instance) = world.state.module_instances.get(&instance_id) else {
            continue;
        };
        if !instance.active {
            continue;
        }
        let key = ModuleRegistry::record_key(&instance.module_id, &instance.module_version);
        let record = world.module_registry.records.get(&key).ok_or_else(|| {
            WorldError::ModuleChangeInvalid {
                reason: format!("module record missing {key}"),
            }
        })?;
        invocations.push(ActiveModuleInvocation {
            instance_id: instance.instance_id.clone(),
            module_id: instance.module_id.clone(),
            install_target: instance.install_target.clone(),
            manifest: record.manifest.clone(),
        });
    }

    let mut module_ids_without_instances: Vec<String> =
        world.module_registry.active.keys().cloned().collect();
    module_ids_without_instances.sort();
    for module_id in module_ids_without_instances {
        if module_ids_with_instances.contains(&module_id) {
            continue;
        }
        let version = world
            .module_registry
            .active
            .get(&module_id)
            .ok_or_else(|| WorldError::ModuleChangeInvalid {
                reason: format!("module not active {module_id}"),
            })?;
        let key = ModuleRegistry::record_key(&module_id, version);
        let record = world.module_registry.records.get(&key).ok_or_else(|| {
            WorldError::ModuleChangeInvalid {
                reason: format!("module record missing {key}"),
            }
        })?;
        invocations.push(ActiveModuleInvocation {
            instance_id: module_id.clone(),
            module_id: module_id.clone(),
            install_target: world
                .state
                .installed_module_targets
                .get(&module_id)
                .cloned()
                .unwrap_or(ModuleInstallTarget::SelfAgent),
            manifest: record.manifest.clone(),
        });
    }

    invocations.sort_by(|left, right| left.instance_id.cmp(&right.instance_id));
    Ok(invocations)
}

fn manifest(id: &str, version: &str) -> ModuleManifest {
    ModuleManifest {
        module_id: id.into(),
        name: "manifest".into(),
        version: version.into(),
        kind: crate::ModuleKind::Pure,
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
fn record(world: &mut World, id: &str, version: &str) {
    world.module_registry.records.insert(
        ModuleRegistry::record_key(id, version),
        ModuleRecord {
            manifest: manifest(id, version),
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
}
fn instance(id: &str, module: &str, version: &str, active: bool) -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: id.into(),
        module_id: module.into(),
        module_version: version.into(),
        wasm_hash: "hash".into(),
        owner_agent_id: "owner".into(),
        install_target: ModuleInstallTarget::SelfAgent,
        active,
        installed_at: 0,
    }
}
fn sources(world: &World) -> ModuleSelectionSources<'_> {
    ModuleSelectionSources {
        registry: &world.module_registry,
        instances: &world.state.module_instances,
        installed_targets: &world.state.installed_module_targets,
    }
}
fn fixture() -> World {
    let mut world = World::new();
    for (id, version) in [
        ("i1", "old"),
        ("i1", "active"),
        ("i2", "v"),
        ("tie", "v"),
        ("fallback", "v"),
    ] {
        record(&mut world, id, version);
    }
    world.module_registry.active.extend([
        ("i1".into(), "active".into()),
        ("blocked".into(), "absent".into()),
        ("tie".into(), "v".into()),
        ("fallback".into(), "v".into()),
    ]);
    world
        .state
        .module_instances
        .insert("outer-a".into(), instance("tie", "i1", "old", true));
    world
        .state
        .module_instances
        .insert("outer-b".into(), instance("tie", "i2", "v", true));
    world.state.module_instances.insert(
        "outer-c".into(),
        instance("ignored", "blocked", "also-absent", false),
    );
    world.state.installed_module_targets.insert(
        "fallback".into(),
        ModuleInstallTarget::LocationInfrastructure {
            location_id: "location".into(),
        },
    );
    world
        .module_registry
        .records
        .get_mut("i1@old")
        .unwrap()
        .manifest
        .module_id = "stored-mismatch-is-not-revalidated".into();
    let name = &mut world
        .module_registry
        .records
        .get_mut("i2@v")
        .unwrap()
        .manifest
        .name;
    name.reserve(64 << 10);
    world
}
#[test]
fn paid_selection_matches_frozen_hot_order_exact_versions_inactive_suppression_and_borrows() {
    let world = fixture();
    let expected = legacy(&world).unwrap();
    let hot = world.collect_active_module_invocations().unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    let owned = collect_paid_module_invocations(sources(&world), 1 << 20, &mut ctx)
        .unwrap_or_else(|_| panic!("paid collection"));
    assert_eq!(expected.len(), hot.len());
    assert_eq!(owned.invocations().len(), expected.len());
    for ((old, hot), row) in expected.iter().zip(&hot).zip(owned.invocations()) {
        assert_eq!(
            (
                &old.instance_id,
                &old.module_id,
                &old.install_target,
                &old.manifest
            ),
            (
                &hot.instance_id,
                &hot.module_id,
                &hot.install_target,
                &hot.manifest
            )
        );
        assert_eq!(row.instance_id, old.instance_id);
        assert_eq!(row.module_id, old.module_id);
        assert_eq!(row.install_target, &old.install_target);
        assert_eq!(row.manifest, &old.manifest);
    }
    let ids: Vec<_> = owned.invocations().map(|row| row.module_id).collect();
    assert_eq!(ids, vec!["fallback", "i1", "i2", "tie"]);
    let row = owned
        .invocations()
        .find(|row| row.module_id == "i1")
        .unwrap();
    assert!(std::ptr::eq(
        row.manifest,
        &world.module_registry.records["i1@old"].manifest
    ));
    let fee = size_of::<Vec<Ranked<'_>>>() + expected.len() * size_of::<Ranked<'_>>();
    assert_eq!(memory.used(), before + fee);
    drop(ctx);
    assert_eq!(memory.used(), fee);
    drop(owned);
    assert_eq!(memory.used(), 0);
}
#[test]
fn selection_missing_record_error_phase_is_before_final_inner_id_sort_and_fallback() {
    let mut world = World::new();
    world
        .state
        .module_instances
        .insert("a".into(), instance("z", "first", "old", true));
    world
        .state
        .module_instances
        .insert("b".into(), instance("a", "second", "v", true));
    world
        .module_registry
        .active
        .insert("a-fallback".into(), "v".into());
    let expected = legacy(&world).unwrap_err();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let Err(ModulePreparationFailure::Business(error)) =
        collect_paid_module_invocations(sources(&world), 1 << 20, &mut ctx)
    else {
        panic!("missing record must remain Business");
    };
    assert_eq!(error.world_error(), &expected);
    assert!(
        matches!(error.world_error(),WorldError::ModuleChangeInvalid{reason} if reason=="module record missing first@old")
    );
    assert!(!ctx.is_poisoned());
    ctx.contribute(|_| Ok::<_, ControlPageError>(())).unwrap();
    drop(ctx);
    assert!(memory.used() > 0);
    drop(error);
    assert_eq!(memory.used(), 0);
}
#[test]
fn selection_duplicate_inactive_module_ids_do_not_accumulate_suppression_graph_fee() {
    let mut world = World::new();
    for n in 0..500 {
        world
            .state
            .module_instances
            .insert(format!("{n:04}"), instance("unused", "same", "v", false));
    }
    world
        .module_registry
        .active
        .insert("same".into(), "missing-but-suppressed".into());
    let memory = MemoryBudget::new(8192, 0).unwrap();
    let mut io = quota();
    let mut allowance = work();
    allowance.visits_remaining = 1_000_000;
    let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 100_000, || false).unwrap();
    let before = memory.used();
    let owned =
        collect_paid_module_invocations(sources(&world), size_of::<Vec<Ranked<'_>>>(), &mut ctx)
            .unwrap_or_else(|_| panic!("duplicate module ids have one temporary set key"));
    assert_eq!(owned.invocations().len(), 0);
    assert_eq!(memory.used(), before + size_of::<Vec<Ranked<'_>>>());
    drop(owned);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
#[test]
fn selection_output_maximum_memory_work_and_cancel_fail_without_owned_rows() {
    for mode in 0..5 {
        let world = fixture();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut allowance = work();
        if mode == 1 {
            allowance.visits_remaining = 0;
        }
        if mode == 2 {
            allowance.bytes_remaining = 0;
        }
        let stop = std::cell::Cell::new(false);
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance, 100_000, || stop.get()).unwrap();
        let filler = if mode == 0 {
            Some(
                memory
                    .reserve((1 << 20) - memory.used() - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            None
        };
        stop.set(mode == 3);
        let before = memory.used();
        let result = collect_paid_module_invocations(
            sources(&world),
            if mode == 4 { 0 } else { 1 << 20 },
            &mut ctx,
        );
        assert!(matches!(result, Err(ModulePreparationFailure::Fatal(_))));
        assert!(ctx.is_poisoned());
        drop(result);
        assert_eq!(memory.used(), before);
        drop(filler);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

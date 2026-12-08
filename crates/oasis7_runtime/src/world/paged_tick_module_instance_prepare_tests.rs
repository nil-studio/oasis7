use super::super::module_read_view::ModuleRows;
use super::*;
use crate::world::capability_authorization_command_stage::ModuleBusinessFailureView;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleManifest, ModuleRecord, ModuleRegistry};
use oasis7_world_state::state::ModuleInstanceState;

fn instance(
    embedded_id: &str,
    module_id: &str,
    version: &str,
    wasm_hash: &str,
    owner: &str,
    installed_at: u64,
) -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: embedded_id.into(),
        module_id: module_id.into(),
        module_version: version.into(),
        wasm_hash: wasm_hash.into(),
        owner_agent_id: owner.into(),
        install_target: ModuleInstallTarget::SelfAgent,
        active: true,
        installed_at,
    }
}

fn manifest(module_id: &str, version: &str, wasm_hash: &str) -> ModuleManifest {
    ModuleManifest {
        module_id: module_id.into(),
        name: "test module".into(),
        version: version.into(),
        kind: crate::ModuleKind::Pure,
        role: Default::default(),
        wasm_hash: wasm_hash.into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    }
}

fn rollback(from_hash: Option<&str>) -> DomainEvent {
    DomainEvent::ModuleRollbackApplied {
        operator_agent_id: "owner".into(),
        instance_id: "outer-key".into(),
        module_id: "module".into(),
        from_module_version: "v1".into(),
        to_module_version: "v2".into(),
        wasm_hash: "to-hash".into(),
        from_wasm_hash: from_hash.map(str::to_owned),
        from_release_request_id: Some(23),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "next-site".into(),
        },
        active: false,
        proposal_id: 17,
        manifest_hash: "manifest".into(),
        fee_kind: ResourceKind::Electricity,
        fee_amount: 0,
    }
}

fn paid_world_error(error: &PagedActionError) -> Option<&WorldError> {
    match error {
        PagedActionError::Effects(failure) => failure.world_error(),
        _ => None,
    }
}

fn target_location_id(target: &ModuleInstallTarget) -> Option<&str> {
    match target {
        ModuleInstallTarget::SelfAgent => None,
        ModuleInstallTarget::LocationInfrastructure { location_id } => Some(location_id),
    }
}

#[test]
fn install_uses_shared_plan_trim_fallback_and_latest_counter_value() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut world = crate::world::World::new();
    world.state.next_module_instance_id = u64::MAX;
    let event = DomainEvent::ModuleInstalled {
        installer_agent_id: "owner".into(),
        instance_id: "  \t".into(),
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "hash".into(),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "site".into(),
        },
        active: true,
        proposal_id: 1,
        manifest_hash: "manifest".into(),
        fee_kind: ResourceKind::Electricity,
        fee_amount: 0,
    };
    let view = ModuleReadView::base(&world);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();

    let prepared = prepare_module_instance(&event, view, 99, 1 << 20, &mut ctx).unwrap();
    assert_eq!(prepared.instance_key, "module");
    assert_eq!(prepared.instance.value().instance_id, "module");
    assert_eq!(prepared.instance.value().installed_at, 99);
    assert_eq!(target_location_id(prepared.target.value()), Some("site"));
    assert_eq!(prepared.next_instance_id, u64::MAX);
    assert!(prepared.instance.uses_budget(&memory));
    assert!(prepared.target.uses_budget(&memory));

    let (key, instance, target, next_id) = prepared.into_updates();
    assert_eq!(key, "module");
    assert_eq!(instance.value().module_id, "module");
    assert_eq!(target_location_id(target.value()), Some("site"));
    assert_eq!(next_id, u64::MAX);
    drop((instance, target));
    drop(ctx);
    drop(io);
    assert_eq!(memory.used(), 0);
}

#[test]
fn rollback_uses_latest_registry_fallback_and_constructs_original_freeze_parts() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut world = crate::world::World::new();
    world.state.next_module_instance_id = 31;
    world.state.module_instances.insert(
        "outer-key".into(),
        instance("embedded-id", "module", "v1", "", "owner", 7),
    );
    world.module_registry.records.insert(
        ModuleRegistry::record_key("module", "v1"),
        ModuleRecord {
            manifest: manifest("module", "v1", "from-hash"),
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
    let event = rollback(Some("from-hash"));
    let view = ModuleReadView::base(&world);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();

    let prepared = prepare_module_instance(&event, view, 41, 1 << 20, &mut ctx).unwrap();
    assert_eq!(prepared.instance_key, "outer-key");
    assert_eq!(prepared.instance.value().instance_id, "embedded-id");
    assert_eq!(prepared.instance.value().owner_agent_id, "owner");
    assert_eq!(prepared.instance.value().installed_at, 7);
    assert_eq!(prepared.instance.value().module_version, "v2");
    assert_eq!(prepared.instance.value().wasm_hash, "to-hash");
    assert_eq!(prepared.next_instance_id, 32);

    let (key, freeze) = prepared
        .prepare_rollback_freeze(view, 1 << 20, &mut ctx)
        .unwrap()
        .expect("new rollback marker");
    assert_eq!(
        key.as_str(),
        ModuleAdmissionFreeze::key("module", "v1", "from-hash")
    );
    assert!(key.uses_budget(&memory));
    assert!(freeze.uses_budget(&memory));
    assert_eq!(freeze.value().module_id, "module");
    assert_eq!(freeze.value().module_version, "v1");
    assert_eq!(freeze.value().wasm_hash, "from-hash");
    assert_eq!(freeze.value().rollback_proposal_id, 17);
    assert_eq!(freeze.value().source_release_request_id, Some(23));
    assert_eq!(freeze.value().reason, "rollback_stop_new_admission");

    let (instance_key, instance, target, next_id) = prepared.into_updates();
    assert_eq!(instance_key, "outer-key");
    assert_eq!(next_id, 32);
    drop((key, freeze, instance, target));
    drop(ctx);
    drop(io);
    assert_eq!(memory.used(), 0);
}

#[test]
fn rollback_existing_marker_is_first_write_and_from_hash_mismatch_is_funded() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut world = crate::world::World::new();
    world.state.module_instances.insert(
        "outer-key".into(),
        instance("embedded-id", "module", "v1", "from-hash", "owner", 7),
    );
    let marker = ModuleAdmissionFreeze {
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "from-hash".into(),
        rollback_proposal_id: 9,
        source_release_request_id: Some(4),
        reason: "first marker".into(),
    };
    world.state.module_admission_freezes.insert(
        ModuleAdmissionFreeze::key("module", "v1", "from-hash"),
        marker.clone(),
    );
    let event = rollback(Some("from-hash"));
    let view = ModuleReadView::base(&world);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();

    let prepared = prepare_module_instance(&event, view, 8, 1 << 20, &mut ctx).unwrap();
    assert!(
        prepared
            .prepare_rollback_freeze(view, 1 << 20, &mut ctx)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        world.state.module_admission_freezes
            [&ModuleAdmissionFreeze::key("module", "v1", "from-hash")]
            .reason,
        "first marker"
    );
    let (key, updated_instance, target, _) = prepared.into_updates();
    assert_eq!(key, "outer-key");
    drop((updated_instance, target));
    drop(ctx);
    drop(io);
    assert_eq!(memory.used(), 0);

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut world = crate::world::World::new();
    world.state.module_instances.insert(
        "outer-key".into(),
        instance("embedded-id", "module", "v1", "wrong-hash", "owner", 7),
    );
    let event = rollback(Some("from-hash"));
    let view = ModuleReadView::base(&world);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();
    let prepared = prepare_module_instance(&event, view, 8, 1 << 20, &mut ctx).unwrap();

    let error = prepared
        .prepare_rollback_freeze(view, 1 << 20, &mut ctx)
        .err()
        .expect("FROM mismatch");
    assert!(ctx.is_poisoned());
    assert!(matches!(
        paid_world_error(&error),
        Some(WorldError::ResourceBalanceInvalid { reason })
            if reason == "rollback FROM artifact identity mismatch"
    ));
    assert!(memory.used() > 0, "paid error keeps its reason alive");
    drop(error);
    drop(prepared);
    drop(ctx);
    drop(io);
    assert_eq!(memory.used(), 0);
}

#[test]
fn rollback_without_from_hash_skips_identity_and_freeze() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut world = crate::world::World::new();
    world.state.module_instances.insert(
        "outer-key".into(),
        instance("embedded-id", "module", "v1", "different-hash", "owner", 7),
    );
    let event = rollback(None);
    let view = ModuleReadView::base(&world);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();

    let prepared = prepare_module_instance(&event, view, 8, 1 << 20, &mut ctx).unwrap();
    assert!(
        prepared
            .prepare_rollback_freeze(view, 1 << 20, &mut ctx)
            .unwrap()
            .is_none()
    );
    assert!(!ctx.is_poisoned());
    let (key, instance, target, _) = prepared.into_updates();
    assert_eq!(key, "outer-key");
    drop((instance, target));
    drop(ctx);
    drop(io);
    assert_eq!(memory.used(), 0);
}

#[test]
fn plan_failure_retains_original_resource_balance_diagnostic_owner() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut world = crate::world::World::new();
    world.state.module_instances.insert(
        "outer-key".into(),
        instance("embedded-id", "module", "v1", "hash", "different-owner", 7),
    );
    let event = rollback(None);
    let view = ModuleReadView::base(&world);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();

    let error = prepare_module_instance(&event, view, 8, 1 << 20, &mut ctx)
        .err()
        .expect("owner mismatch");
    assert!(ctx.is_poisoned());
    assert!(matches!(
        paid_world_error(&error),
        Some(WorldError::ResourceBalanceInvalid { reason })
            if reason == "module instance owner mismatch for rollback: instance=outer-key owner=different-owner operator=owner"
    ));
    assert!(memory.used() > 0, "paid error keeps its reason alive");
    drop(error);
    drop(ctx);
    drop(io);
    assert_eq!(memory.used(), 0);
}

#[test]
fn rollback_reads_the_latest_instance_registry_and_next_id_from_module_rows() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut world = crate::world::World::new();
    world.state.next_module_instance_id = 2;
    world.state.module_instances.insert(
        "outer-key".into(),
        instance("base-embedded", "module", "v1", "base-hash", "owner", 3),
    );
    world.module_registry.records.insert(
        ModuleRegistry::record_key("module", "v1"),
        ModuleRecord {
            manifest: manifest("module", "v1", "base-registry-hash"),
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();
    let mut rows = ModuleRows::new(&world, &mut ctx).unwrap();
    let latest_instance = instance("latest-embedded", "module", "v1", "", "owner", 29);
    let latest_instance = ctx
        .clone_tick_module_instance_graph(&latest_instance, 1 << 20)
        .unwrap();
    rows.contribute_instance("outer-key", Some(latest_instance), &mut ctx)
        .unwrap();
    let latest_record = ModuleRecord {
        manifest: manifest("module", "v1", "latest-registry-hash"),
        registered_at: 1,
        registered_by: "latest-root".into(),
        audit_event_id: None,
    };
    let latest_record = ctx
        .clone_tick_module_record_graph(&latest_record, 1 << 20)
        .unwrap();
    rows.contribute_record(
        &ModuleRegistry::record_key("module", "v1"),
        Some(latest_record),
        &mut ctx,
    )
    .unwrap();
    rows.contribute_next_instance_id(81, &mut ctx).unwrap();

    let event = rollback(Some("latest-registry-hash"));
    let view = rows.view();
    let prepared = prepare_module_instance(&event, view, 41, 1 << 20, &mut ctx).unwrap();
    assert_eq!(prepared.instance.value().instance_id, "latest-embedded");
    assert_eq!(prepared.instance.value().installed_at, 29);
    assert_eq!(prepared.next_instance_id, 82);
    let (key, freeze) = prepared
        .prepare_rollback_freeze(view, 1 << 20, &mut ctx)
        .unwrap()
        .expect("latest registry hash validates FROM");
    assert_eq!(
        key.as_str(),
        ModuleAdmissionFreeze::key("module", "v1", "latest-registry-hash")
    );
    assert_eq!(freeze.value().wasm_hash, "latest-registry-hash");
    let (_, instance, target, next_id) = prepared.into_updates();
    assert_eq!(instance.value().instance_id, "latest-embedded");
    assert_eq!(next_id, 82);

    drop((key, freeze, instance, target));
    drop(rows);
    drop(ctx);
    drop(io);
    assert_eq!(memory.used(), 0);
}

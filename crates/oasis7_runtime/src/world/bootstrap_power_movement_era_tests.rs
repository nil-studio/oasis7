use super::*;
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_world_state::state::ModuleInstanceState;

fn sources(world: &World) -> ModuleSelectionSources<'_> {
    ModuleSelectionSources {
        registry: &world.module_registry,
        instances: &world.state.module_instances,
        installed_targets: &world.state.installed_module_targets,
    }
}

fn instance(
    instance_id: &str,
    module_id: &str,
    version: &str,
    active: bool,
) -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: instance_id.into(),
        module_id: module_id.into(),
        module_version: version.into(),
        wasm_hash: "hash".into(),
        owner_agent_id: "owner".into(),
        install_target: ModuleInstallTarget::SelfAgent,
        active,
        installed_at: 0,
    }
}

#[test]
fn movement_era_zero_short_circuits_without_read_or_work() {
    let mut world = World::new();
    world.module_registry.active.insert(
        M1_STORAGE_POWER_MODULE_ID.into(),
        M1_STORAGE_POWER_MODULE_VERSION.into(),
    );
    world.state.module_instances.insert(
        "m1-instance".into(),
        instance(
            "m1-instance",
            M1_STORAGE_POWER_MODULE_ID,
            M1_STORAGE_POWER_MODULE_VERSION,
            true,
        ),
    );
    let mut calls = 0;

    let result = validate_m1_storage_movement_event_era_from_sources(0, sources(&world), |_, _| {
        calls += 1;
        Err::<(), _>("unexpected work")
    });

    assert_eq!(result, Ok(()));
    assert_eq!(calls, 0);
}

#[test]
fn inactive_instance_suppresses_manifest_fallback() {
    let mut world = World::new();
    world.module_registry.active.insert(
        M1_STORAGE_POWER_MODULE_ID.into(),
        M1_STORAGE_POWER_MODULE_VERSION.into(),
    );
    world.state.module_instances.insert(
        "inactive-m1".into(),
        instance(
            "inactive-m1",
            M1_STORAGE_POWER_MODULE_ID,
            M1_STORAGE_POWER_MODULE_VERSION,
            false,
        ),
    );

    let result = validate_m1_storage_movement_event_era_from_sources(3, sources(&world), |_, _| {
        Ok::<_, &'static str>(())
    });

    assert_eq!(result, Ok(()));
}

#[test]
fn active_v2_instance_rejects_after_full_instance_scan() {
    let mut world = World::new();
    world.state.module_instances.insert(
        "a-m1".into(),
        instance(
            "a-m1",
            M1_STORAGE_POWER_MODULE_ID,
            M1_STORAGE_POWER_MODULE_VERSION,
            true,
        ),
    );
    world.state.module_instances.insert(
        "z-other".into(),
        instance("z-other", "unrelated.module", "1.0.0", true),
    );
    let mut calls = 0;

    let result = validate_m1_storage_movement_event_era_from_sources(3, sources(&world), |_, _| {
        calls += 1;
        Ok::<_, &'static str>(())
    });

    assert_eq!(
        result,
        Err(M1StorageMovementEraCheckFailure::RequiresEraZero)
    );
    // Per row: iterator step and module-id compare; an active M1 row also
    // compares version. The terminal iterator step is charged as well.
    assert_eq!(calls, 6);
}

#[test]
fn hot_wrapper_preserves_the_original_domain_error_text() {
    let mut world = World::new();
    world.next_event_id_era = 3;
    world.state.module_instances.insert(
        "m1-instance".into(),
        instance(
            "m1-instance",
            M1_STORAGE_POWER_MODULE_ID,
            M1_STORAGE_POWER_MODULE_VERSION,
            true,
        ),
    );

    let error = world
        .validate_m1_storage_movement_event_era()
        .expect_err("active M1 v2 must reject nonzero event eras");

    assert!(matches!(
        error,
        WorldError::ModuleChangeInvalid { reason }
            if reason == M1_STORAGE_MOVEMENT_ERA_REASON
    ));
}

#[test]
fn registry_lookup_is_charged_before_it_is_attempted() {
    let world = World::new();
    let mut calls = 0;

    let result = validate_m1_storage_movement_event_era_from_sources(3, sources(&world), |_, _| {
        calls += 1;
        if calls == 2 {
            Err("active lookup")
        } else {
            Ok(())
        }
    });

    assert_eq!(
        result,
        Err(M1StorageMovementEraCheckFailure::Work("active lookup"))
    );
    assert_eq!(calls, 2);
}

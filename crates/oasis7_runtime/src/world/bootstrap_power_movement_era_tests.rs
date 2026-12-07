use super::*;
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_world_state::state::ModuleInstanceState;

// Preserve the Work-observation fixture while exercising the actual closed
// Base reader. Paid-context/foreign-pool coverage lives in the Native banks.
struct Observe<F>(F);
impl<F: FnMut(u64, u64) -> Result<(), &'static str>> ReadBudget for Observe<F> {
    type Error = &'static str;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        (self.0)(visits, bytes)
    }
    fn invalid(&mut self, reason: &'static str) -> Self::Error {
        reason
    }
    fn check_fee(
        &mut self,
        _: &oasis7_proto::memory_budget::MemoryReservation,
    ) -> Result<(), Self::Error> {
        Err("unexpected paid row")
    }
    fn memory_budget(&self) -> Option<&oasis7_proto::memory_budget::MemoryBudget> {
        None
    }
}
fn validate_m1_storage_movement_event_era_from_sources<F>(
    era: u64,
    sources: ModuleSelectionSources<'_>,
    charge: F,
) -> Result<(), M1StorageMovementEraCheckFailure<&'static str>>
where
    F: FnMut(u64, u64) -> Result<(), &'static str>,
{
    super::validate_m1_storage_movement_event_era_from_sources(era, sources, &mut Observe(charge))
}

fn sources(world: &World) -> ModuleSelectionSources<'_> {
    ModuleSelectionSources {
        modules: ModuleReadView::base(world),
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
    // Unified read admission includes tree positioning and source/cursor work
    // as well as both rows, the active version and the terminal observation.
    assert!(calls > 6);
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

    let result =
        validate_m1_storage_movement_event_era_from_sources(3, sources(&world), |visits, bytes| {
            calls += 1;
            if bytes > 0 && visits > 1 {
                Err("active lookup")
            } else {
                Ok(())
            }
        });

    assert_eq!(
        result,
        Err(M1StorageMovementEraCheckFailure::Work("active lookup"))
    );
    assert!(calls > 2);
}

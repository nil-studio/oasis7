use oasis7_agent_api::FactoryModuleSpec;
use oasis7_world_state::state::factory_durability_projection::*;
use oasis7_world_state::state::*;

fn factory() -> FactoryState {
    FactoryState {
        factory_id: "factory.projection".to_owned(),
        site_id: "site.projection".to_owned(),
        builder_agent_id: "builder.projection".to_owned(),
        spec: FactoryModuleSpec {
            factory_id: "factory.projection".to_owned(),
            display_name: "Projection Factory".to_owned(),
            tier: 2,
            tags: vec!["primary".to_owned(), "test".to_owned()],
            build_cost: Vec::new(),
            build_time_ticks: 7,
            base_power_draw: 11,
            recipe_slots: 3,
            throughput_bps: 9_500,
            maintenance_per_tick: 4,
        },
        input_ledger: crate::MaterialLedgerId::world(),
        output_ledger: crate::MaterialLedgerId::world(),
        durability_ppm: 700_000,
        production: crate::FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at: 19,
    }
}

fn expected(factory: &FactoryState, durability_ppm: i64) -> FactoryState {
    let mut expected = factory.clone();
    expected.durability_ppm = durability_ppm;
    expected
}

#[test]
fn projection_replaces_only_durability_and_matches_derived_field_order() {
    let factory = factory();
    let projected = FactoryDurabilityProjection::new(&factory, 123_456);
    let projected_json = serde_json::to_string(&projected).unwrap();
    let expected_json = serde_json::to_string(&expected(&factory, 123_456)).unwrap();
    let projected_cbor = serde_cbor::to_vec(&projected).unwrap();
    let expected_cbor = serde_cbor::to_vec(&expected(&factory, 123_456)).unwrap();

    assert_eq!(projected_json, expected_json);
    assert_eq!(projected_cbor, expected_cbor);
}

#[test]
fn projection_preserves_present_and_skipped_optional_fields() {
    let mut factory = factory();
    factory.site_authority_revision = Some(23);
    factory.site_location_id = Some("location.projection".to_owned());
    factory.location_anchor_revision = None;
    factory.construction_power_profile_key = Some("power.projection".to_owned());
    factory.construction_power_profile_revision = None;

    let projected = FactoryDurabilityProjection::new(&factory, 321_000);
    let actual = serde_json::to_string(&projected).unwrap();
    let expected_json = serde_json::to_string(&expected(&factory, 321_000)).unwrap();
    let actual_cbor = serde_cbor::to_vec(&projected).unwrap();
    let expected_cbor = serde_cbor::to_vec(&expected(&factory, 321_000)).unwrap();

    assert_eq!(actual, expected_json);
    assert_eq!(actual_cbor, expected_cbor);
    assert!(actual.contains("\"site_authority_revision\":23"));
    assert!(actual.contains("\"site_location_id\":\"location.projection\""));
    assert!(actual.contains("\"construction_power_profile_key\":\"power.projection\""));
    assert!(!actual.contains("location_anchor_revision"));
    assert!(!actual.contains("construction_power_profile_revision"));
}

#[test]
fn normalized_durability_matches_the_original_clamp_domain() {
    for value in [i64::MIN, -1, 0, 1_000_000, 1_000_001, i64::MAX] {
        assert_eq!(
            normalized_factory_durability_ppm(value),
            value.clamp(0, 1_000_000)
        );
    }
}

#[test]
fn sparse_block_pause_start_and_resume_match_canonical_production_bytes() {
    let mut base = factory();
    let old = &mut base.production;
    old.current_job_id = Some(2);
    old.current_recipe_id = Some("old".into());
    old.last_started_at = Some(10);
    old.last_completed_at = Some(12);
    old.last_blocked_at = Some(6);
    old.last_resumed_at = Some(7);
    old.current_blocker_action_id = Some(1);
    old.current_blocker_kind = Some("previous".into());
    old.current_blocker_detail = Some("old detail".into());
    old.completed_jobs = 4;
    old.last_completed_recipe_id = Some("old".into());
    old.same_recipe_repeat_count = 4;
    for (blocked, paused, started, resumed) in [
        (false, false, false, false),
        (true, false, false, false),
        (true, true, false, false),
        (true, false, true, false),
        (true, false, true, true),
        (true, true, true, true),
        (false, true, true, true),
        (false, false, true, true),
    ] {
        let mut canonical = base.clone();
        let row = &mut canonical.production;
        if blocked {
            row.status = FactoryProductionStatus::Blocked;
            row.last_blocked_at = Some(21);
            row.current_blocker_kind = Some("material".into());
            row.current_blocker_detail = Some("missing iron".into());
            row.current_job_id = None;
            row.current_recipe_id = None;
            row.last_completed_recipe_id = None;
            row.same_recipe_repeat_count = 0;
            row.last_completed_canonical_snapshot = None;
        }
        if paused {
            crate::state::industry_transition::factory_service::pause_factory_fields(row);
        }
        if started {
            row.status = FactoryProductionStatus::Running;
            row.active_jobs = 1;
            row.current_job_id = Some(8);
            row.current_recipe_id = Some("new".into());
            row.last_started_at = Some(21);
        }
        if resumed {
            row.last_resumed_at = Some(21);
            row.current_blocker_kind = None;
            row.current_blocker_detail = None;
        }
        let projected = crate::state::TickFactoryFields {
            terminal: None,
            id: &base.factory_id,
            factory: &base,
            durability_ppm: base.durability_ppm,
            paused,
            followup: TickProductionFollowup {
                blocked: blocked.then_some(TickProductionBlock {
                    at: 21,
                    kind: "material",
                    detail: "missing iron",
                }),
                resumed_at: resumed.then_some(21),
            },
            recipe_start: started.then_some(TickRecipeProduction {
                job_id: 8,
                recipe_id: "new",
                active_jobs: 1,
                started_at: 21,
            }),
        };
        assert_eq!(
            serde_json::to_vec(&projected).unwrap(),
            serde_json::to_vec(&canonical).unwrap()
        );
        assert_eq!(
            serde_cbor::to_vec(&projected).unwrap(),
            serde_cbor::to_vec(&canonical).unwrap()
        );
    }
}

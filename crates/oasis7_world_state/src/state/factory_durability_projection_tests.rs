use super::*;
use oasis7_wasm_abi::FactoryModuleSpec;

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
    assert_eq!(normalized_factory_durability_ppm(i64::MIN), 0);
    assert_eq!(normalized_factory_durability_ppm(-1), 0);
    assert_eq!(normalized_factory_durability_ppm(0), 0);
    assert_eq!(normalized_factory_durability_ppm(1_000_000), 1_000_000);
    assert_eq!(normalized_factory_durability_ppm(1_000_001), 1_000_000);
    assert_eq!(normalized_factory_durability_ppm(i64::MAX), 1_000_000);
}

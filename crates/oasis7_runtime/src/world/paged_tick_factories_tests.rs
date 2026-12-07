use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::FactoryModuleSpec;
use oasis7_world_state::control_page_cbor::ControlPageContext;

fn factory(factory_id: &str, durability_ppm: i64) -> FactoryState {
    FactoryState {
        factory_id: factory_id.to_owned(),
        site_id: "site.factory-row".to_owned(),
        builder_agent_id: "builder.factory-row".to_owned(),
        spec: FactoryModuleSpec {
            factory_id: factory_id.to_owned(),
            display_name: "Factory Row".to_owned(),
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
        durability_ppm,
        production: crate::FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at: 1,
    }
}

fn event(factory_id: &str, durability_ppm: i64) -> DomainEvent {
    DomainEvent::FactoryDurabilityChanged {
        factory_id: factory_id.to_owned(),
        previous_durability_ppm: 123,
        durability_ppm,
        reason: "source reason is informational".to_owned(),
    }
}

#[test]
fn durability_reads_overlay_latest_value_and_preserve_base_factory() {
    let mut base = World::new();
    base.state
        .factories
        .insert("factory.row".to_owned(), factory("factory.row", 700_000));
    let original = base.state.factories["factory.row"].clone();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = FactoryRows::new(&base);
    assert!(rows.projection_base_matches(&base.state));
    let other = World::new();
    assert!(!rows.projection_base_matches(&other.state));

    assert_eq!(
        rows.read("factory.row", &mut ctx)
            .unwrap()
            .unwrap()
            .durability_ppm(),
        700_000
    );
    assert!(
        rows.contribute_durability_event(&event("factory.row", 800_000), &mut ctx)
            .unwrap()
    );
    assert!(
        rows.contribute_durability_event(&event("factory.row", -5), &mut ctx)
            .unwrap()
    );
    let current = rows.read("factory.row", &mut ctx).unwrap().unwrap();
    assert_eq!(current.durability_ppm(), 0);
    assert_eq!(current.factory(), &original);
    assert_eq!(base.state.factories["factory.row"], original);
    assert_eq!(
        serde_json::to_value(current.projection()).unwrap()["durability_ppm"],
        0
    );

    drop(ctx);
    drop(rows);
    assert_eq!(memory.used(), 0);
}

#[test]
fn reducer_lookup_uses_outer_map_key_and_missing_factories_are_noops() {
    let mut base = World::new();
    base.state
        .factories
        .insert("outer-key".to_owned(), factory("embedded-id", 300_000));
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = FactoryRows::new(&base);

    assert!(rows.read("embedded-id", &mut ctx).unwrap().is_none());
    assert!(
        !rows
            .contribute_durability_event(&event("embedded-id", 500_000), &mut ctx)
            .unwrap()
    );
    assert!(
        rows.contribute_durability_event(&event("outer-key", 1_500_000), &mut ctx)
            .unwrap()
    );
    assert_eq!(
        rows.read("outer-key", &mut ctx)
            .unwrap()
            .unwrap()
            .durability_ppm(),
        1_000_000
    );

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn prepared_patch_is_bound_to_its_factory_map_and_installs_only_the_i64() {
    let mut base = World::new();
    base.state.factories.insert(
        "factory.install".to_owned(),
        factory("factory.install", 250_000),
    );
    let original = base.state.factories["factory.install"].clone();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = FactoryRows::new(&base);
    rows.contribute_durability_event(&event("factory.install", 620_000), &mut ctx)
        .unwrap();
    let prepared = rows.prepare(&mut ctx).unwrap();

    let other = World::new();
    assert!(prepared.matches_target(&base));
    assert!(!prepared.matches_target(&other));
    assert_eq!(base.state.factories["factory.install"], original);
    prepared.install(&mut base);
    let installed = &base.state.factories["factory.install"];
    assert_eq!(installed.durability_ppm, 620_000);
    assert_eq!(installed.factory_id, original.factory_id);
    assert_eq!(installed.site_id, original.site_id);
    assert_eq!(installed.spec, original.spec);
    assert_eq!(installed.production, original.production);

    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn missing_and_non_durability_events_do_not_allocate_or_mutate() {
    let base = World::new();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = FactoryRows::new(&base);

    assert!(
        !rows
            .contribute_durability_event(&event("missing", 50), &mut ctx)
            .unwrap()
    );
    assert!(
        !rows
            .contribute_durability_event(
                &DomainEvent::AgentMoved {
                    agent_id: "agent".to_owned(),
                    from: GeoPos::new(0, 0, 0),
                    to: GeoPos::new(1, 0, 0),
                },
                &mut ctx,
            )
            .unwrap()
    );
    assert_eq!(rows.durability.len(), 0);
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn late_tree_reservation_failure_keeps_prefix_unchanged_and_releases_fees() {
    let mut base = World::new();
    base.state
        .factories
        .insert("factory.low".to_owned(), factory("factory.low", 410_000));
    const LIMIT: usize = 16 << 20;
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    // Keep the real context diagnostic owner funded first. Leave only the
    // actual key's bytes free so failure occurs at the later tree reservation.
    let filler = memory
        .reserve(
            LIMIT - memory.used() - "factory.low".len(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let mut rows = FactoryRows::new(&base);

    let error = rows
        .contribute_durability_event(&event("factory.low", 300_000), &mut ctx)
        .expect_err("node allocation should exceed the key-only budget");
    assert!(
        matches!(&error, PagedActionError::Execution(_)),
        "{error:?}"
    );
    assert!(ctx.is_poisoned());
    assert!(rows.durability.is_empty());
    assert_eq!(base.state.factories["factory.low"].durability_ppm, 410_000);

    drop(rows);
    drop(ctx);
    drop(filler);
    assert_eq!(memory.used(), 0);
}

#[test]
fn latest_update_cannot_be_read_from_a_foreign_memory_pool() {
    let mut base = World::new();
    base.state
        .factories
        .insert("factory.pool".to_owned(), factory("factory.pool", 410_000));
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut foreign_io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut foreign_io, work(), 1_000_000, || false).unwrap();
    let mut rows = FactoryRows::new(&base);
    rows.contribute_durability_event(&event("factory.pool", 500_000), &mut ctx)
        .unwrap();

    let error = match rows.read("factory.pool", &mut foreign_ctx) {
        Err(error) => error,
        Ok(_) => panic!("foreign pool must not read an owned patch"),
    };
    assert!(matches!(
        &error,
        PagedActionError::Invalid("tick factory update pool")
    ));
    assert!(foreign_ctx.is_poisoned());

    drop(rows);
    drop(foreign_ctx);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(foreign.used(), 0);
}

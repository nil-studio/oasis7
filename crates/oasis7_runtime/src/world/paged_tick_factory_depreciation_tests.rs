//! Actual paid body-batch preparation and Hot-order oracle.
use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::state::{FactoryProductionState, FactoryState, RecipeJobState};
use std::collections::BTreeMap;

fn factory(factory_id: &str, durability_ppm: i64) -> FactoryState {
    FactoryState {
        factory_id: factory_id.to_owned(),
        site_id: format!("site-{factory_id}"),
        builder_agent_id: "builder".to_owned(),
        spec: oasis7_wasm_abi::FactoryModuleSpec {
            factory_id: factory_id.to_owned(),
            display_name: "Factory".to_owned(),
            tier: 1,
            tags: Vec::new(),
            build_cost: Vec::new(),
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        input_ledger: crate::MaterialLedgerId::world(),
        output_ledger: crate::MaterialLedgerId::world(),
        durability_ppm,
        production: FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at: 0,
    }
}

fn pending_job(factory_id: &str) -> RecipeJobState {
    RecipeJobState {
        industrial_root_ref: None,
        emergency_power_world_binding: None,
        committed_recipe_origin: None,
        job_id: 7,
        requester_agent_id: "requester".to_owned(),
        factory_id: factory_id.to_owned(),
        recipe_id: "recipe".to_owned(),
        accepted_batches: 1,
        consume: Vec::new(),
        produce: Vec::new(),
        byproducts: Vec::new(),
        power_required: 0,
        power_owner_agent_id: None,
        duration_ticks: 1,
        consume_ledger: crate::MaterialLedgerId::world(),
        output_ledger: crate::MaterialLedgerId::world(),
        bottleneck_tags: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at: 1,
    }
}

#[test]
fn paid_batch_preserves_sorted_hot_outputs_and_pending_recipe_load() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.state.factories = BTreeMap::from([
        ("factory-a".to_owned(), factory("factory-a", 800_000)),
        ("factory-z".to_owned(), factory("factory-z", 800_000)),
    ]);
    world
        .state
        .pending_recipe_jobs
        .insert(7, pending_job("factory-a"));
    let owner = bootstrap(world, &pages);
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    drop(ctx);

    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    let expected: Vec<_> = hot
        .prepare_factory_depreciation_event_bodies_for_test()
        .into_iter()
        .map(|body| match body {
            crate::WorldEventBody::Domain(event) => event,
            other => panic!("unexpected Hot depreciation body: {other:?}"),
        })
        .collect();
    let before_id = frame
        .commands
        .stage
        .as_ref()
        .unwrap()
        .current_event_metadata(None)
        .id;

    let batch = frame.prepare_factory_depreciation_batch(8 << 20).unwrap();
    assert_eq!(batch.len(), 2);
    let mut actual = Vec::new();
    batch
        .consume_all(|body| {
            match body.value() {
                crate::DomainEvent::FactoryDurabilityChanged {
                    factory_id,
                    previous_durability_ppm,
                    durability_ppm,
                    reason,
                } => actual.push((
                    factory_id.clone(),
                    *previous_durability_ppm,
                    *durability_ppm,
                    reason.clone(),
                )),
                other => panic!("unexpected prepared factory event: {other:?}"),
            }
            Ok(())
        })
        .unwrap();

    assert_eq!(
        actual,
        expected
            .into_iter()
            .map(|event| match event {
                crate::DomainEvent::FactoryDurabilityChanged {
                    factory_id,
                    previous_durability_ppm,
                    durability_ppm,
                    reason,
                } => (factory_id, previous_durability_ppm, durability_ppm, reason),
                other => panic!("unexpected Hot depreciation event: {other:?}"),
            })
            .collect::<Vec<_>>()
    );

    assert_eq!(
        actual,
        vec![
            (
                "factory-a".to_owned(),
                800_000,
                798_500,
                "depreciation_tick".to_owned(),
            ),
            (
                "factory-z".to_owned(),
                800_000,
                799_000,
                "depreciation_tick".to_owned(),
            ),
        ]
    );
    let stage = frame.commands.stage.as_ref().unwrap();
    assert!(stage.indexed_events_for_test().is_empty());
    assert_eq!(stage.current_event_metadata(None).id, before_id);
    assert_eq!(
        owner.state().world.state.factories["factory-a"].durability_ppm,
        800_000
    );
    assert_eq!(
        owner.state().world.state.factories["factory-z"].durability_ppm,
        800_000
    );
}

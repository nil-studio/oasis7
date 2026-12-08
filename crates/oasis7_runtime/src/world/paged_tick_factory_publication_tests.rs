//! Actual private Frame publication, not full-prologue or Ready certification.
use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{ControlPageContext, DomainEventParts};
use std::collections::BTreeMap;
fn factory(factory_id: &str, durability_ppm: i64) -> oasis7_world_state::state::FactoryState {
    oasis7_world_state::state::FactoryState {
        factory_id: factory_id.to_owned(),
        site_id: "site.factory-row".to_owned(),
        builder_agent_id: "builder.factory-row".to_owned(),
        spec: oasis7_wasm_abi::FactoryModuleSpec {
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

#[test]
fn private_factory_publication_matches_hot_events_fields_and_roots_without_installing_owner() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.state.materials = BTreeMap::from([("ore".into(), 3)]);
    world.state.material_ledgers.clear();
    world
        .state
        .factories
        .insert("outer".into(), factory("embedded", 700_000));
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
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    for (factory_id, durability_ppm) in [
        ("embedded", 600_000),
        ("outer", 500_000),
        ("outer", -5),
        ("outer", 1_000_001),
    ] {
        let body = control
            .with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.construct_tick_domain_event_body(
                        DomainEventParts::FactoryDurabilityChanged {
                            factory_id,
                            previous_durability_ppm: 123,
                            durability_ppm,
                            reason: "depreciation_tick",
                        },
                        8 << 20,
                    )
                    .map_err(PagedActionError::from)
                })
            })
            .unwrap();
        let event = body.value().clone();
        let expected_id = hot
            .append_event(WorldEventBody::Domain(event), None)
            .unwrap();
        let actual_id = frame
            .publish_factory_depreciation_body(body, 8 << 20)
            .unwrap();
        assert_eq!(actual_id, expected_id);
        control.with_io(|_, _, _, ctx| {
            assert_eq!(frame.materials.compatibility(), &hot.state.materials);
            assert_eq!(
                frame.materials.world(ctx).unwrap().unwrap(),
                &hot.state.material_ledgers[&crate::MaterialLedgerId::world()]
            );
            assert_eq!(
                frame
                    .factories
                    .read("outer", ctx)
                    .unwrap()
                    .unwrap()
                    .durability_ppm(),
                hot.state.factories["outer"].durability_ppm
            );
        });
        let root = super::super::state_root::prefix_state_root(
            &owner.state().world,
            frame.commands.stage.as_ref().unwrap(),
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
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        assert_eq!(
            owner.state().world.state.factories["outer"].durability_ppm,
            700_000
        );
        assert!(owner.state().world.state.material_ledgers.is_empty());
    }
}

#[test]
fn late_capacity_cancellation_discards_private_factory_patch_without_publishing_or_installing() {
    fn run(cancel_at: usize) -> usize {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let p = pages(&memory);
        let mut world = World::new();
        world.state.materials = BTreeMap::from([("ore".into(), 3)]);
        world.state.material_ledgers.clear();
        world
            .state
            .factories
            .insert("outer".into(), factory("embedded", 700_000));
        let owner = bootstrap(world, &p);
        let mut q = quota();
        let mut bootstrap_ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut bootstrap_ctx)
            .map_err(|(_, error)| error)
            .unwrap();
        drop(bootstrap_ctx);
        let polls = std::cell::Cell::new(0usize);
        let armed = std::cell::Cell::new(false);
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || {
            if !armed.get() {
                return false;
            }
            polls.set(polls.get() + 1);
            polls.get() == cancel_at
        })
        .unwrap();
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
        let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
        let body = control
            .with_io(|_, _, _, ctx| {
                ctx.construct_tick_domain_event_body(
                    DomainEventParts::FactoryDurabilityChanged {
                        factory_id: "outer",
                        previous_durability_ppm: 700_000,
                        durability_ppm: 699_000,
                        reason: "depreciation_tick",
                    },
                    8 << 20,
                )
            })
            .unwrap();
        let next_id = frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .current_event_metadata(None)
            .id;
        armed.set(true);
        let result = frame.publish_factory_depreciation_body(body, 8 << 20);
        let publish_polls = polls.get();
        if cancel_at == usize::MAX {
            assert!(result.is_ok());
        } else {
            assert!(matches!(
                result,
                Err(PagedActionError::Page(
                    oasis7_world_state::control_page_cbor::ControlPageError::Value(
                        oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled,
                    ),
                ))
            ));
            let stage = frame
                .commands
                .stage
                .as_ref()
                .expect("Stage restored on failure");
            assert!(stage.indexed_events_for_test().is_empty());
            assert_eq!(stage.current_event_metadata(None).id, next_id);
            // Inspect private DATA with a separately metered read. This grants
            // no ability to reuse the poisoned original Frame/control.
            let mut probe_q = quota();
            let mut probe =
                ControlPageContext::new(&memory, &mut probe_q, work(), 1_000_000, || false)
                    .unwrap();
            assert_eq!(
                frame
                    .factories
                    .read("outer", &mut probe)
                    .unwrap()
                    .unwrap()
                    .durability_ppm(),
                699_000
            );
            assert_eq!(
                frame.materials.compatibility(),
                &owner.state().world.state.materials
            );
            assert!(frame.materials.world(&mut probe).unwrap().is_none());
            control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
            });
            assert_eq!(
                owner.state().world.state.factories["outer"].durability_ppm,
                700_000
            );
            assert!(owner.state().world.state.material_ledgers.is_empty());
        }
        drop(frame);
        publish_polls
    }
    // The final poll precedes event-capacity allocation. A successful probe
    // determines that real boundary instead of a hard-coded callback count.
    let polls = run(usize::MAX);
    assert!(polls > 0);
    run(polls);
}

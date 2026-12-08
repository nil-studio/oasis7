//! Real current candidate roots, not complete-E or Ready certification.
use super::*;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{DomainEvent, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, MaterialLedgerId, ResourceKind};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleRuntimeChargeEventParts, ModuleStateUpdateParts, WorldEventBodyParts,
};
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

fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
#[test]
fn prefix_root_matches_hot_clock_actor_mailbox_material_module_and_runtime_charge_fields() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut original = World::new();
    let pos = GeoPos::new(0, 0, 0);
    let mut cell =
        crate::agent_cell::AgentCell::new(crate::agent_state::AgentState::new("payer", pos), 0);
    cell.state.resources.amounts.insert(ResourceKind::Data, 10);
    cell.state
        .resources
        .amounts
        .insert(ResourceKind::Electricity, 20);
    cell.mailbox.push_back(DomainEvent::AgentRegistered {
        agent_id: "payer".into(),
        pos,
        registration_contract_version: 0,
    });
    original.state.agents.insert("payer".into(), cell);
    original.state.materials = BTreeMap::from([("old".into(), 1)]);
    original.state.material_ledgers.insert(
        MaterialLedgerId::world(),
        BTreeMap::from([("ore".into(), 9)]),
    );
    original
        .state
        .factories
        .insert("outer.factory".into(), factory("embedded.factory", 700_000));
    let owner = owner(original, &p);
    let base = &owner.state().world;
    let mut hot = base.clone();
    let clock = TickClockDelta::ordinary_after(base.state.time);
    hot.state.time = clock.time();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(base, &control)
        .unwrap()
        .at_ordinary_tick(clock);
    let mut agents = AgentRows::new(base);
    let mut factories = FactoryRows::new(base);
    let mut materials = MaterialRows::new(&base.state.material_ledgers, &base.state.materials);
    let governance = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| super::super::governance_rows::GovernanceRows::new(base, ctx))
        })
        .unwrap();
    let modules = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| super::super::module_read_view::ModuleRows::new(base, ctx))
        })
        .unwrap();
    for event in [
        DomainEvent::AgentRegistered {
            agent_id: "new".into(),
            pos,
            registration_contract_version: 0,
        },
        DomainEvent::AgentMoved {
            agent_id: "payer".into(),
            from: pos,
            to: GeoPos::new(9, 8, 7),
        },
    ] {
        control.with_io(|_, _, _, ctx| {
            match &event {
                DomainEvent::AgentRegistered { agent_id, pos, .. } => agents
                    .contribute_registration(agent_id, *pos, clock.time(), 8 << 20, ctx)
                    .unwrap(),
                DomainEvent::AgentMoved { agent_id, to, .. } => agents
                    .contribute_move(agent_id, *to, clock.time(), ctx)
                    .unwrap(),
                _ => unreachable!(),
            }
            agents.route_mailbox_data(&event, 8 << 20, ctx).unwrap();
            materials.normalize_core_body(&event, 8 << 20, ctx).unwrap();
        });
        hot.append_event(WorldEventBody::Domain(event), None)
            .unwrap();
        let root = prefix_state_root(
            base,
            &stage,
            TickRootRows {
                agents: &agents,
                materials: &materials,
                factories: &factories,
                modules: &modules,
                governance: &governance,
                maximum_projection: 8 << 20,
            },
            clock,
            &control,
        )
        .unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
    }
    // Compare real Hot publication after each sparse update, including clamp,
    // replacement, and an embedded ID that must not match the outer map key.
    for (factory_id, durability_ppm) in [
        ("outer.factory", 600_000),
        ("embedded.factory", 111_111),
        ("outer.factory", 1_000_001),
        ("outer.factory", -1),
    ] {
        let event = DomainEvent::FactoryDurabilityChanged {
            factory_id: factory_id.into(),
            previous_durability_ppm: 123,
            durability_ppm,
            reason: "wear".into(),
        };
        control.with_io(|_, _, _, ctx| {
            factories.contribute_durability_event(&event, ctx).unwrap();
        });
        hot.append_event(WorldEventBody::Domain(event), None)
            .unwrap();
        let root = prefix_state_root(
            base,
            &stage,
            TickRootRows {
                agents: &agents,
                materials: &materials,
                factories: &factories,
                modules: &modules,
                governance: &governance,
                maximum_projection: 8 << 20,
            },
            clock,
            &control,
        )
        .unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
        assert_eq!(
            base.state.factories["outer.factory"].durability_ppm,
            700_000
        );
    }
    let update = oasis7_wasm_abi::ModuleStateUpdate {
        module_id: "module".into(),
        trace_id: "state".into(),
        state: vec![1, 2, 3],
    };
    let meta = stage.current_event_metadata(None);
    let paid = control
        .with_io(|_, _, _, ctx| {
            ctx.construct_tick_event_parts(
                meta,
                WorldEventBodyParts::ModuleStateUpdated(ModuleStateUpdateParts {
                    module_id: &update.module_id,
                    trace_id: &update.trace_id,
                    state: &update.state,
                }),
                8 << 20,
            )
        })
        .unwrap();
    stage.append_indexed_module_event(&control, paid).unwrap();
    hot.append_event(WorldEventBody::ModuleStateUpdated(update), None)
        .unwrap();
    let charge = crate::ModuleRuntimeChargeEvent {
        module_id: "module".into(),
        trace_id: "charge".into(),
        payer_agent_id: "payer".into(),
        compute_fee_kind: ResourceKind::Data,
        compute_fee_amount: 2,
        electricity_fee_kind: ResourceKind::Electricity,
        electricity_fee_amount: 3,
        input_bytes: 0,
        output_bytes: 0,
        effect_count: 0,
        emit_count: 0,
    };
    let meta = stage.current_event_metadata(None);
    let paid = control
        .with_io(|_, _, _, ctx| {
            ctx.construct_tick_event_parts(
                meta,
                WorldEventBodyParts::ModuleRuntimeCharged(
                    ModuleRuntimeChargeEventParts::borrow_fields(&charge),
                ),
                8 << 20,
            )
        })
        .unwrap();
    stage.append_indexed_module_event(&control, paid).unwrap();
    hot.append_event(WorldEventBody::ModuleRuntimeCharged(charge), None)
        .unwrap();
    let root = prefix_state_root(
        base,
        &stage,
        TickRootRows {
            agents: &agents,
            materials: &materials,
            factories: &factories,
            modules: &modules,
            governance: &governance,
            maximum_projection: 8 << 20,
        },
        clock,
        &control,
    )
    .unwrap();
    assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
    assert!(!base.state.agents.contains_key("new"));
    assert_eq!(base.state.agents["payer"].state.pos, pos);
    let other = base.clone();
    let wrong = AgentRows::new(&other);
    let before = memory.used();
    assert!(matches!(
        prefix_state_root(
            base,
            &stage,
            TickRootRows {
                agents: &wrong,
                materials: &materials,
                factories: &factories,
                modules: &modules,
                governance: &governance,
                maximum_projection: 8 << 20,
            },
            clock,
            &control
        ),
        Err(PagedActionError::Invalid("tick root source fields differ"))
    ));
    assert!(memory.used() <= before, "foreign source allocated a root");
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
    });
}

//! Actual native sources through the original full state-root kernel.
//! DATA composition only, not module admission, lifecycle PUB or Ready.
use super::super::{
    agents::AgentRows,
    factories::FactoryRows,
    materials::MaterialRows,
    state_root::{TickRootRows, prefix_state_root},
};
use super::*;
use crate::agent_cell::AgentCell;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use crate::world::step_staged_clock::TickClockDelta;
use crate::{DomainEvent, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, MaterialLedgerId};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_world_state::control_page_cbor::{ModuleStateUpdateParts, WorldEventBodyParts};
use oasis7_world_state::{agent_state::AgentState, state::ModuleAdmissionFreeze};

fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
fn instance(id: &str, version: &str) -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: id.into(),
        module_id: "module".into(),
        module_version: version.into(),
        wasm_hash: "new-hash".into(),
        owner_agent_id: "actor".into(),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "latest-site".into(),
        },
        active: true,
        installed_at: 19,
    }
}
fn freeze(proposal: u64) -> ModuleAdmissionFreeze {
    ModuleAdmissionFreeze {
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "old-hash".into(),
        rollback_proposal_id: proposal,
        source_release_request_id: Some(7),
        reason: "rollback_stop_new_admission".into(),
    }
}

#[test]
fn latest_module_rows_match_hot_full_prefix_with_actor_materials_and_stage_state() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    let position = GeoPos::new(1, 2, 3);
    world.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", position), 1),
    );
    world.state.materials.insert("stale".into(), 1);
    world.state.material_ledgers.insert(
        MaterialLedgerId::world(),
        BTreeMap::from([("ore".into(), 9)]),
    );
    world
        .state
        .module_instances
        .insert("removed".into(), instance("old-embedded", "v1"));
    world
        .state
        .installed_module_targets
        .insert("removed".into(), ModuleInstallTarget::SelfAgent);
    world
        .state
        .module_artifact_owners
        .insert("removed".into(), "old-owner".into());
    world.state.module_states.insert("module".into(), vec![0]);
    world.state.next_module_instance_id = 5;
    let owner = owner(world, &p);
    let base = owner_world(&owner);
    let canonical_before = serde_cbor::to_vec(&base.state).unwrap();
    let roots_before = owner.roots().clone();
    let clock = TickClockDelta::ordinary_after(base.state.time);
    let mut hot = base.clone();
    hot.state.time = clock.time();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(base, &control)
        .unwrap()
        .at_ordinary_tick(clock);
    let mut agents = AgentRows::new(base);
    let factories = FactoryRows::new(base);
    let mut materials = MaterialRows::new(&base.state.material_ledgers, &base.state.materials);
    let governance = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| super::super::governance_rows::GovernanceRows::new(base, ctx))
        })
        .unwrap();
    let mut modules = control
        .with_io(|tx, _, _, ctx| tx.contribute(|_| ModuleRows::new(base, ctx)))
        .unwrap();

    let movement = DomainEvent::AgentMoved {
        agent_id: "actor".into(),
        from: position,
        to: GeoPos::new(8, 9, 10),
    };
    control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                agents.contribute_move("actor", GeoPos::new(8, 9, 10), clock.time(), ctx)?;
                agents.route_mailbox_data(&movement, 8 << 20, ctx)?;
                materials.normalize_core_body(&movement, 8 << 20, ctx)
            })
        })
        .unwrap();
    hot.append_event(WorldEventBody::Domain(movement), None)
        .unwrap();

    let next_instance = instance("embedded-z", "v2");
    let target = ModuleInstallTarget::LocationInfrastructure {
        location_id: "latest-site".into(),
    };
    let first = freeze(23);
    let first_key =
        ModuleAdmissionFreeze::key(&first.module_id, &first.module_version, &first.wasm_hash);
    control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    modules.contribute_instance("removed", None, ctx)?;
                    let owned = ctx.clone_tick_module_instance_graph(&next_instance, 8 << 20)?;
                    modules.contribute_instance("outer-a", Some(owned), ctx)?;
                    modules.contribute_target("removed", None, ctx)?;
                    let owned = ctx.clone_tick_module_install_target_graph(&target, 8 << 20)?;
                    modules.contribute_target("module", Some(owned), ctx)?;
                    modules.contribute_artifact_owner("removed", None, 8 << 20, ctx)?;
                    modules.contribute_artifact_owner(
                        "new-hash",
                        Some("latest-owner"),
                        8 << 20,
                        ctx,
                    )?;
                    modules.contribute_next_instance_id(u64::MAX, ctx)?;
                    let owned = ctx.clone_tick_module_admission_freeze_graph(&first, 8 << 20)?;
                    assert!(modules.contribute_first_freeze(&first_key, owned, ctx)?);
                    Ok::<_, PagedActionError>(())
                })
            })
        })
        .unwrap();
    hot.state.module_instances.remove("removed");
    hot.state
        .module_instances
        .insert("outer-a".into(), next_instance);
    hot.state.installed_module_targets.remove("removed");
    hot.state
        .installed_module_targets
        .insert("module".into(), target);
    hot.state.module_artifact_owners.remove("removed");
    hot.state
        .module_artifact_owners
        .insert("new-hash".into(), "latest-owner".into());
    hot.state.next_module_instance_id = u64::MAX;
    hot.state
        .module_admission_freezes
        .entry(first_key.clone())
        .or_insert(first.clone());

    let event = control
        .with_io(|_, _, _, ctx| {
            ctx.construct_tick_event_parts(
                stage.current_event_metadata(None),
                WorldEventBodyParts::ModuleStateUpdated(ModuleStateUpdateParts {
                    module_id: "module",
                    trace_id: "state-trace",
                    state: &[3, 4, 5],
                }),
                8 << 20,
            )
        })
        .unwrap();
    stage.append_indexed_module_event(&control, event).unwrap();
    hot.append_event(
        WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
            module_id: "module".into(),
            trace_id: "state-trace".into(),
            state: vec![3, 4, 5],
        }),
        None,
    )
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
    drop(root);
    assert_ne!(
        hot.current_state_root_hash().unwrap(),
        base.current_state_root_hash().unwrap()
    );
    // The actual first-freeze writer must preserve its first marker. The
    // independently updated Hot state uses the original entry/or_insert rule.
    let replacement = freeze(999);
    control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let owned =
                        ctx.clone_tick_module_admission_freeze_graph(&replacement, 8 << 20)?;
                    assert!(!modules.contribute_first_freeze(&first_key, owned, ctx)?);
                    Ok::<_, PagedActionError>(())
                })
            })
        })
        .unwrap();
    hot.state
        .module_admission_freezes
        .entry(first_key)
        .or_insert(replacement);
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
    assert_eq!(serde_cbor::to_vec(&base.state).unwrap(), canonical_before);
    assert_eq!(owner.roots(), &roots_before);
    drop(root);
    drop(governance);
    drop(modules);
    drop(materials);
    drop(factories);
    drop(agents);
    drop(stage);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn module_root_rejects_different_actual_base_even_in_the_same_memory_pool() {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(World::new(), &p);
    let base = owner_world(&owner);
    let other_world = base.clone();
    let before = serde_cbor::to_vec(&base.state).unwrap();
    let clock = TickClockDelta::ordinary_after(base.state.time);
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let stage = TrustedCommandStage::new_indexed(base, &control)
        .unwrap()
        .at_ordinary_tick(clock);
    let agents = AgentRows::new(base);
    let factories = FactoryRows::new(base);
    let materials = MaterialRows::new(&base.state.material_ledgers, &base.state.materials);
    let governance = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| super::super::governance_rows::GovernanceRows::new(base, ctx))
        })
        .unwrap();
    let modules = control
        .with_io(|tx, _, _, ctx| tx.contribute(|_| ModuleRows::new(&other_world, ctx)))
        .unwrap();
    let error = prefix_state_root(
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
    .err()
    .expect("real module base identity gate");
    assert!(matches!(
        error,
        PagedActionError::Invalid("tick root source fields differ")
    ));
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
    });
    assert_eq!(serde_cbor::to_vec(&base.state).unwrap(), before);
    drop(governance);
    drop(modules);
    drop(materials);
    drop(factories);
    drop(agents);
    drop(stage);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}

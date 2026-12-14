use super::super::FactoryDepreciationRoute;
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::tests::no_stop;
use crate::world::paged_actions::tests::{
    Pages, bootstrap_with_roots, limits, pages, parent, quota, work,
};
use crate::world::safe_alternative::tests::{execute, fixture, proposal, signed};
use crate::{CausedBy, DomainEvent, World, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, MaterialLedgerId, ResourceKind};
use oasis7_client_api::safe_alternative::SafeAlternativeOperationV1 as Alt;
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionTransaction, RootSetV1},
    incremental_value::ValueTreeError,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    FactoryProfileV1, ModuleCallFailure, ModuleCallRequest, ModuleKind, ModuleLimits,
    ModuleManifest, ModuleOutput, ModuleRecord, ModuleRegistry, ModuleRole, ModuleSandbox,
    ModuleSubscription, ModuleSubscriptionStage,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, indexed_action_count, read_action_owner_metadata,
    write_action_owner_metadata,
};
use oasis7_world_state::state::{
    AgentLocationAuthorityV1, FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1,
    FactorySiteAuthorityV1, FactoryState, LocationAnchorV1,
};
use std::{cell::Cell, path::Path, sync::atomic::AtomicBool};

const MAX: usize = 8 << 20;
const BUILDER: &str = "builder";
const FACTORY: &str = "factory.smelter.mk1";
const WEAR: &str = "earlier-smelter";
const SITE: &str = "smelter-site";
const LOC: &str = "smelter-location";

fn funded_build() -> (World, Action) {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: BUILDER.into(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world
        .set_agent_resource_balance(BUILDER, ResourceKind::Electricity, 42)
        .unwrap();
    let anchor = LocationAnchorV1 {
        location_id: LOC.into(),
        active: true,
        authority_revision: 1,
        effective_at: 0,
    };
    world.set_location_anchor(anchor).unwrap();
    let location = AgentLocationAuthorityV1 {
        agent_id: BUILDER.into(),
        location_id: LOC.into(),
        active: true,
        authority_revision: 1,
        effective_at: 0,
    };
    world.set_agent_location_authority(location).unwrap();
    let site = FactorySiteAuthorityV1 {
        site_id: SITE.into(),
        location_id: LOC.into(),
        owner_agent_id: BUILDER.into(),
        authorized_agent_ids: Vec::new(),
        chunk_ready: true,
        active: true,
        authority_revision: 1,
        registered_at: 0,
    };
    world.set_factory_site_authority(site).unwrap();
    let spec = crate::builtin_factory_spec(FACTORY, FACTORY).unwrap();
    let profile = FactoryProfileV1 {
        factory_id: spec.factory_id.clone(),
        tier: spec.tier,
        recipe_slots: spec.recipe_slots,
        tags: spec.tags.clone(),
    };
    world.upsert_factory_profile(profile).unwrap();
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: FACTORY.into(),
            factory_kind: FACTORY.into(),
            source_module_id: None,
            electricity_amount: 10,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .unwrap();
    let ledger = MaterialLedgerId::agent(BUILDER);
    for stack in &spec.build_cost {
        world
            .set_ledger_material_balance(ledger.clone(), &stack.kind, stack.amount + 1)
            .unwrap();
    }
    let mut wear_spec = crate::builtin_factory_spec(FACTORY, WEAR).unwrap();
    wear_spec.maintenance_per_tick = 1;
    world.state.factories.insert(
        WEAR.into(),
        FactoryState {
            factory_id: WEAR.into(),
            site_id: "original-site".into(),
            builder_agent_id: BUILDER.into(),
            spec: wear_spec,
            input_ledger: ledger.clone(),
            output_ledger: ledger,
            durability_ppm: 800_000,
            production: Default::default(),
            site_authority_revision: None,
            site_location_id: None,
            location_anchor_revision: None,
            construction_power_profile_key: None,
            construction_power_profile_revision: None,
            built_at: 0,
        },
    );
    let build = Action::BuildFactory {
        builder_agent_id: BUILDER.into(),
        site_id: SITE.into(),
        spec,
    };
    (world, build)
}

// Match with_live_owner_frame so ordinary and cancelling tests reuse the
// same Tick dispatcher and all of its business action implementations.
fn with_phase<'cancel, C: FnMut() -> bool + 'cancel>(
    world: World,
    poll: C,
    run: impl FnOnce(
        TickBeforeFifo<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool + 'cancel>>,
        &mut RawCommandWorker<'_>,
    ),
) {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    // Capture the real pending queue through the same indexed owner bootstrap
    // used by Runtime, from actual submissions with native allocated IDs.
    let original = world.pending_actions.iter().cloned().collect::<Vec<_>>();
    let (live, journal) = (world.state.clone(), world.journal.clone());
    let mut roots = RootSetV1::empty("owner".into(), [9; 32]).unwrap();
    roots.simulation_tick = world.state.time;
    let owner = bootstrap_with_roots(world, &pages, &roots);
    let mut sink = pages.clone();
    let mut q = quota();
    let mut bootstrap_ctx =
        ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let owner = owner
        .bootstrap_effects(&mut sink, &mut bootstrap_ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    let before = owner.roots().clone();

    {
        let mut q = quota();
        let poll: Box<dyn FnMut() -> bool + 'cancel> = Box::new(poll);
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, poll).unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
                .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, MAX).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut worker = worker(&cancelled);
        let route = FactoryDepreciationRoute::WithModules(&mut worker);
        let phase = TickFrame::begin_before_fifo(&owner, &control, route, MAX)
            .unwrap_or_else(|_| panic!("real paid depreciation"));
        run(phase, &mut worker);
    }
    let snapshot = owner.snapshot(&mut bootstrap_ctx, MAX).unwrap();
    assert_eq!(snapshot.pending_actions, original);
    assert_eq!(owner.state().world.state, live);
    assert_eq!(owner.state().world.journal, journal);
    assert_eq!(owner.roots(), &before);
}

fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("no-module-native-build-fifo")),
        limits: WorkerLimitsV1 {
            address_space_bytes: MAX as u64,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 1_000,
        },
        cancelled,
        maximum_owned: MAX,
    }
}

#[path = "paged_tick_native_claim_fifo_tests.rs"]
mod claim_fifo;

struct NoModule;
impl ModuleSandbox for NoModule {
    fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        panic!("the selected Hot native fixture has no module invocation")
    }
}

#[test]
fn native_build_fifo_drains_mixed_originals_after_nonempty_depreciation() {
    let (mut world, build) = funded_build();
    let Action::BuildFactory { spec, .. } = &build else {
        unreachable!()
    };
    let cost = spec.build_cost.clone();
    let action_id = world.submit_action(build.clone());
    let registration = Action::RegisterAgent {
        agent_id: "later".into(),
        pos: GeoPos::new(0, 0, 0),
    };
    let registered = world.submit_action(registration.clone());
    let duplicate_build = world.submit_action(build);
    let duplicate_registration = world.submit_action(registration);
    let mut hot = world.clone();
    let journal_start = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let native = &hot.journal.events[journal_start..];
    let mut starts = native.iter().enumerate().filter(|(_, e)| {
        matches!(
            &e.body,
            WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
        )
    });
    let (index, start) = starts.next().unwrap();
    assert!(starts.next().is_none());
    assert!(matches!(
        &native[index + 1].body,
        WorldEventBody::Domain(DomainEvent::AgentRegistered { .. })
    ));
    assert_eq!(
        native[index + 1].caused_by,
        Some(CausedBy::Action(registered))
    );
    for (offset, expected) in [(2, duplicate_build), (3, duplicate_registration)] {
        assert!(matches!(&native[index+offset].body,
            WorldEventBody::Domain(DomainEvent::ActionRejected {action_id,..}) if *action_id == expected));
    }
    let end = index + 4;
    assert_eq!(start.caused_by, Some(CausedBy::Action(action_id)));
    assert!(matches!(&native[0].body, WorldEventBody::Domain(
        DomainEvent::FactoryDurabilityChanged { factory_id, .. }) if factory_id == WEAR));
    assert_eq!(hot.state.pending_factory_builds.len(), 1);
    assert!(hot.state.pending_factory_builds[&action_id].ready_at > hot.state.time);
    assert!(!hot.state.factories.contains_key(FACTORY));
    let ledger = MaterialLedgerId::agent(BUILDER);

    with_phase(world, no_stop, |phase, worker| {
        let next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("actual indexed native build"));
        let frame = &next.frame;
        let control = frame.control;
        let stage = frame.commands.stage.as_ref().unwrap();
        let stocks = stage
            .indexed_state_root_fields(control)
            .unwrap()
            .agent_resources;
        assert_eq!(stage.private_event_count(), end);
        for (n, expected) in native[..end].iter().enumerate() {
            let actual = stage.clone_private_tick_event(control, n, MAX).unwrap();
            assert_eq!(actual.value(), expected);
        }
        control.with_io(|tx, source, _, ctx| {
            assert_eq!(indexed_action_count(tx, source, ctx).unwrap(), 0);
            let jobs = frame
                .pending_builds
                .project(&frame.base.state, ctx)
                .unwrap();
            assert_eq!(jobs.started.len(), 1);
            assert!(jobs.settled.is_empty());
            assert_eq!(
                &*jobs.started[&action_id],
                &hot.state.pending_factory_builds[&action_id]
            );
            let wear = frame.factories.read(WEAR, ctx).unwrap().unwrap();
            assert_eq!(
                wear.durability_ppm(),
                hot.state.factories[WEAR].durability_ppm
            );
            // The retained page stays unchanged; the canonical charge is
            // in the same Stage row later paid business and modules read.
            let base = frame.agents.resources(BUILDER, ctx).unwrap().unwrap();
            assert_eq!(base.get(ResourceKind::Electricity), 42);
            let power = stocks[BUILDER].resources.get(ResourceKind::Electricity);
            assert_eq!(power, 32);
            let hot_power = hot.agent_resource_balance(BUILDER, ResourceKind::Electricity);
            assert_eq!(hot_power.unwrap(), power);
            for stack in &cost {
                let balance = frame
                    .materials
                    .raw_balance(&ledger, &stack.kind, ctx)
                    .unwrap();
                assert_eq!(balance, 1);
                assert_eq!(hot.ledger_material_balance(&ledger, &stack.kind), balance);
            }
        });
    });
}

#[test]
fn native_alliance_fifo_reopens_membership_before_conflict_and_meta_progress() {
    use crate::{AgentCell, agent_state::AgentState};
    use WorldEventBody::Domain;
    use oasis7_world_state::gameplay_state::AllianceState;
    let mut source = World::new();
    for id in ["a", "b", "c", "d"] {
        source.state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
        );
    }
    for kind in [ResourceKind::Electricity, ResourceKind::Data] {
        source.set_agent_resource_balance("a", kind, 100).unwrap();
    }
    source.state.alliances.insert(
        "red".into(),
        AllianceState {
            alliance_id: "red".into(),
            formed_by_agent_id: "a".into(),
            members: ["a".to_owned(), "b".to_owned()].into_iter().collect(),
            charter: "old".into(),
            formed_at: 0,
        },
    );
    let form = |id: &str, proposer: &str, member: &str| Action::FormAlliance {
        proposer_agent_id: proposer.into(),
        alliance_id: id.into(),
        members: vec![member.into()],
        charter: "new".into(),
    };
    let dissolve = |operator: &str| Action::DissolveAlliance {
        operator_agent_id: operator.into(),
        alliance_id: "red".into(),
        reason: "end".into(),
    };
    let declare = |id: &str| Action::DeclareWar {
        initiator_agent_id: "a".into(),
        war_id: id.into(),
        aggressor_alliance_id: "red".into(),
        defender_alliance_id: "blue".into(),
        objective: "native".into(),
        intensity: 1,
    };
    let ids = [
        Action::JoinAlliance {
            operator_agent_id: "a".into(),
            alliance_id: " red ".into(),
            member_agent_id: "c".into(),
        },
        Action::LeaveAlliance {
            operator_agent_id: "a".into(),
            alliance_id: "red".into(),
            member_agent_id: "b".into(),
        },
        dissolve("c"),
        form("red", "a", "d"),
        form("blue", "c", "b"),
        declare("first"),
        declare("second"),
        dissolve("a"),
        Action::GrantMetaProgress {
            operator_agent_id: "a".into(),
            target_agent_id: "d".into(),
            track: "track".into(),
            points: 100,
            achievement_id: Some("milestone".into()),
        },
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    let before = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[before..];
    let end = events
        .iter()
        .rposition(|event| event.caused_by == Some(CausedBy::Action(ids[8])))
        .unwrap()
        + 1;
    let mut results = Vec::new();
    for (pair, id) in events[end - 2 * ids.len()..end].chunks_exact(2).zip(ids) {
        assert!(
            matches!(pair[0].body,Domain(DomainEvent::ActionAccepted{action_id,..}) if action_id==id)
        );
        assert_eq!(pair[1].caused_by, Some(CausedBy::Action(id)));
        results.push(&pair[1].body);
    }
    assert!(
        matches!(
            results.as_slice(),
            [
                Domain(DomainEvent::AllianceJoined { .. }),
                Domain(DomainEvent::AllianceLeft { .. }),
                Domain(DomainEvent::AllianceDissolved { .. }),
                Domain(DomainEvent::AllianceFormed { .. }),
                Domain(DomainEvent::AllianceFormed { .. }),
                Domain(DomainEvent::WarDeclared {
                    mobilization_electricity_cost: 16,
                    mobilization_data_cost: 11,
                    ..
                }),
                Domain(DomainEvent::ActionRejected { .. }),
                Domain(DomainEvent::ActionRejected { .. }),
                Domain(DomainEvent::MetaProgressGranted { .. }),
            ]
        ),
        "{results:?}"
    );
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for event in &events[..end] {
        let id = prefix
            .append_event(event.body.clone(), event.caused_by.clone())
            .unwrap();
        assert_eq!(id, event.id);
    }
    let root = prefix.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let mut next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("alliance FIFO"));
        let frame = &mut next.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), end);
        for (index, event) in events[..end].iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        let fields = stage.indexed_state_root_fields(frame.control).unwrap();
        let stock = &fields.agent_resources["a"].resources;
        assert_eq!(stock.get(ResourceKind::Electricity), 84);
        assert_eq!(stock.get(ResourceKind::Data), 89);
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}

#[test]
fn standalone_pause_projects_production_and_industry_stage_without_builds() {
    use super::super::super::factory_service::tests::service_fifo_case;
    let (mut source, _, factory, [_, pause, _, _]) = service_fifo_case();
    let id = source.submit_action(pause);
    let mut hot = source.clone();
    let start = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[start..];
    let end = events
        .iter()
        .rposition(|event| event.caused_by == Some(CausedBy::Action(id)))
        .unwrap()
        + 1;
    assert!(matches!(
        events[end - 1].body,
        WorldEventBody::Domain(DomainEvent::FactoryProductionPaused { .. })
    ));
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for event in &events[..end] {
        assert_eq!(
            prefix
                .append_event(event.body.clone(), event.caused_by.clone())
                .unwrap(),
            event.id
        );
    }
    assert_ne!(
        prefix.state.industry_progress.stage,
        source.state.industry_progress.stage
    );
    assert_eq!(
        prefix.state.factories[factory]
            .production
            .same_recipe_repeat_count,
        0
    );
    let root = prefix.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let mut next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("pause FIFO"));
        let frame = &mut next.frame;
        assert_eq!(
            frame.commands.stage.as_ref().unwrap().private_event_count(),
            end
        );
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}

#[test]
fn native_actor_and_service_fifo_preserves_policy_and_recycled_state() {
    use super::super::super::factory_service::tests::service_fifo_case;
    use oasis7_agent_api::world_action::Observation;
    let (mut source, operator, factory, [maintain, pause, recycle, retired]) = service_fifo_case();
    source.state.gameplay_policy.forbidden_location_ids = vec!["9:8:7".into()];
    let view = source.state.agents[operator].state.body_view.clone();
    let allowed = GeoPos::new(4, 5, 6);
    let ids = [
        Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(0, 0, 0),
        },
        maintain,
        Action::MoveAgent {
            agent_id: "new".into(),
            to: allowed,
        },
        Action::MoveAgent {
            agent_id: "new".into(),
            to: GeoPos::new(9, 8, 7),
        },
        pause,
        Action::QueryObservation {
            agent_id: "new".into(),
        },
        Action::EmitObservation {
            observation: Observation {
                time: 1,
                agent_id: "new".into(),
                pos: allowed,
                visibility_range_cm: 140,
                visible_agents: vec![],
            },
        },
        Action::BodyAction {
            agent_id: "new".into(),
            kind: "sense".into(),
            payload: serde_json::json!({"mode":"test"}),
        },
        Action::EmitBodyAttributes {
            agent_id: operator.into(),
            view,
            reason: "latest".into(),
        },
        Action::ExpandBodyInterface {
            agent_id: "new".into(),
            interface_module_item_id: "absent".into(),
        },
        recycle,
        retired,
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    let before = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let native = &hot.journal.events[before..];
    let end = native
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(ids[11])))
        .unwrap()
        + 1;
    let results = &native[end - ids.len()..end];
    for (event, id) in results.iter().zip(ids) {
        assert_eq!(event.caused_by, Some(CausedBy::Action(id)));
    }
    assert!(matches!(
        &results[1].body,
        WorldEventBody::Domain(DomainEvent::FactoryMaintained { .. })
    ));
    assert!(matches!(
        &results[2].body,
        WorldEventBody::Domain(DomainEvent::AgentMoved { .. })
    ));
    assert!(
        matches!(&results[3].body,WorldEventBody::Domain(DomainEvent::ActionRejected{reason:crate::RejectReason::RuleDenied{notes},..}) if notes==&["move denied by gameplay forbidden_location_ids: 9:8:7"])
    );
    assert!(matches!(
        &results[4].body,
        WorldEventBody::Domain(DomainEvent::FactoryProductionPaused { .. })
    ));
    assert!(matches!(
        &results[11].body,
        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
    ));
    assert!(hot.state.factory_recycle_receipts.contains_key(factory));
    with_phase(source, no_stop, |phase, worker| {
        let next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("actor and service FIFO"));
        let frame = &next.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), end);
        for (index, expected) in native[..end].iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), expected);
        }
        frame.control.with_io(|tx, source, _, ctx| {
            assert_eq!(indexed_action_count(tx, source, ctx).unwrap(), 0);
            assert_eq!(
                frame.agents.read("new", ctx).unwrap().unwrap().position(),
                allowed
            );
            assert!(frame.factories.read(factory, ctx).unwrap().is_none());
            assert!(frame.factories.service_retired(factory, ctx).unwrap());
            let output = MaterialLedgerId::site("output");
            assert_eq!(
                frame.materials.raw_balance(&output, "ore", ctx).unwrap(),
                hot.ledger_material_balance(&output, "ore")
            );
        });
    });
}

#[test]
fn native_contract_fifo_settles_data_once_against_the_latest_grant() {
    use super::super::super::economic_contracts::tests::{
        CREATOR, PEER, accept, open, settle, world,
    };
    use ResourceKind::Data;
    use WorldEventBody::Domain;
    let mut source = world(Data);
    source.chain_resource_manifest.world_id = "economic-world".into();
    source.chain_resource_manifest.chain_id = "economic-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    source.state.resources.insert(Data, 11);
    source
        .state
        .data_access_permissions
        .entry(CREATOR.into())
        .or_default()
        .insert(PEER.into());
    let ids = [
        open(Data),
        accept(),
        Action::RevokeDataAccess {
            owner_agent_id: CREATOR.into(),
            grantee_agent_id: PEER.into(),
        },
        settle(),
        Action::GrantDataAccess {
            owner_agent_id: CREATOR.into(),
            grantee_agent_id: PEER.into(),
        },
        settle(),
        settle(),
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    let start = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[start..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(ids[6])))
        .unwrap()
        + 1;
    let results = &events[end - 12..end];
    for (event, i) in results.iter().zip([0, 0, 1, 1, 2, 3, 3, 4, 5, 5, 6, 6]) {
        assert_eq!(event.caused_by, Some(CausedBy::Action(ids[i])));
    }
    for i in [0, 2, 5, 8, 10] {
        assert!(matches!(
            results[i].body,
            Domain(DomainEvent::ActionAccepted { .. })
        ));
    }
    assert!(matches!(
        results[4].body,
        Domain(DomainEvent::DataAccessRevoked { .. })
    ));
    assert!(matches!(
        results[6].body,
        Domain(DomainEvent::ActionRejected { .. })
    ));
    assert!(matches!(
        results[7].body,
        Domain(DomainEvent::DataAccessGranted { .. })
    ));
    assert!(matches!(
        results[9].body,
        Domain(DomainEvent::EconomicContractSettled {
            success: true,
            transfer_amount: 20,
            tax_amount: 2,
            ..
        })
    ));
    assert!(matches!(
        results[11].body,
        Domain(DomainEvent::ActionRejected { .. })
    ));
    // Reconstruct only the Hot prefix. Later cycles and due jobs do not
    // belong in the root inspected here.
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for event in &events[..end] {
        // Hot publication routes the same mailbox deliveries as the paid Stage.
        let id = prefix
            .append_event(event.body.clone(), event.caused_by.clone())
            .unwrap();
        assert_eq!(id, event.id);
    }
    let root = prefix.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let mut next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("contract FIFO"));
        let frame = &mut next.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), end);
        for (index, event) in events[..end].iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        let fields = stage.indexed_state_root_fields(frame.control).unwrap();
        assert_eq!(fields.treasury.get(&Data), Some(&13));
        for (actor, expected) in [(CREATOR, 78), (PEER, 25)] {
            let stock = &fields.agent_resources[actor].resources;
            assert_eq!(stock.get(Data), expected);
            assert_eq!(stock, &prefix.state.agents[actor].state.resources);
        }
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}

#[test]
fn native_data_fifo_spends_new_stock_only_while_authorized() {
    use super::super::super::collect_data::tests::signed_collection_case;
    let mut source = signed_collection_case();
    let transfer = || Action::EmitResourceTransfer {
        from_agent_id: "collector".into(),
        to_agent_id: "other".into(),
        kind: ResourceKind::Data,
        amount: 5,
    };
    let ids = [
        Action::CollectData {
            collector_agent_id: "collector".into(),
            electricity_cost: 1,
            data_amount: 5,
        },
        Action::TransferResource {
            from_agent_id: "collector".into(),
            to_agent_id: "other".into(),
            kind: ResourceKind::Electricity,
            amount: 1,
        },
        Action::GrantDataAccess {
            owner_agent_id: "collector".into(),
            grantee_agent_id: "other".into(),
        },
        transfer(),
        Action::RevokeDataAccess {
            owner_agent_id: "collector".into(),
            grantee_agent_id: "other".into(),
        },
        transfer(),
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    let before = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[before..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(ids[5])))
        .unwrap()
        + 1;
    let results = &events[end - 12..end];
    use WorldEventBody::Domain;
    assert!(matches!(
        &results[0].body,
        Domain(DomainEvent::DataCollectedAuthenticated { nonce: 7, .. })
    ));
    assert!(matches!(
        &results[1].body,
        Domain(DomainEvent::ActionRejected { .. })
    ));
    assert!(matches!(
        &results[5].body,
        Domain(DomainEvent::DataCollectedAuthenticated { nonce: 8, .. })
    ));
    assert!(
        matches!(&results[7].body, Domain(DomainEvent::ActionRejected { reason: crate::RejectReason::RuleDenied { notes }, .. }) if notes == &["transfer requires rule module"])
    );
    assert!(matches!(
        &results[8].body,
        Domain(DomainEvent::DataAccessGranted { .. })
    ));
    assert!(matches!(
        &results[9].body,
        Domain(DomainEvent::ResourceTransferred { .. })
    ));
    assert!(matches!(
        &results[10].body,
        Domain(DomainEvent::DataAccessRevoked { .. })
    ));
    assert!(matches!(
        &results[11].body,
        Domain(DomainEvent::ActionRejected { .. })
    ));
    with_phase(source, no_stop, |phase, worker| {
        let next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("resource and permission FIFO"));
        let frame = &next.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), end);
        for (index, expected) in events[..end].iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), expected);
        }
        let stocks = stage
            .indexed_state_root_fields(frame.control)
            .unwrap()
            .agent_resources;
        for (actor, power, data) in [("collector", 2, 6), ("other", 100, 5)] {
            let stock = &stocks[actor].resources;
            assert_eq!(stock.get(ResourceKind::Electricity), power);
            assert_eq!(stock.get(ResourceKind::Data), data);
            assert_eq!(
                stock.get(ResourceKind::Data),
                hot.agent_resource_balance(actor, ResourceKind::Data)
                    .unwrap()
            );
        }
    });
}

#[test]
fn native_material_fifo_respects_route_changes_capacity_and_the_single_reroute_receipt() {
    use super::super::super::material_transit::tests::{OPERATOR, fixture, transfer};
    use oasis7_world_state::state::WorldStateProjection;
    let mut source = fixture();
    source
        .state
        .logistics_routes
        .get_mut("a-route")
        .unwrap()
        .owner_agent_id = OPERATOR.into();
    let toggle = |available| Action::SetLogisticsRouteAvailability {
        requester_agent_id: OPERATOR.into(),
        route_id: "a-route".into(),
        available,
    };
    let target = MaterialLedgerId::site("target");
    let shipment = |auto| transfer(target.clone(), 100, Some("a-route"), auto);
    let ids = [
        toggle(false),
        shipment(false),
        toggle(true),
        shipment(false),
        shipment(true),
        transfer(target.clone(), 100, None, false),
        transfer(target.clone(), 0, None, false),
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    let before = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[before..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(ids[6])))
        .unwrap()
        + 1;
    let results = &events[end - 8..end];
    for (event, i) in results.iter().zip([0, 1, 2, 3, 4, 4, 5, 6]) {
        assert_eq!(event.caused_by, Some(CausedBy::Action(ids[i])));
    }
    use WorldEventBody::Domain;
    assert!(matches!(
        &results[1].body,
        Domain(DomainEvent::ActionRejected { .. })
    ));
    assert!(matches!(
        &results[3].body,
        Domain(DomainEvent::MaterialTransitStarted {
            tariff_electricity_total: 6,
            ..
        })
    ));
    assert!(matches!(
        &results[4].body,
        Domain(DomainEvent::MaterialTransitStarted {
            tariff_electricity_total: 12,
            ..
        })
    ));
    assert!(
        matches!(&results[5].body,Domain(DomainEvent::LogisticsPathRerouted{
        original_route_ids,effective_route_ids,reroute_count:1,tariff_electricity_total:12,..
    }) if original_route_ids == &["a-route"] && effective_route_ids == &["b-route"])
    );
    assert!(matches!(
        &results[6].body,
        Domain(DomainEvent::ActionRejected {
            reason: crate::RejectReason::MaterialTransitCapacityExceeded { in_flight: 2, .. },
            ..
        })
    ));
    assert_eq!(hot.ledger_material_balance(&target, "ore"), 8);
    assert_eq!(
        hot.agent_resource_balance(OPERATOR, ResourceKind::Electricity)
            .unwrap(),
        7
    );
    with_phase(source, no_stop, |phase, worker| {
        let next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("native transit FIFO"));
        let frame = &next.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), end);
        for (index, event) in events[..end].iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        let stocks = stage
            .indexed_state_root_fields(frame.control)
            .unwrap()
            .agent_resources;
        assert_eq!(stocks[OPERATOR].resources.get(ResourceKind::Electricity), 7);
        frame.control.with_io(|_, _, _, ctx| {
            let fields = frame.transit.projection(&frame.materials, ctx).unwrap();
            let projected =
                WorldStateProjection::borrowed(&frame.base.state).with_tick_material_replay(fields);
            let paid = serde_json::to_value(projected).unwrap();
            let expected = serde_json::to_value(&hot.state).unwrap();
            for key in [
                "logistics_routes",
                "pending_material_transits",
                "material_ledgers",
                "direct_material_transfer_receipts",
            ] {
                assert_eq!(paid[key], expected[key], "{key}");
            }
        });
    });
}

fn assert_aborted<C: FnMut() -> bool>(
    control: &IndexedCommandControl<'_, '_, '_, Pages, Pages, C>,
) {
    control.with_io(|tx, _, _, ctx| {
        let status = tx.is_staged_branch_v1();
        assert!(matches!(status, Err(ExecutionError::Aborted)));
        assert!(ctx.is_poisoned());
    });
}

#[test]
fn native_build_fifo_rejects_an_earlier_unsupported_original() {
    let (mut world, build) = funded_build();
    world.submit_action(Action::WorldRule {
        actor_id: BUILDER.into(),
        request_id: "future".into(),
        command: oasis7_agent_api::world_action::WorldRuleCommandV1::DeliverAgentOrder {
            order_id: "pending".into(),
        },
    });
    world.submit_action(build);
    assert_unsupported(world, "native actor/factory FIFO front");
}

#[test]
fn native_build_fifo_aborts_an_already_charged_prefix_on_unsupported_original() {
    let (mut world, build) = funded_build();
    world.submit_action(build);
    world.submit_action(Action::WorldRule {
        actor_id: BUILDER.into(),
        request_id: "future".into(),
        command: oasis7_agent_api::world_action::WorldRuleCommandV1::DeliverAgentOrder {
            order_id: "pending".into(),
        },
    });
    assert_unsupported(world, "native actor/factory FIFO front");
}

#[test]
fn native_build_fifo_rejects_real_safe_alternative_binding() {
    let (mut world, private) = fixture();
    let record = world
        .apply_authenticated_safe_alternative(&proposal(&private, "guard-native-build"))
        .unwrap();
    let candidate = &record["candidates"][0];
    let confirmation = signed(
        &private,
        Alt::Confirm {
            request_id: record["request_id"].as_str().unwrap().into(),
            generation: 1,
            candidate_id: candidate["candidate_id"].as_str().unwrap().into(),
            candidate_digest: candidate["candidate_digest"].as_str().unwrap().into(),
            confirmation_id: "native-build-confirm".into(),
            valid_until_tick: 15,
        },
    );
    let record = world
        .apply_authenticated_safe_alternative(&confirmation)
        .unwrap();
    let accepted = world
        .apply_authenticated_safe_alternative(&execute(&private, &record))
        .unwrap();
    let actual = world.pending_actions.front().unwrap();
    let protected_id = accepted["authorization"]["action_id"].as_u64();
    assert_eq!(protected_id, Some(actual.id));
    assert!(world.safe_alternative_action_guard(actual).is_ok());
    assert_unsupported(world, "native actor/factory SafeAlternative");
}

#[test]
fn native_build_fifo_rejects_a_matching_active_rule() {
    let (mut world, build) = funded_build();
    let manifest = ModuleManifest {
        module_id: "build-rule".into(),
        name: "Build Rule".into(),
        version: "v1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: "rule-no-worker".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: Vec::new(),
            action_kinds: vec!["action.economy.build_factory".into()],
            stage: Some(ModuleSubscriptionStage::PreAction),
            filters: None,
        }],
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    };
    world
        .module_registry
        .active
        .insert(manifest.module_id.clone(), manifest.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
    world.submit_action(build);
    assert_unsupported(world, "native actor/factory module/rule profile");
}

fn assert_unsupported(world: World, expected: &'static str) {
    with_phase(world, no_stop, |phase, worker| {
        let control = phase.frame.control;
        assert!(matches!(phase.drain_native_fifo(worker, MAX),
            Err(NativeBuildFifoFailure::Control(PagedActionError::Unsupported(actual))) if actual == expected));
        assert_aborted(control);
    });
}

#[test]
fn native_build_fifo_short_original_and_cancel_leave_no_continuation() {
    for cancel in [false, true] {
        let halted = Cell::new(false);
        let (mut world, build) = funded_build();
        world.submit_action(build);
        with_phase(
            world,
            || halted.get(),
            |phase, worker| {
                let control = phase.frame.control;
                halted.set(cancel);
                let failure = phase.drain_native_fifo(worker, if cancel { MAX } else { 1 });
                use NativeBuildFifoFailure::Control;
                use PagedActionError::Page;
                assert!(match failure {
                    Err(Control(Page(ControlPageError::Value(ValueTreeError::Cancelled)))) =>
                        cancel,
                    Err(Control(Page(ControlPageError::Invalid("action raw output limit")))) =>
                        !cancel,
                    _ => false,
                });
                assert_aborted(control);
            },
        );
    }
}

#[test]
fn native_build_fifo_rejects_a_same_value_write_or_a_branch_change() {
    use NativeBuildFifoFailure::Control;
    use PagedActionError::Execution;
    use oasis7_formal_protocol::controlled_authority::formal::bounded_context::{
        FormalBoundedContextV1, FormalBoundedWorkV1,
    };
    for branch in [false, true] {
        with_phase(World::new(), no_stop, |phase, worker| {
            let io = phase.frame.control;
            let _child = io
                .with_control(|tx, source, sink, ctx| {
                    if branch {
                        let work = FormalBoundedWorkV1::new(100_000, 16 << 20).unwrap();
                        let mut stop = || false;
                        let mut common =
                            FormalBoundedContextV1::new(ctx.memory_budget(), &work, &mut stop);
                        let child = tx
                            .begin_staged_branch_v1(&mut common, &tx.guard(), &tx.parent_fence())
                            .unwrap();
                        Ok(Some(child))
                    } else {
                        let same = read_action_owner_metadata(tx, source, ctx)?;
                        write_action_owner_metadata(tx, source, sink, ctx, same)?;
                        Ok(None)
                    }
                })
                .unwrap();
            assert!(matches!(
                phase.drain_native_fifo(worker, MAX),
                Err(Control(Execution(ExecutionError::StaleGuard)))
            ));
            assert_aborted(io);
        });
    }
}

#[path = "paged_tick_native_governance_fifo_tests.rs"]
mod governance;

#[path = "paged_tick_native_recipe_fifo_tests.rs"]
mod recipe_fifo;

#[test]
fn recycled_factory_root_preserves_existing_history_and_matches_hot_prefix() {
    use super::super::super::factory_service::tests::service_fifo_case;
    use oasis7_world_state::state::FactoryRecycleReceiptV1;
    for history in [false, true] {
        let (mut source, _, factory, actions) = service_fifo_case();
        if history {
            for key in ["0-old", "zz-old"] {
                source.state.retired_factory_ids.insert(key.into());
                source.state.factory_recycle_receipts.insert(
                    key.into(),
                    FactoryRecycleReceiptV1 {
                        factory_id: key.into(),
                        operator_agent_id: "previous".into(),
                        ..Default::default()
                    },
                );
            }
        }
        let ids = actions.map(|action| source.submit_action(action));
        let mut hot = source.clone();
        let start = hot.journal.events.len();
        hot.step_with_modules(&mut NoModule).unwrap();
        let events = &hot.journal.events[start..];
        let end = events
            .iter()
            .rposition(|e| e.caused_by == Some(CausedBy::Action(ids[3])))
            .unwrap()
            + 1;
        let mut prefix = source.clone();
        prefix.state.time = events[0].time;
        for event in &events[..end] {
            assert_eq!(
                prefix
                    .append_event(event.body.clone(), event.caused_by.clone())
                    .unwrap(),
                event.id
            );
        }
        assert!(prefix.state.retired_factory_ids.contains(factory));
        assert_eq!(
            prefix.state.factory_recycle_receipts[factory].factory_id,
            factory
        );
        let root = prefix.current_state_root_hash().unwrap();
        with_phase(source, no_stop, |phase, worker| {
            let mut next = phase
                .drain_native_fifo(worker, MAX)
                .unwrap_or_else(|_| panic!("recycle FIFO"));
            assert_eq!(&*next.frame.prefix_state_root(MAX).unwrap(), &root);
        });
    }
}

#[path = "paged_tick_native_industry_fifo_tests.rs"]
mod industry_fifo;

#[path = "paged_tick_native_market_fifo_tests.rs"]
mod market_fifo;

#[path = "paged_tick_native_admission_tests.rs"]
mod admission;
#[path = "paged_tick_native_monetary_fifo_tests.rs"]
mod monetary_fifo;
#[path = "paged_tick_native_restricted_fifo_tests.rs"]
mod restricted_fifo;
#[path = "paged_tick_native_review_fifo_tests.rs"]
mod review_fifo;
#[path = "paged_tick_native_reward_fifo_tests.rs"]
mod reward_fifo;

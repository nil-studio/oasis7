//! Actual private Frame lifecycle publication, independently compared with Hot.
//! No action admission, worker execution, canonical installation or Ready claim.
use super::*;
use crate::agent_cell::AgentCell;
use crate::agent_state::AgentState;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use crate::{CausedBy, DomainEvent, World, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, MaterialLedgerId, ModuleInstallTarget, ResourceKind};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry, ModuleSubscription,
    ModuleSubscriptionStage,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, DomainEventParts};
use oasis7_world_state::state::ModuleAdmissionFreeze;
use std::collections::BTreeMap;

fn source_world() -> World {
    let mut world = World::new();
    let mut cell = AgentCell::new(AgentState::new("owner", GeoPos::new(1, 2, 3)), 0);
    cell.state.resources.amounts.insert(ResourceKind::Data, 100);
    cell.state
        .resources
        .amounts
        .insert(ResourceKind::Electricity, 100);
    world.state.agents.insert("owner".into(), cell);
    world.state.resources.insert(ResourceKind::Data, 20);
    world.state.resources.insert(ResourceKind::Electricity, 30);
    world.state.materials = BTreeMap::from([("stale compatibility".into(), 91)]);
    world
        .state
        .material_ledgers
        .insert(MaterialLedgerId::World, BTreeMap::from([("ore".into(), 7)]));
    for (version, hash) in [("v1", "hash1"), ("v2", "hash2")] {
        world.module_registry.records.insert(
            ModuleRegistry::record_key("module", version),
            ModuleRecord {
                manifest: ModuleManifest {
                    module_id: "module".into(),
                    name: "tick module".into(),
                    version: version.into(),
                    kind: ModuleKind::Reducer,
                    role: Default::default(),
                    wasm_hash: hash.into(),
                    interface_version: "wasm-1".into(),
                    exports: vec!["reduce".into()],
                    subscriptions: vec![ModuleSubscription {
                        event_kinds: vec![],
                        action_kinds: vec![],
                        stage: Some(ModuleSubscriptionStage::Tick),
                        filters: None,
                    }],
                    required_caps: vec![],
                    abi_contract: Default::default(),
                    artifact_identity: None,
                    limits: ModuleLimits::default(),
                },
                registered_at: 0,
                registered_by: "owner".into(),
                audit_event_id: None,
            },
        );
    }
    world
}
fn install() -> DomainEvent {
    DomainEvent::ModuleInstalled {
        installer_agent_id: "owner".into(),
        instance_id: "  slot  ".into(),
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "hash1".into(),
        install_target: ModuleInstallTarget::SelfAgent,
        active: true,
        proposal_id: 1,
        manifest_hash: "manifest1".into(),
        fee_kind: ResourceKind::Data,
        fee_amount: 3,
    }
}
fn upgrade(proposal_id: u64) -> DomainEvent {
    DomainEvent::ModuleUpgraded {
        upgrader_agent_id: "owner".into(),
        instance_id: "slot".into(),
        module_id: "module".into(),
        from_module_version: "v1".into(),
        to_module_version: "v2".into(),
        wasm_hash: "hash2".into(),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "site".into(),
        },
        active: true,
        proposal_id,
        manifest_hash: "manifest2".into(),
        fee_kind: ResourceKind::Electricity,
        fee_amount: 4,
    }
}
fn rollback(proposal_id: u64) -> DomainEvent {
    DomainEvent::ModuleRollbackApplied {
        operator_agent_id: "owner".into(),
        instance_id: "slot".into(),
        module_id: "module".into(),
        from_module_version: "v2".into(),
        to_module_version: "v1".into(),
        wasm_hash: "hash1".into(),
        from_wasm_hash: Some("hash2".into()),
        from_release_request_id: Some(19),
        install_target: ModuleInstallTarget::SelfAgent,
        active: false,
        proposal_id,
        manifest_hash: "manifest1".into(),
        fee_kind: ResourceKind::Data,
        fee_amount: 5,
    }
}
macro_rules! frame_fixture {
    ($source:expr; $memory:ident,$p:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$control:ident,$frame:ident) => {
        let $memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let $p = pages(&$memory);
        let $owner = bootstrap($source, &$p);
        let mut q = quota();
        let mut initial =
            ControlPageContext::new(&$memory, &mut q, work(), 1_000_000, || false).unwrap();
        let $owner = $owner
            .bootstrap_effects(&mut $p.clone(), &mut initial)
            .map_err(|(_, error)| error)
            .unwrap();
        drop(initial);
        let mut q = quota();
        let mut $ctx =
            ControlPageContext::new(&$memory, &mut q, work(), 1_000_000, || false).unwrap();
        let mut $tx = ExecutionTransaction::begin(
            parent($owner.roots().clone()),
            [8; 32],
            &$p,
            &$memory,
            limits(),
        )
        .unwrap();
        let mut $sink = $p.clone();
        let $control =
            IndexedCommandControl::new(&mut $tx, &$p, &mut $sink, &mut $ctx, 8192, 8 << 20)
                .unwrap();
        let mut $frame = TickFrame::begin(&$owner, &$control).unwrap_or_else(|_| panic!("begin"));
    };
}

#[test]
fn actual_lifecycle_publication_matches_hot_fields_fees_mailbox_schedule_and_full_root() {
    frame_fixture!(source_world(); memory,p,owner,ctx,tx,sink,control,frame);
    let original = oasis7_world_state::util::to_canonical_cbor(&owner.state().world.state).unwrap();
    let roots = owner.roots().clone();
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    let freeze_key = ModuleAdmissionFreeze::key("module", "v2", "hash2");
    // Re-enter v2 before the second rollback: this is a valid actual latest
    // FROM state, while the same artifact freeze must keep proposal 3.
    for (index, event) in [install(), upgrade(2), rollback(3), upgrade(4), rollback(5)]
        .into_iter()
        .enumerate()
    {
        let action_id = 100 + index as u64;
        let expected = hot
            .append_event(
                WorldEventBody::Domain(event.clone()),
                Some(CausedBy::Action(action_id)),
            )
            .unwrap();
        let body = control
            .with_io(|_, _, _, ctx| {
                ctx.construct_tick_domain_event_body(
                    DomainEventParts::borrow_fields(&event),
                    8 << 20,
                )
            })
            .unwrap();
        assert_eq!(
            frame
                .publish_module_instance_body(body, action_id, 8 << 20)
                .unwrap(),
            expected
        );
        let stage = frame.commands.stage.as_ref().expect("Stage restored");
        let fields = stage.indexed_state_root_fields(&control).unwrap();
        assert_eq!(
            fields.agent_resources["owner"].resources,
            hot.state.agents["owner"].state.resources
        );
        assert_eq!(
            fields.agent_resources["owner"].last_active,
            hot.state.agents["owner"].last_active
        );
        for kind in [ResourceKind::Data, ResourceKind::Electricity] {
            let actual = fields
                .treasury
                .get(&kind)
                .or_else(|| owner.state().world.state.resources.get(&kind));
            assert_eq!(actual, hot.state.resources.get(&kind));
        }
        control.with_io(|_, _, _, ctx| {
            let view = frame.modules.view();
            assert_eq!(
                view.instance("slot", ctx).unwrap(),
                hot.state.module_instances.get("slot")
            );
            assert!(view.instance("  slot  ", ctx).unwrap().is_none());
            assert_eq!(
                view.target("module", ctx).unwrap(),
                hot.state.installed_module_targets.get("module")
            );
            assert_eq!(
                view.next_instance_id(ctx).unwrap(),
                hot.state.next_module_instance_id
            );
            assert_eq!(
                view.admission_freeze(&freeze_key, ctx).unwrap(),
                hot.state.module_admission_freezes.get(&freeze_key)
            );
            let actor = frame.agents.read("owner", ctx).unwrap().unwrap();
            assert_eq!(actor.last_active(), hot.state.agents["owner"].last_active);
            assert_eq!(
                actor.mailbox().len(ctx).unwrap(),
                hot.state.agents["owner"].mailbox.len()
            );
            for (ordinal, event) in hot.state.agents["owner"].mailbox.iter().enumerate() {
                assert_eq!(actor.mailbox().get(ordinal, ctx).unwrap(), Some(event));
            }
            assert_eq!(frame.materials.compatibility(), &hot.state.materials);
        });
        // Test-only borrowed schedule access: no new production qualification.
        assert_eq!(
            stage.indexed_module_tick_schedule_for_test(),
            &hot.module_tick_schedule
        );
        assert!(hot.module_tick_schedule.contains_key("  slot  "));
        assert_eq!(
            stage.indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        assert_eq!(
            stage.current_event_metadata(None).id,
            World::preview_next_event_id(hot.next_event_id, hot.next_event_id_era).0
        );
        let root = super::super::state_root::prefix_state_root(
            &owner.state().world,
            stage,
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
        if index >= 2 {
            assert_eq!(
                hot.state.module_admission_freezes[&freeze_key].rollback_proposal_id,
                3
            );
        }
        assert_eq!(owner.roots(), &roots);
        assert_eq!(
            oasis7_world_state::util::to_canonical_cbor(&owner.state().world.state).unwrap(),
            original
        );
    }
    drop(frame);
    drop(control);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn module_instance_fee_and_native_precheck_failures_restore_stage_without_owner_install() {
    for mode in 0..2 {
        let mut source = source_world();
        if mode == 0 {
            source
                .state
                .agents
                .get_mut("owner")
                .unwrap()
                .state
                .resources
                .amounts
                .insert(ResourceKind::Data, 0);
        }
        frame_fixture!(source; memory,p,owner,ctx,tx,sink,control,frame);
        let original =
            oasis7_world_state::util::to_canonical_cbor(&owner.state().world.state).unwrap();
        let roots = owner.roots().clone();
        let stage = frame.commands.stage.as_ref().unwrap();
        let id = stage.current_event_metadata(None).id;
        let event = if mode == 0 { install() } else { upgrade(2) };
        let mut hot = owner.state().world.clone();
        hot.state.time = frame.clock.time();
        let expected = hot
            .append_event(
                WorldEventBody::Domain(event.clone()),
                Some(CausedBy::Action(7)),
            )
            .unwrap_err();
        let body = control
            .with_io(|_, _, _, ctx| {
                ctx.construct_tick_domain_event_body(
                    DomainEventParts::borrow_fields(&event),
                    8 << 20,
                )
            })
            .unwrap();
        let error = frame
            .publish_module_instance_body(body, 7, 8 << 20)
            .unwrap_err();
        let PagedActionError::Effects(failure) = &error else {
            panic!("funded original business failure: {error:?}")
        };
        assert_eq!(failure.world_error(), Some(&expected));
        let stage = frame
            .commands
            .stage
            .as_ref()
            .expect("failed publication restores Stage");
        assert_eq!(stage.current_event_metadata(None).id, id);
        assert!(stage.indexed_events_for_test().is_empty());
        control.with_io(|tx, _, _, ctx| {
            assert!(ctx.is_poisoned());
            assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
        });
        assert_eq!(owner.roots(), &roots);
        assert_eq!(
            oasis7_world_state::util::to_canonical_cbor(&owner.state().world.state).unwrap(),
            original
        );
        drop(error);
        drop(frame);
        drop(control);
        drop(tx);
        drop(ctx);
        drop(owner);
        drop(sink);
        drop(p);
        assert_eq!(memory.used(), 0);
    }
}

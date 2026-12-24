use super::*;
use crate::world::paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use crate::{Action, ActionEnvelope, ResourceDelta, RuleDecision, RuleVerdict, World};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{path::Path, sync::atomic::AtomicBool};

fn owner(world: World, pages: &Pages) -> crate::world::paged_actions::PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut quota, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

#[test]
fn native_rule_frame_reuses_one_stage_and_its_event_prefix_without_touching_owner() {
    let mut world = World::new();
    world.module_registry = Default::default();
    world.state.module_instances.clear();
    world.state.installed_module_targets.clear();
    world.pending_actions.push_back(ActionEnvelope {
        id: 8,
        action: Action::RegisterAgent {
            agent_id: "first".into(),
            pos: GeoPos::new(0, 0, 0),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    });
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(world, &pages);
    let before = owner.roots().clone();
    let mut quota = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
            .unwrap();
    let mut sink = pages.clone();
    let control = crate::world::capability_authorization_command_stage::IndexedCommandControl::new(
        &mut tx,
        &pages,
        &mut sink,
        &mut ctx,
        8192,
        1 << 20,
    )
    .unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    assert!(frame.commands.stage.is_none());
    let front = frame.next_front(1 << 20).unwrap().unwrap();
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("must-not-open-empty-rule-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: 1 << 20,
    };
    let treasury = BTreeMap::from([(ResourceKind::Data, 12), (ResourceKind::Electricity, 8)]);
    let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
    let prefix = || TickRulePrefix {
        treasury: &treasury,
        read_reducer_state: &no_reducer,
    };
    let outcome = frame
        .run_front_rule_phases(&front, None, prefix(), &mut worker, 1 << 20)
        .unwrap_or_else(|_| panic!("empty native Rule route"));
    assert_eq!(outcome.decision().verdict, RuleVerdict::Allow);
    assert_eq!(outcome.decision().action_id, front.original.id);
    assert!(
        frame
            .apply_final_rule_fee(&front, None, &outcome, None, &treasury)
            .unwrap()
            .is_none()
    );

    let decision = RuleDecision {
        action_id: front.original.id,
        verdict: RuleVerdict::Modify,
        override_action: Some(Action::QueryObservation {
            agent_id: "first".into(),
        }),
        cost: ResourceDelta::default(),
        notes: vec![],
    };
    let modified = control
        .with_io(|_, _, _, ctx| PaidRuleOutcome::from_decision_for_test(&decision, 1 << 20, ctx))
        .unwrap();
    let final_action = frame
        .prepare_final_rule_action(&front, &modified, 1 << 20)
        .unwrap()
        .unwrap();
    assert_eq!(final_action.envelope().id, front.original.id);
    assert_eq!(
        frame.commands.stage.as_ref().unwrap().private_event_count(),
        1
    );
    assert_eq!(
        frame
            .run_private_post_event(0, None, prefix(), &mut worker, 1 << 20)
            .unwrap_or_else(|_| panic!("empty native PostEvent route")),
        0,
    );
    assert_eq!(
        frame
            .run_front_post_action(
                &front,
                Some(&final_action),
                None,
                prefix(),
                &mut worker,
                1 << 20
            )
            .unwrap_or_else(|_| panic!("empty native PostAction route")),
        0,
    );
    assert_eq!(
        frame.commands.stage.as_ref().unwrap().private_event_count(),
        1
    );
    assert!(
        crate::world::paged_actions::tests::owner_world(&owner)
            .journal
            .events
            .is_empty()
    );
    assert_eq!(owner.roots(), &before);
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    let missing = frame.run_front_post_action(
        &front,
        Some(&final_action),
        Some(1),
        prefix(),
        &mut worker,
        1 << 20,
    );
    assert!(matches!(
        missing,
        Err(RulePhaseFailure::Fatal(PagedActionError::Invalid(
            "private Tick event index"
        )))
    ));
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(owner.roots(), &before);
}

#[test]
fn governed_manifest_updates_feed_the_actual_next_rule_route() {
    use crate::world::paged_actions::tests::owner_world;
    use oasis7_world_state::manifest::Manifest;

    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let before = owner.roots().clone();
    let mut io_budget = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx =
        ControlPageContext::new(&memory, &mut io_budget, work(), 1_000_000, cancel).unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
            .unwrap();
    let mut sink = pages.clone();
    let control = crate::world::capability_authorization_command_stage::IndexedCommandControl::new(
        &mut tx,
        &pages,
        &mut sink,
        &mut ctx,
        8192,
        1 << 20,
    )
    .unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    let base = owner_world(&owner);
    let mut hot = base.clone();
    hot.state.time = frame.clock.time();
    let treasury = &base.state.resources;
    let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
    let prefix = || TickRulePrefix {
        treasury,
        read_reducer_state: &no_reducer,
    };
    frame
        .with_ordinary_module_stage(prefix(), |_, input| {
            assert_eq!(input.modules.world_manifest, base.manifest());
            Ok::<_, PagedActionError>(())
        })
        .unwrap();

    for version in [101, 102] {
        let manifest = Manifest {
            version,
            content: serde_json::json!({"latest": version, "values": ["data", "power"]}),
        };
        let update = ManifestUpdate {
            manifest_hash: oasis7_world_state::util::hash_json(&manifest).unwrap(),
            manifest,
        };
        let expected = hot
            .append_event(crate::WorldEventBody::ManifestUpdated(update.clone()), None)
            .unwrap();
        assert_eq!(
            frame.publish_governed_manifest(&update, 1 << 20).unwrap(),
            expected
        );
        frame
            .with_ordinary_module_stage(prefix(), |_, input| {
                assert_eq!(input.modules.world_manifest, hot.manifest());
                assert_eq!(input.modules.world_manifest, &update.manifest);
                Ok::<_, PagedActionError>(())
            })
            .unwrap();
    }
    let stage = frame.commands.stage.as_ref().unwrap();
    assert_eq!(
        stage.indexed_lifecycle_fields_for_test().2,
        hot.journal.events.as_slice()
    );
    assert_eq!(owner.roots(), &before);
    assert_ne!(base.manifest(), hot.manifest());

    let manifest = Manifest {
        version: 103,
        content: serde_json::json!({"too_large": ["some manifest content"]}),
    };
    let update = ManifestUpdate {
        manifest_hash: oasis7_world_state::util::hash_json(&manifest).unwrap(),
        manifest,
    };
    assert_paged_tick_rule_frame_err(
        &frame.publish_governed_manifest(&update, 1),
        "frame.publish_governed_manifest(&update, 1)",
    );
    let stage = frame.commands.stage.as_ref().unwrap();
    assert_eq!(stage.private_event_count(), 2);
    assert_ne!(base.manifest().version, 103);
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert_paged_tick_rule_frame_err(
            &tx.contribute(|_| Ok::<_, PagedActionError>(())),
            "tx.contribute(|_| Ok::<_, PagedActionError>(()))",
        );
    });
    drop(frame);
    drop(control);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

fn assert_paged_tick_rule_frame_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

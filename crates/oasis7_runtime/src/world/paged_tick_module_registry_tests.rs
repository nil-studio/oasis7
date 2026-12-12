use super::*;
use crate::world::{
    capability_authorization_command_stage::IndexedCommandControl,
    paged_actions::tests::{bootstrap, limits, owner_world, pages, parent, quota, work},
};
use crate::{CausedBy, World, WorldEventBody};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRegistry, ModuleSubscription,
    ModuleSubscriptionStage,
};
use oasis7_world_state::control_page_cbor::{ModuleEventParts, TickEventMeta, WorldEventBodyParts};

const MAXIMUM: usize = 8 << 20;

fn manifest(version: &str, hash: &str, scheduled: bool) -> ModuleManifest {
    let subscriptions = if scheduled {
        vec![ModuleSubscription {
            event_kinds: vec![],
            action_kinds: vec![],
            stage: Some(ModuleSubscriptionStage::Tick),
            filters: None,
        }]
    } else {
        Vec::new()
    };
    ModuleManifest {
        module_id: "module".into(),
        name: "registry module".into(),
        version: version.into(),
        kind: ModuleKind::Reducer,
        role: Default::default(),
        wasm_hash: hash.into(),
        interface_version: "wasm-1".into(),
        exports: vec!["reduce".into()],
        subscriptions,
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    }
}

fn activation(version: &str) -> ModuleEventKind {
    ModuleEventKind::ActivateModule {
        module_id: "module".into(),
        version: version.into(),
        activated_by: "operator".into(),
    }
}

macro_rules! fixture {
    ($world:expr; $memory:ident, $pages:ident, $owner:ident, $ctx:ident,
        $tx:ident, $sink:ident, $control:ident, $frame:ident) => {
        let $memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let $pages = pages(&$memory);
        let $owner = bootstrap($world, &$pages);
        let mut initial_quota = quota();
        let mut $ctx =
            ControlPageContext::new(&$memory, &mut initial_quota, work(), 1_000_000, || false)
                .unwrap();
        let $owner = $owner
            .bootstrap_effects(&mut $pages.clone(), &mut $ctx)
            .map_err(|(_, error)| error)
            .unwrap();
        let mut $tx = ExecutionTransaction::begin(
            parent($owner.roots().clone()),
            [8; 32],
            &$pages,
            &$memory,
            limits(),
        )
        .unwrap();
        let mut $sink = $pages.clone();
        let $control =
            IndexedCommandControl::new(&mut $tx, &$pages, &mut $sink, &mut $ctx, 8192, MAXIMUM)
                .unwrap();
        let mut $frame = TickFrame::begin(&$owner, &$control).unwrap_or_else(|_| panic!("begin"));
        $frame.ensure_tick_journal_stage().unwrap();
    };
}

fn owned<C: FnMut() -> bool>(
    event: &ModuleEvent,
    meta: TickEventMeta<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> OwnedTickEvent {
    ctx.construct_tick_event_parts(
        meta,
        WorldEventBodyParts::ModuleEvent(ModuleEventParts::borrow_fields(event)),
        MAXIMUM,
    )
    .unwrap()
}

#[test]
fn latest_governed_registry_artifacts_schedule_and_journal_match_hot() {
    let mut source = World::new();
    source.module_tick_schedule.insert("unrelated".into(), 42);
    fixture!(source; memory, p, owner, ctx, tx, sink, control, frame);
    let roots = owner.roots().clone();
    let mut hot = owner_world(&owner).clone();
    hot.state.time = frame.clock.time();

    let operations = [
        ModuleEventKind::RegisterModule {
            module: manifest("v1", "hash1", true),
            registered_by: "registrar".into(),
        },
        activation("v1"),
        ModuleEventKind::UpgradeModule {
            module_id: "module".into(),
            from_version: "v1".into(),
            to_version: "v2".into(),
            wasm_hash: "hash2".into(),
            manifest: manifest("v2", "hash2", false),
            upgraded_by: "upgrader".into(),
        },
        activation("v2"),
        activation("v1"),
        ModuleEventKind::DeactivateModule {
            module_id: "module".into(),
            reason: "retired".into(),
            deactivated_by: "operator".into(),
        },
    ];
    for (index, kind) in operations.into_iter().enumerate() {
        let event = ModuleEvent {
            proposal_id: index as u64 + 1,
            kind,
        };
        let expected_id = hot
            .append_event(WorldEventBody::ModuleEvent(event.clone()), None)
            .unwrap();
        let meta = frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .module_event_metadata();
        let event = control.with_io(|_, _, _, ctx| owned(&event, meta, ctx));
        assert_eq!(
            frame.publish_governed_module_event(event, MAXIMUM).unwrap(),
            expected_id
        );

        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(
            stage.indexed_module_tick_schedule_for_test(),
            &hot.module_tick_schedule
        );
        assert_eq!(
            stage.indexed_lifecycle_fields_for_test().2,
            hot.journal.events.as_slice()
        );
        control.with_io(|_, _, _, ctx| {
            let view = frame.modules.view();
            for (version, hash) in [("v1", "hash1"), ("v2", "hash2")] {
                let key = ModuleRegistry::record_key("module", version);
                let latest = hot.module_registry.records.get(&key);
                assert_eq!(view.record(&key, ctx).unwrap(), latest);
                assert_eq!(
                    view.has_module_artifact(hash, ctx).unwrap(),
                    hot.module_artifacts.contains(hash),
                );
                assert_eq!(
                    frame.modules.cache_invalidated_for_test(&key),
                    latest.is_some()
                );
            }
            assert_eq!(
                view.active_version("module", ctx).unwrap(),
                hot.module_registry.active.get("module").map(String::as_str),
            );
            assert!(!frame.modules.cache_invalidated_for_test("unrelated"));
        });
        assert_eq!(owner.roots(), &roots);
        assert!(owner_world(&owner).module_registry.records.is_empty());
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
fn governed_event_rejects_missing_version_wrong_cause_and_foreign_pool() {
    for mode in 0..3 {
        fixture!(World::new(); memory, p, owner, ctx, tx, sink, control, frame);
        let event = ModuleEvent {
            proposal_id: 1,
            kind: activation("missing"),
        };
        let stage = frame.commands.stage.as_ref().unwrap();
        let mut meta = stage.module_event_metadata();
        let id = meta.id;
        let cause = CausedBy::Action(7);
        if mode == 1 {
            meta.caused_by = Some(&cause);
        }
        let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
        let paid = if mode == 2 {
            let mut quota = quota();
            let mut foreign_ctx =
                ControlPageContext::new(&foreign, &mut quota, work(), 1_000_000, || false).unwrap();
            owned(&event, meta, &mut foreign_ctx)
        } else {
            control.with_io(|_, _, _, ctx| owned(&event, meta, ctx))
        };
        let failure = frame
            .publish_governed_module_event(paid, MAXIMUM)
            .unwrap_err();
        if mode == 0 {
            let mut hot = owner_world(&owner).clone();
            hot.state.time = frame.clock.time();
            let expected = hot
                .append_event(WorldEventBody::ModuleEvent(event), None)
                .unwrap_err();
            let PagedActionError::Effects(actual) = &failure else {
                panic!("typed original failure: {failure:?}");
            };
            assert_eq!(actual.world_error(), Some(&expected));
        }
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.module_event_metadata().id, id);
        assert!(stage.indexed_lifecycle_fields_for_test().2.is_empty());
        assert!(stage.indexed_module_tick_schedule_for_test().is_empty());
        assert!(owner_world(&owner).module_registry.active.is_empty());
        control.with_io(|tx, _, _, ctx| {
            assert!(ctx.is_poisoned());
            assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
        });
        drop(failure);
        drop(frame);
        drop(control);
        drop(tx);
        drop(ctx);
        drop(owner);
        drop(sink);
        drop(p);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }
}

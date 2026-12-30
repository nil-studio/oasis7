//! Schedule DATA preparation; publication eligibility is supplied elsewhere.
use super::*;
use crate::world::{
    module_tick_runtime::prepare_module_instance_schedule_with,
    paged_actions::tests::{bootstrap, limits, pages, parent, quota, work},
};
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry, ModuleRole,
    ModuleSubscription, ModuleSubscriptionStage,
};
fn manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "module".into(),
        name: "Module".into(),
        version: "v1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: "hash".into(),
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
    }
}
fn event(id: &str, active: bool) -> crate::DomainEvent {
    crate::DomainEvent::ModuleInstalled {
        installer_agent_id: "owner".into(),
        instance_id: id.into(),
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "hash".into(),
        install_target: oasis7_agent_api::world_action::ModuleInstallTarget::SelfAgent,
        active,
        proposal_id: 1,
        manifest_hash: "manifest".into(),
        fee_kind: oasis7_agent_api::world_action::ResourceKind::Data,
        fee_amount: 0,
    }
}
#[test]
fn original_schedule_choice_preserves_untrimmed_install_and_resolved_tick_stage() {
    let manifest = manifest();
    for (id, expected) in [("  instance  ", "  instance  "), (" \t", "module")] {
        let event = event(id, true);
        let mut calls = 0;
        let result = prepare_module_instance_schedule_with(
            &event,
            7,
            |_, _, _| {
                calls += 1;
                Ok::<_, ()>(&manifest)
            },
            &mut |_, _| Ok(()),
        )
        .unwrap();
        assert_eq!(result, Some((expected, Some(7))));
        assert_eq!(calls, 1);
    }
    let inactive = event("instance", false);
    assert_eq!(
        prepare_module_instance_schedule_with(
            &inactive,
            7,
            |_, _, _| panic!("inactive lookup"),
            &mut |_, _| Ok::<_, ()>(())
        )
        .unwrap(),
        Some(("instance", None))
    );
}
#[test]
fn actual_stage_schedule_plan_does_not_apply_until_consumed_and_matches_hot() {
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(32 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    let m = manifest();
    world.module_registry.records.insert(
        ModuleRegistry::record_key("module", "v1"),
        ModuleRecord {
            manifest: m,
            registered_at: 0,
            registered_by: "owner".into(),
            audit_event_id: None,
        },
    );
    world.module_tick_schedule.insert("old".into(), 3);
    let expected = World::prepare_module_instance_schedule_with_registry(
        &world.module_registry,
        &event("  instance  ", true),
        0,
    )
    .unwrap()
    .unwrap();
    let owner = bootstrap(world, &p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap();
    let mut tx = oasis7_formal_protocol::incremental_execution::ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let io = IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(
        crate::world::paged_actions::tests::owner_world(&owner),
        &io,
    )
    .unwrap();
    let source = ModuleReadView::base(crate::world::paged_actions::tests::owner_world(&owner));
    let event = event("  instance  ", true);
    let plan = stage
        .prepare_indexed_module_instance_schedule(&io, source, &event, 1 << 20)
        .unwrap()
        .unwrap();
    assert_eq!(stage.module_tick_schedule.len(), 1);
    drop(plan);
    assert_eq!(stage.module_tick_schedule.len(), 1);
    let plan = stage
        .prepare_indexed_module_instance_schedule(&io, source, &event, 1 << 20)
        .unwrap()
        .unwrap();
    plan.apply(&mut stage);
    assert_eq!(stage.module_tick_schedule[&expected.0], expected.1.unwrap());
    assert_eq!(stage.module_tick_schedule["old"], 3);
}

#[test]
fn schedule_limit_and_late_cancellation_leave_private_stage_unchanged() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for cancel in [false, true] {
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(32 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(World::new(), &p);
        let mut q = quota();
        let cancelled = AtomicBool::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || {
            cancelled.load(Ordering::Relaxed)
        })
        .unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, e)| e)
            .unwrap();
        let mut tx = oasis7_formal_protocol::incremental_execution::ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &p,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = p.clone();
        let io =
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let stage = TrustedCommandStage::new_indexed(
            crate::world::paged_actions::tests::owner_world(&owner),
            &io,
        )
        .unwrap();
        cancelled.store(cancel, Ordering::Relaxed);
        let result = stage.prepare_indexed_module_instance_schedule(
            &io,
            ModuleReadView::base(crate::world::paged_actions::tests::owner_world(&owner)),
            &event("absent", false),
            if cancel { 1 << 20 } else { 0 },
        );
        assert_module_instance_schedule_err(&result, "result");
        assert!(stage.module_tick_schedule.is_empty());
        io.with_io(|tx, _, _, ctx| {
            assert!(ctx.is_poisoned());
            assert_module_instance_schedule_err(
                &tx.contribute(|_| Ok::<_, PagedActionError>(())),
                "tx.contribute(|_| Ok::<_, PagedActionError>(()))",
            );
        });
    }
}

fn assert_module_instance_schedule_err<T, E: std::fmt::Debug>(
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

#[test]
fn due_scan_materializes_only_awake_keys_and_keeps_the_oldest_delay() {
    let schedule = BTreeMap::from([
        ("a".to_owned(), u64::MAX),
        ("b".to_owned(), 9),
        ("c".to_owned(), 0),
        ("d".to_owned(), 8),
    ]);
    for (now, expected, age) in [
        (0, vec!["c"], 0),
        (9, vec!["b", "c", "d"], 9),
        (u64::MAX, vec!["a", "b", "c", "d"], u64::MAX),
    ] {
        let mut reads = 0;
        let mut due = vec![];
        let oldest = scan_due_module_ticks(
            &schedule,
            now,
            || {
                reads += 1;
                Ok::<_, ()>(())
            },
            |id| {
                due.push(id.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(due, expected);
        assert_eq!(reads, schedule.len());
        assert_eq!(oldest, Some(age));
    }
}

#[test]
fn due_scan_charges_before_dispatch_and_stops_at_first_refusal() {
    let schedule = BTreeMap::from([
        ("a".to_owned(), 11),
        ("b".to_owned(), 10),
        ("c".to_owned(), 10),
    ]);
    for (now, budget, expected) in [
        (9, 3, Ok(None)),
        (10, 1, Err("unpaid")),
        (10, 2, Err("due")),
    ] {
        let mut reads = 0;
        let result = scan_due_module_ticks(
            &schedule,
            now,
            || {
                reads += 1;
                if reads > budget {
                    return Err("unpaid");
                }
                Ok(())
            },
            |id| {
                assert_eq!(id, "b");
                Err("due")
            },
        );
        assert_eq!(result, expected);
        assert_eq!(reads, if now == 9 { 3 } else { 2 });
    }
}

#[test]
fn paged_guard_rejects_at_the_wake_tick_without_consuming_the_schedule() {
    let mut world = World::new();
    world.module_tick_schedule.insert("sleeping".into(), 11);
    world.module_tick_schedule.insert("waking".into(), 10);
    let stage = TrustedCommandStage::new(&world).unwrap();
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(1 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || false).unwrap();
    stage.ensure_no_due_ticks(9, &mut ctx).unwrap();
    assert!(matches!(
        stage.ensure_no_due_ticks(10, &mut ctx),
        Err(PagedActionError::Invalid("due module Tick schedule"))
    ));
    assert_eq!(stage.module_tick_schedule, world.module_tick_schedule);
}

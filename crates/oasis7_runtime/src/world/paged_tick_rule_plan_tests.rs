//! End-to-end Linux real-worker (`SealedFd`) tests for the Runtime multi-group
//! serial `RulePlan` host and private `TickFrame` transaction (#9173).

#[path = "paged_tick_rule_plan_fixture.rs"]
pub(super) mod fixture;

use super::*;
use crate::{
    Action, CausedBy, DomainEvent, WorldEventBody,
    world::{
        paged_actions::tests::{limits, no_stop, parent, quota, work},
        paid_rule_budget_scope::runtime_adapter::PaidRuleFailureKind,
    },
};
pub(in crate::world) use fixture::{
    MAX_OWNED, bootstrap_paged_owner, raw_worker, with_installed_worker,
};
#[cfg(feature = "test_tier_full")]
pub(in crate::world) use fixture::lock_rule_plan_heavy_test;
use fixture::{
    PowerLedgerDomain, RuleGuestKind, SubscriberMode, TwoGroupGovernedWorld,
    default_prologue_budget,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;

#[test]
fn native_v0_binding_delegates_unchanged_and_preserves_fifo_order() {
    with_installed_worker(|memory, worker_file| {
        let fx = TwoGroupGovernedWorld::build(RuleGuestKind::AddDelta(2), SubscriberMode::None);
        let binding = fx.mint_binding(memory, 0);
        assert!(matches!(binding, ActiveRuleBinding::NativeV0 { .. }));

        let baseline = memory.used();
        {
            let mut world = (*fx.genesis_world).clone();
            world.submit_action(Action::RegisterAgent {
                agent_id: "native-bob".into(),
                pos: GeoPos {
                    x_cm: 0,
                    y_cm: 0,
                    z_cm: 0,
                },
            });
            let (owner, p) = bootstrap_paged_owner(world, memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 2_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = PowerLedgerDomain::new(vec![5]);
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &default_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            assert!(outcome.evidence.is_none());
            assert!(outcome.held_ordinary.is_none());
            let Ok(drained) = outcome.phase.drain_native_fifo(&mut worker, MAX_OWNED) else {
                panic!("drain_native_fifo failed");
            };
            let stage = drained.frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), 1);
        }
        assert_eq!(memory.used(), baseline);
    });
}

#[test]
fn two_group_serial_plan_reads_prior_group_candidate_routes_exact_event_ranges_before_fifo_and_replays_identically()
 {
    assert_eq!(
        RulePlanPrologueMode::select(true, false, false),
        RulePlanPrologueMode::ExecuteAdvancingTick
    );
    assert!(!RulePlanPrologueMode::select(true, true, false).should_execute_prologue());
    assert!(!RulePlanPrologueMode::select(true, false, true).should_execute_prologue());
    assert!(!RulePlanPrologueMode::select(false, false, false).should_execute_prologue());

    with_installed_worker(|memory, worker_file| {
        let fx =
            TwoGroupGovernedWorld::build(RuleGuestKind::AddDelta(2), SubscriberMode::EmitAudit);
        let binding = fx.mint_binding(memory, 2);
        assert!(matches!(binding, ActiveRuleBinding::GovernedPlan(_)));

        let run_once = || {
            let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            // Row 0 = 5 (emits event), Row 1 = 0 (zero output -> zero event IDs consumed!).
            let mut domain = PowerLedgerDomain::new(vec![5, 0]);
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &default_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();

            assert_eq!(domain.staged_g0_total, Some(5));
            // Group 2 read Group 1's private candidate `5` and computed `5 + 2 = 7`!
            assert_eq!(domain.staged_g1_total, Some(7));
            assert_eq!(domain.seen_read_points.len(), 2);
            assert_ne!(domain.seen_read_points[0], domain.seen_read_points[1]);

            let ev = outcome.evidence.as_ref().unwrap();
            assert_eq!(ev.groups.len(), 2);
            // Group 0: 2 rows frozen, only 1 original event `[0..1)` emitted, 1 post_event
            // subscriber route appending `ModuleEmitted` at index `1` (`post_group == 2`).
            assert_eq!(ev.groups[0].group_id, "g0");
            assert_eq!(ev.groups[0].frozen_rows, 2);
            assert_eq!(ev.groups[0].original_events_start, 0);
            assert_eq!(ev.groups[0].original_events_end, 1);
            assert_eq!(ev.groups[0].post_event_routes, 1);
            assert_eq!(ev.groups[0].post_group_private_events, 2);

            // Group 1: 1 row frozen (from Group 0's candidate), 1 original event `[2..3)`
            // (excluding Group 0's subscriber event at index 1!), 1 post_event route (`post_group == 4`).
            assert_eq!(ev.groups[1].group_id, "g1");
            assert_eq!(ev.groups[1].frozen_rows, 1);
            assert_eq!(ev.groups[1].original_events_start, 2);
            assert_eq!(ev.groups[1].original_events_end, 3);
            assert_eq!(ev.groups[1].post_event_routes, 1);
            assert_eq!(ev.groups[1].post_group_private_events, 4);

            // 3 ordered worker call receipts (2 batches in g0 + 1 batch in g1), positive actual fuel.
            assert_eq!(ev.call_receipts.len(), 3);
            assert_eq!(ev.used.calls, 3);
            assert!(ev.used.fuel > 0);
            assert!(ev.used.work > 0);
            assert_eq!(ev.used.original_events, 2);
            for r in &ev.call_receipts {
                assert!(r.delivery.usage.fuel_used > 0);
                assert_eq!(r.logical.fuel, r.delivery.usage.fuel_used);
            }
            let held = outcome.held_ordinary.expect("ordinary floor held");

            let digest = ev.evidence_digest();
            let plan_hash = ev.plan_hash;

            // Now drain pending FIFO (`RegisterAgent`) strictly AFTER both RulePlan groups!
            let Ok(mut drained) = outcome.phase.drain_native_fifo(&mut worker, MAX_OWNED) else {
                panic!("drain_native_fifo failed");
            };
            assert_eq!(held.downgrade().bytes(), 65_536);
            let root = (*drained.frame.prefix_state_root(MAX_OWNED).unwrap()).clone();
            let stage = drained.frame.commands.stage.as_ref().unwrap();
            // Events 0..4 belong to g0/g1 + their post_event routes; FIFO events start at index 4,
            // and evidence consumed ZERO business event IDs (sequential IDs 1, 2, 3, 4, 5, ...).
            let e0 = stage
                .clone_private_tick_event(&control, 0, MAX_OWNED)
                .unwrap();
            let e1 = stage
                .clone_private_tick_event(&control, 1, MAX_OWNED)
                .unwrap();
            let e2 = stage
                .clone_private_tick_event(&control, 2, MAX_OWNED)
                .unwrap();
            let e3 = stage
                .clone_private_tick_event(&control, 3, MAX_OWNED)
                .unwrap();
            let e4 = stage
                .clone_private_tick_event(&control, 4, MAX_OWNED)
                .unwrap();
            let first_id = (drained.frame.base.journal.events.len() as u64) + 1;
            assert_eq!(e0.value().id, first_id);
            assert!(matches!(
                e0.value().body,
                WorldEventBody::Domain(DomainEvent::WorldRuleCommitted { action_id: 0, .. })
            ));
            assert_eq!(e1.value().id, first_id + 1);
            assert!(matches!(e1.value().body, WorldEventBody::ModuleEmitted(_)));
            assert_eq!(e2.value().id, first_id + 2);
            assert!(matches!(
                e2.value().body,
                WorldEventBody::Domain(DomainEvent::WorldRuleCommitted { action_id: 0, .. })
            ));
            assert_eq!(e3.value().id, first_id + 3);
            assert!(matches!(e3.value().body, WorldEventBody::ModuleEmitted(_)));
            assert_eq!(e4.value().id, first_id + 4);
            assert!(matches!(e4.value().caused_by, Some(CausedBy::Action(_))));
            (digest, plan_hash, root)
        };

        let baseline = memory.used();
        let (digest_a, plan_hash_a, root_a) = run_once();
        assert_eq!(memory.used(), baseline);
        let (digest_b, plan_hash_b, root_b) = run_once();
        assert_eq!(memory.used(), baseline);
        assert_eq!(digest_a, digest_b);
        assert_eq!(plan_hash_a, plan_hash_b);
        assert_eq!(root_a, root_b);
    });
}

#[test]
fn zero_row_group_invokes_zero_calls_and_still_verifies_live_artifact_and_identity() {
    with_installed_worker(|memory, worker_file| {
        let fx = TwoGroupGovernedWorld::build(RuleGuestKind::AddDelta(2), SubscriberMode::None);
        let binding = fx.mint_binding(memory, 2);

        // 1. Valid world with 0 source rows: 0 WASM calls, 0 events, full identity checks pass.
        {
            let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 2_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = PowerLedgerDomain::new(Vec::new());
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &default_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            let ev = outcome.evidence.as_ref().unwrap();
            assert_eq!(ev.call_receipts.len(), 0);
            assert_eq!(ev.used.calls, 0);
            assert_eq!(ev.groups[0].frozen_rows, 0);
            assert_eq!(ev.groups[1].frozen_rows, 0);
            verify_replayed_rule_plan_evidence(&ev.evidence_digest(), &ev.plan_hash, ev).unwrap();
        }

        // 2. Remove Group 0 artifact from live World while keeping 0 source rows:
        //    must still fail closed with `Refused` before freezing!
        {
            let mut missing_artifact_world = (*fx.target_world).clone();
            missing_artifact_world
                .module_artifact_bytes
                .remove(&fx.g0_wasm_hash);
            let (owner, p) = bootstrap_paged_owner(missing_artifact_world, memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 2_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = PowerLedgerDomain::new(Vec::new());
            let res = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &default_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            );
            assert!(matches!(
                res,
                Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                    if e.kind == PaidRuleFailureKind::Logical(PortError::Refused)
            ));
        }
    });
}

#[test]
fn group2_or_subscriber_failure_budget_shortfall_and_final_cancellation_discard_group1_candidate_and_preserve_fifo_front()
 {
    with_installed_worker(|memory, worker_file| {
        // Case A: Group 2 traps after Group 1 already succeeded and staged its event.
        {
            let fx = TwoGroupGovernedWorld::build(RuleGuestKind::Trap, SubscriberMode::EmitAudit);
            let binding = fx.mint_binding(memory, 2);
            let original_pending = fx.target_world.pending_actions.clone();
            let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
            let before_roots = owner.roots().clone();
            let original_meta = owner.metadata();
            let baseline = memory.used();
            {
                let mut sink = p.clone();
                let mut q = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
                let mut tx = ExecutionTransaction::begin(
                    parent(before_roots.clone()),
                    [8; 32],
                    &p,
                    memory,
                    limits(),
                )
                .unwrap();
                let control =
                    IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                        .unwrap();
                let stop = AtomicBool::new(false);
                let mut worker = raw_worker(worker_file, &stop);
                let mut domain = PowerLedgerDomain::new(vec![5]);
                let res = TickFrame::begin_before_fifo_with_rule_binding(
                    &owner,
                    &control,
                    &binding,
                    &default_prologue_budget(),
                    &mut domain,
                    &mut worker,
                    &stop,
                    MAX_OWNED,
                );
                assert!(matches!(res, Err(RulePlanPrologueFailure::RuleAdapter(_))));
                // Transaction and context are irrevocably poisoned.
                assert!(
                    control
                        .with_io(|tx, _, _, _| tx.contribute(|_| Ok::<_, ControlPageError>(())))
                        .is_err()
                );
                assert!(
                    control
                        .with_io(|_, _, _, ctx| ctx.contribute(|_| Ok::<_, ControlPageError>(())))
                        .is_err()
                );
            }
            assert_eq!(memory.used(), baseline);
            assert_eq!(owner.roots(), &before_roots);
            assert_eq!(owner.metadata(), original_meta);
            assert_eq!(
                owner.state().world.journal.events.len(),
                fx.target_world.journal.events.len()
            );
            let mut q = quota();
            let mut snap_ctx =
                ControlPageContext::new(memory, &mut q, work(), 1_000_000, no_stop).unwrap();
            let snap = owner.snapshot(&mut snap_ctx, MAX_OWNED).unwrap();
            assert_eq!(
                snap.pending_actions,
                original_pending.into_iter().collect::<Vec<_>>()
            );
            drop(snap);
            drop(snap_ctx);
            assert_eq!(memory.used(), baseline);
        }

        // Case B: Group 1 `post_event` subscriber traps -> `EventRouteFailure` aborts & rolls back Group 1.
        {
            let fx = TwoGroupGovernedWorld::build(RuleGuestKind::AddDelta(2), SubscriberMode::Trap);
            let binding = fx.mint_binding(memory, 2);
            let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
            let before_roots = owner.roots().clone();
            let original_meta = owner.metadata();
            let baseline = memory.used();
            {
                let mut sink = p.clone();
                let mut q = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
                let mut tx = ExecutionTransaction::begin(
                    parent(before_roots.clone()),
                    [8; 32],
                    &p,
                    memory,
                    limits(),
                )
                .unwrap();
                let control =
                    IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                        .unwrap();
                let stop = AtomicBool::new(false);
                let mut worker = raw_worker(worker_file, &stop);
                let mut domain = PowerLedgerDomain::new(vec![5]);
                let res = TickFrame::begin_before_fifo_with_rule_binding(
                    &owner,
                    &control,
                    &binding,
                    &default_prologue_budget(),
                    &mut domain,
                    &mut worker,
                    &stop,
                    MAX_OWNED,
                );
                assert!(matches!(res, Err(RulePlanPrologueFailure::EventRoute(_))));
            }
            assert_eq!(memory.used(), baseline);
            assert_eq!(owner.roots(), &before_roots);
            assert_eq!(owner.metadata(), original_meta);
        }

        // Case C & D: 1-call-short logical budget (Group 2 rejected after Group 1 succeeds)
        // AND final-group cancellation (`stop` tripped in Group 2 terminal staging).
        {
            let fx = TwoGroupGovernedWorld::build(RuleGuestKind::AddDelta(2), SubscriberMode::None);
            let binding = fx.mint_binding(memory, 2);
            let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
            let before_roots = owner.roots().clone();
            let original_meta = owner.metadata();
            let baseline = memory.used();

            // Case C: `later_bounds.fifo.calls = 2`, total `calls = 3` -> only 1 call left for plan,
            // so Group 1 (1 call) succeeds and Group 2 (2nd call) fails closed with `Limit`!
            {
                let mut tight_budget = default_prologue_budget();
                tight_budget.logical_limit.calls = 3;
                let mut sink = p.clone();
                let mut q = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
                let mut tx = ExecutionTransaction::begin(
                    parent(before_roots.clone()),
                    [8; 32],
                    &p,
                    memory,
                    limits(),
                )
                .unwrap();
                let control =
                    IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                        .unwrap();
                let stop = AtomicBool::new(false);
                let mut worker = raw_worker(worker_file, &stop);
                let mut domain = PowerLedgerDomain::new(vec![5]);
                let res = TickFrame::begin_before_fifo_with_rule_binding(
                    &owner,
                    &control,
                    &binding,
                    &tight_budget,
                    &mut domain,
                    &mut worker,
                    &stop,
                    MAX_OWNED,
                );
                assert!(matches!(
                    res,
                    Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                        if e.kind == PaidRuleFailureKind::Logical(PortError::Limit)
                ));
            }
            assert_eq!(memory.used(), baseline);

            // Case E: `later_bounds.fifo.original_events = 4`, total `original_events = 5` ->
            // only 1 original event left for plan, so Group 2 fails closed with `Limit`!
            {
                let mut tight_budget = default_prologue_budget();
                tight_budget.logical_limit.original_events = 5;
                let mut sink = p.clone();
                let mut q = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
                let mut tx = ExecutionTransaction::begin(
                    parent(before_roots.clone()),
                    [8; 32],
                    &p,
                    memory,
                    limits(),
                )
                .unwrap();
                let control =
                    IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                        .unwrap();
                let stop = AtomicBool::new(false);
                let mut worker = raw_worker(worker_file, &stop);
                let mut domain = PowerLedgerDomain::new(vec![5]);
                let res = TickFrame::begin_before_fifo_with_rule_binding(
                    &owner,
                    &control,
                    &binding,
                    &tight_budget,
                    &mut domain,
                    &mut worker,
                    &stop,
                    MAX_OWNED,
                );
                assert!(matches!(
                    res,
                    Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                        if e.kind == PaidRuleFailureKind::Logical(PortError::Limit)
                ));
            }
            assert_eq!(memory.used(), baseline);

            // Case D: Cancellation tripped at Group 2 terminal completion -> entire candidate discarded!
            {
                let mut sink = p.clone();
                let mut q = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
                let mut tx = ExecutionTransaction::begin(
                    parent(before_roots.clone()),
                    [8; 32],
                    &p,
                    memory,
                    limits(),
                )
                .unwrap();
                let control =
                    IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                        .unwrap();
                let stop = AtomicBool::new(false);
                let mut worker = raw_worker(worker_file, &stop);
                let mut domain = PowerLedgerDomain::new(vec![5]);
                domain.cancel_on_g1_sink = Some(&stop);
                let res = TickFrame::begin_before_fifo_with_rule_binding(
                    &owner,
                    &control,
                    &binding,
                    &default_prologue_budget(),
                    &mut domain,
                    &mut worker,
                    &stop,
                    MAX_OWNED,
                );
                assert!(matches!(
                    res,
                    Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                        if e.kind == PaidRuleFailureKind::Logical(PortError::Cancelled)
                ));
            }
            assert_eq!(memory.used(), baseline);
            assert_eq!(owner.roots(), &before_roots);
            assert_eq!(owner.metadata(), original_meta);
        }
    });
}

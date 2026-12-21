use super::*;
use crate::control_page_cbor::tests::{io, work};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
};

fn floor<C>(ctx: &ControlPageContext<'_, C>, ordinary_bytes: usize) -> ControlBudgetFloor {
    let work = ctx.work.as_ref().unwrap();
    ControlBudgetFloor {
        visits: work.visits_remaining,
        work_bytes: work.bytes_remaining,
        ordinary_bytes,
        nodes: ctx.io.nodes_remaining,
        read_bytes: ctx.io.read_bytes_remaining,
        write_bytes: ctx.io.write_bytes_remaining,
        operations: ctx.operations,
    }
}

#[test]
fn protected_budget_checks_every_remaining_dimension_before_entry() {
    let pool = MemoryBudget::new(65536, 4096).unwrap();
    for short in 0..=7 {
        let mut q = io();
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || false).unwrap();
        ctx.charge_work(2, 3).unwrap();
        ctx.operation().unwrap();
        let baseline = pool.used();
        let ordinary = 65536 - 4096 - baseline;
        let mut bound = floor(&ctx, ordinary);
        match short {
            0 => {}
            1 => bound.visits += 1,
            2 => bound.work_bytes += 1,
            3 => bound.nodes += 1,
            4 => bound.read_bytes += 1,
            5 => bound.write_bytes += 1,
            6 => bound.operations += 1,
            _ => bound.ordinary_bytes += 1,
        }
        let other = pool.clone();
        let mut entered = false;
        let result = ctx.with_protected_budget(bound, |view| {
            entered = true;
            view.check()?;
            assert!(matches!(
                other.reserve_ordinary(1),
                Err(oasis7_proto::memory_budget::MemoryLimitExceeded { .. })
            ));
            let recovery = other.reserve(4096, MemoryClass::Recovery).unwrap();
            assert_eq!(pool.used(), 65536);
            drop(recovery);
            view.charge_work(0, 0)
        });
        assert_eq!(entered, short == 0);
        assert_eq!(ctx.is_poisoned(), short != 0);
        if short == 0 {
            let ((), mut held) = result.unwrap();
            assert_eq!(held.bytes(), ordinary);
            assert!(held.uses_budget(&pool));
            assert!(!held.uses_budget(&MemoryBudget::new(65536, 0).unwrap()));
            let portion = held.split(64).unwrap();
            assert!(matches!(
                other.reserve_ordinary(1),
                Err(oasis7_proto::memory_budget::MemoryLimitExceeded { .. })
            ));
            assert_eq!(held.bytes(), ordinary - 64);
            drop(portion);
            assert_eq!(other.reserve_ordinary(64).unwrap().bytes(), 64);
        } else {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(
                    ValueTreeError::ResourceLimited(_) | ValueTreeError::Memory(_)
                ))
            ));
        }
        assert_eq!(pool.used(), baseline);
    }
    assert_eq!(pool.used(), 0);
}

#[test]
fn protected_budget_keeps_actual_debits_and_latches_swallowed_errors() {
    let pool = MemoryBudget::new(65536, 0).unwrap();
    for failure in 0..=5 {
        let mut q = io();
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || false).unwrap();
        let baseline = pool.used();
        let mut bound = floor(&ctx, 4096);
        bound.visits -= 5;
        bound.work_bytes -= 7;
        let result = ctx.with_protected_budget(bound, |view| {
            view.charge_work(2, 2)?;
            let scratch = view.reserve_ordinary(16)?;
            assert!(scratch.uses_budget(&pool));
            assert_eq!(pool.used(), baseline + 4096 + 16);
            view.charge_work(2, 5)?;
            match failure {
                0 => return view.charge_work(1, 0),
                1 => assert!(matches!(
                    view.charge_work(2, 0),
                    Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                        "protected visits"
                    )))
                )),
                2 => assert!(matches!(
                    view.charge_work(1, 1),
                    Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                        "protected work bytes"
                    )))
                )),
                3 => assert!(matches!(
                    view.charge_work(u64::MAX, 0),
                    Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                        "protected visits"
                    )))
                )),
                4 => assert!(matches!(
                    view.charge_work(1, u64::MAX),
                    Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                        "protected work bytes"
                    )))
                )),
                _ => assert!(matches!(
                    view.reserve_ordinary(usize::MAX),
                    Err(ControlPageError::Value(ValueTreeError::Memory(_)))
                )),
            }
            assert!(matches!(view.check(), Err(ControlPageError::Poisoned)));
            assert!(matches!(
                view.reserve_ordinary(1),
                Err(ControlPageError::Poisoned)
            ));
            Ok(())
        });
        if failure == 0 {
            let (_, held) = result.unwrap();
            assert_eq!(pool.used(), baseline + held.bytes());
            drop(held);
        } else {
            assert!(matches!(result, Err(ControlPageError::Poisoned)));
            assert!(matches!(
                ctx.charge_work(0, 0),
                Err(ControlPageError::Poisoned)
            ));
        }
        let left = floor(&ctx, 0);
        assert_eq!(
            left.visits,
            work().visits_remaining - if failure == 0 { 5 } else { 4 }
        );
        assert_eq!(left.work_bytes, work().bytes_remaining - 7);
        assert_eq!(left.nodes, io().nodes_remaining);
        assert_eq!(left.read_bytes, io().read_bytes_remaining);
        assert_eq!(left.write_bytes, io().write_bytes_remaining);
        assert_eq!(left.operations, 8);
        assert_eq!(pool.used(), baseline);
    }
    assert_eq!(pool.used(), 0);
}

#[test]
fn protected_budget_releases_on_rejection_cancel_and_unwind() {
    let pool = MemoryBudget::new(65536, 0).unwrap();
    for (mode, temporary) in (0..4).flat_map(|m| [(m, false), (m, true)]) {
        let mut q = io();
        let stop = Cell::new(false);
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || stop.get()).unwrap();
        let mut bound = floor(&ctx, if temporary { 0 } else { 4096 });
        bound.visits -= 1;
        let baseline = pool.used();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let callback = |view: &RestrictedControlWork<'_, '_, _>| {
                view.charge_work(1, 0)?;
                let scratch = view.reserve_ordinary(64)?;
                match mode {
                    0 => return Err(ControlPageError::Invalid("host refusal")),
                    1 => panic!("cancel candidate"),
                    2 => {
                        stop.set(true);
                        view.check()?;
                    }
                    _ => stop.set(true),
                }
                Ok(scratch)
            };
            if temporary {
                ctx.with_protected_work(bound, callback)
            } else {
                ctx.with_protected_budget(bound, callback)
                    .map(|(value, _)| value)
            }
        }));
        match mode {
            0 => assert!(matches!(
                result,
                Ok(Err(ControlPageError::Invalid("host refusal")))
            )),
            1 => {
                let Err(panic_payload) = result else {
                    panic!("mode 1 must panic")
                };
                assert_eq!(
                    panic_payload.downcast_ref::<&str>(),
                    Some(&"cancel candidate")
                );
            }
            _ => assert!(matches!(
                result,
                Ok(Err(ControlPageError::Value(ValueTreeError::Cancelled)))
            )),
        }
        stop.set(false);
        assert!(ctx.is_poisoned());
        assert!(matches!(
            ctx.charge_work(0, 0),
            Err(ControlPageError::Poisoned)
        ));
        assert_eq!(floor(&ctx, 0).visits, work().visits_remaining - 1);
        assert_eq!(pool.used(), baseline);
    }
    assert_eq!(pool.used(), 0);
}

#[test]
fn protected_budget_preserves_the_last_operation_for_a_real_queue_read() {
    use crate::{
        control_page_cbor::{
            ControlFamilyV1, ControlQueueInput, bootstrap_control_queue,
            tests::{Pages, effects},
        },
        snapshot_view::SnapshotView,
    };
    use oasis7_formal_protocol::incremental_execution::RootSetV1;
    use std::sync::Arc;

    let pool = MemoryBudget::new(128 << 20, 1 << 20).unwrap();
    {
        let pages = Pages::new(&pool);
        let mut q = io();
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 3, || false).unwrap();
        let roots = bootstrap_control_queue(
            &RootSetV1::empty("queue".into(), [9; 32]).unwrap(),
            ControlQueueInput::Effects(&effects(1, 2)),
            &pages,
            &mut pages.clone(),
            &mut ctx,
        )
        .unwrap();
        let view = SnapshotView::new(Arc::new(roots.clone()), Arc::new(pages)).unwrap();
        let mut bound = floor(&ctx, 4096);
        assert_eq!(bound.operations, 1);
        bound.visits -= 3;
        bound.work_bytes -= 4;
        let before = floor(&ctx, 0);
        let ((), held) = ctx
            .with_protected_budget(bound, |v| v.charge_work(3, 4))
            .unwrap();
        let left = floor(&ctx, 0);
        assert_eq!(left.visits, before.visits - 3);
        assert_eq!(left.work_bytes, before.work_bytes - 4);
        assert_eq!(left.nodes, before.nodes);
        assert_eq!(left.read_bytes, before.read_bytes);
        assert_eq!(left.write_bytes, before.write_bytes);
        let family = ControlFamilyV1::PendingEffects;
        assert_eq!(
            view.control_queue_info(family, &mut ctx).unwrap().records,
            1
        );
        assert_eq!(ctx.operations, 0);
        assert!(ctx.io.nodes_remaining < left.nodes);
        assert!(ctx.io.read_bytes_remaining < left.read_bytes);
        assert!(matches!(
            view.control_queue_info(family, &mut ctx),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_))
                | ControlPageError::Execution(_)
                | ControlPageError::Invalid(_))
        ));
        assert!(ctx.is_poisoned());
        // This consumer uses its existing allocations. It has no lease input.
        assert_eq!(held.bytes(), 4096);
    }
    assert_eq!(pool.used(), 0);
}

#[test]
fn protected_budget_enforces_the_parent_depth_without_partial_debits() {
    let pool = MemoryBudget::new(65536, 0).unwrap();
    for (visits, bytes, depth, error) in [
        (2, 3, 2, None),
        (1, 1, 3, Some("control consumer depth")),
        (0, 0, usize::MAX, Some("control consumer depth")),
        (3, 2, 2, Some("protected visits")),
        (1, 4, 2, Some("protected work bytes")),
    ] {
        let mut q = io();
        let mut limits = work();
        limits.max_depth = 2;
        let mut ctx = ControlPageContext::new(&pool, &mut q, limits, 8, || false).unwrap();
        let baseline = pool.used();
        let mut bound = floor(&ctx, 4096);
        let initial = (bound.visits, bound.work_bytes);
        bound.visits -= 3;
        bound.work_bytes -= 5;
        let result = ctx.with_protected_budget(bound, |view| {
            view.charge_work(1, 2)?;
            let debit = view.charge_work_at_depth(visits, bytes, depth);
            if let Some(reason) = error {
                assert!(matches!(
                    debit,
                    Err(ControlPageError::Value(ValueTreeError::ResourceLimited(actual))) if actual == reason
                ));
                // The callback cannot suppress a depth or floor error.
            } else {
                debit.unwrap();
            }
            Ok::<_, ControlPageError>(())
        });
        let charged = if error.is_some() {
            assert!(matches!(result, Err(ControlPageError::Poisoned)));
            (1, 2)
        } else {
            let ((), held) = result.unwrap();
            assert_eq!(held.bytes(), 4096);
            (3, 5)
        };
        assert_eq!(ctx.is_poisoned(), error.is_some());
        let left = ctx.work.as_ref().unwrap();
        assert_eq!(left.visits_remaining, initial.0 - charged.0);
        assert_eq!(left.bytes_remaining, initial.1 - charged.1);
        assert_eq!(pool.used(), baseline);
    }
    assert_eq!(pool.used(), 0);
}

#[test]
fn protected_budget_intersects_cbor_structure_without_copying_credit() {
    let pool = MemoryBudget::new(65536, 0).unwrap();
    let mut q = io();
    let mut parent = work();
    parent.max_depth = 4;
    parent.max_map_keys = 14;
    parent.max_key_bytes = 18;
    let mut ctx = ControlPageContext::new(&pool, &mut q, parent, 8, || false).unwrap();
    let baseline = pool.used();
    let mut bound = floor(&ctx, 4096);
    bound.visits -= 1;
    bound.work_bytes -= 3;
    let expected = (bound.visits, bound.work_bytes);
    let ((), held) = ctx
        .with_protected_budget(bound, |view| -> Result<()> {
            for ((depth, keys, bytes), limits) in [
                ((5, 10, 19), (4, 10, 18)),
                ((2, 15, 16), (2, 14, 16)),
                ((0, 0, 0), (0, 0, 0)),
            ] {
                let mut local = work();
                local.visits_remaining = 7;
                local.bytes_remaining = 9;
                local.max_depth = depth;
                local.max_map_keys = keys;
                local.max_key_bytes = bytes;
                let actual = view.restrict_cbor_structure(local)?;
                assert_eq!(
                    (actual.max_depth, actual.max_map_keys, actual.max_key_bytes),
                    limits
                );
                assert_eq!((actual.visits_remaining, actual.bytes_remaining), (7, 9));
            }
            view.charge_work_at_depth(1, 3, 4)
        })
        .unwrap();
    let left = ctx.work.as_ref().unwrap();
    assert_eq!((left.visits_remaining, left.bytes_remaining), expected);
    assert_eq!(
        (left.max_depth, left.max_map_keys, left.max_key_bytes),
        (4, 14, 18)
    );
    assert_eq!(pool.used(), baseline + 4096);
    drop(held);
    assert_eq!(pool.used(), baseline);
}

#[test]
fn protected_budget_latches_cancelled_cbor_structure_lookup() {
    let pool = MemoryBudget::new(65536, 0).unwrap();
    let mut q = io();
    let cancel = Cell::new(false);
    let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || cancel.get()).unwrap();
    let baseline = pool.used();
    let bound = floor(&ctx, 4096);
    let result = ctx.with_protected_budget(bound, |view| -> Result<()> {
        cancel.set(true);
        assert!(matches!(
            view.restrict_cbor_structure(work()),
            Err(ControlPageError::Value(ValueTreeError::Cancelled))
        ));
        cancel.set(false);
        Ok(())
    });
    assert!(matches!(result, Err(ControlPageError::Poisoned)));
    assert!(ctx.is_poisoned());
    assert_eq!(pool.used(), baseline);
}

#[test]
fn temporary_floor_keeps_admission_order_and_releases_only_its_guard() {
    let pool = MemoryBudget::new(65536, 4096).unwrap();
    for mode in 0..4 {
        let mut q = io();
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || false).unwrap();
        let available = 65536 - 4096 - pool.used();
        let mut bound = floor(&ctx, if mode == 1 { available - 1 } else { 0 });
        let held = pool
            .reserve_ordinary(if mode == 1 { 0 } else { available })
            .unwrap();
        let recovery = pool
            .reserve(usize::from(mode >= 2), MemoryClass::Recovery)
            .unwrap();
        if mode == 3 {
            bound.visits += 1;
        }
        let mut entered = false;
        let result = ctx.with_protected_work(bound, |view| {
            entered = true;
            if mode == 1 {
                assert!(pool.reserve_ordinary(2).is_err());
            }
            view.reserve_ordinary(usize::from(mode == 1))
        });
        assert_eq!(entered, mode < 2);
        assert_eq!(ctx.is_poisoned(), mode >= 2);
        match mode {
            0 | 1 => {
                let owned = result.unwrap();
                assert!(owned.uses_budget(&pool));
                assert_eq!(owned.bytes(), usize::from(mode == 1));
                if mode == 1 {
                    assert_eq!(pool.used(), 65536 - 4096 - available + 1);
                }
            }
            3 => assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                    "protected visits"
                )))
            )),
            _ => assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            )),
        }
        drop(recovery);
        drop(held);
    }
    assert_eq!(pool.used(), 0);
}

use super::*;
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
};

fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 128 << 20,
        write_bytes_remaining: 128 << 20,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 128 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}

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

#[test]
fn protected_charge_matches_view_at_each_cancel_and_unwind_boundary() {
    for ordinary in [0, 64] {
        for fail_at in 0..=4 {
            for panic_at_failure in [false, true] {
                let run = |direct: bool| {
                    let pool = MemoryBudget::new(65536, 4096).unwrap();
                    let mut q = io();
                    let polls = Cell::new(0);
                    let trace = RefCell::new(Vec::new());
                    let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
                        polls.set(polls.get() + 1);
                        trace.borrow_mut().push(pool.used());
                        let fail = polls.get() == fail_at;
                        assert!(!(fail && panic_at_failure), "stop");
                        fail
                    })
                    .unwrap();
                    let mut bound = floor(&ctx, ordinary);
                    bound.visits -= 1;
                    bound.work_bytes -= 2;
                    let before = pool.used();
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        if direct {
                            ctx.charge_protected_work(&bound, 1, 2)
                        } else {
                            ctx.with_protected_work(bound, |r| r.charge_work(1, 2))
                        }
                    }));
                    assert_eq!(result.is_err(), fail_at != 0 && panic_at_failure);
                    assert_eq!(ctx.is_poisoned(), fail_at != 0);
                    assert!(ctx.cancelled.try_borrow_mut().is_ok());
                    assert_eq!(pool.used(), before);
                    let left = ctx.work.as_ref().unwrap();
                    let spent = u64::from(fail_at == 0 || fail_at > 2);
                    assert_eq!(left.visits_remaining, work().visits_remaining - spent);
                    assert_eq!(left.bytes_remaining, work().bytes_remaining - 2 * spent);
                    let status = result.ok().map(|x| format!("{x:?}"));
                    if fail_at != 0 {
                        assert!(matches!(
                            ctx.charge_protected_work(&bound, 0, 0),
                            Err(ControlPageError::Poisoned)
                        ));
                    }
                    assert_eq!(polls.get(), if fail_at == 0 { 4 } else { fail_at });
                    drop(ctx);
                    assert_eq!(pool.used(), 0);
                    (status, trace.into_inner())
                };
                assert_eq!(run(true), run(false));
            }
        }
    }
}

#[test]
fn protected_charge_rejects_a_leaked_callback_borrow_before_debit() {
    for direct in [false, true] {
        let pool = MemoryBudget::new(65536, 4096).unwrap();
        let mut q = io();
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || false).unwrap();
        let before = pool.used();
        let mut bound = floor(&ctx, 0);
        bound.visits -= 1;
        bound.work_bytes -= 2;
        std::mem::forget(ctx.cancelled.borrow());
        let result = catch_unwind(AssertUnwindSafe(|| {
            if direct {
                ctx.charge_protected_work(&bound, 1, 2)
            } else {
                ctx.with_protected_work(bound, |r| r.charge_work(1, 2))
            }
        }));
        assert!(result.is_err());
        assert!(ctx.is_poisoned());
        let left = ctx.work.as_ref().unwrap();
        assert_eq!(left.visits_remaining, work().visits_remaining);
        assert_eq!(left.bytes_remaining, work().bytes_remaining);
        assert_eq!(pool.used(), before);
    }
}

#[test]
fn protected_charge_latches_missing_work_even_if_restored() {
    let pool = MemoryBudget::new(65536, 4096).unwrap();
    let mut q = io();
    let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || panic!("polled")).unwrap();
    let bound = floor(&ctx, 0);
    let original = ctx.work.take();
    assert!(matches!(
        ctx.charge_protected_work(&bound, 0, 0),
        Err(ControlPageError::Poisoned)
    ));
    ctx.work = original;
    assert!(matches!(
        ctx.charge_protected_work(&bound, 0, 0),
        Err(ControlPageError::Poisoned)
    ));
}

#[test]
fn protected_charge_keeps_earlier_debits_and_latches_a_late_cancel() {
    for direct in [false, true] {
        let pool = MemoryBudget::new(65536, 4096).unwrap();
        let mut q = io();
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
            polls.set(polls.get() + 1);
            polls.get() == 12
        })
        .unwrap();
        let before = pool.used();
        let mut bound = floor(&ctx, 0);
        bound.visits -= 3;
        bound.work_bytes -= 6;
        let mut debit = || {
            if direct {
                ctx.charge_protected_work(&bound, 1, 2)
            } else {
                ctx.with_protected_work(bound, |r| r.charge_work(1, 2))
            }
        };
        debit().unwrap();
        debit().unwrap();
        assert!(matches!(
            debit(),
            Err(ControlPageError::Value(ValueTreeError::Cancelled))
        ));
        assert!(matches!(debit(), Err(ControlPageError::Poisoned)));
        let left = ctx.work.as_ref().unwrap();
        assert_eq!(left.visits_remaining, bound.visits);
        assert_eq!(left.bytes_remaining, bound.work_bytes);
        assert_eq!(polls.get(), 12);
        assert_eq!(pool.used(), before);
    }
}

#[test]
fn protected_charge_matches_view_for_exhaustion_and_recovery_pressure() {
    for mode in 0..=12 {
        let run = |direct: bool| {
            let pool = MemoryBudget::new(65536, 4096).unwrap();
            let mut q = io();
            let polls = Cell::new(0);
            let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
                polls.set(polls.get() + 1);
                false
            })
            .unwrap();
            let mut bound = floor(&ctx, 0);
            bound.visits -= 1;
            bound.work_bytes -= 2;
            match mode {
                1 => bound.visits += 2,
                2 => bound.work_bytes += 3,
                3 => bound.nodes += 1,
                4 => bound.read_bytes += 1,
                5 => bound.write_bytes += 1,
                6 => bound.operations += 1,
                7 => bound.visits += 1,
                8 => bound.work_bytes += 1,
                9 => {
                    bound.visits += 1;
                    bound.work_bytes += 1;
                }
                12 => bound.operations += 1,
                _ => {}
            }
            let peer = pool.clone();
            let recovery = (mode >= 10).then(|| {
                peer.reserve(
                    65536 - 4096 - pool.used() + usize::from(mode != 10),
                    MemoryClass::Recovery,
                )
                .unwrap()
            });
            let baseline = pool.used();
            let result = if direct {
                ctx.charge_protected_work(&bound, 1, 2)
            } else {
                ctx.with_protected_work(bound, |r| r.charge_work(1, 2))
            };
            assert_eq!(result.is_ok(), matches!(mode, 0 | 10));
            assert_eq!(ctx.is_poisoned(), result.is_err());
            assert_eq!(pool.used(), baseline);
            let left = ctx.work.as_ref().unwrap();
            let outcome = (
                format!("{result:?}"),
                polls.get(),
                left.visits_remaining,
                left.bytes_remaining,
            );
            drop(recovery);
            drop(ctx);
            assert_eq!(pool.used(), 0);
            outcome
        };
        assert_eq!(run(false), run(true), "mode {mode}");
    }
}

#[test]
fn protected_charge_matches_view_when_peer_crosses_limit_during_poll() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for at in 1..=4 {
        for cancel in [false, true] {
            let run = |direct: bool| {
                let pool = MemoryBudget::new(65536, 4096).unwrap();
                let mut q = io();
                let flag = AtomicBool::new(false);
                let polls = Cell::new(0);
                let mut held = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
                    polls.set(polls.get() + 1);
                    if polls.get() == at {
                        // Join before reading the signal to make the interleaving exact.
                        held = Some(std::thread::scope(|scope| {
                            scope
                                .spawn(|| {
                                    let guard = pool
                                        .reserve(
                                            65536 - 4096 + 1 - pool.used(),
                                            MemoryClass::Recovery,
                                        )
                                        .unwrap();
                                    flag.store(cancel, Ordering::Release);
                                    guard
                                })
                                .join()
                                .unwrap()
                        }));
                    }
                    flag.load(Ordering::Acquire)
                })
                .unwrap();
                let mut bound = floor(&ctx, 0);
                bound.visits -= 1;
                bound.work_bytes -= 2;
                let result = if direct {
                    ctx.charge_protected_work(&bound, 1, 2)
                } else {
                    ctx.with_protected_work(bound, |r| r.charge_work(1, 2))
                };
                // Recovery pressure can refuse entry, never revoke an admitted debit.
                let rejected = at == 1 || cancel;
                assert_eq!(result.is_err(), rejected);
                assert_eq!(ctx.is_poisoned(), rejected);
                assert_eq!(polls.get(), if rejected { at } else { 4 });
                assert_eq!(pool.used(), 65536 - 4096 + 1);
                let spent = u64::from(at > 2 || !rejected);
                let left = ctx.work.as_ref().unwrap();
                assert_eq!(left.visits_remaining, work().visits_remaining - spent);
                assert_eq!(left.bytes_remaining, work().bytes_remaining - 2 * spent);
                drop(ctx);
                drop(held);
                assert_eq!(pool.used(), 0);
                format!("{result:?}")
            };
            assert_eq!(run(false), run(true), "poll {at}, cancel {cancel}");
        }
    }
}

#[test]
fn protected_charge_and_reserve_matches_split_at_every_boundary() {
    for ordinary in [0, 64] {
        for bytes in [0, 512] {
            for fail_at in 0..=8 {
                for unwind in [false, true] {
                    let run = |paired: bool| {
                        let pool = MemoryBudget::new(65536, 4096).unwrap();
                        let mut q = io();
                        let trace = RefCell::new(Vec::new());
                        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
                            let mut polls = trace.borrow_mut();
                            polls.push(pool.used());
                            let failed = polls.len() == fail_at;
                            assert!(!(failed && unwind), "cancel callback");
                            failed
                        })
                        .unwrap();
                        let mut bound = floor(&ctx, ordinary);
                        bound.visits -= 1;
                        bound.work_bytes -= bytes as u64;
                        let before = pool.used();
                        let outcome = catch_unwind(AssertUnwindSafe(|| {
                            if paired {
                                ctx.charge_and_reserve_protected_ordinary(&bound, bytes)
                            } else {
                                ctx.charge_protected_work(&bound, 1, bytes as u64)?;
                                ctx.with_protected_work(bound, |r| r.reserve_ordinary(bytes))
                            }
                        }));
                        assert_eq!(outcome.is_err(), fail_at != 0 && unwind);
                        assert_eq!(ctx.is_poisoned(), fail_at != 0);
                        assert_eq!(trace.borrow().len(), if fail_at == 0 { 8 } else { fail_at });
                        let status = outcome.ok().map(|result| {
                            assert_eq!(result.is_ok(), fail_at == 0);
                            if let Ok(held) = &result {
                                assert_eq!(held.bytes(), bytes);
                                assert!(held.uses_budget(&pool));
                                assert_eq!(pool.used(), before + bytes);
                            }
                            result.err().map(|err| format!("{err:?}"))
                        });
                        assert_eq!(pool.used(), before);
                        let left = ctx.work.as_ref().unwrap();
                        let spent = u64::from(fail_at == 0 || fail_at > 2);
                        assert_eq!(left.visits_remaining, work().visits_remaining - spent);
                        assert_eq!(
                            left.bytes_remaining,
                            work().bytes_remaining - spent * bytes as u64
                        );
                        drop(ctx);
                        assert_eq!(pool.used(), 0);
                        (status, trace.into_inner())
                    };
                    assert_eq!(run(true), run(false));
                }
            }
        }
    }
}

#[test]
fn protected_charge_and_reserve_rechecks_capacity_after_debit() {
    for at in 1..=8 {
        for headroom in [0, 511, 512] {
            let run = |paired: bool| {
                let pool = MemoryBudget::new(65536, 4096).unwrap();
                let mut q = io();
                let polls = Cell::new(0);
                let mut recovery = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
                    polls.set(polls.get() + 1);
                    if polls.get() == at {
                        // Leave room for exactly the frame or cross one of
                        // the two admission limits before/after allocation.
                        let take = 65536 - 4096 - pool.used() - if at >= 7 { 0 } else { headroom };
                        let take = if headroom == 0 { take + 1 } else { take };
                        recovery = Some(pool.reserve(take, MemoryClass::Recovery).unwrap());
                    }
                    false
                })
                .unwrap();
                let mut bound = floor(&ctx, 0);
                bound.visits -= 1;
                bound.work_bytes -= 512;
                let result = if paired {
                    ctx.charge_and_reserve_protected_ordinary(&bound, 512)
                } else {
                    ctx.charge_protected_work(&bound, 1, 512)
                        .and_then(|()| ctx.with_protected_work(bound, |r| r.reserve_ordinary(512)))
                };
                assert_eq!(result.is_ok(), at >= 7 || headroom == 512);
                assert_eq!(ctx.is_poisoned(), result.is_err());
                let left = ctx.work.as_ref().unwrap();
                let spent = u64::from(at != 1 || headroom != 0);
                assert_eq!(left.visits_remaining, work().visits_remaining - spent);
                assert_eq!(left.bytes_remaining, work().bytes_remaining - spent * 512);
                let outcome = (
                    polls.get(),
                    result.err().map(|e| format!("{e:?}")),
                    pool.used(),
                );
                drop(ctx);
                drop(recovery);
                assert_eq!(pool.used(), 0);
                outcome
            };
            assert_eq!(run(true), run(false), "at {at}, headroom {headroom}");
        }
    }
}

#[test]
fn protected_charge_run_matches_individual_admissions() {
    for ordinary in [0, 64] {
        // Include each poll of the second and third debits after admission.
        for (mode, at) in (1..=12)
            .flat_map(|at| [(0, at), (1, at), (2, at)])
            .chain((3..=11).map(|mode| (mode, 0)))
        {
            let run = |reuse: bool, hinted: bool| {
                let pool = MemoryBudget::new(65536, 4096).unwrap();
                let mut q = io();
                let trace = RefCell::new(Vec::new());
                let mut pressure = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
                    let mut trace = trace.borrow_mut();
                    trace.push(pool.used());
                    if trace.len() != at {
                        return false;
                    }
                    match mode {
                        0 => true,
                        1 => panic!("poll"),
                        _ => {
                            pressure = Some(
                                pool.reserve(65536 - 4096 + 1 - pool.used(), MemoryClass::Recovery)
                                    .unwrap(),
                            );
                            false
                        }
                    }
                })
                .unwrap();
                let mut bound = floor(&ctx, ordinary);
                bound.visits -= 2;
                bound.work_bytes -= 3;
                match mode {
                    3 => bound.visits += 1,
                    4 => bound.work_bytes += 1,
                    5 => bound.nodes += 1,
                    6 => bound.read_bytes += 1,
                    7 => bound.write_bytes += 1,
                    8 => bound.operations += 1,
                    _ => {}
                }
                let exercise = |charge: &mut dyn FnMut(u64, u64) -> Result<()>| {
                    let mut log = Vec::new();
                    for (v, b) in [
                        (1, 0),
                        (0, 1),
                        (
                            if mode == 9 { u64::MAX } else { 1 },
                            if mode == 10 { u64::MAX } else { 2 },
                        ),
                        (0, 0),
                    ] {
                        // Retry even after an error or unwind. The poison latch must win.
                        log.push(
                            catch_unwind(AssertUnwindSafe(|| charge(v, b)))
                                .ok()
                                .map(|result| format!("{result:?}")),
                        );
                    }
                    log
                };
                let mut hint = OrdinaryZeroHint::default();
                let log = if hinted {
                    exercise(&mut ctx.protected_work_run_with_hint(bound, Some(&mut hint)))
                } else if reuse {
                    exercise(&mut ctx.protected_work_run(bound))
                } else {
                    exercise(&mut |v, b| ctx.charge_protected_work(&bound, v, b))
                };
                let left = ctx.work.as_ref().unwrap();
                let outcome = (
                    log,
                    ctx.is_poisoned(),
                    left.visits_remaining,
                    left.bytes_remaining,
                    pool.used(),
                );
                drop(ctx);
                drop(pressure);
                assert_eq!(pool.used(), 0);
                (outcome, trace.into_inner())
            };
            let baseline = run(false, false);
            assert_eq!(run(true, false), baseline, "mode {mode}, poll {at}");
            assert_eq!(run(true, true), baseline, "hint mode {mode}, poll {at}");
        }
    }
}

#[test]
fn protected_charge_pool_hint_rechecks_live_capacity_and_pool_identity() {
    let large = MemoryBudget::new(64, 16).unwrap();
    let small = MemoryBudget::new(16, 4).unwrap();
    let mut hint = OrdinaryZeroHint::default();
    assert_eq!(hint.observed_changes(), None);
    drop(hint.borrow(&large).unwrap());
    let held = large.reserve(48, MemoryClass::Ordinary).unwrap();
    drop(hint.borrow(&large).unwrap());
    assert_eq!(hint.observed_changes(), Some(1));
    // A valid counter from another pool can be above this pool's limit.
    drop(hint.borrow(&small).unwrap());
    let pressure = large.reserve(1, MemoryClass::Recovery).unwrap();
    assert_eq!(
        hint.borrow(&large).unwrap_err(),
        large.borrow_ordinary_zero().unwrap_err()
    );
    assert_eq!(hint.observed_changes(), Some(2));
    drop(pressure);
    drop(hint.borrow(&large).unwrap());
    drop(held);
    drop(hint.borrow(&large).unwrap());
    assert_eq!(large.used(), 0);
    assert_eq!(small.used(), 0);
}

#[test]
fn protected_charge_run_revalidates_after_context_changes() {
    let pool = MemoryBudget::new(65536, 4096).unwrap();
    let mut q = io();
    let polls = Cell::new(0);
    let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
        polls.set(polls.get() + 1);
        false
    })
    .unwrap();
    let bound = floor(&ctx, 0);
    drop(ctx.protected_work_run(bound));
    assert_eq!(polls.get(), 0);
    ctx.protected_work_run(bound)(0, 0).unwrap();
    assert_eq!(polls.get(), 4);
    ctx.operation().unwrap();
    assert!(matches!(
        ctx.protected_work_run(bound)(0, 0),
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
            "protected operations"
        )))
    ));
    assert!(ctx.is_poisoned());
}

#[test]
fn protected_charge_sequence_matches_groups_across_frames() {
    fn frame<'io, C: FnMut() -> bool>(
        seq: &mut ProtectedWorkSequence<'_, 'io, C>,
        scoped: bool,
        bytes: usize,
    ) -> Result<impl Sized + use<'io, C>> {
        if scoped {
            Ok((Some(seq.charge_frame(bytes)?), None))
        } else {
            Ok((None, Some(seq.charge_and_reserve(bytes)?)))
        }
    }
    // Start with work or a frame, then keep the first frame live across
    // more work and a second reservation. Inject at every poll, including
    // the four exit polls where work or memory has already been spent.
    for first_frame in [false, true] {
        for ordinary in [0, 64] {
            let run = |reuse: bool, scoped: bool, at: usize, mode: u8| {
                let pool = MemoryBudget::new(65536, 4096).unwrap();
                let mut q = io();
                let trace = RefCell::new(Vec::new());
                let mut pressure = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 8, || {
                    let mut t = trace.borrow_mut();
                    t.push(pool.used());
                    if t.len() != at {
                        return false;
                    }
                    match mode {
                        0 => true,
                        1 => panic!("injected"),
                        _ => {
                            let take = 65536 - 4096 - pool.used() + 1;
                            pressure = Some(pool.reserve(take, MemoryClass::Recovery).unwrap());
                            false
                        }
                    }
                })
                .unwrap();
                let mut f = floor(&ctx, ordinary);
                f.visits -= 4;
                f.work_bytes -= 514;
                match mode {
                    3 => f.visits += 1,
                    4 => f.work_bytes += 1,
                    5 => f.operations += 1,
                    6 => std::mem::forget(ctx.cancelled.borrow()),
                    _ => {}
                }
                let result = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
                    if reuse {
                        let mut sequence = ctx.protected_work_sequence(f);
                        if !first_frame {
                            sequence.charge(1, 0)?;
                        }
                        let _outer = frame(&mut sequence, scoped, 512)?;
                        sequence.charge(0, 1)?;
                        let _inner = frame(&mut sequence, scoped, 0)?;
                        sequence.charge(1, 1)?;
                        if first_frame {
                            sequence.charge(1, 0)?;
                        }
                    } else {
                        if !first_frame {
                            ctx.charge_protected_work(&f, 1, 0)?;
                        }
                        let _outer = ctx.charge_and_reserve_protected_ordinary(&f, 512)?;
                        ctx.charge_protected_work(&f, 0, 1)?;
                        let _inner = ctx.charge_and_reserve_protected_ordinary(&f, 0)?;
                        ctx.charge_protected_work(&f, 1, 1)?;
                        if first_frame {
                            ctx.charge_protected_work(&f, 1, 0)?;
                        }
                    }
                    Ok(())
                }));
                let status = result.ok().map(|r| format!("{r:?}"));
                let w = ctx.work.as_ref().unwrap();
                let spent = (w.visits_remaining, w.bytes_remaining, ctx.is_poisoned());
                drop(ctx);
                drop(pressure);
                assert_eq!(pool.used(), 0);
                (status, spent, trace.into_inner())
            };
            let ok = run(false, false, 0, 0);
            assert_eq!(ok.0.as_deref(), Some("Ok(())"));
            assert_eq!(ok.2.len(), 28);
            assert_eq!(ok, run(true, false, 0, 0));
            assert_eq!(ok, run(true, true, 0, 0));
            for mode in 0..=6 {
                for at in if mode < 3 { 1..=28 } else { 0..=0 } {
                    let expected = run(false, false, at, mode);
                    for scoped in [false, true] {
                        assert_eq!(
                            run(true, scoped, at, mode),
                            expected,
                            "at={at}, mode={mode}, scoped={scoped}"
                        );
                    }
                }
            }
        }
    }
}

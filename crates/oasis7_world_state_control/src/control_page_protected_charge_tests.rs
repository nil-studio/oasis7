use super::*;

#[test]
fn protected_charge_matches_view_at_each_cancel_and_unwind_boundary() {
    for ordinary in [0, 64] {
        for fail_at in 0..=4 {
            for panic_at_failure in [false, true] {
                let run = |direct: bool| {
                    let pool = protected_pool();
                    let mut q = large_io();
                    let polls = Cell::new(0);
                    let trace = RefCell::new(Vec::new());
                    let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
                        polls.set(polls.get() + 1);
                        trace.borrow_mut().push(pool.used());
                        let fail = polls.get() == fail_at;
                        assert!(!(fail && panic_at_failure), "stop");
                        fail
                    })
                    .unwrap();
                    let mut bound = control_floor(&ctx, ordinary);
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
                    assert_eq!(left.visits_remaining, large_work().visits_remaining - spent);
                    assert_eq!(
                        left.bytes_remaining,
                        large_work().bytes_remaining - 2 * spent
                    );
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
        let pool = protected_pool();
        let mut q = large_io();
        let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || false).unwrap();
        let before = pool.used();
        let mut bound = control_floor(&ctx, 0);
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
        assert_eq!(left.visits_remaining, large_work().visits_remaining);
        assert_eq!(left.bytes_remaining, large_work().bytes_remaining);
        assert_eq!(pool.used(), before);
    }
}

#[test]
fn protected_charge_latches_missing_work_even_if_restored() {
    let pool = protected_pool();
    let mut q = large_io();
    let mut ctx =
        ControlPageContext::new(&pool, &mut q, large_work(), 8, || panic!("polled")).unwrap();
    let bound = control_floor(&ctx, 0);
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
        let pool = protected_pool();
        let mut q = large_io();
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
            polls.set(polls.get() + 1);
            polls.get() == 12
        })
        .unwrap();
        let before = pool.used();
        let mut bound = control_floor(&ctx, 0);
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
            let pool = protected_pool();
            let mut q = large_io();
            let polls = Cell::new(0);
            let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
                polls.set(polls.get() + 1);
                false
            })
            .unwrap();
            let mut bound = control_floor(&ctx, 0);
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
                let pool = protected_pool();
                let mut q = large_io();
                let flag = AtomicBool::new(false);
                let polls = Cell::new(0);
                let mut held = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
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
                let mut bound = control_floor(&ctx, 0);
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
                assert_eq!(left.visits_remaining, large_work().visits_remaining - spent);
                assert_eq!(
                    left.bytes_remaining,
                    large_work().bytes_remaining - 2 * spent
                );
                drop(ctx);
                drop(held);
                assert_eq!(pool.used(), 0);
                format!("{result:?}")
            };
            assert_eq!(run(false), run(true), "poll {at}, cancel {cancel}");
        }
    }
}

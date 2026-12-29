use super::*;

#[test]
fn protected_charge_and_reserve_matches_split_at_every_boundary() {
    for ordinary in [0, 64] {
        for bytes in [0, 512] {
            for fail_at in 0..=8 {
                for unwind in [false, true] {
                    let run = |paired: bool| {
                        let pool = protected_pool();
                        let mut q = large_io();
                        let trace = RefCell::new(Vec::new());
                        let mut ctx =
                            ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
                                let mut polls = trace.borrow_mut();
                                polls.push(pool.used());
                                let failed = polls.len() == fail_at;
                                assert!(!(failed && unwind), "cancel callback");
                                failed
                            })
                            .unwrap();
                        let mut bound = control_floor(&ctx, ordinary);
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
                        assert_eq!(left.visits_remaining, large_work().visits_remaining - spent);
                        assert_eq!(
                            left.bytes_remaining,
                            large_work().bytes_remaining - spent * bytes as u64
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
                let pool = protected_pool();
                let mut q = large_io();
                let polls = Cell::new(0);
                let mut recovery = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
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
                let mut bound = control_floor(&ctx, 0);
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
                assert_eq!(left.visits_remaining, large_work().visits_remaining - spent);
                assert_eq!(
                    left.bytes_remaining,
                    large_work().bytes_remaining - spent * 512
                );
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
                let pool = protected_pool();
                let mut q = large_io();
                let trace = RefCell::new(Vec::new());
                let mut pressure = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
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
                let mut bound = control_floor(&ctx, ordinary);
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
    let pool = protected_pool();
    let mut q = large_io();
    let polls = Cell::new(0);
    let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
        polls.set(polls.get() + 1);
        false
    })
    .unwrap();
    let bound = control_floor(&ctx, 0);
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
                let pool = protected_pool();
                let mut q = large_io();
                let trace = RefCell::new(Vec::new());
                let mut pressure = None;
                let mut ctx = ControlPageContext::new(&pool, &mut q, large_work(), 8, || {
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
                let mut f = control_floor(&ctx, ordinary);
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

use super::*;
use std::cell::Cell;

const LARGE: usize = 512 << 10;

fn fixture(size: usize) -> World {
    let mut value = world();
    value
        .state
        .module_states
        .insert("qualification".into(), vec![255; size]);
    value
}

// The cancellation counter is armed only after prepare and the real seal.
// Neither the context nor its work budget is replaced between these steps.
fn qualify(size: usize, bytes: u64, cancel_after: usize) -> (usize, Option<ControlPageError>) {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let initial = fixture(size);
    let before = initial.snapshot();
    let mut cold = owner(initial, &p);
    let roots_before = cold.roots().clone();
    let base = parent(roots_before.clone());
    let tick = base.roots.simulation_tick;
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [91; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut allowance = work();
    allowance.bytes_remaining = bytes;
    let armed = Cell::new(false);
    let checks = Cell::new(0);
    let mut ctx = ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, || {
        if !armed.get() {
            return false;
        }
        checks.set(checks.get() + 1);
        checks.get() > cancel_after
    })
    .unwrap();
    let params = serde_json::Value::Null;
    let origin = EffectOrigin::Plan {
        name: "qualification".into(),
    };
    let prepared = cold
        .prepare_effects(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            [PagedEffectRequest::Emit {
                kind: "allowed",
                params: &params,
                cap_ref: "cap",
                origin: &origin,
            }],
            1 << 20,
        )
        .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
    armed.set(true);
    let result = prepared.qualify(
        sealed.binding(),
        &sealed.transition().record.after,
        &mut ctx,
    );
    let error = match result {
        Ok(ready) => {
            assert!(!ctx.is_poisoned());
            // Qualification is not installation, even on the success path.
            drop(ready);
            None
        }
        Err(error) => {
            assert!(ctx.is_poisoned());
            Some(match error {
                PagedActionError::Page(error)
                | PagedActionError::Effects(PagedEffectFailure(StageError::Control(error))) => {
                    error
                }
                other => panic!("expected original typed work/cancel cause: {other:?}"),
            })
        }
    };
    assert_eq!(cold.state().world.snapshot(), before);
    assert_eq!(cold.roots(), &roots_before);
    let count = checks.get();
    drop(ctx);
    drop(sealed);
    drop(guard);
    drop(tx);
    drop(cold);
    drop(p);
    assert_eq!(memory.used(), 0);
    (count, error)
}

#[test]
fn qualification_debits_large_state_on_the_same_prepare_budget() {
    assert!(qualify(0, 1 << 20, usize::MAX).1.is_none());
    assert!(matches!(
        qualify(LARGE, 1 << 20, usize::MAX).1,
        Some(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(_)
        ))
    ));
}

#[test]
fn qualification_cancellation_observes_the_large_state_walk() {
    let (small_checks, error) = qualify(0, 64 << 30, usize::MAX);
    assert!(error.is_none());
    assert!(small_checks > 0);
    assert!(
        small_checks < LARGE,
        "cancel during the additional scalar walk"
    );
    assert!(matches!(
        qualify(LARGE, 64 << 30, small_checks).1,
        Some(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
        ))
    ));
}

#[test]
fn qualification_with_sufficient_work_keeps_the_original_hot_root() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut hot = fixture(LARGE);
    let mut cold = owner(fixture(LARGE), &p);
    assert_eq!(cold.state().world.snapshot(), hot.snapshot());
    let params = serde_json::Value::Null;
    let origin = EffectOrigin::Plan {
        name: "qualification".into(),
    };
    hot.emit_effect("allowed", params.clone(), "cap", origin.clone())
        .unwrap();
    let output = apply(
        &mut cold,
        &p,
        [PagedEffectRequest::Emit {
            kind: "allowed",
            params: &params,
            cap_ref: "cap",
            origin: &origin,
        }],
    );
    assert_eq!(
        cold.state().world.current_state_root_hash().unwrap(),
        hot.current_state_root_hash().unwrap()
    );
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let snapshot = cold.snapshot(&mut ctx, 16 << 20).unwrap();
    assert_eq!(&*snapshot, &hot.snapshot());
    let commitment = cold.commitment_envelope_v2(&mut ctx, 16 << 20).unwrap();
    assert_eq!(
        commitment,
        WorldCommitmentEnvelope::v2_from_snapshot(&hot.snapshot()).unwrap()
    );
    drop(snapshot);
    drop(ctx);
    drop(output);
    drop(cold);
    drop(p);
    assert_eq!(memory.used(), 0);
}

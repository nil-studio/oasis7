use super::*;
use std::cell::Cell;

fn other_certificate(seed: u8) -> SessionDelegationCert {
    let key = SigningKey::from_bytes(&[seed; 32]);
    let mut certificate = certificate(0);
    certificate.actor_id = key.verifying_key().to_bytes();
    certificate.sign(&key).unwrap();
    certificate
}

fn paid_install<C: FnMut() -> bool>(
    registry: &SessionDelegationRegistry,
    originals: &[SessionAuthorityOriginal<'_>],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<PreparedSessionRegistryInstall>, ControlPageError> {
    let mut steps = Vec::new();
    for &original in originals {
        let prior: Vec<_> = steps.iter().collect();
        let step = ctx
            .prepare_stage_s1_authority_step(
                SessionAuthorityPrefix {
                    spends: &[],
                    registry,
                    earlier: &prior,
                    world: WORLD,
                    host_tick: TICK,
                },
                original,
                LIMIT,
            )
            .unwrap();
        steps.push(step);
    }
    let prior: Vec<_> = steps.iter().collect();
    ctx.prepare_stage_s1_session_install(
        SessionAuthorityPrefix {
            spends: &[],
            registry,
            earlier: &prior,
            world: WORLD,
            host_tick: TICK,
        },
        maximum,
    )
}

#[test]
fn prepared_install_moves_existing_rows_and_history_into_the_native_slots() {
    let first = certificate(0);
    let untouched = other_certificate(11);
    let inserted = other_certificate(19);
    let inserted_bytes = inserted.encode();
    let mut held = SessionDelegationRegistry::default();
    held.register(WORLD, &untouched.encode(), 1).unwrap();
    held.register(WORLD, &first.encode(), 1).unwrap();
    held.revoke(WORLD, &revocation(0, 1).encode()).unwrap();
    held.register(WORLD, &certificate(1).encode(), 2).unwrap();
    held.spend(first.actor_id, 1, 0, 13).unwrap();
    let untouched_bytes = held
        .row(untouched.actor_id)
        .unwrap()
        .certificate_bytes
        .as_ptr();
    let touched = held.row(first.actor_id).unwrap();
    let touched_certificate = touched.certificate_bytes.as_ptr();
    let retained_proof = touched.revocation_history[&1].original_bytes.as_ptr();
    let next_revoke = revocation(1, 2).encode();
    let originals = [
        SessionAuthorityOriginal::Register(&inserted_bytes),
        SessionAuthorityOriginal::Revoke(&next_revoke),
    ];
    let mut expected = held.clone();
    expected.register(WORLD, &inserted_bytes, TICK).unwrap();
    expected.revoke(WORLD, &next_revoke).unwrap();
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let cancelled = Cell::new(false);
    let mut ctx =
        ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || cancelled.get()).unwrap();
    let baseline = pool.used();
    let before = held.clone();
    let prepared = paid_install(&held, &originals, LIMIT, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(held, before);
    drop(prepared.bind(&mut held, &mut ctx).unwrap());
    assert_eq!(held, before);
    assert_eq!(pool.used(), baseline);

    let prepared = paid_install(&held, &originals, LIMIT, &mut ctx)
        .unwrap()
        .unwrap();
    let ready = prepared.bind(&mut held, &mut ctx).unwrap();
    // The mutation cannot ask this pool for allocation or run another metered gate.
    let hold = pool
        .reserve(LIMIT - pool.used(), MemoryClass::Ordinary)
        .unwrap();
    cancelled.set(true);
    let allocations = ready.install();
    assert_eq!(held, expected);
    assert_eq!(
        held.row(untouched.actor_id)
            .unwrap()
            .certificate_bytes
            .as_ptr(),
        untouched_bytes
    );
    let touched = held.row(first.actor_id).unwrap();
    assert_eq!(touched.certificate_bytes.as_ptr(), touched_certificate);
    assert_eq!(
        touched.revocation_history[&1].original_bytes.as_ptr(),
        retained_proof
    );
    assert_eq!(touched.cumulative_quota_spend, 13);
    assert!(allocations.outer.is_some());
    let touched_fees = allocations
        .actors
        .iter()
        .find(|row| row.actor == first.actor_id)
        .unwrap();
    assert!(touched_fees.certificate.is_none());
    assert_eq!(
        touched_fees.last_revocation.as_ref().unwrap().bytes(),
        next_revoke.len()
    );
    let history = touched_fees.history.as_ref().unwrap();
    assert_eq!(history.proofs.len(), 1);
    assert_eq!(history.proofs[0].nonce, 2);
    assert!(!history.proofs[0].replaces_existing);
    assert_eq!(history.proofs[0].bytes.bytes(), next_revoke.len());
    let inserted_fees = allocations
        .actors
        .iter()
        .find(|row| row.actor == inserted.actor_id)
        .unwrap();
    assert_eq!(
        inserted_fees.certificate.as_ref().unwrap().bytes(),
        inserted_bytes.len()
    );
    assert!(inserted_fees.history.is_none());
    drop(hold);
    drop(held);
    drop(allocations);
    assert_eq!(pool.used(), baseline);
}

#[test]
fn prepared_install_backfills_verified_last_only_history_on_existing_row() {
    let first = certificate(0);
    let mut held = SessionDelegationRegistry::default();
    held.register(WORLD, &first.encode(), 1).unwrap();
    let recovery = revocation(0, 7).encode();
    held.revoke(WORLD, &recovery).unwrap();
    held.rows
        .get_mut(&hex::encode(first.actor_id))
        .unwrap()
        .revocation_history
        .clear();
    held.register(WORLD, &certificate(1).encode(), 2).unwrap();
    held.validate(WORLD).unwrap();
    let current = revocation(1, 8).encode();
    let rekey = certificate(2).encode();
    let originals = [
        SessionAuthorityOriginal::Revoke(&current),
        SessionAuthorityOriginal::Register(&rekey),
        SessionAuthorityOriginal::Revoke(&recovery),
    ];
    let mut expected = held.clone();
    expected.revoke(WORLD, &current).unwrap();
    expected.register(WORLD, &rekey, TICK).unwrap();
    assert!(expected.revoke(WORLD, &recovery).unwrap().repeated);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
    let prepared = paid_install(&held, &originals, LIMIT, &mut ctx)
        .unwrap()
        .unwrap();
    let allocation = prepared.bind(&mut held, &mut ctx).unwrap().install();
    assert_eq!(held, expected);
    assert!(allocation.outer.is_none());
    assert_eq!(allocation.actors.len(), 1);
    let history = allocation.actors[0].history.as_ref().unwrap();
    assert!(history.proofs.iter().map(|proof| proof.nonce).eq([7, 8]));
    assert!(history.proofs.iter().all(|proof| !proof.replaces_existing));
    assert_eq!(
        held.row(first.actor_id).unwrap().revocation_history[&7].original_bytes,
        recovery
    );
    drop(held);
    drop(allocation);
}

#[test]
fn stale_wrong_registry_foreign_pool_and_cancelled_bind_leave_state_and_budget_intact() {
    for mode in 0..4 {
        let initial = certificate(0);
        let mut registry = SessionDelegationRegistry::default();
        registry.register(WORLD, &initial.encode(), 1).unwrap();
        let mut other = registry.clone();
        let rekey = certificate(1).encode();
        let originals = [SessionAuthorityOriginal::Register(&rekey)];
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let cancelled = Cell::new(false);
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || cancelled.get())
                .unwrap();
        let baseline = pool.used();
        let prepared = paid_install(&registry, &originals, LIMIT, &mut ctx)
            .unwrap()
            .unwrap();
        if mode == 0 {
            registry.spend(initial.actor_id, 0, 0, 3).unwrap();
        }
        let expected = registry.clone();
        let result = match mode {
            0 => prepared.bind(&mut registry, &mut ctx).map(|_| ()),
            1 => prepared.bind(&mut other, &mut ctx).map(|_| ()),
            2 => {
                let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
                let mut quota = io();
                let mut foreign =
                    ControlPageContext::new(&foreign, &mut quota, work(), 1 << 18, || false)
                        .unwrap();
                prepared.bind(&mut registry, &mut foreign).map(|_| ())
            }
            3 => {
                cancelled.set(true);
                prepared.bind(&mut registry, &mut ctx).map(|_| ())
            }
            _ => unreachable!(),
        };
        if mode == 3 {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Cancelled))
            ));
        } else {
            assert!(matches!(
                result,
                Err(ControlPageError::Invalid(
                    "Stage S1 session installation source"
                ))
            ));
        }
        assert_eq!(registry, expected);
        assert_eq!(pool.used(), baseline);
    }
}

#[test]
fn install_uses_exact_candidate_backing_and_never_prepares_repeated_only_updates() {
    let initial = certificate(0).encode();
    let registry = SessionDelegationRegistry::default();
    let attempt = |maximum| {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
        let baseline = pool.used();
        let result = paid_install(
            &registry,
            &[SessionAuthorityOriginal::Register(&initial)],
            maximum,
            &mut ctx,
        )
        .map(|candidate| candidate.is_some());
        assert!(registry.is_empty());
        assert_eq!(pool.used(), baseline);
        result
    };
    let mut low = 0;
    let mut high = 32 << 10;
    while high - low > 1 {
        let middle = (low + high) / 2;
        if attempt(middle).is_ok() {
            high = middle;
        } else {
            low = middle;
        }
    }
    assert!(attempt(high).unwrap());
    assert!(matches!(
        attempt(high - 1),
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_)))
    ));

    let mut registry = SessionDelegationRegistry::default();
    registry.register(WORLD, &initial, 1).unwrap();
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
    let baseline = pool.used();
    assert!(
        paid_install(
            &registry,
            &[SessionAuthorityOriginal::Register(&initial)],
            0,
            &mut ctx
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(pool.used(), baseline);
}

#[test]
fn ordered_business_debits_install_without_new_authority_and_reject_stale_balances() {
    let cert = certificate(0);
    let mut registry = SessionDelegationRegistry::default();
    registry.register(WORLD, &cert.encode(), 1).unwrap();
    registry.spend(cert.actor_id, 0, 0, 3).unwrap();
    let retained = registry.clone();
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let charge = |before, amount| SessionQuotaSpend {
        actor: cert.actor_id,
        epoch: 0,
        before,
        amount,
    };
    for invalid in [
        charge(3, 1),
        charge(10, 11),
        charge(10, u64::MAX),
        SessionQuotaSpend {
            epoch: 1,
            ..charge(10, 1)
        },
    ] {
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
        let prefix = SessionAuthorityPrefix {
            registry: &registry,
            earlier: &[],
            spends: &[charge(3, 7), invalid],
            world: WORLD,
            host_tick: TICK,
        };
        assert!(ctx.prepare_stage_s1_session_install(prefix, LIMIT).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(registry, retained);
    }
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
    let spends = [charge(3, 7), charge(10, 10)];
    let prefix = || SessionAuthorityPrefix {
        registry: &registry,
        earlier: &[],
        spends: &spends,
        world: WORLD,
        host_tick: TICK,
    };
    assert_eq!(
        ctx.read_stage_s1_session_authority(prefix(), cert.actor_id)
            .unwrap()
            .unwrap()
            .cumulative_quota_spend,
        20
    );
    let prepared = ctx
        .prepare_stage_s1_session_install(prefix(), LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(registry, retained);
    let ready = prepared.bind(&mut registry, &mut ctx).unwrap();
    let _allocations = ready.install();
    let mut native = retained;
    native.spend(cert.actor_id, 0, 3, 10).unwrap();
    native.spend(cert.actor_id, 0, 10, 20).unwrap();
    assert_eq!(registry, native);
}

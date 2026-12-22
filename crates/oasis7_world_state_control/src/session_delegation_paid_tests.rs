use super::*;
use ed25519_dalek::SigningKey;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::{memory_budget::MemoryBudget, orthogonal_intent::SCOPE_GAMEPLAY};
use oasis7_wasm_abi::CanonicalCborWorkV1;

#[path = "session_delegation_install_tests.rs"]
mod install_tests;

const WORLD: [u8; 16] = [6; 16];
const TICK: u64 = 9;
const LIMIT: usize = 1 << 20;

fn certificate(epoch: u32) -> SessionDelegationCert {
    let master = SigningKey::from_bytes(&[7; 32]);
    let mut cert = SessionDelegationCert {
        world_id: WORLD,
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes(),
        session_epoch: epoch,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 20,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    cert
}

fn revocation(epoch: u32, nonce: u64) -> SessionRevocation {
    let master = SigningKey::from_bytes(&[7; 32]);
    let mut revocation = SessionRevocation {
        world_id: WORLD,
        actor_id: master.verifying_key().to_bytes(),
        revoked_epoch: epoch,
        revocation_nonce: nonce,
        signature: [0; 64],
    };
    revocation.sign(&master).unwrap();
    revocation
}

fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1 << 16,
        read_bytes_remaining: 1 << 24,
        write_bytes_remaining: 1 << 24,
    }
}

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1 << 24,
        bytes_remaining: 1 << 24,
        max_depth: 32,
        max_map_keys: 1024,
        max_key_bytes: 256,
    }
}

fn parity(
    registry: &SessionDelegationRegistry,
    original: SessionAuthorityOriginal<'_>,
    paid: &PaidSessionAuthorityStep<'_>,
    expected: AuthorityOutcome,
) {
    let (tag, bytes) = original.parts();
    assert_eq!(paid.outcome, expected);
    assert_eq!(paid.original_digest, *blake3::hash(bytes).as_bytes());
    let native = registry.row(expected.actor).unwrap();
    match &paid.change {
        SessionAuthorityChange::AlreadyAccepted => assert!(expected.repeated),
        SessionAuthorityChange::Register {
            certificate_bytes,
            registered_at_tick,
            active_epoch,
        } => {
            assert!(!expected.repeated);
            assert_eq!(tag, 1);
            assert_eq!(bytes, certificate_bytes.as_slice());
            assert_eq!(native.certificate_bytes, *certificate_bytes);
            assert_eq!(native.registered_at_tick, *registered_at_tick);
            assert_eq!(native.active_epoch, *active_epoch);
            assert!(native.active);
            assert_eq!(native.cumulative_quota_spend, 0);
        }
        SessionAuthorityChange::Revoke {
            nonce,
            record,
            recover_legacy,
        } => {
            assert!(!expected.repeated);
            assert_eq!(tag, 2);
            assert_eq!(bytes, record.original_bytes.as_slice());
            assert_eq!(native.revocation_history[nonce], *record);
            assert_eq!(native.last_revocation_bytes, record.original_bytes);
            assert_eq!(native.active_epoch, record.result_epoch);
            assert!(!native.active);
            if let Some((old_nonce, old)) = recover_legacy {
                assert_eq!(native.revocation_history[old_nonce], *old);
            }
        }
    }
}

#[test]
fn ordered_originals_match_native_fresh_and_repeated_authority() {
    let base = SessionDelegationRegistry::default();
    let mut native = base.clone();
    let first = certificate(0).encode();
    let first_revoke = revocation(0, 1).encode();
    let second = certificate(1).encode();
    let second_revoke = revocation(1, 2).encode();
    let originals = [
        SessionAuthorityOriginal::Register(&first),
        SessionAuthorityOriginal::Revoke(&first_revoke),
        SessionAuthorityOriginal::Register(&first),
        SessionAuthorityOriginal::Register(&second),
        SessionAuthorityOriginal::Revoke(&second_revoke),
        SessionAuthorityOriginal::Revoke(&first_revoke),
    ];
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
    let baseline = pool.used();
    let mut steps = Vec::new();
    for original in originals {
        let earlier: Vec<_> = steps.iter().collect();
        let paid = ctx
            .prepare_stage_s1_authority_step(
                SessionAuthorityPrefix {
                    spends: &[],
                    registry: &base,
                    earlier: &earlier,
                    world: WORLD,
                    host_tick: TICK,
                },
                original,
                LIMIT,
            )
            .unwrap();
        let expected = match original {
            SessionAuthorityOriginal::Register(bytes) => native.register(WORLD, bytes, TICK),
            SessionAuthorityOriginal::Revoke(bytes) => native.revoke(WORLD, bytes),
        }
        .unwrap();
        parity(&native, original, &paid, expected);
        steps.push(paid);
        let earlier: Vec<_> = steps.iter().collect();
        let latest = ctx
            .read_stage_s1_session_authority(
                SessionAuthorityPrefix {
                    spends: &[],
                    registry: &base,
                    earlier: &earlier,
                    world: WORLD,
                    host_tick: TICK,
                },
                expected.actor,
            )
            .unwrap()
            .unwrap();
        let row = native.row(expected.actor).unwrap();
        assert_eq!(latest.certificate_bytes, row.certificate_bytes.as_slice());
        assert_eq!(latest.active_epoch, row.active_epoch);
        assert_eq!(latest.active, row.active);
        assert_eq!(latest.registered_at_tick, row.registered_at_tick);
        assert_eq!(latest.cumulative_quota_spend, row.cumulative_quota_spend);
        assert_eq!(latest.last_revocation_nonce, row.last_revocation_nonce);
    }
    assert!(base.is_empty());
    // The same charged object cannot be passed as the beginning of a
    // different trajectory after its preceding operation is omitted.
    assert!(matches!(
        ctx.prepare_stage_s1_authority_step(
            SessionAuthorityPrefix {
                spends: &[],
                registry: &base,
                earlier: &[&steps[1]],
                world: WORLD,
                host_tick: TICK
            },
            SessionAuthorityOriginal::Register(&first),
            LIMIT,
        ),
        Err(SessionAuthorityError::Control(ControlPageError::Invalid(
            "ordered session authority prefix source"
        )))
    ));
    drop(steps);
    assert_eq!(pool.used(), baseline);
}

#[test]
fn ordered_prefix_recovers_only_the_legacy_original_before_overwriting_it() {
    let first = certificate(0);
    let mut state = SessionDelegationRegistry::default();
    state.register(WORLD, &first.encode(), 1).unwrap();
    let first_revoke = revocation(0, 7).encode();
    state.revoke(WORLD, &first_revoke).unwrap();
    let key = hex::encode(first.actor_id);
    state.rows.get_mut(&key).unwrap().revocation_history.clear();
    state.register(WORLD, &certificate(1).encode(), 2).unwrap();
    state.spend(first.actor_id, 1, 0, 9).unwrap();
    let second_revoke = revocation(1, 8).encode();
    let mut native = state.clone();

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
    let empty = SessionAuthorityPrefix {
        spends: &[],
        registry: &state,
        earlier: &[],
        world: WORLD,
        host_tick: TICK,
    };
    let fresh = SessionAuthorityOriginal::Revoke(&second_revoke);
    let paid = ctx
        .prepare_stage_s1_authority_step(empty, fresh, LIMIT)
        .unwrap();
    let expected = native.revoke(WORLD, &second_revoke).unwrap();
    parity(&native, fresh, &paid, expected);
    let SessionAuthorityChange::Revoke {
        recover_legacy: Some((7, legacy)),
        ..
    } = &paid.change
    else {
        panic!("authenticated legacy record");
    };
    assert_eq!(legacy.original_bytes, first_revoke);
    assert!(state.rows[&key].revocation_history.is_empty());

    let earlier = [&paid];
    let retry = SessionAuthorityOriginal::Revoke(&first_revoke);
    let plan = ctx
        .prepare_stage_s1_authority_step(
            SessionAuthorityPrefix {
                spends: &[],
                registry: &state,
                earlier: &earlier,
                world: WORLD,
                host_tick: TICK,
            },
            retry,
            LIMIT,
        )
        .unwrap();
    assert_eq!(plan.outcome, native.revoke(WORLD, &first_revoke).unwrap());
    assert!(matches!(
        plan.change,
        SessionAuthorityChange::AlreadyAccepted
    ));
    let prior = [&paid, &plan];
    let latest = ctx
        .read_stage_s1_session_authority(
            SessionAuthorityPrefix {
                spends: &[],
                registry: &state,
                earlier: &prior,
                world: WORLD,
                host_tick: TICK,
            },
            first.actor_id,
        )
        .unwrap()
        .unwrap();
    assert!(!latest.active);
    assert_eq!(latest.active_epoch, 2);
    assert_eq!(latest.cumulative_quota_spend, 9);
}

#[test]
fn rejected_or_unfunded_original_does_not_retain_a_change() {
    let registry = SessionDelegationRegistry::default();
    let registration = certificate(0).encode();
    let make_prefix = |world| SessionAuthorityPrefix {
        spends: &[],
        registry: &registry,
        earlier: &[],
        world,
        host_tick: TICK,
    };
    let original = SessionAuthorityOriginal::Register(&registration);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || false).unwrap();
    let baseline = pool.used();
    let mut tampered = registration.clone();
    let last = tampered.last_mut().unwrap();
    *last ^= 1;
    assert!(matches!(
        ctx.prepare_stage_s1_authority_step(
            make_prefix(WORLD),
            SessionAuthorityOriginal::Register(&tampered),
            LIMIT
        ),
        Err(SessionAuthorityError::Rule(
            "session certificate signature/time"
        ))
    ));
    assert!(matches!(
        ctx.prepare_stage_s1_authority_step(make_prefix([0; 16]), original, LIMIT),
        Err(SessionAuthorityError::Rule("session world/scope"))
    ));
    assert!(matches!(
        ctx.prepare_stage_s1_authority_step(make_prefix(WORLD), original, 1),
        Err(SessionAuthorityError::Control(_))
    ));
    assert_eq!(pool.used(), baseline);
    drop(ctx);
    let mut quota = io();
    let mut cancelled =
        ControlPageContext::new(&pool, &mut quota, work(), 1 << 18, || true).unwrap();
    assert!(matches!(
        cancelled.prepare_stage_s1_authority_step(make_prefix(WORLD), original, LIMIT),
        Err(SessionAuthorityError::Control(_))
    ));
    drop(cancelled);
    assert_eq!(pool.used(), 0);
    assert!(registry.is_empty());
}

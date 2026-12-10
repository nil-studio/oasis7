use super::super::build_factory::tests::with_frame;
use super::*;
use crate::world::{participant_tests, session_delegation};
use ed25519_dalek::SigningKey;
use oasis7_proto::orthogonal_intent::{BlobRefList, SCOPE_GAMEPLAY};
use oasis7_world_state::control_page_cbor::{
    StageS1OriginalExpectation, StageS1OriginalLimits, StageS1OriginalWrite,
};
use std::cell::Cell;

#[path = "paged_tick_stage_s1_session_owner_tests.rs"]
mod session_owner_tests;

const LIMIT: usize = 1 << 20;
const COMMIT: u64 = 7;

fn base() -> World {
    let mut world = participant_tests::fixture();
    world
        .install_private_participant_fixture_policy(participant_tests::policy())
        .unwrap();
    let (owner, admission) = participant_tests::request("session-owner", "session-register");
    world
        .apply_participant_registration(&owner, &admission, "main", 0)
        .unwrap();
    world
}

fn certificate(world: &World, seed: u8, epoch: u32) -> SessionDelegationCert {
    let master = SigningKey::from_bytes(&[seed; 32]);
    let mut value = SessionDelegationCert {
        world_id: session_delegation::wire_id(world).unwrap(),
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[90; 32]).verifying_key().to_bytes(),
        session_epoch: epoch,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 10,
        master_signature: [0; 64],
    };
    value.sign(&master).unwrap();
    value
}

fn revoke(first: &SessionDelegationCert) -> Vec<u8> {
    let mut revocation = SessionRevocation {
        world_id: first.world_id,
        actor_id: first.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revocation.sign(&SigningKey::from_bytes(&[72; 32])).unwrap();
    revocation.encode().to_vec()
}

#[test]
fn signed_prefix_matches_native_original_journal_receipts_and_latest_authority() {
    let source = base();
    let first = certificate(&source, 72, 0);
    let second = certificate(&source, 72, 1);
    let register_first = first.encode();
    let revoke_first = revoke(&first);
    let register_second = second.encode();
    let originals = [
        SessionAuthorityOriginal::Register(&register_first),
        SessionAuthorityOriginal::Revoke(&revoke_first),
        SessionAuthorityOriginal::Register(&register_second),
    ];
    let mut native = source.clone();
    with_frame(
        source,
        || false,
        |frame, memory| {
            native.state.time = frame.clock.time();
            native
                .append_capability_authorization_event_batch(vec![
                    CapabilityAuthorizationEvent::SessionDelegationRegistered {
                        certificate_bytes: register_first.clone(),
                        host_tick: COMMIT,
                    },
                    CapabilityAuthorizationEvent::SessionDelegationRevoked {
                        revocation_bytes: revoke_first.clone(),
                        host_tick: COMMIT,
                    },
                    CapabilityAuthorizationEvent::SessionDelegationRegistered {
                        certificate_bytes: register_second.clone(),
                        host_tick: COMMIT,
                    },
                ])
                .unwrap();
            frame
                .contribute_stage_s1_authority_prefix(COMMIT, &originals, LIMIT)
                .unwrap();
            let stage = frame.commands.stage.as_ref().unwrap();
            let journal: Vec<_> = stage.retained_event_prefix().unwrap().collect();
            let actual = &journal[journal.len() - originals.len()..];
            let expected = &native.journal.events[native.journal.events.len() - originals.len()..];
            for (event, expected) in actual.iter().zip(expected) {
                assert_eq!(*event, expected);
                assert!(event.caused_by.is_none());
                assert_eq!(event.time, native.state.time);
            }
            let prepared = frame.stage_s1_prepared_authority().unwrap();
            for (index, (original, operation)) in prepared.originals().enumerate() {
                let (register, bytes) = match original {
                    SessionAuthorityOriginal::Register(bytes) => (true, bytes),
                    SessionAuthorityOriginal::Revoke(bytes) => (false, bytes),
                };
                let expected_original: &[u8] =
                    [&register_first, &revoke_first, &register_second][index];
                assert_eq!(bytes, expected_original);
                assert_eq!(operation.ordinal, index as u32);
                assert_eq!(operation.event_range, index..index + 1);
                assert_eq!(operation.register, register);
                assert_eq!(operation.original_digest, *blake3::hash(bytes).as_bytes());
                assert_eq!(operation.original_epoch, [0, 0, 1][index]);
                assert_eq!(operation.sequence_or_nonce, [0, 1, 1][index]);
                assert_eq!(operation.receipt.session_epoch, [0, 1, 1][index]);
                assert_eq!(operation.receipt.actor_pubkey, first.actor_id);
                assert_eq!(operation.receipt.commit_tick.get(), COMMIT);
                assert!(!operation.receipt.repeated);
                frame
                    .contribute(|ctx| {
                        let native_hash = ctx.canonical_sha256(&expected[index])?;
                        assert_eq!(hex::encode(operation.receipt.receipt_hash), *native_hash);
                        Ok(())
                    })
                    .unwrap();
            }
            let owner_root = &frame.stage_s1_parent_roots;
            // This fixture retains all three new events. The output is tied
            // to those events' offsets from the first staged authority event.
            let events: Vec<WorldEvent> = actual.iter().map(|event| (**event).clone()).collect();
            let identity = StageS1OriginalExpectation {
                tick: COMMIT,
                leader_epoch: 1,
                parent_ledger: [5; 32],
            };
            let limits = StageS1OriginalLimits {
                payload_bytes: LIMIT,
                metadata_bytes: LIMIT,
                event_bytes: LIMIT,
            };
            frame
                .contribute(|ctx| {
                    let required = originals.len() * size_of::<StageS1OriginalOperation>()
                        + register_first.len()
                        + revoke_first.len()
                        + register_second.len();
                    let operations = prepared.prepare_wal_operations(required, ctx)?;
                    assert_eq!(operations.reserved_bytes(), required);
                    assert!(operations.uses_budget(memory));
                    assert_eq!(operations.len(), originals.len());
                    for (index, operation) in operations.iter().enumerate() {
                        let staged = &prepared.operations[index];
                        assert_eq!(
                            operation.original.as_slice(),
                            [&register_first[..], &revoke_first[..], &register_second[..]][index]
                        );
                        assert_eq!(operation.actor, first.actor_id);
                        assert_eq!(operation.epoch, [0, 0, 1][index]);
                        assert_eq!(operation.sequence, [0, 1, 1][index]);
                        assert_eq!(operation.ordinal, index as u32);
                        assert_eq!(
                            (operation.event_start, operation.event_end),
                            (index, index + 1)
                        );
                        assert_eq!(operation.digest, staged.original_digest);
                        assert_eq!(operation.spend, 0);
                        let receipt = match (&operation.kind, &operation.receipt, index) {
                            (
                                StageS1OriginalKind::Register,
                                StageS1OriginalReceipt::Register(receipt),
                                0 | 2,
                            )
                            | (
                                StageS1OriginalKind::Revoke,
                                StageS1OriginalReceipt::Revoke(receipt),
                                1,
                            ) => receipt,
                            _ => panic!("authority original kind or ordinal changed"),
                        };
                        assert_eq!(receipt, &staged.receipt);
                    }

                    // The validator checks original/receipt/event identity.
                    // Keep the retained RootSet as a codec fixture, not an
                    // asserted post-transaction root or a durability witness.
                    let fixture_roots = owner_root.canonical_bytes().unwrap();
                    let image = ctx
                        .encode_stage_s1_original_record(
                            &StageS1OriginalWrite {
                                identity,
                                deterministic_time_ms: COMMIT * 1000,
                                parent_roots: &fixture_roots,
                                next_roots: &fixture_roots,
                                state_root: "fixture state root",
                                authorization_root: "fixture authorization root",
                                receipts_root: "fixture receipts root",
                                operations: operations.as_slice(),
                                events: &events,
                                tail: events.len()..events.len(),
                                consumed: &BlobRefList::default(),
                            },
                            limits,
                        )
                        .unwrap();
                    let original = ctx
                        .decode_stage_s1_original_record(image.payload(), identity, limits)
                        .unwrap();
                    ctx.check_stage_s1_original_authority_events(&original, first.world_id)
                        .unwrap();
                    Ok(())
                })
                .unwrap();
            frame
                .with_stage_s1_session_authority(COMMIT, first.actor_id, |row| {
                    let row = row.unwrap();
                    let expected = native
                        .capability_revocation_state
                        .session_delegations
                        .row(first.actor_id)
                        .unwrap();
                    assert_eq!(row.certificate_bytes, expected.certificate_bytes.as_slice());
                    assert_eq!(row.active_epoch, expected.active_epoch);
                    assert_eq!(row.active, expected.active);
                    assert_eq!(row.last_revocation_nonce, expected.last_revocation_nonce);
                    assert_eq!(row.cumulative_quota_spend, expected.cumulative_quota_spend);
                    Ok(())
                })
                .unwrap();
            assert!(
                frame
                    .base
                    .capability_revocation_state
                    .session_delegations
                    .row(first.actor_id)
                    .is_none()
            );
            let before = memory.used();
            let authorization = frame
                .prepare_stage_s1_authorization_root(COMMIT, LIMIT)
                .unwrap();
            assert_eq!(
                authorization.as_str(),
                native.capability_authorization_root()
            );
            assert_ne!(
                authorization.as_str(),
                frame.base.capability_authorization_root()
            );
            assert!(frame.commands.root.is_none());
            assert!(authorization.uses_budget(memory));
            drop(authorization);
            assert_eq!(memory.used(), before);
        },
    );
}

#[test]
fn authority_wal_operations_refuse_short_budget_or_cancellation_without_install() {
    for cancel in [false, true] {
        let world = base();
        let bytes = certificate(&world, 72, 0).encode();
        let cancelled = Cell::new(false);
        with_frame(
            world,
            || cancelled.get(),
            |frame, memory| {
                frame
                    .contribute_stage_s1_authority_prefix(
                        COMMIT,
                        &[SessionAuthorityOriginal::Register(&bytes)],
                        LIMIT,
                    )
                    .unwrap();
                let prepared = frame.stage_s1_prepared_authority().unwrap();
                let before = memory.used();
                let base_journal_len = frame.base.journal.events.len();
                let base_next_event = frame.base.next_event_id;
                cancelled.set(cancel);
                let result = frame.contribute(|ctx| {
                    let maximum = if cancel {
                        LIMIT
                    } else {
                        size_of::<StageS1OriginalOperation>() + bytes.len() - 1
                    };
                    prepared.prepare_wal_operations(maximum, ctx)
                });
                if cancel {
                    assert!(result.is_err());
                } else {
                    assert!(matches!(
                        result,
                        Err(PagedActionError::Invalid(
                            "Stage S1 WAL authority operation bound"
                        ))
                    ));
                }
                assert_eq!(memory.used(), before);
                assert_eq!(frame.base.journal.events.len(), base_journal_len);
                assert_eq!(frame.base.next_event_id, base_next_event);
                assert!(
                    frame
                        .base
                        .capability_revocation_state
                        .session_delegations
                        .is_empty()
                );
            },
        );
    }
}

#[test]
fn stage_s1_commitment_without_authority_changes_matches_retained_native_root() {
    with_frame(
        base(),
        || false,
        |frame, _| {
            let root = frame
                .prepare_stage_s1_authorization_root(COMMIT, LIMIT)
                .unwrap();
            assert_eq!(root.as_str(), frame.base.capability_authorization_root());
            assert!(frame.commands.stage.is_none());
            assert!(frame.stage_s1_prepared_authority().is_none());
        },
    );
}

#[test]
fn stage_s1_commitment_rejects_stale_clock_or_cancellation_before_publication() {
    for cancellation in [false, true] {
        let world = base();
        let cert = certificate(&world, 72, 0).encode();
        let cancelled = Cell::new(false);
        with_frame(
            world,
            || cancelled.get(),
            |frame, memory| {
                frame
                    .contribute_stage_s1_authority_prefix(
                        COMMIT,
                        &[SessionAuthorityOriginal::Register(&cert)],
                        LIMIT,
                    )
                    .unwrap();
                let before = memory.used();
                cancelled.set(cancellation);
                let commit_tick = if cancellation { COMMIT } else { COMMIT + 1 };
                let result = frame.prepare_stage_s1_authorization_root(commit_tick, LIMIT);
                if cancellation {
                    assert!(result.is_err());
                } else {
                    assert!(matches!(
                        result,
                        Err(PagedActionError::Invalid(
                            "Stage S1 authority read belongs to a different prefix"
                        ))
                    ));
                }
                assert_eq!(memory.used(), before);
                assert!(frame.commands.root.is_none());
                assert!(
                    frame
                        .base
                        .capability_revocation_state
                        .session_delegations
                        .is_empty()
                );
            },
        );
    }
}

#[test]
fn repeated_or_untrusted_original_never_appends_the_prepared_prefix() {
    for repeated in [true, false] {
        let world = base();
        let first = certificate(&world, 72, 0).encode();
        let other = if repeated {
            first.clone()
        } else {
            certificate(&world, 91, 0).encode()
        };
        with_frame(
            world,
            || false,
            |frame, _| {
                let result = frame.contribute_stage_s1_authority_prefix(
                    COMMIT,
                    &[
                        SessionAuthorityOriginal::Register(&first),
                        SessionAuthorityOriginal::Register(&other),
                    ],
                    LIMIT,
                );
                if repeated {
                    assert!(
                        matches!(result, Err(StageS1AuthorityFailure::Repeated(outcome)) if outcome.repeated)
                    );
                } else {
                    assert!(matches!(result, Err(StageS1AuthorityFailure::Runtime(_))));
                }
                assert!(frame.stage_s1_prepared_authority().is_none());
                assert_eq!(
                    frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .stage_s1_authority_event_cursor()
                        .2,
                    0
                );
            },
        );
    }
}

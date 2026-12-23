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
    let base_world = base();
    for cancel in [false, true] {
        let world = base_world.clone();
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
                    assert_s1_authority_err(&result, "result");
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
    let base_world = base();
    for cancellation in [false, true] {
        let world = base_world.clone();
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
                    assert_s1_authority_err(&result, "result");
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
    let base_world = base();
    for repeated in [true, false] {
        let world = base_world.clone();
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

#[cfg(unix)]
mod intent_session_recheck {
    use super::super::super::build_factory::tests::with_live_owner_frame;
    use super::*;
    use crate::stage_s1::{
        anchored_writer::{AnchoredWriter, WalFence, WalScope},
        command_wal::WalFrame,
        host_contract::DelegationLimits,
        sequencer::LocalFlockSequencer,
    };
    use crate::world::paged_actions::tests::{Pages, bootstrap_with_roots, pages, quota, work};
    use oasis7_formal_protocol::{
        incremental_execution::RootSetV1, incremental_value::ValueTreeError,
    };
    use oasis7_proto::{
        memory_budget::MemoryBudget, orthogonal_intent::IntentEnvelope,
        viewer::GameplayActionRequest,
    };
    use oasis7_world_state::control_page_cbor::ControlPageError;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn with_unchanged_live_owner<'cancel, C: FnMut() -> bool + 'cancel>(
        world: &World,
        cancelled: C,
        run: impl FnOnce(
            &mut TickFrame<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool + 'cancel>>,
            &MemoryBudget,
        ),
    ) {
        with_parent_height(world, 0, cancelled, run)
    }

    fn with_parent_height<'cancel, C: FnMut() -> bool + 'cancel>(
        world: &World,
        height: u64,
        cancelled: C,
        run: impl FnOnce(
            &mut TickFrame<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool + 'cancel>>,
            &MemoryBudget,
        ),
    ) {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let pages = pages(&memory);
        let mut roots =
            RootSetV1::empty(world.chain_resource_manifest.world_id.clone(), [9; 32]).unwrap();
        roots.height = height;
        roots.simulation_tick = world.state.time;
        let owner = bootstrap_with_roots(world.clone(), &pages, &roots);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut pages.clone(), &mut ctx)
            .ok()
            .unwrap();
        let before = owner.roots().clone();
        let (owner, ()) = with_live_owner_frame(owner, cancelled, run);
        let live = &owner.state().world;
        assert_eq!(owner.roots(), &before);
        assert_eq!(live.journal, world.journal);
        assert_eq!(
            live.capability_revocation_state.session_delegations,
            world.capability_revocation_state.session_delegations
        );
    }

    pub(super) fn with_writer(
        world: &World,
        accepted_parent_original: Option<&[u8]>,
        run: impl FnOnce(&QualifiedIntentAppend<'_>),
    ) {
        with_append(
            world,
            accepted_parent_original.map(|bytes| (bytes, *blake3::hash(bytes).as_bytes())),
            |writer, lock| {
                let append = writer
                    .qualify_intent_append(WalFence::Local(lock), |_, _| Ok(()))
                    .unwrap();
                run(&append);
                0
            },
        )
    }

    pub(super) fn with_append(
        world: &World,
        accepted_parent_original: Option<(&[u8], [u8; 32])>,
        run: impl FnOnce(&mut AnchoredWriter, &LocalFlockSequencer) -> u64,
    ) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "o7-s1-intent-session-recheck-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let lock = LocalFlockSequencer::acquire(&directory).unwrap();
        let fence = || WalFence::Local(&lock);
        let manifest = &world.chain_resource_manifest;
        let scope =
            WalScope::new(&manifest.world_id, manifest.genesis_ref.as_deref().unwrap()).unwrap();
        let mut writer =
            AnchoredWriter::create_genesis(&directory.join("wal"), scope, [2; 32], fence())
                .unwrap();
        let tick = u64::from(accepted_parent_original.is_some());
        if let Some((original, ledger)) = accepted_parent_original {
            // This physical fixture supplies the real writer's tick, not
            // semantic provenance for the separately prepared native owner.
            writer
                .commit(
                    &WalFrame {
                        epoch: 1,
                        tick: 1,
                        payload: original.to_vec(),
                    },
                    ledger,
                    fence(),
                )
                .unwrap();
        }
        assert_eq!(writer.last_tick(), tick);
        let added = run(&mut writer, &lock);
        assert_eq!(writer.last_tick(), tick + added);
        drop(writer);
        drop(lock);
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn signed_intent(cert: &SessionDelegationCert, seed: u8) -> Vec<u8> {
        let mut original = IntentEnvelope {
            world_id: cert.world_id,
            actor_id: cert.actor_id,
            session_epoch: cert.session_epoch,
            client_seq: 1,
            max_tick_expiry: 8,
            action: GameplayActionRequest {
                action_id: "build_factory_smelter_mk1".into(),
                target_agent_id: "builder".into(),
                actor_agent_id: None,
                player_id: "session-owner".into(),
                public_key: None,
                auth: None,
            },
            blob_refs: BlobRefList::default(),
            signature: [0; 64],
        };
        original.sign(&SigningKey::from_bytes(&[seed; 32])).unwrap();
        original.encode().unwrap()
    }

    fn verified_input<'wire>(
        cert: &SessionDelegationCert,
        signed_bytes: &'wire [u8],
    ) -> VerifiedIntent<'wire> {
        VerifiedIntent {
            world_wire_id: cert.world_id,
            actor_pubkey: cert.actor_id,
            session_epoch: cert.session_epoch,
            client_seq: 1,
            max_tick_expiry: 8,
            signed_bytes,
            delegation: DelegationLimits {
                session_pubkey: cert.session_pubkey,
                certificate_digest: *blake3::hash(&cert.encode()).as_bytes(),
                allowed_scope_mask: cert.allowed_scope_mask,
                max_quota_spend: cert.max_quota_spend,
            },
        }
    }

    fn assert_aborted<C: FnMut() -> bool>(frame: &TickFrame<'_, '_, '_, '_, Pages, Pages, C>) {
        frame.control.with_io(|tx, _, _, ctx| {
            assert!(ctx.is_poisoned());
            assert!(matches!(
                tx.is_staged_branch_v1(),
                Err(oasis7_formal_protocol::incremental_execution::ExecutionError::Aborted)
            ));
        });
    }

    fn assert_denied(result: Result<(), PagedActionError>) {
        let Err(PagedActionError::Effects(failure)) = result else {
            panic!("the current authority must refuse the intent: {result:?}");
        };
        assert!(matches!(
            failure.world_error(),
            Some(WorldError::CapabilityAuthorizationDenied { reason })
                if reason == "current session signature/authority"
        ));
    }

    #[test]
    fn next_writer_tick_rechecks_real_staged_authority_and_fails_closed() {
        let world = base();
        let cert = certificate(&world, 72, 0);
        let register = cert.encode();
        let revoked = revoke(&cert);
        let good = signed_intent(&cert, 90);
        let wrong = signed_intent(&cert, 91);
        with_writer(&world, None, |writer| {
            let last = Cell::new(0);
            for (name, signed) in [
                ("accepted", &good),
                ("wrong signature", &wrong),
                ("revoked", &good),
                ("late cancel", &good),
            ] {
                let polls = Cell::new(None);
                with_unchanged_live_owner(
                    &world,
                    || {
                        let Some(n) = polls.get() else {
                            return false;
                        };
                        polls.set(Some(n + 1));
                        name == "late cancel" && n + 1 == last.get()
                    },
                    |frame, memory| {
                        let originals = [
                            SessionAuthorityOriginal::Register(&register),
                            SessionAuthorityOriginal::Revoke(&revoked),
                        ];
                        let originals = &originals[..1 + usize::from(name == "revoked")];
                        frame
                            .contribute_stage_s1_authority_prefix(1, originals, LIMIT)
                            .unwrap();
                        let retained = memory.used();
                        polls.set(Some(0));
                        let result = frame.recheck_stage_s1_intent_session(
                            writer,
                            &verified_input(&cert, signed),
                        );
                        let count = polls.replace(None).unwrap();
                        match name {
                            "accepted" => {
                                result.unwrap();
                                assert!(count > 1);
                                // Stop on precisely the final poll of this real successful input.
                                last.set(count);
                                frame
                                    .with_stage_s1_session_authority(1, cert.actor_id, |row| {
                                        assert_eq!(row.unwrap().cumulative_quota_spend, 0);
                                        Ok(())
                                    })
                                    .unwrap();
                            }
                            "late cancel" => {
                                assert_eq!(count, last.get());
                                assert!(matches!(
                                    result,
                                    Err(PagedActionError::Page(ControlPageError::Value(
                                        ValueTreeError::Cancelled
                                    )))
                                ));
                                assert_aborted(frame);
                            }
                            _ => {
                                assert_denied(result);
                                assert_aborted(frame);
                            }
                        }
                        assert_eq!(memory.used(), retained, "{name}");
                        assert_eq!(
                            frame
                                .commands
                                .stage
                                .as_ref()
                                .unwrap()
                                .stage_s1_authority_event_cursor()
                                .2,
                            originals.len()
                        );
                    },
                );
            }
        });
    }

    #[test]
    fn next_writer_tick_denies_a_session_valid_only_at_the_accepted_parent() {
        let mut world = base();
        let mut cert = certificate(&world, 72, 0);
        cert.expires_at_tick = 1;
        cert.sign(&SigningKey::from_bytes(&[72; 32])).unwrap();
        let register = cert.encode();
        world
            .append_capability_authorization_event_batch(vec![
                CapabilityAuthorizationEvent::SessionDelegationRegistered {
                    certificate_bytes: register.clone(),
                    host_tick: 1,
                },
            ])
            .unwrap();
        let signed = signed_intent(&cert, 90);
        let intent = verified_input(&cert, &signed);
        with_writer(&world, Some(&register), |writer| {
            let authority = world
                .stage_s1_session_authority(cert.world_id, cert.actor_id, writer.tip().tick())
                .unwrap()
                .unwrap();
            assert!(authority.active);
            with_unchanged_live_owner(
                &world,
                || false,
                |frame, _| {
                    frame
                        .contribute(|ctx| {
                            assert!(
                                verify_current_intent(cert.world_id, &intent, authority, ctx)
                                    .is_ok()
                            );
                            Ok(())
                        })
                        .unwrap();
                    assert_denied(frame.recheck_stage_s1_intent_session(writer, &intent));
                    assert!(frame.stage_s1_prepared_authority().is_none());
                    assert!(frame.commands.stage.is_none());
                },
            );
        });
    }

    fn batch_wire(
        world: &World,
        wrong_player: bool,
        cert: &SessionDelegationCert,
        seq: u64,
        expiry: u64,
        missing: bool,
    ) -> Vec<u8> {
        use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
        let mut env = IntentEnvelope::decode(&signed_intent(cert, 90)).unwrap();
        let member = world
            .capability_revocation_state
            .participants
            .bindings
            .values()
            .next()
            .unwrap();
        if expiry > 0 {
            env.action.target_agent_id = member.agent_id.clone();
            env.action.player_id = member.owner_binding.clone();
            if wrong_player {
                env.action.player_id.push('x');
            }
        }
        env.client_seq = seq;
        env.max_tick_expiry = expiry;
        if missing {
            env.blob_refs
                .push(BlobRef {
                    cid: [11; 32],
                    byte_len: 9,
                    kind: BlobKind::Blueprint,
                })
                .unwrap();
        }
        env.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
        env.encode().unwrap()
    }

    #[test]
    fn batch_authenticates_expired_and_live_originals_after_the_same_registration() {
        use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let world = base();
        let cert = certificate(&world, 72, 0);
        let register = cert.encode();
        let revoked = revoke(&cert);
        let first = batch_wire(&world, false, &cert, 1, 0, true);
        with_writer(&world, None, |writer| {
            for case in [
                "live",
                "expired",
                "gap",
                "repeat",
                "signature",
                "missing",
                "revoked",
                "wrong scope",
                "wrong player",
                "low memory",
                "limit",
                "trailing",
            ] {
                let dir = std::env::temp_dir().join(format!(
                    "o7-batch-admission-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                with_unchanged_live_owner(
                    &world,
                    || false,
                    |frame, memory| {
                        let mut id = cert.world_id;
                        if case == "wrong scope" {
                            id[0] ^= 1;
                        }
                        let scope =
                            VerifiedAssetScope::create_new(LocalCasStore::new(&dir), memory, id)
                                .unwrap();
                        if case == "expired" {
                            scope.require_recovery();
                        }
                        let seq = match case {
                            "gap" => 3,
                            "repeat" => 1,
                            _ => 2,
                        };
                        let mut second = batch_wire(
                            &world,
                            case == "wrong player",
                            &cert,
                            seq,
                            u64::from(case != "expired"),
                            case == "missing" || case == "expired",
                        );
                        if case == "signature" {
                            *second.last_mut().unwrap() ^= 1;
                        }
                        if case == "trailing" {
                            second.push(0);
                        }
                        let auth = [
                            SessionAuthorityOriginal::Register(&register),
                            SessionAuthorityOriginal::Revoke(&revoked),
                        ];
                        let auth = &auth[..1 + usize::from(case == "revoked")];
                        let mut wires = vec![first.as_slice(), second.as_slice()];
                        if case == "limit" {
                            wires.resize(128, &second);
                        }
                        let result = frame.admit_stage_s1_batch(
                            writer,
                            auth,
                            &wires,
                            &scope,
                            if case == "low memory" { 16384 } else { LIMIT },
                        );
                        if matches!(case, "live" | "expired") {
                            let batch = result.unwrap();
                            assert!(
                                matches!(batch.source,super::BatchSource::Live{parent,..} if parent == *writer.tip())
                            );
                            assert_eq!(batch.ordered.len(), 2);
                            for (index, row) in batch.ordered.iter().enumerate() {
                                assert_eq!(row.ordinal as usize, index + 1);
                                assert_eq!(row.envelope.client_seq, index as u64 + 1);
                                assert_eq!(row.intent.signed_bytes, wires[index]);
                                assert_eq!(row.starting_spend, 0);
                            }
                            assert_eq!(
                                batch.lease.as_ref().map(|l| l.references()),
                                (case == "live").then_some(&BlobRefList::default())
                            );
                            frame.record_stage_s1_build(&batch, None, LIMIT).unwrap();
                            if case == "expired" {
                                frame.record_stage_s1_build(&batch, None, LIMIT).unwrap();
                                let ops = frame.stage_s1_business_operations(&batch).unwrap();
                                assert_eq!(ops.len(), 2);
                                assert!(ops.iter().all(|op| op.spend == 0
                                    && op.event_start == 1
                                    && op.event_end == 1));
                                assert_eq!(ops[1].ordinal, 2);
                                let joined = frame.stage_s1_batch_operations(&batch).unwrap();
                                assert_eq!(joined.len(), 3);
                                assert_eq!(joined[0].ordinal, 0);
                                assert_eq!((joined[0].event_start, joined[0].event_end), (0, 1));
                                assert!(matches!(joined[0].kind, StageS1OriginalKind::Register));
                                assert_eq!(joined[1].original, wires[0]);
                                assert_eq!(joined[2].original, wires[1]);
                            }
                            drop(batch);
                            assert_s1_authority_err(
                                &frame.admit_stage_s1_batch(writer, &[], &wires, &scope, LIMIT),
                                "frame .admit_stage_s1_batch(writer, &[], &wires, &scope, LIMIT)",
                            );
                        } else {
                            assert_s1_authority_err(&result, case);
                        }
                        assert_aborted(frame);
                    },
                );
                std::fs::remove_dir_all(dir).unwrap();
            }
        });
    }

    #[test]
    fn native_business_uses_exact_start_receipt_and_stages_only_the_actual_quota() {
        use super::super::super::rule_frame::TickRulePrefix;
        use crate::world::capability_authorization_command_stage::RawCommandWorker;
        use crate::world::stage_s1_paid_gameplay::{
            factory_action,
            tests::{funded_smelter, verified},
        };
        use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
        use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
        use std::{path::Path, sync::atomic::AtomicBool};
        let (mut world, original) = funded_smelter();
        let wire = original.encode().unwrap();
        let intent = verified(&world, &original, &wire);
        let expected = Box::new(world.clone())
            .prepare_stage_s1_paid_gameplay(
                &intent,
                &original.action.player_id,
                factory_action(&original).unwrap(),
                2,
            )
            .unwrap();
        let register = world
            .capability_revocation_state
            .session_delegations
            .row(original.actor_id)
            .unwrap()
            .certificate_bytes
            .clone();
        let id = world.submit_action(factory_action(&original).unwrap());
        let directory =
            std::env::temp_dir().join(format!("o7-batch-actual-debit-{}", std::process::id()));
        with_writer(&world, Some(&register), |writer| {
            with_parent_height(
                &world,
                1,
                || false,
                |frame, memory| {
                    let scope = VerifiedAssetScope::create_new(
                        LocalCasStore::new(&directory),
                        memory,
                        original.world_id,
                    )
                    .unwrap();
                    let batch = frame
                        .admit_stage_s1_batch(writer, &[], &[&wire], &scope, LIMIT)
                        .unwrap();
                    let front = frame.next_governance_front(LIMIT, LIMIT).unwrap().unwrap();
                    assert_eq!(front.original.id, id);
                    let cancelled = AtomicBool::new(false);
                    let mut worker = RawCommandWorker {
                        executable: WorkerExecutableV1::FixturePath(Path::new(
                            "no-build-rule-module",
                        )),
                        limits: WorkerLimitsV1 {
                            address_space_bytes: LIMIT as u64,
                            max_request_bytes: LIMIT as u64,
                            max_output_bytes: LIMIT as u64,
                            wall_time_ms: 1000,
                        },
                        cancelled: &cancelled,
                        maximum_owned: LIMIT,
                    };
                    let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                    let settled = frame
                        .run_and_settle_front_rule(
                            &front,
                            TickRulePrefix {
                                treasury: &world.state.resources,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            LIMIT,
                        )
                        .unwrap_or_else(|_| panic!("build rule"));
                    let (result, _) = frame
                        .publish_factory_build(&front, settled, LIMIT)
                        .unwrap()
                        .unwrap();
                    frame
                        .record_stage_s1_build(&batch, Some((id, &result)), LIMIT)
                        .unwrap();
                    let ops = frame.stage_s1_business_operations(&batch).unwrap();
                    assert_eq!(ops.len(), 1);
                    let op = &ops[0];
                    assert_eq!(op.spend, expected.spend());
                    assert_eq!(op.original, wire);
                    assert_eq!(op.event_start, 0);
                    assert_eq!(op.event_end, result.index + 1);
                    let StageS1OriginalReceipt::Intent(actual) = &op.receipt else {
                        panic!("intent receipt")
                    };
                    assert_eq!(actual, expected.receipt());
                    assert_eq!(
                        frame
                            .with_stage_s1_session_authority(2, original.actor_id, |r| Ok(r
                                .unwrap()
                                .cumulative_quota_spend))
                            .unwrap(),
                        expected.spend()
                    );
                    assert!(
                        frame
                            .prepare_stage_s1_session_write(2, LIMIT)
                            .unwrap()
                            .is_some()
                    );
                    assert_eq!(
                        frame
                            .prepare_stage_s1_authorization_root(2, LIMIT)
                            .unwrap()
                            .as_str(),
                        expected.world().capability_authorization_root()
                    );
                    assert_s1_authority_err(
                        &frame.record_stage_s1_build(&batch, Some((id, &result)), LIMIT),
                        "frame .record_stage_s1_build(&batch, Some((id, &result)), LIMIT)",
                    );
                    assert_aborted(frame);
                },
            );
        });
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(unix)]
#[path = "paged_tick_stage_s1_queue_tests.rs"]
mod queue_tests;

#[cfg(unix)]
#[path = "paged_tick_stage_s1_authority_batch_tests.rs"]
mod authority_batch_tests;

fn assert_s1_authority_err<T, E: std::fmt::Debug>(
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

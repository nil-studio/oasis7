use super::*;

#[track_caller]
fn assert_err_any<T, E: std::fmt::Debug>(result: std::result::Result<T, E>, expected: &[&str]) {
    let Some(err) = result.err() else {
        panic!("expected error matching {expected:?}");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}
use ed25519_dalek::SigningKey;
use oasis7_client_api::orthogonal_response::*;
use oasis7_proto::{orthogonal_intent::BlobRefList, viewer::GameplayActionRequest};
fn part() -> OutboxPartition {
    OutboxPartition::new(
        WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
        hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes()),
        SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes(),
    )
    .unwrap()
}
fn cert(epoch: u32) -> Vec<u8> {
    let mut cert = SessionDelegationCert {
        world_id: world_wire_id("world", "genesis"),
        actor_id: part().actor,
        session_pubkey: SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes(),
        session_epoch: epoch,
        issued_at_tick: 0,
        expires_at_tick: 1000,
        allowed_scope_mask: 1,
        max_quota_spend: 10000,
        master_signature: [0; 64],
    };
    cert.sign(&SigningKey::from_bytes(&[9; 32])).unwrap();
    cert.encode().to_vec()
}
fn raw(epoch: u32, seq: u64, size: usize) -> Vec<u8> {
    let mut intent = IntentEnvelope {
        world_id: world_wire_id("world", "genesis"),
        actor_id: part().actor,
        session_epoch: epoch,
        client_seq: seq,
        max_tick_expiry: if seq == 41 { 40 } else { 1000 },
        action: GameplayActionRequest {
            action_id: "move".into(),
            target_agent_id: "agent".into(),
            actor_agent_id: None,
            player_id: "p".into(),
            public_key: None,
            auth: None,
        },
        blob_refs: BlobRefList::default(),
        signature: [0; 64],
    };
    if size != 0 {
        let extra = size - intent.encode().unwrap().len();
        intent.action.player_id.push_str(&"p".repeat(extra));
        while matches!(
            intent.encode(),
            Err(oasis7_proto::orthogonal_intent::WireError::Oversized)
        ) {
            intent.action.player_id.pop();
        }
    }
    intent.sign(&SigningKey::from_bytes(&[8; 32])).unwrap();
    intent.encode().unwrap()
}
fn verified(kind: ControlKind, result: ControlResult, tick: u64) -> VerifiedResponse {
    let p = part();
    let expected =
        ExpectedResponse::new(kind, p.world, p.service, b"signed request original").unwrap();
    let signed = sign_response(&expected, tick, result, &"07".repeat(32)).unwrap();
    verify_response(&expected, &serde_json::to_vec(&signed).unwrap()).unwrap()
}
fn authority(epoch: u32) -> VerifiedAuthority {
    authority_for(&cert(epoch), if epoch == 0 { 39 } else { 100 })
}
fn authority_for(raw: &[u8], tick: u64) -> VerifiedAuthority {
    let certificate = SessionDelegationCert::decode(raw).unwrap();
    let epoch = certificate.session_epoch;
    verified(
        ControlKind::Authority,
        ControlResult::Authority {
            actor_pubkey: part().actor,
            next_registration_epoch: Some(epoch + 1),
            next_revocation_nonce: Some(1.into()),
            authority: Some(SessionAuthority {
                active: true,
                active_session_epoch: epoch,
                session_pubkey: certificate.session_pubkey,
                certificate_digest: *blake3::hash(raw).as_bytes(),
                allowed_scope_mask: certificate.allowed_scope_mask.into(),
                cumulative_quota_spend: 0.into(),
                max_quota_spend: certificate.max_quota_spend.into(),
            }),
        },
        tick,
    )
    .into_authority(part().actor)
    .unwrap()
}
fn resume(epoch: u32, last: u64, originals: &[Vec<u8>]) -> VerifiedResume {
    let records = originals
        .iter()
        .map(|original| {
            let intent = IntentEnvelope::decode(original).unwrap();
            IntentReceipt {
                actor_pubkey: part().actor,
                session_epoch: epoch,
                client_seq: intent.client_seq.into(),
                commit_tick: (40 + intent.client_seq).into(),
                original_intent_digest: *blake3::hash(original).as_bytes(),
                receipt_hash: [1; 32],
                outcome_code: u16::from(intent.client_seq == 41),
            }
        })
        .collect();
    verified(
        ControlKind::Resume,
        ControlResult::Resume(ResumeResult {
            closed_epoch: None,
            actor_pubkey: part().actor,
            session_epoch: epoch,
            last_committed_seq: (last != 0).then(|| last.into()),
            records,
        }),
        if epoch == 0 && originals.is_empty() {
            39
        } else {
            100
        },
    )
    .into_resume(part().actor, epoch)
    .unwrap()
}
fn bare_resume_at(epoch: u32, committed: u64, tick: u64) -> VerifiedResume {
    verified(
        ControlKind::Resume,
        ControlResult::Resume(ResumeResult {
            closed_epoch: None,
            actor_pubkey: part().actor,
            session_epoch: epoch,
            last_committed_seq: Some(committed.into()),
            records: Vec::new(),
        }),
        tick,
    )
    .into_resume(part().actor, epoch)
    .unwrap()
}

#[test]
fn new_epoch_enqueue_waits_for_exact_older_original_proof() {
    let mut state = OutboxState::initialize(part(), &resume(0, 39, &[])).unwrap();
    let old = raw(0, 40, 0);
    let old_cert = cert(0);
    state.enqueue(&authority(0), &old_cert, &old).unwrap();
    state.reconcile(&resume(1, 0, &[])).unwrap();
    assert_eq!(state.reconcile(&bare_resume_at(0, 42, 100)).unwrap(), 0);

    let current = raw(1, 1, 0);
    let current_cert = cert(1);
    let before = state.encode().unwrap();
    assert_eq!(state.next_sequence(1).unwrap(), Some(1));
    assert_eq!(
        state.enqueue(&authority(1), &current_cert, &current),
        Err(OutboxError::RecoveryRequired)
    );
    assert_eq!(*state.encode().unwrap(), *before);
    assert_eq!(state.next_sequence(1).unwrap(), Some(1));
    assert_eq!(state.pending()[0].original(), old);
    assert_eq!(state.pending()[0].certificate(), old_cert);

    // A legacy mixed-epoch record still decodes and permits an exact duplicate.
    let mut legacy = state.0.clone();
    legacy
        .epochs
        .iter_mut()
        .find(|row| row.epoch == 1)
        .unwrap()
        .issued = 1;
    legacy.pending.push(PendingIntent {
        epoch: 1,
        seq: 1,
        certificate: current_cert.clone(),
        original: current.clone(),
    });
    let mut legacy = OutboxState::decode(&part(), &serde_cbor::to_vec(&legacy).unwrap()).unwrap();
    let legacy_before = legacy.encode().unwrap();
    legacy
        .enqueue(&authority(1), &current_cert, &current)
        .unwrap();
    assert_eq!(*legacy.encode().unwrap(), *legacy_before);
    assert_eq!(
        legacy.enqueue(&authority(1), &current_cert, &raw(1, 2, 0)),
        Err(OutboxError::RecoveryRequired)
    );
    assert_eq!(legacy.next_sequence(1).unwrap(), Some(2));

    assert_eq!(state.reconcile(&resume(0, 42, &[old])).unwrap(), 1);
    state
        .enqueue(&authority(1), &current_cert, &current)
        .unwrap();
    let next = raw(1, 2, 0);
    state.enqueue(&authority(1), &current_cert, &next).unwrap();
    assert_eq!(state.next_sequence(1).unwrap(), Some(3));
    assert_eq!(state.pending()[0].original(), current);
    assert_eq!(state.pending()[1].original(), next);
}

#[test]
fn expiry_equal_to_the_observed_tick_is_not_locally_discarded() {
    let mut state = OutboxState::initialize(part(), &resume(0, 0, &[])).unwrap();
    let mut intent = IntentEnvelope::decode(&raw(0, 1, 0)).unwrap();
    intent.max_tick_expiry = 39;
    intent.sign(&SigningKey::from_bytes(&[8; 32])).unwrap();
    assert!(
        state
            .enqueue(&authority(0), &cert(0), &intent.encode().unwrap())
            .is_ok()
    );
}
#[test]
fn a_newer_response_cannot_roll_back_the_session_commit_watermark() {
    let mut state = OutboxState::initialize(part(), &resume(0, 39, &[])).unwrap();
    state
        .enqueue(&authority(0), &cert(0), &raw(0, 40, 0))
        .unwrap();
    state.reconcile(&resume(0, 40, &[])).unwrap();
    let backwards = verified(
        ControlKind::Resume,
        ControlResult::Resume(ResumeResult {
            closed_epoch: None,
            actor_pubkey: part().actor,
            session_epoch: 0,
            last_committed_seq: Some(39.into()),
            records: Vec::new(),
        }),
        101,
    )
    .into_resume(part().actor, 0)
    .unwrap();
    assert_err_any(
        state.reconcile(&backwards),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    assert_eq!(state.pending()[0].original(), raw(0, 40, 0));
}

#[test]
fn pending_bytes_and_missing_proofs_survive_rekey_and_codec_roundtrip() {
    let mut state = OutboxState::initialize(part(), &resume(0, 39, &[])).unwrap();
    let originals: Vec<_> = (40..=42).map(|seq| raw(0, seq, 0)).collect();
    for original in &originals {
        state.enqueue(&authority(0), &cert(0), original).unwrap();
    }
    state
        .enqueue(&authority(0), &cert(0), &originals[0])
        .unwrap();
    assert_eq!(state.pending().len(), 3);
    assert_eq!(
        state
            .reconcile(&resume(
                0,
                42,
                &[originals[0].clone(), originals[2].clone()]
            ))
            .unwrap(),
        2
    );
    assert_eq!(state.pending()[0].original(), originals[1]);
    state.reconcile(&resume(1, 0, &[])).unwrap();
    let encoded = state.encode().unwrap();
    let mut state = OutboxState::decode(&part(), &encoded).unwrap();
    assert_eq!(state.pending()[0].original(), originals[1]);
    assert_eq!(state.pending()[0].certificate(), cert(0));
    assert_eq!(
        state
            .reconcile(&resume(0, 42, &[originals[1].clone()]))
            .unwrap(),
        1
    );
    assert!(state.pending().is_empty());
    assert_eq!(state.next_sequence(1).unwrap(), Some(1));
    assert_err_any(
        state.next_sequence(0),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
}

#[test]
fn reconcile_keeps_unproven_buffers_and_refuses_a_signed_conflict_atomically() {
    let mut state = OutboxState::initialize(part(), &resume(0, 39, &[])).unwrap();
    let old_cert = cert(0);
    let originals: Vec<_> = (40..=43).map(|seq| raw(0, seq, 0)).collect();
    for original in &originals {
        state.enqueue(&authority(0), &old_cert, original).unwrap();
    }
    let buffers = |state: &OutboxState| {
        state
            .pending()
            .iter()
            .map(|row| (row.original().as_ptr(), row.certificate().as_ptr()))
            .collect::<Vec<_>>()
    };
    let addresses = buffers(&state);
    let before = state.encode().unwrap();

    // The first receipt matches, but the later signed receipt names a different original.
    let other = raw(0, 42, 512);
    assert_ne!(other, originals[2]);
    let conflict = resume(0, 43, &[originals[0].clone(), other]);
    assert!(conflict.proves(40, &originals[0]).is_some());
    assert!(conflict.proves(42, &originals[2]).is_none());
    assert_eq!(state.reconcile(&conflict), Err(OutboxError::Conflict));
    assert_eq!(state.encode().unwrap().as_slice(), before.as_slice());
    assert_eq!(buffers(&state), addresses);

    assert_eq!(state.reconcile(&bare_resume_at(0, 43, 100)).unwrap(), 0);
    assert_eq!(buffers(&state), addresses);
    assert_eq!(state.reconcile(&resume(1, 0, &[])).unwrap(), 0);
    assert_eq!(buffers(&state), addresses);

    let proof = resume(0, 43, &[originals[0].clone(), originals[2].clone()]);
    assert_eq!(state.reconcile(&proof).unwrap(), 2);
    assert_eq!(buffers(&state), [addresses[1], addresses[3]]);
    let encoded = state.encode().unwrap();
    let restored = OutboxState::decode(&part(), &encoded).unwrap();
    assert_eq!(restored.encode().unwrap().as_slice(), encoded.as_slice());
    assert_eq!(restored.pending().len(), 2);
    assert_eq!(restored.next_sequence(1).unwrap(), Some(1));
    assert_eq!(restored.next_sequence(0).unwrap(), Some(44));
    for (row, original) in restored
        .pending()
        .iter()
        .zip([&originals[1], &originals[3]])
    {
        assert_eq!(row.original(), original.as_slice());
        assert_eq!(row.certificate(), old_cert.as_slice());
    }
}

#[test]
fn full_partition_is_checked_before_accepting_any_watermark_or_deleting_raws() {
    let mut state = OutboxState::initialize(part(), &resume(0, 39, &[])).unwrap();
    state
        .enqueue(&authority(0), &cert(0), &raw(0, 40, 0))
        .unwrap();
    for mode in 0..3 {
        let mut other = part();
        let secret = if mode == 1 { "06" } else { "07" };
        match mode {
            0 => other.world.genesis_digest.push('x'),
            1 => {
                other.service =
                    hex::encode(SigningKey::from_bytes(&[6; 32]).verifying_key().to_bytes())
            }
            _ => other.actor[0] ^= 1,
        }
        let expected =
            ExpectedResponse::new(ControlKind::Resume, other.world, other.service, b"request")
                .unwrap();
        let signed = sign_response(
            &expected,
            100,
            ControlResult::Resume(ResumeResult {
                closed_epoch: None,
                actor_pubkey: other.actor,
                session_epoch: 0,
                last_committed_seq: Some(100.into()),
                records: Vec::new(),
            }),
            &secret.repeat(32),
        )
        .unwrap();
        let proof = verify_response(&expected, &serde_json::to_vec(&signed).unwrap())
            .unwrap()
            .into_resume(other.actor, 0)
            .unwrap();
        let before = state.encode().unwrap();
        assert_err_any(
            state.reconcile(&proof),
            &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
        );
        assert_eq!(*state.encode().unwrap(), *before);
    }
}
#[test]
fn per_epoch_and_aggregate_caps_and_static_signatures_are_failclosed() {
    let mut state = OutboxState::initialize(part(), &resume(0, 0, &[])).unwrap();
    state.remember_certificate(&authority(0), &cert(0)).unwrap();
    assert_eq!(state.certificate().unwrap(), cert(0));
    state.set_cursor(Some("cursor".into())).unwrap();
    assert_eq!(state.cursor(), Some("cursor"));
    for seq in 1..=64 {
        let original = raw(0, seq, 4096);
        assert_eq!(original.len(), 4096);
        state.enqueue(&authority(0), &cert(0), &original).unwrap();
    }
    assert_eq!(
        state.enqueue(&authority(0), &cert(0), &raw(0, 65, 0)),
        Err(OutboxError::Backpressure)
    );
    assert_err_any(
        state.enqueue(&authority(1), &cert(1), &raw(1, 1, 0)),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    state.reconcile(&resume(1, 0, &[])).unwrap();
    assert_eq!(state.pending().len(), 64);
    assert_eq!(
        state.enqueue(&authority(1), &cert(1), &raw(1, 1, 0)),
        Err(OutboxError::Backpressure)
    );
    let encoded = state.encode().unwrap();
    assert!(encoded.len() + 48 < 1 << 20);
    assert_eq!(
        OutboxState::decode(&part(), &encoded)
            .unwrap()
            .pending()
            .len(),
        64
    );
    assert_err_any(
        state.set_cursor(Some("x".repeat(2049))),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    let mut original = raw(0, 1, 4096);
    original[0] ^= 1;
    assert_err_any(
        state.enqueue(&authority(0), &cert(0), &original),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    assert_err_any(
        state.enqueue(&authority(0), &cert(0), &vec![0; 4097]),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    assert_err_any(
        OutboxState::decode(&part(), &[0x9b, 255, 255, 255, 255, 255, 255, 255, 255]),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
}
#[test]
fn raw_conflict_and_changed_certificate_never_replace_the_original() {
    let mut state = OutboxState::initialize(part(), &resume(0, 0, &[])).unwrap();
    let original = raw(0, 1, 0);
    state.enqueue(&authority(0), &cert(0), &original).unwrap();
    assert_eq!(
        state.enqueue(&authority(0), &cert(0), &raw(0, 1, 512)),
        Err(OutboxError::Conflict)
    );
    let mut bad = cert(0);
    *bad.last_mut().unwrap() ^= 1;
    assert_err_any(
        state.enqueue(&authority(0), &bad, &original),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    let mut wrong = original.clone();
    *wrong.last_mut().unwrap() ^= 1;
    assert_err_any(
        state.enqueue(&authority(0), &cert(0), &wrong),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    assert_err_any(
        state.enqueue(&authority(0), &cert(0), &vec![0; 4097]),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    assert_eq!(state.pending()[0].original(), original);
    let mut other = part();
    other.world.world_id.push('x');
    assert_err_any(
        OutboxState::decode(&other, &state.encode().unwrap()),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
}

#[test]
fn registering_a_read_certificate_does_not_self_grant_gameplay_or_sequence() {
    let mut state = OutboxState::initialize(part(), &resume(0, 0, &[])).unwrap();
    let mut certificate = SessionDelegationCert::decode(&cert(1)).unwrap();
    certificate.allowed_scope_mask = 4;
    certificate.sign(&SigningKey::from_bytes(&[9; 32])).unwrap();
    let bytes = certificate.encode();
    let view = authority_for(&bytes, 100);
    state.remember_certificate(&view, &bytes).unwrap();
    assert_eq!(state.certificate().unwrap(), bytes);
    assert_err_any(
        state.next_sequence(1),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    assert_err_any(
        state.enqueue(&view, &bytes, &raw(1, 1, 0)),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
}
#[test]
fn historic_queries_keep_the_current_baseline_and_epoch_metadata_is_bounded() {
    let mut state = OutboxState::initialize(part(), &resume(0, 39, &[])).unwrap();
    state
        .enqueue(&authority(0), &cert(0), &raw(0, 40, 0))
        .unwrap();
    for epoch in 1..100 {
        state.reconcile(&resume(epoch, 0, &[])).unwrap();
    }
    assert_eq!(state.0.epochs.len(), 2);
    assert_eq!(state.pending().len(), 1);
    assert_eq!(state.next_sequence(99).unwrap(), Some(1));
    state.reconcile(&resume(0, 40, &[raw(0, 40, 0)])).unwrap();
    assert_eq!(state.next_sequence(99).unwrap(), Some(1));
    assert_err_any(
        state.next_sequence(0),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
}

#[test]
fn decoding_never_loses_allocated_uncommitted_originals() {
    let mut state = OutboxState::initialize(part(), &resume(0, 0, &[])).unwrap();
    for seq in 1..=2 {
        state
            .enqueue(&authority(0), &cert(0), &raw(0, seq, 0))
            .unwrap();
    }
    let rejected = [false, true].map(|clear| {
        let mut broken = state.0.clone();
        if clear {
            broken.pending.clear();
        } else {
            broken.pending.remove(0);
        }
        matches!(
            OutboxState::decode(&part(), &serde_cbor::to_vec(&broken).unwrap()),
            Err(OutboxError::Invalid
                | OutboxError::Backpressure
                | OutboxError::Conflict
                | OutboxError::RecoveryRequired)
        )
    });
    assert_eq!(rejected, [true, true]);
    state.reconcile(&resume(0, 2, &[raw(0, 1, 0)])).unwrap();
    assert_eq!(state.pending().len(), 1);
    assert!(OutboxState::decode(&part(), &state.encode().unwrap()).is_ok());
}

#[cfg(any(unix, windows))]
#[path = "orthogonal_outbox_native_tests.rs"]
mod native;

#[test]
fn duplicate_success_advances_tick_but_conflict_does_not() {
    let mut state = OutboxState::initialize(part(), &resume(0, 0, &[])).unwrap();
    let original = raw(0, 1, 0);
    state.enqueue(&authority(0), &cert(0), &original).unwrap();
    let newer = authority_for(&cert(0), 100);
    assert_eq!(
        state.enqueue(&newer, &cert(0), &raw(0, 1, 512)),
        Err(OutboxError::Conflict)
    );
    assert_eq!(state.last_service_tick(), 39);
    state.enqueue(&newer, &cert(0), &original).unwrap();
    assert_eq!(state.last_service_tick(), 100);
    assert_eq!(state.pending()[0].original(), original);
    assert_eq!(state.pending()[0].certificate(), cert(0));
    assert_err_any(
        state.enqueue(&authority_for(&cert(0), 80), &cert(0), &raw(0, 2, 0)),
        &["Invalid", "Conflict", "Backpressure", "RecoveryRequired"],
    );
    assert_eq!(state.pending().len(), 1);
}

#[test]
fn epoch_close_must_bind_the_durable_certificate_and_still_needs_a_receipt() {
    let mut state = OutboxState::initialize(part(), &resume(0, 39, &[])).unwrap();
    let old = raw(0, 40, 0);
    let registered = cert(0);
    state.enqueue(&authority(0), &registered, &old).unwrap();
    state.reconcile(&resume(1, 0, &[])).unwrap();
    let close = |registration_digest| {
        verified(
            ControlKind::Resume,
            ControlResult::Resume(ResumeResult {
                actor_pubkey: part().actor,
                session_epoch: 0,
                last_committed_seq: Some(40.into()),
                records: Vec::new(),
                closed_epoch: Some(ClosedEpoch {
                    registration_digest,
                    original_digest: *blake3::hash(&cert(1)).as_bytes(),
                    cause: EpochClosure::Rotated,
                    receipt: AuthorityOperation {
                        actor_pubkey: part().actor,
                        session_epoch: 1,
                        commit_tick: 99.into(),
                        receipt_hash: [5; 32],
                        repeated: false,
                    },
                }),
            }),
            100,
        )
        .into_resume(part().actor, 0)
        .unwrap()
    };
    let before = state.encode().unwrap();
    assert_eq!(state.reconcile(&close([0; 32])), Err(OutboxError::Conflict));
    assert_eq!(*state.encode().unwrap(), *before);
    assert_eq!(
        state
            .reconcile(&close(*blake3::hash(&registered).as_bytes()))
            .unwrap(),
        0
    );
    assert_eq!(state.pending()[0].original(), old);
    assert_eq!(state.reconcile(&resume(0, 40, &[old])).unwrap(), 1);
}

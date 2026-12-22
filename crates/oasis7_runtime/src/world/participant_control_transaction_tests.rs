use super::*;
use crate::service_admission::participant_handover::transaction::{prepare, verify_replay};
use oasis7_world_state::service_admission::participant_control::transaction::{
    ControlTransactionV1, MAX_OPERATIONS, MAX_TRANSACTION_BYTES, check_proof_size,
    transaction_digest,
};

fn grant(intent: &ControlIntentV1, id: &str) -> ControlProofV1 {
    let mut copy = intent.clone();
    copy.operation_id = id.into();
    signed(OWNER_GRANT, &copy, OWNER)
}

fn candidate(world: &World, key: &str, batch: &[ControlProofV1]) -> Vec<u8> {
    prepare(world, key, batch)
        .unwrap()
        .event_bytes()
        .unwrap()
        .to_vec()
}

// Only the existing test seam may install a hypothetical verified predecessor.
// Neither transaction function is a snapshot restore or a World writer.
fn seed_prior(world: &mut World, key: &str, batch: &[ControlProofV1]) {
    let mut trial = ControlSimulation::new(world, key).unwrap();
    for proof in batch {
        assert!(matches!(trial.apply(proof), Ok(Preview::Proposed(_))));
    }
    let row = trial.into_candidate().unwrap();
    world
        .capability_revocation_state
        .participant_controls
        .insert(key.to_owned(), row);
}

fn reject_edited(
    world: &World,
    key: &str,
    original: &[u8],
    edit: impl FnOnce(&mut ControlTransactionV1),
) {
    let mut changed = serde_cbor::from_slice(original).unwrap();
    edit(&mut changed);
    let bytes = serde_cbor::to_vec(&changed).unwrap();
    assert_ne!(bytes, original);
    // Even a matching outer digest cannot excuse an invalid transition.
    assert_participant_transaction_err(
        verify_replay(world, key, &bytes, transaction_digest(&bytes)),
        "verify_replay(world, key, &bytes, transaction_digest(&bytes))",
    );
}

#[test]
fn frozen_batch_has_one_ordered_entry_per_change_and_no_retry_event() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let before = world.snapshot();
    let authorize = grant(&intent, "authorize");
    let handover = approved(&takeover(&intent, B, "hand-B", 0), B);
    let revoke = revoke(&intent, 1);
    let unique = [authorize.clone(), handover.clone(), revoke.clone()];
    let proposed = [
        Preview::Proposed(expected(0)),
        Preview::Proposed(expected(1)),
        Preview::Proposed(expected(2)),
    ];
    let bytes = candidate(&world, key, &unique);
    let batch = prepare(
        &world,
        key,
        &[
            authorize.clone(),
            authorize,
            handover.clone(),
            revoke,
            handover.clone(),
        ],
    )
    .unwrap();
    assert_eq!(
        batch.previews(),
        &[
            proposed[0],
            Preview::Replayed(expected(0)),
            proposed[1],
            proposed[2],
            Preview::Replayed(expected(1)),
        ]
    );
    assert_eq!(batch.event_bytes(), Some(bytes.as_slice()));
    assert_eq!(
        verify_replay(&world, key, &bytes, transaction_digest(&bytes)).unwrap(),
        proposed
    );
    assert_eq!(world.snapshot(), before);
    seed_prior(&mut world, key, &unique);
    // A real journal entry cannot re-apply an already recorded batch.
    assert_participant_transaction_err(
        verify_replay(&world, key, &bytes, transaction_digest(&bytes)),
        "verify_replay(&world, key, &bytes, transaction_digest(&bytes))",
    );
    world.state.time = 6;
    let retry = prepare(&world, key, &unique).unwrap();
    assert_eq!(
        retry.previews(),
        &[
            Preview::Replayed(expected(0)),
            Preview::Replayed(expected(1)),
            Preview::Replayed(expected(2)),
        ]
    );
    assert!(retry.event_bytes().is_none());
    let mut forged = handover;
    forged.fresh_issuer_signature = None;
    assert_participant_transaction_err(
        prepare(&world, key, &[forged]),
        "prepare(&world, key, &[forged])",
    );
}

#[test]
fn separate_grant_handover_and_revocation_events_chain_across_ticks() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let mut prior = None;
    for (tick, proof) in [
        (0, grant(&intent, "authorize")),
        (1, approved(&takeover(&intent, B, "hand-B", 0), B)),
        (2, revoke(&intent, 1)),
    ] {
        world.state.time = tick;
        let batch = std::slice::from_ref(&proof);
        let bytes = candidate(&world, key, batch);
        let tx: ControlTransactionV1 = serde_cbor::from_slice(&bytes).unwrap();
        assert_eq!(tx.host_tick, tick);
        if let Some(last) = prior {
            assert_eq!(tx.previous_history, last);
        }
        assert_ne!(tx.previous_history, tx.next_history);
        prior = Some(tx.next_history);
        assert_eq!(
            verify_replay(&world, key, &bytes, transaction_digest(&bytes)).unwrap(),
            [Preview::Proposed(ControlOutcomeV1 {
                committed_tick: tick,
                generation: tick,
                cumulative_batches: 0,
            })]
        );
        seed_prior(&mut world, key, batch);
        assert!(prepare(&world, key, batch).unwrap().event_bytes().is_none());
    }
}

#[test]
fn equal_generation_grants_still_commit_to_order_and_completeness() {
    let (world, intent) = registered();
    let key = &intent.account_key;
    let a = grant(&intent, "alpha");
    let b = grant(&intent, "beta");
    let bytes = candidate(&world, key, &[a.clone(), b.clone()]);
    let digest = transaction_digest(&bytes);
    reject_edited(&world, key, &bytes, |tx| tx.transitions.swap(0, 1));
    reject_edited(&world, key, &bytes, |tx| tx.transitions.truncate(1));
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions.remove(0);
    });
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions.swap_remove(0);
        let copy = serde_cbor::to_vec(&tx.transitions[0]).unwrap();
        tx.transitions.push(serde_cbor::from_slice(&copy).unwrap());
    });
    // A re-encoded valid prefix and a complete but reordered valid batch
    // both have internally consistent histories. Only the pinned digest
    // distinguishes them from the transaction the journal committed.
    for other in [
        candidate(&world, key, std::slice::from_ref(&a)),
        candidate(&world, key, &[b, a]),
    ] {
        assert!(verify_replay(&world, key, &other, transaction_digest(&other)).is_ok());
        assert_participant_transaction_err(
            verify_replay(&world, key, &other, digest),
            "verify_replay(&world, key, &other, digest)",
        );
    }
}

#[test]
fn divergent_histories_of_equal_length_and_generation_are_not_interchangeable() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let next = grant(&intent, "next");
    seed_prior(&mut world, key, &[grant(&intent, "left")]);
    let bytes = candidate(&world, key, std::slice::from_ref(&next));
    let digest = transaction_digest(&bytes);
    assert!(verify_replay(&world, key, &bytes, digest).is_ok());
    world
        .capability_revocation_state
        .participant_controls
        .remove(key);
    seed_prior(&mut world, key, &[grant(&intent, "right")]);
    let other = candidate(&world, key, &[next]);
    let left: ControlTransactionV1 = serde_cbor::from_slice(&bytes).unwrap();
    let right: ControlTransactionV1 = serde_cbor::from_slice(&other).unwrap();
    assert_ne!(left.previous_history, right.previous_history);
    assert_ne!(left.next_history, right.next_history);
    assert_participant_transaction_err(
        verify_replay(&world, key, &bytes, digest),
        "verify_replay(&world, key, &bytes, digest)",
    );
    assert!(verify_replay(&world, key, &other, transaction_digest(&other)).is_ok());
}

#[test]
fn receipts_signatures_and_headers_are_reconstructed_at_the_actual_tick() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let batch = [
        grant(&intent, "authorize"),
        approved(&takeover(&intent, B, "hand-B", 0), B),
    ];
    let bytes = candidate(&world, key, &batch);
    let digest = transaction_digest(&bytes);
    reject_edited(&world, key, &bytes, |tx| tx.api_rev += 1);
    reject_edited(&world, key, &bytes, |tx| tx.host_tick += 1);
    reject_edited(&world, key, &bytes, |tx| tx.previous_history[1] ^= 1);
    reject_edited(&world, key, &bytes, |tx| tx.next_history[0] ^= 1);
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions[1].outcome.committed_tick += 1
    });
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions[0].outcome.generation += 1
    });
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions[1].outcome.cumulative_batches += 1
    });
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions[1].proof.fresh_issuer_signature = None;
    });
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions[0].proof.signer.signature_hex = "00".repeat(64);
    });
    reject_edited(&world, key, &bytes, |tx| {
        tx.transitions[0].proof.signer.request.branch_id = "other".into();
    });
    assert_participant_transaction_err(
        verify_replay(&world, "another", &bytes, digest),
        "verify_replay(&world, \"another\", &bytes, digest)",
    );
    assert!(verify_replay(&world, key, &bytes, digest).is_ok());
    world.state.time = 1;
    assert_participant_transaction_err(
        verify_replay(&world, key, &bytes, digest),
        "verify_replay(&world, key, &bytes, digest)",
    );
    let later = candidate(&world, key, &batch);
    assert_ne!(later, bytes);
    world
        .capability_revocation_state
        .participants
        .policy
        .as_mut()
        .unwrap()
        .generation += 1;
    assert_participant_transaction_err(
        verify_replay(&world, key, &later, transaction_digest(&later)),
        "verify_replay(&world, key, &later, transaction_digest(&later))",
    );
}

#[test]
fn conflicting_takeover_or_prior_revocation_discards_the_entire_projection() {
    let (mut world, intent) = registered();
    let key = &intent.account_key;
    let authorize = grant(&intent, "authorize");
    let b = approved(&takeover(&intent, B, "hand-B", 0), B);
    let c = approved(&takeover(&intent, C, "hand-C", 0), C);
    let before = world.snapshot();
    for invalid in [
        [authorize.clone(), b.clone(), c.clone()],
        [authorize.clone(), revoke(&intent, 0), b.clone()],
        [authorize.clone(), c, revoke(&intent, 0)],
    ] {
        assert_participant_transaction_err(
            prepare(&world, key, &invalid),
            "prepare(&world, key, &invalid)",
        );
        assert_eq!(world.snapshot(), before);
    }
    seed_prior(&mut world, key, &[authorize]);
    let bytes = candidate(&world, key, std::slice::from_ref(&b));
    seed_prior(&mut world, key, &[revoke(&intent, 0)]);
    // Revoking an unused grant does not advance generation, but still
    // invalidates a previously simulated takeover.
    assert_participant_transaction_err(
        verify_replay(&world, key, &bytes, transaction_digest(&bytes)),
        "verify_replay(&world, key, &bytes, transaction_digest(&bytes))",
    );
    assert_participant_transaction_err(prepare(&world, key, &[b]), "prepare(&world, key, &[b])");
}

#[test]
fn typed_and_encoded_limits_apply_before_replay_and_on_retries() {
    let (world, intent) = registered();
    let key = &intent.account_key;
    let grant = grant(&intent, "authorize");
    assert_participant_transaction_err(prepare(&world, key, &[]), "prepare(&world, key, &[])");
    assert_participant_transaction_err(
        prepare(&world, key, &vec![grant.clone(); MAX_OPERATIONS + 1]),
        "prepare(&world, key, &vec![grant.clone(); MAX_OPERATIONS + 1])",
    );
    let bytes = candidate(&world, key, &vec![grant.clone(); MAX_OPERATIONS]);
    let mut oversized = grant;
    oversized.signer.signature_hex = "ab".repeat(4096);
    assert_participant_transaction_err(
        check_proof_size(&oversized),
        "check_proof_size(&oversized)",
    );
    assert_participant_transaction_err(
        prepare(&world, key, &[oversized]),
        "prepare(&world, key, &[oversized])",
    );
    reject_edited(&world, key, &bytes, |tx| tx.transitions.clear());
    let mut tx: ControlTransactionV1 = serde_cbor::from_slice(&bytes).unwrap();
    let entry = serde_cbor::to_vec(&tx.transitions[0]).unwrap();
    for _ in 0..MAX_OPERATIONS {
        tx.transitions.push(serde_cbor::from_slice(&entry).unwrap());
    }
    let too_many = serde_cbor::to_vec(&tx).unwrap();
    assert!(too_many.len() < MAX_TRANSACTION_BYTES);
    assert_participant_transaction_err(
        serde_cbor::from_slice::<ControlTransactionV1>(&too_many),
        "serde_cbor::from_slice::<ControlTransactionV1>(&too_many)",
    );
    let mut trailing = bytes.clone();
    trailing.push(0);
    // An indefinite-length map decodes to identical evidence, but is not
    // the exact encoding emitted by the writer.
    let mut indefinite = bytes.clone();
    assert_eq!(indefinite[0], 0xa5);
    indefinite[0] = 0xbf;
    indefinite.push(0xff);
    assert!(serde_cbor::from_slice::<ControlTransactionV1>(&indefinite).is_ok());
    for malformed in [
        vec![],
        vec![0; MAX_TRANSACTION_BYTES + 1],
        indefinite,
        too_many,
        trailing,
        bytes[..bytes.len() - 1].to_vec(),
    ] {
        assert_participant_transaction_err(
            verify_replay(&world, key, &malformed, transaction_digest(&malformed)),
            "verify_replay(&world, key, &malformed, transaction_digest(&malformed))",
        );
    }
    assert!(verify_replay(&world, key, &bytes, transaction_digest(&bytes)).is_ok());
}

#[allow(dead_code)]
fn assert_participant_transaction_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected participant control transaction rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

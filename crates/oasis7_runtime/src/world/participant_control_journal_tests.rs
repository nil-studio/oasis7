use super::*;
use crate::service_admission::participant_handover::transaction::journal::DetachedControlJournal;
use oasis7_world_state::service_admission::participant_control::transaction::MAX_OPERATIONS;

fn restore(parent: &World, staged: &DetachedControlJournal) -> DetachedControlJournal {
    let bytes = oasis7_world_state::codec::journal_cbor(staged.journal()).unwrap();
    let journal = oasis7_world_state::codec::journal_from_cbor(&bytes).unwrap();
    DetachedControlJournal::recover(parent, &journal, &staged.after_state_root().unwrap()).unwrap()
}

#[test]
fn reconstruct_each_control_cut_from_a_fresh_parent_and_recover_the_exact_result() {
    let (world, intent) = registered();
    let snapshot = world.snapshot();
    let journal = world.journal().clone();
    let proofs = [
        signed(OWNER_GRANT, &intent, OWNER),
        approved(&takeover(&intent, B, "hand-B", 0), B),
        revoke(&intent, 1),
    ];
    for count in 1..=proofs.len() {
        let staged = DetachedControlJournal::stage(&world, &proofs[..count]).unwrap();
        let restored = restore(&world, &staged);
        let bytes = staged.snapshot_cbor().unwrap();
        assert_eq!(
            crate::blake3_hex(&bytes),
            staged.after_state_root().unwrap()
        );
        assert_eq!(bytes, restored.snapshot_cbor().unwrap());
        assert_eq!(staged.positions(), restored.positions());
        assert_eq!(staged.positions().len(), count);
        assert_eq!(
            staged.positions()[0].previous_root,
            world.capability_authorization_root()
        );
        for pair in staged.positions().windows(2) {
            assert_eq!(pair[0].next_root, pair[1].previous_root);
        }
        for (i, proof) in proofs.iter().enumerate() {
            let result = restored.original(proof);
            if i < count {
                assert_eq!(result, Ok(expected(i as u64)));
            } else {
                assert_control_journal_err(&result, "result");
            }
        }
        assert_eq!(
            restored.journal().events.len(),
            journal.events.len() + count
        );
        assert_eq!(world.snapshot(), snapshot);
        assert_eq!(world.journal(), &journal);
    }
}

#[test]
fn incomplete_reordered_conflicting_or_overlong_history_cannot_release_a_result() {
    let (world, intent) = registered();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let b = approved(&takeover(&intent, B, "hand-B", 0), B);
    let c = approved(&takeover(&intent, C, "hand-C", 0), C);
    let staged = DetachedControlJournal::stage(&world, &[grant.clone(), b.clone()]).unwrap();
    let root = staged.after_state_root().unwrap();
    let reject = |journal: &crate::Journal| {
        assert_control_journal_err(
            &DetachedControlJournal::recover(&world, journal, &root),
            "DetachedControlJournal::recover(&world, journal, &root)",
        );
    };
    let mut changed = staged.journal().clone();
    let end = changed.events.len() - 1;
    changed.events.swap(end, end - 1);
    reject(&changed);
    changed.events.swap(end, end - 1);
    changed.events[end].id += 1;
    reject(&changed);
    changed.events.pop();
    reject(&changed);
    let fork = DetachedControlJournal::stage(&world, &[grant.clone(), c.clone()]).unwrap();
    reject(fork.journal());
    assert_control_journal_err(
        &restore(&world, &staged).original(&c),
        "restore(&world, &staged).original(&c)",
    );
    assert_control_journal_err(
        &DetachedControlJournal::stage(&world, &[grant.clone(), b, c]),
        "DetachedControlJournal::stage(&world, &[grant.clone(), b, c])",
    );
    assert_control_journal_err(
        &DetachedControlJournal::stage(&world, &[grant.clone(), grant.clone()]),
        "DetachedControlJournal::stage(&world, &[grant.clone(), grant.clone()])",
    );
    assert_control_journal_err(
        &DetachedControlJournal::stage(&world, &[]),
        "DetachedControlJournal::stage(&world, &[])",
    );
    assert_control_journal_err(
        &DetachedControlJournal::stage(&world, &vec![grant; MAX_OPERATIONS + 1]),
        "DetachedControlJournal::stage(&world, &vec![grant; MAX_OPERATIONS + 1])",
    );
    assert!(
        world
            .capability_revocation_state()
            .participant_controls
            .is_empty()
    );
}

#[test]
fn replay_authenticates_envelope_and_signed_bytes_even_when_receipt_matches() {
    let (world, intent) = registered();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let proposal = DetachedControlJournal::stage(&world, &[grant]).unwrap();
    let mut journal = proposal.journal().clone();
    let WorldEventBody::CapabilityAuthorization(
        CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
            transaction_bytes, ..
        },
    ) = &mut journal.events.last_mut().unwrap().body
    else {
        unreachable!()
    };
    let mut tx: oasis7_world_state::service_admission::participant_control::transaction::ControlTransactionV1 =
        serde_cbor::from_slice(transaction_bytes).unwrap();
    tx.transitions[0].proof.signer.signature_hex = "00".repeat(64);
    *transaction_bytes = serde_cbor::to_vec(&tx).unwrap();
    assert_control_journal_err(
        &DetachedControlJournal::recover(&world, &journal, &proposal.after_state_root().unwrap()),
        "DetachedControlJournal::recover(&world, &journal, &proposal.after_sta...",
    );
}

#[test]
fn separate_qualified_cuts_keep_signed_original_and_offset_across_revocation() {
    let (world, intent) = registered();
    let proofs = [
        signed(OWNER_GRANT, &intent, OWNER),
        approved(&takeover(&intent, B, "hand-B", 0), B),
        revoke(&intent, 1),
    ];
    let grant = DetachedControlJournal::stage(&world, &proofs[..1]).unwrap();
    let hand = DetachedControlJournal::stage(&world, &proofs[..2]).unwrap();
    let end = DetachedControlJournal::stage(&world, &proofs).unwrap();
    let resume = || restore(&world, &grant);
    let revoked = resume()
        .recover_next(hand.journal(), &hand.after_state_root().unwrap())
        .unwrap()
        .recover_next(end.journal(), &end.after_state_root().unwrap())
        .unwrap();
    assert_eq!(revoked.positions(), end.positions());
    for (i, proof) in proofs.iter().enumerate() {
        assert_eq!(
            revoked.original_in_segment(proof),
            Ok((i, expected(i as u64)))
        );
    }
    let mut forged = proofs[1].clone();
    forged.fresh_issuer_signature = None;
    assert_control_journal_err(
        &revoked.original_in_segment(&forged),
        "revoked.original_in_segment(&forged)",
    );
    let other = approved(&takeover(&intent, C, "hand-B", 0), C);
    assert_control_journal_err(
        &revoked.original_in_segment(&other),
        "revoked.original_in_segment(&other)",
    );
    assert_control_journal_err(
        &resume().recover_next(grant.journal(), &grant.after_state_root().unwrap()),
        "resume() .recover_next(grant.journal(), &grant.after_state_root().unw...",
    );
    assert_control_journal_err(
        &resume().recover_next(hand.journal(), &end.after_state_root().unwrap()),
        "resume() .recover_next(hand.journal(), &end.after_state_root().unwrap())",
    );
    let mut changed = hand.journal().clone();
    let first = world.journal().events.len();
    changed.events[first].id += 1;
    assert_control_journal_err(
        &resume().recover_next(&changed, &hand.after_state_root().unwrap()),
        "resume() .recover_next(&changed, &hand.after_state_root().unwrap())",
    );
}

#[test]
fn retry_from_before_the_requested_range_cannot_be_attributed_to_the_next_cut() {
    let (mut world, intent) = registered();
    let grant = signed(OWNER_GRANT, &intent, OWNER);
    let hand = approved(&takeover(&intent, B, "hand-B", 0), B);
    crate::service_admission::participant_handover::transaction::ControlPublisher::for_test(
        &mut world,
    )
    .commit(&intent.account_key, &grant)
    .unwrap();
    let staged = DetachedControlJournal::stage(&world, std::slice::from_ref(&hand)).unwrap();
    let restored = restore(&world, &staged);
    assert_eq!(restored.original(&grant), Ok(expected(0)));
    assert_eq!(
        restored.original_in_segment(&grant).unwrap_err(),
        "control command absent from recovered segment"
    );
    assert_eq!(restored.original_in_segment(&hand), Ok((0, expected(1))));
}

#[test]
fn the_operation_limit_applies_across_publications_and_not_per_file() {
    let (world, mut grant) = registered();
    let commands = (0..MAX_OPERATIONS)
        .map(|i| {
            grant.operation_id = format!("allow-{i}");
            signed(OWNER_GRANT, &grant, OWNER)
        })
        .collect::<Vec<_>>();
    let first = DetachedControlJournal::stage(&world, &commands[..1]).unwrap();
    let all = DetachedControlJournal::stage(&world, &commands).unwrap();
    let restored = restore(&world, &first)
        .recover_next(all.journal(), &all.after_state_root().unwrap())
        .unwrap();
    assert_eq!(restored.positions().len(), MAX_OPERATIONS);
    assert_eq!(
        restored.original_in_segment(commands.last().unwrap()),
        Ok((MAX_OPERATIONS - 1, expected(0)))
    );
    let mut extra = all.journal().clone();
    extra.events.push(extra.events.last().unwrap().clone());
    let Err(error) = restored.recover_next(&extra, &all.after_state_root().unwrap()) else {
        panic!("the seventeenth operation was accepted")
    };
    assert_eq!(error, "control journal continuation outside bound");
}

fn assert_control_journal_err<T, E: std::fmt::Debug>(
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

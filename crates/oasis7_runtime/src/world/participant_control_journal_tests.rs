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
                assert!(result.is_err());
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
        assert!(DetachedControlJournal::recover(&world, journal, &root).is_err());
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
    assert!(restore(&world, &staged).original(&c).is_err());
    assert!(DetachedControlJournal::stage(&world, &[grant.clone(), b, c]).is_err());
    assert!(DetachedControlJournal::stage(&world, &[grant.clone(), grant.clone()]).is_err());
    assert!(DetachedControlJournal::stage(&world, &[]).is_err());
    assert!(DetachedControlJournal::stage(&world, &vec![grant; MAX_OPERATIONS + 1]).is_err());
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
    assert!(
        DetachedControlJournal::recover(&world, &journal, &proposal.after_state_root().unwrap())
            .is_err()
    );
}

//! Use the real writer, coordinator, journal and private directory. The
//! endpoint signers are in-memory fixtures, not a deployment qualification.
use super::*;
use session::History;

type Writer = FormalWriter<Endpoint, Endpoint>;

#[test]
fn participant_node_writes_distinct_cuts_and_continues_after_restart() {
    std::thread::Builder::new()
        .name("participant-control-session-cuts".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(check_participant_node_writes_distinct_cuts_and_continues_after_restart)
        .unwrap()
        .join()
        .unwrap();
}

#[inline(never)]
fn check_participant_node_writes_distinct_cuts_and_continues_after_restart() {
    let (root, hook, initial, proofs) = open_registered();
    let primary = endpoint(&initial, EndpointRole::Primary, false);
    let replica = endpoint(&initial, EndpointRole::Replica, false);
    let open = |terminal: &VerifiedFormalReadAnchorV1, pins: &[PinnedControl<'_>]| {
        Writer::open_participant(
            root.clone(),
            fixtures::key(4),
            ReleaseSecurityPolicy::default(),
            History {
                ordinary_through: 1,
                origin: &initial,
                terminal,
                pins,
            },
            primary.clone(),
            replica.clone(),
        )
    };
    assert_formal_writer_control_err(&open(&initial, &[]), "second writer");
    drop(hook);
    let mut writer = open(&initial, &[]).unwrap();
    let grant = original(&initial, &proofs[..1]);
    let mut invalid = proofs[0].clone();
    invalid.signer.signature_hex = fixtures::h(44);
    assert_formal_writer_control_err(
        &writer.prepare(&original(&initial, &[invalid])),
        "bad owner",
    );
    assert!(!root.join("pending.cbor").exists());
    writer.prepare(&grant).unwrap();
    assert_eq!(writer.anchor().checkpoint(), initial.checkpoint());
    assert!(
        writer
            .world()
            .capability_revocation_state()
            .participant_controls
            .is_empty()
    );
    drop(writer);

    // Restart at Frozen and publish exactly once through the Node hook.
    let mut node = Hook::new(open(&initial, &[]).unwrap()).unwrap();
    node.prepare_local_continuation(&grant).unwrap();
    node.on_commit_outcome_with_expected(grant.context.clone(), None, None)
        .unwrap();
    node.complete_local_continuation(&grant.context).unwrap();
    let boundary = node.bootstrap().unwrap();
    drop(node);
    let (first, first_proof) = read_published_candidate_at(&root, 2).unwrap().unwrap();
    let head = verify_formal_qualified(
        &first_proof,
        initial.authority(),
        Some(initial.head()),
        None,
    )
    .unwrap();
    let mid = initial
        .after_verified_commit(initial.authority().clone(), head)
        .unwrap();
    let first_digest = proof_digest(&first_proof).unwrap();
    let pins = [PinnedControl {
        original: &grant,
        proof_digest: &first_digest,
    }];
    assert_formal_writer_control_err(&open(&initial, &[]), "stale terminal");
    assert_formal_writer_control_err(&open(&mid, &[]), "missing pin");
    assert_formal_writer_control_err(
        &restore(&first, &ReleaseSecurityPolicy::default()),
        "generic restore still refuses controls",
    );
    let mut node = Hook::new(open(&mid, &pins).unwrap()).unwrap();
    // Lost delivery of a terminal result must not allocate another generation.
    node.on_commit_outcome_with_expected(grant.context.clone(), None, None)
        .unwrap();
    node.complete_local_continuation(&grant.context).unwrap();
    let mut no_issuer = proofs[1].clone();
    no_issuer.fresh_issuer_signature = None;
    let denied = successor(&mid, &grant, &boundary, &[no_issuer]);
    assert_formal_writer_control_err(&node.prepare_local_continuation(&denied), "no issuer");
    let handover = successor(&mid, &grant, &boundary, &proofs[1..]);
    node.prepare_local_continuation(&handover).unwrap();
    node.on_commit_outcome_with_expected(handover.context.clone(), None, None)
        .unwrap();
    node.complete_local_continuation(&handover.context).unwrap();
    drop(node);

    let (_, second_proof) = read_published_candidate_at(&root, 3).unwrap().unwrap();
    let head =
        verify_formal_qualified(&second_proof, mid.authority(), Some(mid.head()), None).unwrap();
    let end = mid
        .after_verified_commit(mid.authority().clone(), head)
        .unwrap();
    let second_digest = proof_digest(&second_proof).unwrap();
    let pins = [
        PinnedControl {
            original: &grant,
            proof_digest: &first_digest,
        },
        PinnedControl {
            original: &handover,
            proof_digest: &second_digest,
        },
    ];
    // Simulate process death after both endpoints have published but
    // before the local artifact has been durably replaced.
    let local = root.join("published/00000000000000000003.cbor");
    std::fs::remove_file(&local).unwrap();
    let mut writer = open(&end, &pins).unwrap();
    assert!(local.is_file());
    assert_eq!(writer.resume_original().unwrap(), second_proof);
    let (before, _) =
        restart::read_genesis(&root, &ReleaseSecurityPolicy::default(), &initial).unwrap();
    let first = writer
        .participant_control_receipt(&before, &initial, &proofs[0])
        .unwrap();
    let second = writer
        .participant_control_receipt(&before, &initial, &proofs[1])
        .unwrap();
    // A historical match must not escape if a later qualified file
    // disappears, even with a cached and authenticated in-memory terminal.
    let terminal_bytes = std::fs::read(&local).unwrap();
    std::fs::remove_file(&local).unwrap();
    assert_formal_writer_control_err(
        &writer.participant_control_receipt(&before, &initial, &proofs[0]),
        "missing suffix after matching grant",
    );
    durable_transaction::write_private_file_durable(&local, &terminal_bytes).unwrap();
    let again = writer
        .participant_control_receipt(&before, &initial, &proofs[0])
        .unwrap();
    assert_eq!(again.position, first.position);
    assert_eq!(again.commit, first.commit);
    assert_eq!(first.commit, mid.head().head());
    assert_eq!(second.commit, end.head().head());
    assert_eq!(first.outcome.generation, 0);
    assert_eq!(second.outcome.generation, 1);
    assert_eq!(first.position.next_root, second.position.previous_root);
    assert_eq!(writer.world().journal().len(), before.journal().len() + 2);
    assert!(!root.join("published/00000000000000000004.cbor").exists());
    writer.acknowledge(&end.head().head().record_id).unwrap();
    drop(writer);
    let mut false_original = grant.clone();
    false_original.context.committed_at_unix_ms += 1;
    let wrong = [
        PinnedControl {
            original: &false_original,
            proof_digest: &first_digest,
        },
        PinnedControl {
            original: &handover,
            proof_digest: &second_digest,
        },
    ];
    assert_formal_writer_control_err(&open(&end, &wrong), "wrong pinned predecessor");
    assert_eq!(
        open(&end, &pins).unwrap().anchor().checkpoint(),
        end.checkpoint()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn participant_lost_decision_requires_reopen_and_exact_cached_candidate() {
    std::thread::Builder::new()
        .name("participant-control-session-reopen".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(check_participant_lost_decision_requires_reopen_and_exact_cached_candidate)
        .unwrap()
        .join()
        .unwrap();
}

#[inline(never)]
fn check_participant_lost_decision_requires_reopen_and_exact_cached_candidate() {
    let (root, hook, anchor, proofs) = open_registered();
    drop(hook);
    let primary = endpoint(&anchor, EndpointRole::Primary, false);
    let replica = endpoint(&anchor, EndpointRole::Replica, true);
    let open = || {
        Writer::open_participant(
            root.clone(),
            fixtures::key(4),
            ReleaseSecurityPolicy::default(),
            History {
                ordinary_through: 1,
                origin: &anchor,
                terminal: &anchor,
                pins: &[],
            },
            primary.clone(),
            replica.clone(),
        )
        .unwrap()
    };
    let mut writer = open();
    let command = original(&anchor, &proofs);
    writer.prepare(&command).unwrap();
    assert_formal_writer_control_err(&writer.resume_original(), "decision lost");
    assert_eq!(writer.anchor().checkpoint(), anchor.checkpoint());
    assert_formal_writer_control_err(&writer.resume_original(), "poisoned");
    assert!(!root.join("published/00000000000000000002.cbor").exists());
    drop(writer);
    let path = root.join("pending.cbor");
    let original: Pending = read(&path).unwrap();
    let mut bad = original.clone();
    bad.candidate
        .as_mut()
        .unwrap()
        .candidate
        .record
        .projection_root = fixtures::h(123);
    durable_transaction::write_private_file_durable(&path, &to_cbor(&bad).unwrap()).unwrap();
    let mut writer = open();
    assert_formal_writer_control_err(&writer.resume_original(), "forged cached projection");
    assert_eq!(writer.anchor().checkpoint(), anchor.checkpoint());
    drop(writer);
    durable_transaction::write_private_file_durable(&path, &to_cbor(&original).unwrap()).unwrap();
    let mut writer = open();
    let proof = writer.resume_original().unwrap();
    assert_eq!(writer.resume_original().unwrap(), proof);
    assert_eq!(proof.decision.record.position, 2);
    assert_eq!(
        writer
            .world()
            .capability_revocation_state()
            .participant_controls
            .len(),
        1
    );
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}

#[path = "formal_control_production_tests.rs"]
mod production;

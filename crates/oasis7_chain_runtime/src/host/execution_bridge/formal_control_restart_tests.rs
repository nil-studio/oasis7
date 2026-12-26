//! Test-only signers bind a real input closure, execution result and replay.
//! The other output roles are fixture data, never an executable candidate.
use super::super::super::super::super::{formal_node_hook::fixture_control, formal_snapshot};
use super::*;
use oasis7_node::NodeExecutionBootstrap;
use restart::PinnedControl;

fn first_publication(
    root: &Path,
    origin: &VerifiedFormalReadAnchorV1,
    input: &NodeLocalExecutionContinuation,
    commands: &[ControlProofV1],
) -> (Published, VerifiedFormalReadAnchorV1) {
    let release = ReleaseSecurityPolicy::default();
    let (initial, _) = read_published_candidate_at(root, 1).unwrap().unwrap();
    let before = restore(&initial, &release).unwrap();
    let bootstrap = restoration::initial_bootstrap(&initial.material, &before, origin).unwrap();
    publication(&before, &bootstrap, origin, input, commands, 0, false)
}

fn publication(
    before: &World,
    bootstrap: &NodeExecutionBootstrap,
    origin: &VerifiedFormalReadAnchorV1,
    input: &NodeLocalExecutionContinuation,
    commands: &[ControlProofV1],
    prefix: usize,
    bad_result: bool,
) -> (Published, VerifiedFormalReadAnchorV1) {
    let release = ReleaseSecurityPolicy::default();
    let original =
        fixture_control(input, bootstrap, &origin.head().record().world.world_id).unwrap();
    let (body, material) = if prefix == 0 {
        formal_package::control_material::fixture_material(origin, &original, before, &release)
            .unwrap()
    } else {
        let prior = DetachedControlJournal::stage(before, &commands[..prefix]).unwrap();
        formal_package::control_material::replay_material(
            origin, &original, before, &release, &prior,
        )
        .unwrap()
    };
    let (mut stored, _) = fixture_after(before, origin, commands, prefix);
    let candidate = &mut stored.candidate;
    let frozen = candidate.frozen.as_mut().unwrap();
    frozen.reservation.signature_hex = fixtures::sign(frozen_signing_bytes(&body).unwrap(), 4);
    let reservation = body.reservation_id().unwrap();
    for (receipt, seed) in [(&mut frozen.primary, 5), (&mut frozen.replica, 6)] {
        receipt.body.reservation_id = reservation.clone();
        receipt.signature_hex =
            fixtures::sign(frozen_receipt_signing_bytes(&receipt.body).unwrap(), seed);
    }
    let record = &mut candidate.candidate.record;
    record.schema_version = 3;
    record.request_digest = body.request_digest.clone();
    record.runtime_manifest_digest = body.runtime_manifest_digest.clone();
    record.frozen_reservation_id = Some(reservation);
    frozen.reservation.body = body;
    candidate.material = material.clone();
    candidate.frozen_material = Some(material);
    let run = DetachedControlJournal::stage(before, commands).unwrap();
    let output = &mut candidate.material;
    let mut objects: BTreeMap<_, _> = output
        .objects
        .drain(..)
        .map(|item| (item.content_hash.clone(), item))
        .collect();
    let bytes = run.snapshot_cbor().unwrap();
    let after = oasis7_world_state::codec::snapshot_from_cbor(&bytes).unwrap();
    let snapshot = formal_snapshot::append(
        &mut objects,
        candidate.frozen_material.as_ref().unwrap(),
        &oasis7_world_state::codec::snapshot_from_cbor(
            &formal_snapshot::bytes(candidate.frozen_material.as_ref().unwrap()).unwrap(),
        )
        .unwrap(),
        &after,
        bytes,
    )
    .unwrap();
    let journal = formal_package::insert(
        &mut objects,
        oasis7_world_state::codec::journal_cbor(run.journal()).unwrap(),
        vec![],
    );
    let (mut result, effect) =
        restart::execution_result(before, input, record, run.journal()).unwrap();
    if bad_result {
        result.execution_block_hash = fixtures::h(87);
    }
    let effect = formal_package::insert(&mut objects, effect, vec![]);
    let result = formal_package::insert(
        &mut objects,
        to_cbor(&result).unwrap(),
        vec![snapshot.clone(), journal.clone(), effect],
    );
    output.roots.insert(ArtifactRole::Result, result);
    output.roots.insert(ArtifactRole::Snapshot, snapshot);
    output.roots.insert(ArtifactRole::Journal, journal);
    output.objects = objects.into_values().collect();
    output.after_state_root = record.after_state_root.clone();
    record.artifact_roots = output.roots.clone();
    record.result_root = output.roots[&ArtifactRole::Result].clone();
    verify_record_material(record, output).unwrap();
    stored.proof = fixtures::qualified_proof(
        record.clone(),
        Some(frozen.clone()),
        origin.authority(),
        Some(origin.head()),
        None,
        4,
        5,
        6,
    );
    candidate.candidate.writer_signature_hex = stored.proof.decision.writer_signature_hex.clone();
    let head =
        verify_formal_qualified(&stored.proof, origin.authority(), Some(origin.head()), None)
            .unwrap();
    let terminal = origin
        .after_verified_commit(origin.authority().clone(), head)
        .unwrap();
    (stored, terminal)
}

#[test]
fn reopen_control_batch_from_disk_requires_the_exact_original_and_both_pins() {
    std::thread::Builder::new()
        .name("participant-control-reopen-batch".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(check_reopen_control_batch_from_disk_requires_the_exact_original_and_both_pins)
        .unwrap()
        .join()
        .unwrap();
}

#[inline(never)]
fn check_reopen_control_batch_from_disk_requires_the_exact_original_and_both_pins() {
    let (root, mut hook, origin, commands) = open_registered();
    let input = original(&origin, &commands);
    let preview = hook.inspect_control_original(&input).unwrap();
    let (stored, terminal) = first_publication(&root, &origin, &input, &commands);
    let record = terminal.head().record();
    assert_eq!(preview.after_state_root, record.after_state_root);
    assert_eq!(preview.request_digest, record.request_digest);
    let release = ReleaseSecurityPolicy::default();
    let digest = proof_digest(&stored.proof).unwrap();
    let reopen = |input, command, pin: &str| {
        restart::receipt(
            &root,
            &release,
            &origin,
            &terminal,
            &[PinnedControl {
                proof_digest: pin,
                original: input,
            }],
            command,
        )
    };
    let read = || reopen(&input, &commands[1], &digest);
    let write = |publication| publish(&root, publication, terminal.head()).unwrap();
    write(&stored);
    assert_formal_writer_control_err(&read(), "writer is locked");
    drop(hook);
    let grant = reopen(&input, &commands[0], &digest).unwrap();
    let handover = read().unwrap();
    assert_eq!(grant.outcome.generation, 0);
    assert_eq!(handover.outcome.generation, 1);
    assert_eq!(grant.position.next_root, handover.position.previous_root);
    assert_eq!(handover.commit, terminal.head().head());
    assert_eq!(read().unwrap().position, handover.position);
    assert_formal_writer_control_err(
        &restore(&stored.candidate, &release),
        "live restore stays disabled",
    );
    assert_formal_writer_control_err(
        &reopen(&input, &commands[1], &fixtures::h(3)),
        "wrong proof pin",
    );

    let mut changed = input.clone();
    changed.context.committed_at_unix_ms += 1;
    assert_formal_writer_control_err(
        &reopen(&changed, &commands[1], &digest),
        "changed Node original",
    );
    let mut unsigned = commands[1].clone();
    unsigned.fresh_issuer_signature = None;
    assert_formal_writer_control_err(&reopen(&input, &unsigned, &digest), "missing signatures");
    let pending = root.join("pending.cbor");
    std::fs::write(&pending, [0xf6]).unwrap();
    assert_formal_writer_control_err(&read(), "uncertain pending");
    std::fs::remove_file(pending).unwrap();
    let mut damaged = stored.clone();
    damaged.candidate.frozen_material = None;
    write(&damaged);
    assert_formal_writer_control_err(&read(), "missing Frozen original");
    let mut damaged = stored.clone();
    damaged
        .candidate
        .material
        .objects
        .iter_mut()
        .find(|o| o.content_hash == record.artifact_roots[&ArtifactRole::Snapshot])
        .unwrap()
        .bytes[0] ^= 1;
    write(&damaged);
    assert_formal_writer_control_err(&read(), "damaged control Snapshot");
    write(&stored);
    assert_eq!(read().unwrap().outcome, handover.outcome);
    std::fs::remove_file(root.join("published/00000000000000000001.cbor")).unwrap();
    assert_formal_writer_control_err(&read(), "missing external genesis material");
    std::fs::remove_dir_all(root).unwrap();
}

/// A distinct consensus decision, not a second operation in the first batch.
fn successor(
    parent: &VerifiedFormalReadAnchorV1,
    grant: &NodeLocalExecutionContinuation,
    result: &NodeExecutionBootstrap,
    commands: &[ControlProofV1],
) -> NodeLocalExecutionContinuation {
    next_frames(parent, grant, result, actions_for(parent, commands))
}

fn next_frames(
    parent: &VerifiedFormalReadAnchorV1,
    grant: &NodeLocalExecutionContinuation,
    result: &NodeExecutionBootstrap,
    actions: Vec<NodeConsensusAction>,
) -> NodeLocalExecutionContinuation {
    let mut request = original_frames(parent, actions);
    let c = &mut request.context;
    c.height = result.height + 1;
    c.slot = grant.next_slot;
    c.committed_at_unix_ms += 1;
    c.node_block_hash = blake3_hex(
        &to_cbor((
            1_u8,
            &c.world_id,
            c.height,
            c.slot,
            c.epoch,
            &c.proposer_id,
            &result.consensus_block_hash,
            &c.action_root,
        ))
        .unwrap(),
    );
    request.next_slot = c.slot + 1;
    request.next_height = c.height;
    request.predecessor_committed_height = result.height;
    request.predecessor_execution_height = result.height;
    request.predecessor_node_block_hash = Some(result.consensus_block_hash.clone());
    request.predecessor_execution_block_hash = Some(result.execution_block_hash.clone());
    request
}

#[test]
fn reopen_two_control_commits_checks_the_terminal_before_returning_a_historical_grant() {
    std::thread::Builder::new()
        .name("participant-control-reopen-two".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(
            check_reopen_two_control_commits_checks_the_terminal_before_returning_a_historical_grant,
        )
        .unwrap()
        .join()
        .unwrap();
}

#[inline(never)]
fn check_reopen_two_control_commits_checks_the_terminal_before_returning_a_historical_grant() {
    let (root, hook, origin, commands) = open_registered();
    drop(hook);
    let release = ReleaseSecurityPolicy::default();
    let grant = original(&origin, &commands[..1]);
    let (first, mid) = first_publication(&root, &origin, &grant, &commands[..1]);
    let first_pin = publish(&root, &first, mid.head()).unwrap();
    let material = &first.candidate.material;
    let result: super::super::super::super::super::ExecutionBridgeRecord =
        capture::decode_role(material, ArtifactRole::Result).unwrap();
    let parent = NodeExecutionBootstrap {
        height: result.height,
        consensus_block_hash: grant.context.node_block_hash.clone(),
        execution_block_hash: result.execution_block_hash,
        execution_state_root: mid.head().record().after_state_root.clone(),
    };
    assert_formal_writer_control_err(
        &restore(&first.candidate, &release),
        "no live control restore",
    );
    let (initial, _) = read_published_candidate_at(&root, 1).unwrap().unwrap();
    let before = restore(&initial, &release).unwrap();
    let handover = successor(&mid, &grant, &parent, &commands[1..]);
    let (last, end) = publication(&before, &parent, &mid, &handover, &commands, 1, false);
    let last_pin = proof_digest(&last.proof).unwrap();
    let pins = [
        PinnedControl {
            proof_digest: &first_pin,
            original: &grant,
        },
        PinnedControl {
            proof_digest: &last_pin,
            original: &handover,
        },
    ];
    let read = |pins: &[PinnedControl<'_>], command| {
        restart::receipt(&root, &release, &origin, &end, pins, command)
    };
    let early = || read(&pins, &commands[0]);
    assert_formal_writer_control_err(&early(), "terminal file missing");
    publish(&root, &last, end.head()).unwrap();
    let a = early().unwrap();
    let b = read(&pins, &commands[1]).unwrap();
    assert_eq!(a.commit, mid.head().head());
    assert_eq!(b.commit, end.head().head());
    assert_eq!(a.position.next_root, b.position.previous_root);
    assert_eq!(a.outcome.generation, 0);
    assert_eq!(b.outcome.generation, 1);
    assert_formal_writer_control_err(&read(&pins[..1], &commands[0]), "removed last pin");
    let mut changed = grant.clone();
    changed.context.committed_at_unix_ms += 1;
    for (digest, input) in [(&last_pin, &grant), (&first_pin, &changed)] {
        let wrong = [
            PinnedControl {
                proof_digest: digest,
                original: input,
            },
            PinnedControl {
                proof_digest: &last_pin,
                original: &handover,
            },
        ];
        assert_formal_writer_control_err(&read(&wrong, &commands[0]), "prefix pin or Node request");
    }

    // Even a freshly signed successor with the right state, journal and
    // original must not release ANY receipt if the execution hash is false.
    let (bad, wrong_end) = publication(&before, &parent, &mid, &handover, &commands, 1, true);
    let bad_pin = publish(&root, &bad, wrong_end.head()).unwrap();
    let wrong_pins = [
        PinnedControl {
            proof_digest: &first_pin,
            original: &grant,
        },
        PinnedControl {
            proof_digest: &bad_pin,
            original: &handover,
        },
    ];
    let failed = restart::receipt(
        &root,
        &release,
        &origin,
        &wrong_end,
        &wrong_pins,
        &commands[0],
    );
    assert_formal_writer_control_err(&failed, "signed false execution result");
    publish(&root, &last, end.head()).unwrap();
    assert_eq!(early().unwrap().position, a.position);
    std::fs::remove_file(root.join("published/00000000000000000002.cbor")).unwrap();
    assert_formal_writer_control_err(&read(&pins, &commands[1]), "missing grant");
    std::fs::remove_dir_all(root).unwrap();
}

#[path = "formal_control_session_tests.rs"]
mod session_tests;

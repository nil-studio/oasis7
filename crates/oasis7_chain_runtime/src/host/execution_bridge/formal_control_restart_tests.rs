//! Test-only signers bind a real input closure and nonempty replay output.
//! The other output roles are fixture data, never an executable candidate.
use super::super::super::super::super::{formal_node_hook::fixture_control, formal_snapshot};
use super::*;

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
    let original =
        fixture_control(input, &bootstrap, &origin.head().record().world.world_id).unwrap();
    let (body, material) =
        formal_package::control_material::fixture_material(origin, &original, &before, &release)
            .unwrap();
    let (mut stored, _) = fixture(&before, origin, commands);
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
    let run = DetachedControlJournal::stage(&before, commands).unwrap();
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
        &before.snapshot(),
        &after,
        bytes,
    )
    .unwrap();
    let journal = formal_package::insert(
        &mut objects,
        oasis7_world_state::codec::journal_cbor(run.journal()).unwrap(),
        vec![],
    );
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
        restart::receipt(&root, &release, &origin, &terminal, pin, input, command)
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

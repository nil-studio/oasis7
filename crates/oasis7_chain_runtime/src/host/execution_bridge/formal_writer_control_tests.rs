//! Real World and private publication I/O with test authority keys. The
//! synthetic successor commits the exact input and journal. It cannot be
//! submitted as an executable package and does not enable participant writes.
use super::*;
use crate::formal_live_survivor_participant_policy::install_for_identity;
use oasis7_agent_api::game::{
    DecimalU64, GAME_PARTICIPANT_ADMISSION_DOMAIN, GAME_PARTICIPANT_REGISTER_DOMAIN,
    GameIdentityNamespaceV1, GameParticipantAdmissionV1, GameParticipantRegisterV1,
};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_node::NodeConsensusAction;
use oasis7_runtime::{
    formal_read_fixtures as fixtures,
    service_admission::{participant, participant_policy::policy_digest},
};
use oasis7_world_service::authority::sign_read_request;
use oasis7_world_service::correlation::participant_control;
use oasis7_world_state::service_admission::participant_control::{
    ApprovalV1, ControlChangeV1, ProductionGrantV1, binding_digest,
    proof::{
        ControlIntentV1, ControlProofV1, DEVICE_ACCEPT, FRESH_ADMISSION, OWNER_GRANT,
        device_fingerprint,
    },
};
use std::{
    collections::BTreeMap,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
};

fn signed(intent: ControlIntentV1, domain: &str, seed: u8) -> ControlProofV1 {
    ControlProofV1 {
        signer: sign_read_request(domain, intent, &fixtures::h(seed)).unwrap(),
        fresh_issuer_signature: None,
    }
}

fn registered() -> (World, VerifiedFormalReadAnchorV1, [ControlProofV1; 2]) {
    let (mut world, _, initial, _) = fixtures::actual_world_initial_fixture();
    let identity = &initial.head().record().world;
    let id = WorldIdentity {
        world_id: identity.world_id.clone(),
        genesis_digest: identity.genesis_digest.clone(),
    };
    let namespace = GameIdentityNamespaceV1 {
        service_id: "formal-identity".into(),
        environment_id: "integration".into(),
        instance_epoch: DecimalU64(1),
    };
    install_for_identity(&mut world, &id, 1, true, namespace.clone(), 71);
    let request = GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: "register-existing".into(),
        identity_namespace: namespace.clone(),
        account_id: "account-existing".into(),
        world_id: id.world_id.clone(),
        genesis_digest: id.genesis_digest.clone(),
        owner_public_key: fixtures::public(72),
        owner_key_version: DecimalU64(1),
    };
    let tick = world.state().time;
    let grant = GameParticipantAdmissionV1 {
        api_rev: 1,
        business_digest: participant::business_digest(&request).unwrap(),
        identity_namespace: namespace,
        account_id: request.account_id.clone(),
        world_id: id.world_id,
        genesis_digest: id.genesis_digest,
        owner_public_key: request.owner_public_key.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        policy_generation: DecimalU64(1),
        valid_from_tick: DecimalU64(tick),
        valid_until_tick: DecimalU64(tick + 16),
    };
    let account_key = participant::account_key(&request).unwrap();
    let receipt = world
        .apply_participant_registration(
            &sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, request, &fixtures::h(72))
                .unwrap(),
            &sign_read_request(GAME_PARTICIPANT_ADMISSION_DOMAIN, grant, &fixtures::h(71)).unwrap(),
            "main",
            0,
        )
        .unwrap();
    let (world, _, origin, _) =
        fixtures::actual_world_initial_fixture_from_world_with_projection_root(
            world,
            fixtures::h(50),
            |_| fixtures::h(83),
        );
    let policy = world
        .capability_revocation_state()
        .participants
        .policy
        .as_ref()
        .unwrap();
    let mut authorize = ControlIntentV1 {
        account_key,
        policy_digest: policy_digest(policy).unwrap(),
        binding_digest: binding_digest(&receipt).unwrap(),
        branch_id: "main".into(),
        reorg_epoch: 0,
        operation_id: "authorize".into(),
        expected_generation: 0,
        valid_from_tick: tick,
        valid_until_tick: tick + 10,
        change: ControlChangeV1::Grant(ProductionGrantV1 {
            approval: ApprovalV1::AuthenticatedDevice,
            task_id: "smelt".into(),
            max_batches: 3,
            valid_from: tick,
            valid_until: tick + 40,
        }),
    };
    // The Node orders a batch by its key-derived IDs. Pick two stable
    // operation IDs in that order; never sort a batch in the adapter.
    let mut second = "device-b".to_string();
    let id = |name: &str| {
        let mut grant = authorize.clone();
        grant.operation_id = name.into();
        participant_control::encode(origin.head(), &signed(grant, OWNER_GRANT, 72))
            .unwrap()
            .0
    };
    if id(&authorize.operation_id) > id(&second) {
        std::mem::swap(&mut authorize.operation_id, &mut second);
    }
    let accept = ControlIntentV1 {
        operation_id: second,
        change: ControlChangeV1::Handover {
            grant_id: authorize.operation_id.clone(),
            device: device_fingerprint(&fixtures::key(73).verifying_key().to_bytes()),
        },
        ..authorize.clone()
    };
    let mut b = signed(accept.clone(), DEVICE_ACCEPT, 73);
    b.fresh_issuer_signature = Some(signed(accept, FRESH_ADMISSION, 71).signer.signature_hex);
    (world, origin, [signed(authorize, OWNER_GRANT, 72), b])
}

fn actions_for(
    parent: &VerifiedFormalReadAnchorV1,
    commands: &[ControlProofV1],
) -> Vec<NodeConsensusAction> {
    commands
        .iter()
        .map(|command| {
            let (id, bytes) = participant_control::encode(parent.head(), command).unwrap();
            NodeConsensusAction::from_payload(id, "service-relay", bytes).unwrap()
        })
        .collect()
}

fn fixture(
    original: &World,
    parent: &VerifiedFormalReadAnchorV1,
    proofs: &[ControlProofV1],
) -> (Published, VerifiedFormalCommitV1) {
    fixture_after(original, parent, proofs, 0)
}

// Build all signed operations from the untouched origin. Only the new
// events belong to this record, while its Journal contains the full prefix.
fn fixture_after(
    original: &World,
    parent: &VerifiedFormalReadAnchorV1,
    proofs: &[ControlProofV1],
    prefix: usize,
) -> (Published, VerifiedFormalCommitV1) {
    let run = DetachedControlJournal::stage(original, proofs).unwrap();
    let (_, _, template) = fixtures::actual_world_successor_fixture(parent, original.clone());
    let mut frozen = template.decision.frozen.unwrap();
    let mut record = template.decision.record;
    let journal = run.journal();
    let events = &journal.events[original.journal().events.len() + prefix..];
    record.event_root = blake3_hex(&to_cbor(events).unwrap());
    record.after_state_root = run.after_state_root().unwrap();
    record
        .artifact_roots
        .insert(ArtifactRole::Snapshot, record.after_state_root.clone());
    let mut objects = BTreeMap::new();
    let actions = actions_for(parent, &proofs[prefix..]);
    let input = formal_package::insert(&mut objects, to_cbor(&actions).unwrap(), vec![]);
    record.action_root = oasis7_node::compute_consensus_action_root(&actions).unwrap();
    record
        .artifact_roots
        .insert(ArtifactRole::Input, input.clone());
    record.payload_digest = input.clone();
    frozen.reservation.body.payload_digest = input;
    frozen.reservation.signature_hex =
        fixtures::sign(frozen_signing_bytes(&frozen.reservation.body).unwrap(), 4);
    let reservation = frozen.reservation.body.reservation_id().unwrap();
    record.frozen_reservation_id = Some(reservation.clone());
    for (receipt, seed) in [(&mut frozen.primary, 5), (&mut frozen.replica, 6)] {
        receipt.body.reservation_id = reservation.clone();
        receipt.signature_hex =
            fixtures::sign(frozen_receipt_signing_bytes(&receipt.body).unwrap(), seed);
    }
    let reference = formal_package::insert(
        &mut objects,
        oasis7_world_state::codec::journal_cbor(journal).unwrap(),
        vec![],
    );
    record
        .artifact_roots
        .insert(ArtifactRole::Journal, reference);
    let proof = fixtures::qualified_proof(
        record.clone(),
        Some(frozen),
        parent.authority(),
        Some(parent.head()),
        None,
        4,
        5,
        6,
    );
    let head =
        verify_formal_qualified(&proof, parent.authority(), Some(parent.head()), None).unwrap();
    let published = Published {
        schema_version: 1,
        candidate: FormalCandidateMaterialV1 {
            candidate: SignedCanonicalCandidateV1 {
                record: record.clone(),
                writer_signature_hex: proof.decision.writer_signature_hex.clone(),
            },
            material: ClosedRecord {
                payload_digest: record.payload_digest,
                before_state_root: record.before_state_root,
                after_state_root: record.after_state_root,
                roots: record.artifact_roots,
                objects: objects.into_values().collect(),
            },
            frozen: proof.decision.frozen.clone(),
            frozen_material: None,
            branch: proof.decision.branch,
        },
        proof,
    };
    (published, head)
}

fn directory() -> PathBuf {
    let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "oasis7-handover-{}",
        durable_transaction::unique_token()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path.join("published"))
        .unwrap();
    path
}

#[test]
fn private_recovery_replays_only_the_independently_pinned_successor() {
    let (world, origin, proofs) = registered();
    let before = world.snapshot();
    for count in 1..=proofs.len() {
        let root = directory();
        let (stored, head) = fixture(&world, &origin, &proofs[..count]);
        let path = root
            .join("published")
            .join(format!("{:020}.cbor", head.record().position));
        assert_formal_writer_control_err(
            &recover(&root, &world, &origin, &head),
            "recover(&root, &world, &origin, &head)",
        );
        let digest = publish(&root, &stored, &head).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            terminal(&root, &head, Some(&digest), &stored.candidate)
                .unwrap()
                .proof,
            stored.proof
        );
        drop(stored);
        // Discard both the prepared World and its return value before lookup.
        let recovered = recover(&root, &world, &origin, &head).unwrap();
        for (i, proof) in proofs[..count].iter().enumerate() {
            let receipt = recovered.receipt(proof, &digest).unwrap();
            assert_eq!(receipt.commit, head.head());
            assert_eq!(receipt.outcome.generation, i as u64);
            assert_eq!(receipt.position, recovered.run.positions()[i]);
        }
        let restored = recovered.run;
        assert_eq!(restored.positions().len(), count);
        assert_eq!(restored.original(&proofs[0]).unwrap().generation, 0);
        if count == 1 {
            assert_formal_writer_control_err(
                &restored.original(&proofs[1]),
                "restored.original(&proofs[1])",
            );
        } else {
            assert_eq!(restored.original(&proofs[1]).unwrap().generation, 1);
            assert_eq!(
                restored.positions()[0].next_root,
                restored.positions()[1].previous_root
            );
        }
        assert_formal_writer_control_err(
            &check_live_output(&world, &world, restored.journal()),
            "check_live_output(&world, &world, restored.journal())",
        );
        assert_formal_writer_control_err(
            &check_live_restore(&before, restored.journal()),
            "check_live_restore(&before, restored.journal())",
        );
        assert!(check_live_restore(&before, world.journal()).is_ok());
        assert_eq!(world.snapshot(), before);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn partial_write_wrong_head_changed_proof_or_corrupt_journal_never_releases_receipt() {
    let (world, origin, proofs) = registered();
    let root = directory();
    let (short, alternate) = fixture(&world, &origin, &proofs[..1]);
    let (stored, head) = fixture(&world, &origin, &proofs);
    assert_formal_writer_control_err(
        &publish(&root, &short, &head),
        "publish(&root, &short, &head)",
    );
    let path = root
        .join("published")
        .join(format!("{:020}.cbor", head.record().position));
    std::fs::create_dir(&path).unwrap();
    assert_formal_writer_control_err(
        &publish(&root, &stored, &head),
        "publish(&root, &stored, &head)",
    );
    assert_formal_writer_control_err(
        &recover(&root, &world, &origin, &head),
        "recover(&root, &world, &origin, &head)",
    );
    std::fs::remove_dir(&path).unwrap();
    let digest = publish(&root, &stored, &head).unwrap();
    assert_formal_writer_control_err(
        &recover(&root, &world, &origin, &alternate),
        "recover(&root, &world, &origin, &alternate)",
    );
    let mut changed = stored.clone();
    changed.proof.replica_complete.signature_hex = "00".repeat(64);
    durable_transaction::write_private_file_durable(&path, &to_cbor(&changed).unwrap()).unwrap();
    assert_formal_writer_control_err(
        &terminal(&root, &head, Some(&digest), &stored.candidate),
        "terminal(&root, &head, Some(&digest), &stored.candidate)",
    );
    assert_formal_writer_control_err(
        &recover(&root, &world, &origin, &head),
        "recover(&root, &world, &origin, &head)",
    );
    let mut changed = stored;
    changed.candidate.material.objects[0].bytes[0] ^= 1;
    durable_transaction::write_private_file_durable(&path, &to_cbor(&changed).unwrap()).unwrap();
    assert_formal_writer_control_err(
        &recover(&root, &world, &origin, &head),
        "recover(&root, &world, &origin, &head)",
    );
    durable_transaction::write_private_file_durable(&path, &[0xf6]).unwrap();
    assert_formal_writer_control_err(
        &recover(&root, &world, &origin, &head),
        "recover(&root, &world, &origin, &head)",
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[allow(dead_code)]
fn assert_formal_writer_control_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected formal writer control rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

#[test]
fn separate_publications_recover_the_exact_command_position_only_after_durable_readback() {
    let (world, origin, commands) = registered();
    let root = directory();
    let (grant, first) = fixture(&world, &origin, &commands[..1]);
    let granted = origin
        .after_verified_commit(origin.authority().clone(), first.clone())
        .unwrap();
    let (handover, last) = fixture_after(&world, &granted, &commands, 1);
    let open = || recover(&root, &world, &origin, &last);
    let first_digest = publish(&root, &grant, &first).unwrap();
    assert_formal_writer_control_err(&open(), "qualified tail absent on disk");
    let early = recover(&root, &world, &origin, &first).unwrap();
    assert_formal_writer_control_err(
        &early.receipt(&commands[1], &first_digest),
        "handover not yet published",
    );
    drop(early);
    let last_digest = publish(&root, &handover, &last).unwrap();
    drop(handover);
    let run = open().unwrap();
    let a = run.receipt(&commands[0], &last_digest).unwrap();
    let b = run.receipt(&commands[1], &last_digest).unwrap();
    assert_eq!(a.commit, first.head());
    assert_eq!(b.commit, last.head());
    assert_eq!(a.position.next_root, b.position.previous_root);
    assert_eq!(a.outcome.generation, 0);
    assert_eq!(b.outcome.generation, 1);
    assert_formal_writer_control_err(
        &run.receipt(&commands[1], &first_digest),
        "stale proof digest",
    );
    let mut unsigned = commands[1].clone();
    unsigned.fresh_issuer_signature = None;
    assert_formal_writer_control_err(&run.receipt(&unsigned, &last_digest), "missing issuer");
    drop(run);
    let retry = open().unwrap().receipt(&commands[1], &last_digest).unwrap();
    assert_eq!(retry.position, b.position);
    assert_eq!(retry.outcome, b.outcome);
    assert_eq!(retry.commit, b.commit);

    // A valid but different first publication cannot replace the predecessor
    // even though both operations carry correct signatures.
    let (both, fork) = fixture(&world, &origin, &commands);
    publish(&root, &both, &fork).unwrap();
    assert_formal_writer_control_err(&open(), "valid competing prefix");
    publish(&root, &grant, &first).unwrap();
    let path = root
        .join("published")
        .join(format!("{:020}.cbor", first.record().position));
    let mut damaged = grant;
    damaged.proof.primary_complete.signature_hex = "00".repeat(64);
    durable_transaction::write_private_file_durable(&path, &to_cbor(&damaged).unwrap()).unwrap();
    assert_formal_writer_control_err(&open(), "invalid intermediate proof");
    std::fs::remove_file(&path).unwrap();
    assert_formal_writer_control_err(&open(), "missing intermediate publication");
    assert!(
        world
            .capability_revocation_state()
            .participant_controls
            .is_empty()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn locked_writer_rehearses_real_signed_commands_without_publishing_or_issuing_receipts() {
    use super::super::tests::endpoint;
    use oasis7_distfs::controlled_authority::replicated_protocol::EndpointRole;
    let (world, origin, commands) = registered();
    let root = directory();
    let open = || {
        FormalWriter::open(
            root.clone(),
            fixtures::key(4),
            ReleaseSecurityPolicy::default(),
            world.clone(),
            origin.clone(),
            endpoint(&origin, EndpointRole::Primary, false),
            endpoint(&origin, EndpointRole::Replica, false),
        )
    };
    let mut writer = open().unwrap();
    assert_formal_writer_control_err(&open(), "concurrent writer");
    let (stored, head) = fixture(&world, &origin, &commands);
    let actions = actions_for(&origin, &commands);
    let preview = writer.preview_control_commands(&actions).unwrap();
    assert_eq!(preview.payload_digest, head.record().payload_digest);
    assert_eq!(preview.action_root, head.record().action_root);
    assert_eq!(preview.parent, origin.head().head());
    assert_eq!(
        preview.journal_root,
        head.record().artifact_roots[&ArtifactRole::Journal]
    );
    assert_eq!(preview.after_state_root, head.record().after_state_root);
    assert_eq!(preview.event_root, head.record().event_root);
    assert_eq!(writer.world().snapshot(), world.snapshot());
    assert_eq!(writer.world().journal(), world.journal());
    assert!(
        std::fs::read_dir(root.join("published"))
            .unwrap()
            .next()
            .is_none()
    );
    assert_formal_writer_control_err(
        &writer.participant_control_receipt(&world, &origin, &commands[0]),
        "preview cannot release committed grant",
    );
    let mut changed = commands.clone();
    changed[1].fresh_issuer_signature = None;
    assert_formal_writer_control_err(
        &writer.preview_control_commands(&actions_for(&origin, &changed)),
        "unauthenticated handover",
    );
    // Busy-state fixture only. This synthetic request can never be resumed.
    writer.pending = Some(Pending {
        schema_version: 1,
        original: stored
            .candidate
            .frozen
            .as_ref()
            .unwrap()
            .reservation
            .clone(),
        material: stored.candidate.material.clone(),
        candidate: None,
        frozen_certificate: None,
    });
    assert_formal_writer_control_err(
        &writer.preview_control_commands(&actions),
        "pending original",
    );
    writer.pending = None;
    writer.poisoned = true;
    assert_formal_writer_control_err(
        &writer.preview_control_commands(&actions),
        "uncertain writer",
    );
    assert_formal_writer_control_err(
        &writer.participant_control_receipt(&world, &origin, &commands[1]),
        "uncertain receipt",
    );
    drop(writer);
    let mut reopened = open().unwrap();
    assert_eq!(
        reopened
            .preview_control_commands(&actions)
            .unwrap()
            .event_root,
        preview.event_root
    );
    // Install only the verified cut and digest to isolate the receipt
    // path. Even this fixture cannot use a pending or missing publication.
    reopened.anchor = origin
        .after_verified_commit(origin.authority().clone(), head.clone())
        .unwrap();
    reopened.qualified_digest = Some(proof_digest(&stored.proof).unwrap());
    let finish =
        |p: &ControlPreview| reopened.finish_control_command(&world, &origin, p, &commands[1]);
    assert_formal_writer_control_err(&finish(&preview), "unpublished cut");
    publish(&root, &stored, &head).unwrap();
    let receipt = finish(&preview).unwrap();
    assert_eq!(receipt.commit, head.head());
    assert_eq!(receipt.outcome.generation, 1);
    assert_eq!(finish(&preview).unwrap().position, receipt.position);
    let mut wrong = preview;
    wrong.action_root = fixtures::h(2);
    assert_formal_writer_control_err(&finish(&wrong), "different consensus root");
    wrong.action_root = head.record().action_root.clone();
    wrong.parent.record_id = fixtures::h(3);
    assert_formal_writer_control_err(&finish(&wrong), "different parent");
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn control_inputs_bind_the_relay_order_parent_and_original_service_request() {
    let (world, origin, commands) = registered();
    let (stored, successor) = fixture(&world, &origin, &commands);
    let actions = actions_for(&origin, &commands);
    let parent = origin.head();
    let batch = input::verify(parent, &actions).unwrap();
    assert_eq!(batch.commands, commands);
    assert_eq!(batch.action_root, successor.record().action_root);
    assert_eq!(batch.payload_digest, successor.record().payload_digest);
    let reject = |actions: &[NodeConsensusAction], reason: &str| {
        assert_formal_writer_control_err(&input::verify(parent, actions), reason);
    };
    reject(&[], "empty input");
    reject(
        &vec![actions[0].clone(); MAX_OPERATIONS + 1],
        "too many commands",
    );
    reject(
        &[actions[1].clone(), actions[0].clone()],
        "reordered commands",
    );
    reject(
        &[actions[0].clone(), actions[0].clone()],
        "duplicate operation",
    );
    let mut corrupt = actions.clone();
    corrupt[0].payload_hash = fixtures::h(12);
    reject(&corrupt, "invalid hash");
    let mut corrupt = actions.clone();
    corrupt[0].action_id ^= 1;
    reject(&corrupt, "wrong action key");
    let mut corrupt = actions.clone();
    corrupt[0].submitter_player_id = " relay".into();
    reject(&corrupt, "noncanonical submitter");
    let other = origin
        .after_verified_commit(origin.authority().clone(), successor.clone())
        .unwrap();
    let changed = actions_for(&other, &commands);
    assert_eq!(changed[0].action_id, actions[0].action_id);
    assert_ne!(changed[0].payload_hash, actions[0].payload_hash);
    reject(&changed, "different parent");
    let run = DetachedControlJournal::stage(&world, &commands).unwrap();
    let suffix = &run.journal().events[world.journal().events.len()..];
    let check =
        |candidate, record, events| input::check_publication(parent, candidate, record, events);
    let candidate = &stored.candidate;
    let record = successor.record();
    check(candidate, record, suffix).unwrap();
    let mut reversed = suffix.to_vec();
    reversed.reverse();
    assert_formal_writer_control_err(&check(candidate, record, &reversed), "wrong journal order");
    assert_formal_writer_control_err(&check(candidate, record, &suffix[..1]), "omitted action");
    let mut altered = record.clone();
    altered.action_root = fixtures::h(2);
    assert_formal_writer_control_err(&check(candidate, &altered, suffix), "wrong action root");
    let mut missing = candidate.clone();
    missing.material.roots.remove(&ArtifactRole::Input);
    assert_formal_writer_control_err(&check(&missing, record, suffix), "unbound consensus input");
    let mut corrupted = candidate.clone();
    let object = corrupted
        .material
        .objects
        .iter_mut()
        .find(|item| item.content_hash == record.payload_digest)
        .unwrap();
    object.bytes[0] ^= 1;
    assert_formal_writer_control_err(
        &check(&corrupted, record, suffix),
        "corrupt consensus input",
    );
}

#[test]
fn control_frames_reject_noncanonical_metadata_and_unsigned_overrides() {
    use oasis7_world_service::consensus_action_payload::*;
    let (_, origin, commands) = registered();
    let parent = origin.head();
    let (id, encoded) = participant_control::encode(parent, &commands[0]).unwrap();
    let mut envelope = decode_consensus_action_payload_envelope(&encoded).unwrap();
    let check = |bytes: &[u8]| {
        assert_formal_writer_control_err(
            &participant_control::decode(parent, id, bytes),
            "unexpected frame",
        );
    };
    check(&[]);
    check(&vec![0; 16 * 1024 + 1]);
    envelope.version = 2;
    check(&encode_consensus_action_payload(&envelope).unwrap());
    envelope.version = 1;
    for (key, value) in [
        ("deadline_unix_ms", serde_json::json!(99)),
        ("unknown", serde_json::json!(true)),
        ("correlation", serde_json::Value::Null),
    ] {
        let mut changed = envelope.clone();
        let ConsensusActionPayloadBody::RuntimeAction {
            action: oasis7_runtime::Action::WorldServiceIntent { request },
        } = &mut changed.body
        else {
            panic!("expected service command")
        };
        request[key] = value;
        check(&encode_consensus_action_payload(&changed).unwrap());
    }
}

#[path = "formal_control_material_tests.rs"]
mod material_tests;

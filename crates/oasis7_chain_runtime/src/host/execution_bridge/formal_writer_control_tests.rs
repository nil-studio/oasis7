//! Real World and private publication I/O with test authority keys. The
//! synthetic successor commits only the journal under test. It cannot be
//! submitted as an executable package and does not enable participant writes.
use super::*;
use crate::formal_live_survivor_participant_policy::install_for_identity;
use oasis7_agent_api::game::{
    DecimalU64, GAME_PARTICIPANT_ADMISSION_DOMAIN, GAME_PARTICIPANT_REGISTER_DOMAIN,
    GameIdentityNamespaceV1, GameParticipantAdmissionV1, GameParticipantRegisterV1,
};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_runtime::{
    formal_read_fixtures as fixtures,
    service_admission::{participant, participant_policy::policy_digest},
};
use oasis7_world_service::authority::sign_read_request;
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
    let authorize = ControlIntentV1 {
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
    let accept = ControlIntentV1 {
        operation_id: "device-b".into(),
        change: ControlChangeV1::Handover {
            grant_id: "authorize".into(),
            device: device_fingerprint(&fixtures::key(73).verifying_key().to_bytes()),
        },
        ..authorize.clone()
    };
    let mut b = signed(accept.clone(), DEVICE_ACCEPT, 73);
    b.fresh_issuer_signature = Some(signed(accept, FRESH_ADMISSION, 71).signer.signature_hex);
    (world, origin, [signed(authorize, OWNER_GRANT, 72), b])
}

fn fixture(
    original: &World,
    parent: &VerifiedFormalReadAnchorV1,
    proofs: &[ControlProofV1],
) -> (Published, VerifiedFormalCommitV1) {
    let run = DetachedControlJournal::stage(original, proofs).unwrap();
    let (_, _, template) = fixtures::actual_world_successor_fixture(parent, original.clone());
    let frozen = template.decision.frozen;
    let mut record = template.decision.record;
    let journal = run.journal();
    let events = &journal.events[original.journal().events.len()..];
    record.event_root = blake3_hex(&to_cbor(events).unwrap());
    record.after_state_root = run.after_state_root().unwrap();
    record
        .artifact_roots
        .insert(ArtifactRole::Snapshot, record.after_state_root.clone());
    let mut objects = BTreeMap::new();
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
        frozen,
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
        let restored = recover(&root, &world, &origin, &head).unwrap();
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

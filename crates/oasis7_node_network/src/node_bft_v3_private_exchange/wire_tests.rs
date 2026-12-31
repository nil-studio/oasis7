//! Compact protocol framing only: these vectors do not prove World execution,
//! current issuer permission, provider custody, or active membership.
use super::super::{package, staging::PrivateStage};
use super::*;
use ed25519_dalek::{Signer, SigningKey};
use oasis7_bft_protocol::{
    v2::{BftScopeV2, BftValidatorTransitionV2, BftValidatorV2},
    v3::BftBlockHeaderV3,
};
use oasis7_client_api::{
    world_service::WorldIdentity,
    world_service_full_sync::{FormalNodeReadGrantBodyV1, FormalNodeReadRoleV1},
};
use oasis7_consensus::tendermint_v2::BftValidatorSetV2;
use oasis7_consensus::tendermint_v3::FormalBftExecutionCommitmentV1;
use std::{io::Write, time::Duration};

fn hash(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
fn large_transition_value() -> BftHeaderValueV3 {
    let scope = BftScopeV2 {
        world_id: "wire-boundary".into(),
        chain_id: "chain".into(),
        genesis_hash: hash(1),
    };
    let validators: Vec<_> = (0u16..256)
        .map(|i| {
            let mut seed = [19; 32];
            seed[..2].copy_from_slice(&i.to_be_bytes());
            BftValidatorV2 {
                validator_id: format!("{i:03}-{}", "v".repeat(252)),
                public_key_hex: hex::encode(
                    SigningKey::from_bytes(&seed).verifying_key().to_bytes(),
                ),
                voting_power: 1,
            }
        })
        .collect();
    assert!(validators.iter().all(|v| v.validator_id.len() == 256));
    let set = BftValidatorSetV2::new(scope.clone(), validators.clone()).unwrap();
    let transition = BftValidatorTransitionV2 {
        source_commit_ref: hash(2),
        source_state_root: hash(3),
        source_profile: "bft".into(),
        source_epoch: 0,
        target_epoch: 2,
        epoch_length_ticks: 2,
        mapping_ruleset_hash: hash(4),
        scheduled_height: 2,
        activation_height: 4,
        old_validator_set_hash: hash(5),
        new_validators: validators,
        new_validator_set_hash: set.set_hash().into(),
        governance_action_digest: hash(6),
        projected_registry_digest: hash(7),
    };
    transition.validate().unwrap();
    let commitment = FormalBftExecutionCommitmentV1 {
        domain: "oasis7.formal.bft.execution.v1".into(),
        schema_version: 1,
        profile: "bft".into(),
        profile_version: 1,
        activation_digest: hash(8),
        scope,
        height: 2,
        parent_tick: 1,
        parent_commit_ref: hash(2),
        parent_semantic_state_root: hash(3),
        authority_epoch: 1,
        active_validator_set_hash: hash(5),
        schedule_policy_hash: hash(4),
        manifest_hash: hash(9),
        post_manifest_hash: hash(10),
        action_root: hash(11),
        event_root: hash(12),
        execution_state_root: hash(13),
        state_root: hash(14),
        projection_root: hash(15),
        result_root: hash(16),
        transition: Some(transition),
        transition_ref: None,
    };
    let value = BftHeaderValueV3 {
        header: BftBlockHeaderV3 {
            protocol_version: 3,
            execution_commitment_hash: commitment.digest().unwrap(),
            actions_cbor_digest: hash(17),
        },
        execution_commitment: commitment,
    };
    value.validate_binding().unwrap();
    value
}
fn target(value: &BftHeaderValueV3, kind: NodeBftPrivateFetchKindV3) -> Target {
    Target {
        context: BftPeerContextV3 {
            scope: value.execution_commitment.scope.clone(),
            activation_digest: value.execution_commitment.activation_digest.clone(),
            target_digest: hash(18),
        },
        height: value.execution_commitment.height,
        header_id: value.block_id().unwrap(),
        execution_commitment_hash: value.header.execution_commitment_hash.clone(),
        kind,
        requester_peer_id: libp2p::PeerId::random().to_string(),
        serving_peer_id: libp2p::PeerId::random().to_string(),
        nonce: hash(19),
        operation: BftCandidateReadOperationV3::Manifest,
    }
}
fn pending(value: &BftHeaderValueV3) -> Request {
    let target = target(value, NodeBftPrivateFetchKindV3::PendingCandidate);
    let key = SigningKey::from_bytes(&[21; 32]);
    let public = hex::encode(key.verifying_key().to_bytes());
    let body = target
        .pending_body(value, "validator".into(), public.clone(), hash(20), 1)
        .unwrap();
    let proof = BftCandidateReadProofV3::sign(body.clone(), &key).unwrap();
    proof.verify_for(&body, &public).unwrap();
    Request {
        domain: DOMAIN.into(),
        schema_version: 2,
        target,
        authorization: NodeBftPrivateReadAuthorizationV3::Pending(Box::new(proof)),
        chunk_index: None,
    }
}
fn committed(value: &BftHeaderValueV3) -> Request {
    let target = target(value, NodeBftPrivateFetchKindV3::CommittedState);
    let reader = SigningKey::from_bytes(&[22; 32]);
    let subject = hex::encode(reader.verifying_key().to_bytes());
    let grant = FormalNodeReadGrantV1::sign(
        FormalNodeReadGrantBodyV1 {
            schema_version: 1,
            world: WorldIdentity {
                world_id: target.context.scope.world_id.clone(),
                genesis_digest: target.context.scope.genesis_hash.clone(),
            },
            chain_id: target.context.scope.chain_id.clone(),
            node_public_key: subject.clone(),
            role: FormalNodeReadRoleV1::FullReadOnly,
            grant_epoch: 1,
            authority_epoch: 1,
            not_before_unix_ms: 1,
            expires_unix_ms: 1000,
        },
        &hex::encode([23; 32]),
    )
    .unwrap();
    let payload = committed_payload(&target, &grant, &subject).unwrap();
    let signature = hex::encode(reader.sign(&payload).to_bytes());
    verify_signature(&subject, &payload, &signature).unwrap();
    Request {
        domain: DOMAIN.into(),
        schema_version: 2,
        target,
        authorization: NodeBftPrivateReadAuthorizationV3::Committed(Box::new(
            NodeBftCommittedReadAuthorizationV3 {
                grant,
                subject_public_key: subject,
                signature_hex: signature,
            },
        )),
        chunk_index: None,
    }
}
#[test]
fn compact_wire2_real_signed_requests_fit_with_maximum_transition() {
    let value = large_transition_value();
    assert!(encode(&value).unwrap().len() > MAX_FRAME);
    assert_eq!(
        encode_frame(&value).unwrap_err(),
        "private frame exceeds 64KiB"
    );
    for request in [pending(&value), committed(&value)] {
        request.validate().unwrap();
        request.target.validate_value(&value).unwrap();
        let bytes = encode_frame(&request).unwrap();
        assert!(bytes.len() < MAX_FRAME);
        let decoded: Request = decode_frame(&bytes).unwrap();
        decoded.validate().unwrap();
        decoded.target.validate_value(&value).unwrap();
    }
}
#[test]
fn compact_wire2_exact_value_binding_rejects_changed_identity() {
    let value = large_transition_value();
    let original = target(&value, NodeBftPrivateFetchKindV3::PendingCandidate);
    for field in 0..3 {
        let mut changed = original.clone();
        match field {
            0 => changed.height += 1,
            1 => changed.header_id = hash(90),
            _ => changed.execution_commitment_hash = hash(91),
        }
        changed.validate().unwrap();
        assert_eq!(
            changed.validate_value(&value).unwrap_err(),
            "private compact target differs from original public value"
        );
    }
}
#[test]
fn compact_wire2_rejects_old_domain_schema_noncanonical_and_trailing() {
    let value = large_transition_value();
    let request = pending(&value);
    for (domain, schema) in [("oasis7.bft.private-candidate.exchange.v1", 2), (DOMAIN, 1)] {
        let mut old = request.clone();
        old.domain = domain.into();
        old.schema_version = schema;
        let decoded: Request = decode_frame(&encode_frame(&old).unwrap()).unwrap();
        let err = decoded.validate().unwrap_err();
        assert!(
            err == "private request domain/schema"
                || err == "private manifest/package operation/schema mismatch",
            "{err}"
        );
    }
    let mut trailing = encode_frame(&request).unwrap();
    trailing.push(0);
    assert_eq!(
        decode_frame::<Request>(&trailing).unwrap_err(),
        "private CBOR trailing"
    );
    assert_eq!(
        decode_frame::<u64>(&[0x18, 0x01]).unwrap_err(),
        "noncanonical private typed frame"
    );
    assert_eq!(decode_frame::<u64>(&[0x01]).unwrap(), 1);
}

pub(in super::super) fn candidate_fixture(
    actions: &[crate::NodeConsensusAction],
) -> NodeBftPrivateCandidatePackageV3 {
    let mut value = large_transition_value();
    let actions_cbor = encode(&actions).unwrap();
    value.execution_commitment.action_root = crate::compute_consensus_action_root(actions).unwrap();
    value.header.execution_commitment_hash = value.execution_commitment.digest().unwrap();
    value.header.actions_cbor_digest =
        oasis7_bft_protocol::v3::actions_cbor_digest_v3(&actions_cbor).unwrap();
    NodeBftPrivateCandidatePackageV3 {
        candidate: crate::NodeBftPrivateCandidateV3 {
            public_value: value,
            actions_cbor,
        },
        dependency_nodes: vec![],
    }
}
pub(in super::super) fn stage(bytes: &[u8]) -> (PrivateStage, Manifest) {
    let mut stage =
        PrivateStage::new(bytes.len(), Instant::now() + Duration::from_secs(60)).unwrap();
    stage.write_all(bytes).unwrap();
    (
        stage,
        Manifest {
            package_digest: package::package_digest(bytes),
            total_bytes: bytes.len() as u64,
            chunk_size: CHUNK,
            total_chunks: bytes.len().div_ceil(CHUNK as usize) as u32,
        },
    )
}
#[test]
fn staged_candidate_accepts_maximum_public_value_and_near_capacity_closure() {
    use oasis7_formal_protocol::controlled_authority::formal::business_index::{
        BusinessIndexLeafKindV1, BusinessIndexLeafV1, BusinessIndexNodeV1,
    };
    let actions =
        [
            crate::NodeConsensusAction::from_payload(1, "staging", vec![0; 1024 * 1024 - 512])
                .unwrap(),
        ];
    let mut p = candidate_fixture(&actions);
    for index in 0u32..4096 {
        let bytes = BusinessIndexNodeV1::leaf(BusinessIndexLeafV1 {
            key_digest: blake3::hash(&index.to_be_bytes()).to_hex().to_string(),
            kind: BusinessIndexLeafKindV1::Outcome,
            canonical_value: vec![42; 16 * 1024 - 128],
        })
        .unwrap()
        .encode()
        .unwrap();
        p.dependency_nodes
            .push((blake3::hash(&bytes).to_hex().to_string(), bytes));
    }
    p.dependency_nodes.sort_by(|a, b| a.0.cmp(&b.0));
    let expected = p.candidate.public_value.clone();
    let bytes = package::encode_package(&p).unwrap();
    assert!(bytes.len() > 65 * 1024 * 1024 && bytes.len() < MAX_PACKAGE);
    // A near-capacity canonical package is encoded into one exact-reserved
    // Vec; the sender cannot hide geometric spare bytes from its cache cap.
    assert!(bytes.capacity() <= MAX_PACKAGE);
    assert!(bytes.capacity() >= bytes.len());
    let (stage, manifest) = stage(&bytes);
    drop(bytes);
    drop(p);
    let decoded = package::decode_staged(stage, &manifest).unwrap();
    assert_eq!(decoded.candidate.public_value, expected);
    assert_eq!(decoded.dependency_nodes.len(), 4096);
    let payload_capacity: usize = decoded
        .dependency_nodes
        .iter()
        .map(|(_, b)| b.capacity())
        .sum();
    assert!(payload_capacity <= 64 * 1024 * 1024);
    assert!(decoded.candidate.actions_cbor.len() > 1024 * 1024 - 1024);
}
#[test]
fn staged_candidate_rejects_wrong_original_and_noncanonical_fields() {
    let bytes = package::encode_package(&candidate_fixture(&[])).unwrap();
    assert!(bytes.capacity() <= MAX_PACKAGE);
    for field in 0..3 {
        let (stage, mut manifest) = stage(&bytes);
        match field {
            0 => manifest.package_digest = hash(99),
            1 => manifest.total_bytes -= 1,
            _ => manifest.total_bytes += 1,
        }
        let err = package::decode_staged(stage, &manifest).unwrap_err();
        assert!(
            err == "private package original digest/length mismatch"
                || err == "private package stream validation"
                || err.contains("private"),
            "{err}"
        );
    }
    let mut cases = vec![bytes[..bytes.len() - 1].to_vec()];
    let mut trailing = bytes.clone();
    trailing.push(0);
    cases.push(trailing);
    for key in ["unknown", "schema_version"] {
        let mut extra = bytes.clone();
        assert_eq!(extra[0], 0xa5);
        extra[0] = 0xa6;
        extra.extend(encode(&key).unwrap());
        extra.push(1);
        cases.push(extra);
    }
    let key = b"schema_version";
    let offset = bytes.windows(key.len()).position(|v| v == key).unwrap() + key.len();
    let mut noncanonical = bytes;
    noncanonical.splice(offset..offset + 1, [0x18, 0x01]);
    cases.push(noncanonical);
    for bytes in cases {
        let (stage, manifest) = stage(&bytes);
        let err = package::decode_staged(stage, &manifest).unwrap_err();
        assert!(
            err == "private package stream validation"
                || err == "private package original digest/length mismatch"
                || err.contains("private"),
            "{err}"
        );
    }
}

#[test]
fn explicit_schema3_candidate_binary_batches_keep_legacy_frames_and_request_authority() {
    let value = large_transition_value();
    let manifest = Manifest {
        package_digest: hash(29),
        total_bytes: u64::from(CHUNK * BATCH_CHUNKS) + 7,
        chunk_size: CHUNK,
        total_chunks: BATCH_CHUNKS + 1,
    };
    manifest.operation().validate().unwrap();
    let mut request = pending(&value);
    let original_request = encode_frame(&request).unwrap();
    request.target.operation = manifest.operation();
    request.chunk_index = Some(0);
    request.schema_version = 3;
    let key = SigningKey::from_bytes(&[21; 32]);
    let key_hex = hex::encode(key.verifying_key().to_bytes());
    let body = request
        .target
        .pending_body(&value, "validator".into(), key_hex.clone(), hash(20), 1)
        .unwrap();
    let proof = BftCandidateReadProofV3::sign(body.clone(), &key).unwrap();
    proof.verify_for(&body, &key_hex).unwrap();
    request.authorization = NodeBftPrivateReadAuthorizationV3::Pending(Box::new(proof));
    request.validate().unwrap();
    assert_eq!(
        request.batch_range().unwrap(),
        (0, (CHUNK * BATCH_CHUNKS) as usize)
    );

    let raw_request = encode_frame(&request).unwrap();
    let decoded_request: Request = decode_frame(&raw_request).unwrap();
    decoded_request.validate().unwrap();
    assert_eq!(
        decoded_request.request_digest().unwrap(),
        request.request_digest().unwrap()
    );

    let binary_bytes = vec![0xa7; (CHUNK * BATCH_CHUNKS) as usize];
    let response = Response {
        domain: DOMAIN.into(),
        request_digest: request.request_digest().unwrap(),
        manifest: manifest.clone(),
        chunk_index: Some(0),
        chunk_hex: None,
        batch_bytes: Some(BatchBytes::new(binary_bytes.clone()).unwrap()),
    };
    let encoded = encode_frame(&response).unwrap();
    assert!(encoded.len() < MAX_FRAME);
    let decoded: Response = decode_frame(&encoded).unwrap();
    assert_eq!(decoded.batch_bytes.unwrap().as_slice(), binary_bytes);
    assert!(decoded.chunk_hex.is_none());

    request.chunk_index = Some(BATCH_CHUNKS);
    request.validate().unwrap();
    assert_eq!(
        request.batch_range().unwrap(),
        (
            (CHUNK * BATCH_CHUNKS) as usize,
            (CHUNK * BATCH_CHUNKS) as usize + 7
        )
    );
    let last = Response {
        domain: DOMAIN.into(),
        request_digest: request.request_digest().unwrap(),
        manifest,
        chunk_index: Some(BATCH_CHUNKS),
        chunk_hex: None,
        batch_bytes: Some(BatchBytes::new(vec![0xc9; 7]).unwrap()),
    };
    let decoded: Response = decode_frame(&encode_frame(&last).unwrap()).unwrap();
    assert_eq!(decoded.batch_bytes.unwrap().as_slice(), &[0xc9; 7]);

    request.chunk_index = Some(1);
    assert_eq!(
        request.validate().unwrap_err(),
        "private batch schema/start chunk alignment"
    );
    request.chunk_index = Some(6);
    assert!(
        request.validate().unwrap_err().contains("chunk"),
        "out-of-range batch start chunk must fail"
    );
    request.chunk_index = None;
    assert_eq!(
        request.validate().unwrap_err(),
        "private manifest/package operation/schema mismatch"
    );
    request.chunk_index = Some(0);
    request.schema_version = 4;
    assert_eq!(
        request.validate().unwrap_err(),
        "private manifest/package operation/schema mismatch"
    );

    // Schema-2 manifest and its request digest remain byte-for-byte canonical.
    let old: Request = decode_frame(&original_request).unwrap();
    old.validate().unwrap();
    assert_eq!(encode_frame(&old).unwrap(), original_request);
    assert_eq!(
        BatchBytes::new(Vec::new()).unwrap_err(),
        "private binary batch byte capacity"
    );
    assert_eq!(
        BatchBytes::new(vec![0; (CHUNK * BATCH_CHUNKS) as usize + 1]).unwrap_err(),
        "private binary batch byte capacity"
    );

    // A correctly framed but oversized CBOR bstr must fail at the bounded
    // visitor, before a caller could treat it as valid binary material.
    let mut malicious = vec![0x59, 0xc0, 0x01];
    malicious.resize(3 + (CHUNK * BATCH_CHUNKS) as usize + 1, 1);
    assert_eq!(
        decode_frame::<BatchBytes>(&malicious).unwrap_err(),
        "private CBOR string capacity"
    );

    let weak_identity_point_key = "01".to_string() + &"00".repeat(31);
    let zero_signature = "00".repeat(64);
    assert_eq!(
        verify_signature(&weak_identity_point_key, b"reader-payload", &zero_signature).unwrap_err(),
        "private reader key is weak"
    );
}

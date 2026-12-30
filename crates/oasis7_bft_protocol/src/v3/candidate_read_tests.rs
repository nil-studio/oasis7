use super::*;
fn h(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
fn body() -> BftCandidateReadBodyV3 {
    BftCandidateReadBodyV3 {
        schema_version: 3,
        activation_digest: h(1),
        target_digest: h(2),
        scope: BftScopeV2 {
            world_id: "read-proof-world".into(),
            chain_id: "chain".into(),
            genesis_hash: h(3),
        },
        validator_id: "validator".into(),
        validator_public_key_hex: hex::encode(
            SigningKey::from_bytes(&[17; 32]).verifying_key().to_bytes(),
        ),
        candidate_policy_digest: h(21),
        candidate_grant_generation: 1,
        authority_epoch: 1,
        active_validator_set_hash: h(4),
        schedule_policy_hash: h(5),
        candidate_height: 9,
        parent_height: 8,
        parent_commit_ref: h(6),
        parent_state_root: h(7),
        parent_manifest_hash: h(8),
        header_id: h(9),
        execution_commitment_hash: h(10),
        requester_peer_id: "QmYwAPJzv5CZsnAzt8auVZRnGiRAkCfE2xJznsUKWK8GWX".into(),
        serving_peer_id: "QmYwAPJzv5CZsnAzt8auVZRnGiRAkCfE2xJznsUKWK8GWX".into(),
        nonce: h(11),
        operation: BftCandidateReadOperationV3::Manifest,
    }
}
#[test]
fn candidate_read_proof_binds_exact_context_and_new_grant_generation() {
    let body = body();
    let key = SigningKey::from_bytes(&[17; 32]);
    let proof = BftCandidateReadProofV3::sign(body.clone(), &key).unwrap();
    proof
        .verify_for(&body, &body.validator_public_key_hex)
        .unwrap();
    let base_body_json = serde_json::to_value(&body).unwrap();
    for field in [
        "activation_digest",
        "target_digest",
        "candidate_policy_digest",
        "nonce",
        "header_id",
        "validator_public_key_hex",
    ] {
        let mut wrong = base_body_json.clone();
        wrong[field] = serde_json::Value::String(h(99));
        let wrong: BftCandidateReadBodyV3 = serde_json::from_value(wrong).unwrap();
        assert_candidate_read_v3_err(
            proof.verify_for(&wrong, &body.validator_public_key_hex),
            "proof .verify_for(&wrong, &body.validator_public_key_hex)",
        );
    }
    let mut replacement = body.clone();
    replacement.candidate_grant_generation += 1;
    assert_candidate_read_v3_err(
        proof.verify_for(&replacement, &body.validator_public_key_hex),
        "proof .verify_for(&replacement, &body.validator_public_key_hex)",
    );
    let mut forged = proof.clone();
    forged.body = replacement.clone();
    assert_candidate_read_v3_err(
        forged.verify_for(&replacement, &body.validator_public_key_hex),
        "forged .verify_for(&replacement, &body.validator_public_key_hex)",
    );
    let mut crossed = proof;
    crossed.signature_hex = hex::encode(
        key.sign(&domain_framed("oasis7.bft.vote.v3.sign", &body).unwrap())
            .to_bytes(),
    );
    assert_candidate_read_v3_err(
        crossed.verify_for(&body, &body.validator_public_key_hex),
        "crossed .verify_for(&body, &body.validator_public_key_hex)",
    );
}
#[test]
fn candidate_read_manifest_cannot_authorize_package_or_out_of_range_chunk() {
    assert_candidate_read_v3_err(
        body().operation.chunk_range(0),
        "body().operation.chunk_range(0)",
    );
    let op = BftCandidateReadOperationV3::Package {
        package_digest: h(1),
        total_bytes: 16_385,
        chunk_size: 16_384,
        total_chunks: 2,
    };
    assert_eq!(op.chunk_range(0).unwrap(), (0, 16_384));
    assert_eq!(op.chunk_range(1).unwrap(), (16_384, 1));
    assert_candidate_read_v3_err(op.chunk_range(2), "op.chunk_range(2)");
    for (bytes, size, count) in [
        (0, 1, 0),
        (1, 0, 1),
        (1, 16_385, 1),
        (16_385, 16_384, 1),
        (u64::MAX, 1, 1),
        (BFT_CANDIDATE_READ_MAX_PACKAGE_BYTES_V3 + 1, 16_384, 1),
    ] {
        assert_candidate_read_v3_err(
            BftCandidateReadOperationV3::Package {
                package_digest: h(1),
                total_bytes: bytes,
                chunk_size: size,
                total_chunks: count,
            }
            .validate(),
            "BftCandidateReadOperationV3::Package { package_digest: h(1), total_bytes",
        );
    }
}
#[test]
fn candidate_read_structure_never_accepts_private_inputs_or_unbounded_strings() {
    let mut value = serde_json::to_value(body()).unwrap();
    value["actions_cbor"] = serde_json::json!([1, 2, 3]);
    assert_candidate_read_v3_err(
        serde_json::from_value::<BftCandidateReadBodyV3>(value),
        "serde_json::from_value::<BftCandidateReadBodyV3>(value)",
    );
    let mut value = serde_json::to_value(body()).unwrap();
    value["activation_digest"] = serde_json::Value::String("a".repeat(129));
    assert_candidate_read_v3_err(
        serde_json::from_value::<BftCandidateReadBodyV3>(value),
        "serde_json::from_value::<BftCandidateReadBodyV3>(value)",
    );
    let mut value = body();
    value.parent_height = u64::MAX;
    value.candidate_height = 0;
    assert_candidate_read_v3_err(value.validate(), "value.validate()");
    let mut value = body();
    value.candidate_grant_generation = 0;
    assert_candidate_read_v3_err(value.validate(), "value.validate()");
    let mut value = body();
    value.requester_peer_id = "self-reported-peer".into();
    assert_candidate_read_v3_err(value.validate(), "value.validate()");
    let mut value = body();
    value.requester_peer_id = "a".repeat(128);
    assert_candidate_read_v3_err(value.validate(), "value.validate()");
    for bad in ["val\0id", "val\x1bid", "val\u{7f}id"] {
        let mut value = body();
        value.validator_id = bad
            .replace("\\0", "\0")
            .replace("\\x1b", "\x1b")
            .replace("\\u{7f}", "\u{7f}");
        assert_eq!(
            value.validate().unwrap_err(),
            "candidate read schema/height/validator bounds"
        );
    }
}

fn assert_candidate_read_v3_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected candidate read v3 rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

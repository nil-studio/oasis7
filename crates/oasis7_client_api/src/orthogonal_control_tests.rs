use super::*;
use crate::world_service::{
    private_goal::verify_owner_signature_strict, sign_read_request, signing_bytes,
};
#[test]
fn node_bigint_vector_preserves_numeric_cbor_and_the_existing_signature() {
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../fixtures/orthogonal-control/authority-nonce-v1.json"
    ))
    .unwrap();
    let request: AuthorityRequest = serde_json::from_value(vector["request"].clone()).unwrap();
    assert_eq!(request.nonce.get(), u64::MAX);
    let path = crate::orthogonal_response::ControlKind::Authority.path();
    let image = signing_bytes(path, &request).unwrap();
    assert_eq!(
        hex::encode(&image),
        vector["canonical_hex"].as_str().unwrap()
    );
    let signed = sign_read_request(path, request, &hex::encode([7; 32])).unwrap();
    assert_eq!(
        signed.signature_hex,
        vector["signature_hex"].as_str().unwrap()
    );
    verify_owner_signature_strict(
        path,
        &signed.request,
        &signed.subject_public_key,
        &signed.signature_hex,
    )
    .unwrap();
    let raw = serde_json::to_vec(&signed).unwrap();
    let decoded = decode_control::<AuthorityRequest>(&raw).unwrap();
    assert_eq!(decoded.request.nonce.get(), u64::MAX);
    for nonce in [
        serde_json::json!(u64::MAX),
        serde_json::json!("01"),
        serde_json::json!("-1"),
        serde_json::json!("18446744073709551616"),
    ] {
        let mut changed = serde_json::to_value(&signed).unwrap();
        changed["request"]["nonce"] = nonce;
        assert_orthogonal_control_err(
            decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap()),
            "decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap(",
        );
    }
    let text = String::from_utf8(raw).unwrap();
    let duplicate = text.replacen("\"nonce\":", "\"nonce\":\"1\",\"nonce\":", 1);
    assert_orthogonal_control_err(
        decode_control::<AuthorityRequest>(duplicate.as_bytes()),
        "decode_control::<AuthorityRequest>(duplicate.as_bytes())",
    );
    let mut changed = serde_json::to_value(&signed).unwrap();
    changed["extra"] = true.into();
    assert_orthogonal_control_err(
        decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap()),
        "decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap(",
    );
    changed.as_object_mut().unwrap().remove("extra");
    changed["request"]["extra"] = true.into();
    assert_orthogonal_control_err(
        decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap()),
        "decode_control::<AuthorityRequest>(&serde_json::to_vec(&changed).unwrap(",
    );
    assert_orthogonal_control_err(
        decode_control::<AuthorityRequest>(&vec![b' '; 4097]),
        "decode_control::<AuthorityRequest>(&vec![b' '; 4097])",
    );
}

#[test]
fn signed_owner_view_preserves_negative_and_large_resource_balances() {
    use crate::world_service::{
        VIEW_PATH, WorldIdentity, request_digest, resource_basis::ResourceDecimalI64V1,
        sign_service_response,
    };
    use ed25519_dalek::SigningKey;
    let world = WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    };
    let master = SigningKey::from_bytes(&[5; 32]);
    let mut cert = SessionDelegationCert {
        world_id: oasis7_proto::orthogonal_intent::world_wire_id("world", "genesis"),
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes(),
        session_epoch: 1,
        issued_at_tick: 1,
        expires_at_tick: 4,
        allowed_scope_mask: SCOPE_PROJECTION_READ,
        max_quota_spend: 6,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    let request = SessionViewRequest {
        world_wire_id: cert.world_id,
        actor_pubkey: cert.actor_id,
        session_epoch: 1,
        nonce: 1.into(),
        agent_id: "agent".into(),
    };
    let raw = serde_json::to_vec(
        &sign_read_request(VIEW_PATH, request.clone(), &hex::encode([8; 32])).unwrap(),
    )
    .unwrap();
    let payload = SessionView {
        request,
        world: world.clone(),
        commit_tick: 3.into(),
        simulation_tick: 2.into(),
        root_digest: [6; 32],
        authority: SessionAuthority {
            active: true,
            active_session_epoch: cert.session_epoch,
            session_pubkey: cert.session_pubkey,
            certificate_digest: *blake3::hash(&cert.encode()).as_bytes(),
            allowed_scope_mask: cert.allowed_scope_mask.into(),
            cumulative_quota_spend: 3.into(),
            max_quota_spend: cert.max_quota_spend.into(),
        },
        last_committed_seq: Some(u64::MAX.into()),
        electricity: ResourceDecimalI64V1(-3),
        data: ResourceDecimalI64V1(i64::MAX),
    };
    let key = hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes());
    let signed = sign_service_response(
        VIEW_PATH,
        request_digest(VIEW_PATH, &raw.as_slice()).unwrap(),
        payload.clone(),
        &hex::encode([7; 32]),
    )
    .unwrap();
    let encoded = serde_json::to_vec(&signed).unwrap();
    assert_eq!(
        verify_session_view(&raw, &cert, &encoded, &world, &key).unwrap(),
        payload
    );
    // A second valid delegation for this same signer and epoch is not interchangeable.
    let mut replaced = cert.clone();
    replaced.expires_at_tick += 1;
    replaced.sign(&master).unwrap();
    assert_orthogonal_control_err(
        verify_session_view(&raw, &replaced, &encoded, &world, &key),
        "verify_session_view(&raw, &replaced, &encoded, &world, &key)",
    );
    // A service signature alone cannot authorize another master or a different session.
    for change in [
        |p: &mut SessionView| p.request.actor_pubkey[0] ^= 1,
        |p: &mut SessionView| p.authority.active_session_epoch += 1,
        |p: &mut SessionView| p.authority.allowed_scope_mask = 0.into(),
        |p: &mut SessionView| p.last_committed_seq = Some(0.into()),
    ] {
        let mut wrong = payload.clone();
        change(&mut wrong);
        let original = serde_json::to_vec(
            &sign_read_request(VIEW_PATH, wrong.request.clone(), &hex::encode([8; 32])).unwrap(),
        )
        .unwrap();
        let response = sign_service_response(
            VIEW_PATH,
            request_digest(VIEW_PATH, &original.as_slice()).unwrap(),
            wrong,
            &hex::encode([7; 32]),
        )
        .unwrap();
        assert_orthogonal_control_err(
            verify_session_view(
                &original,
                &cert,
                &serde_json::to_vec(&response).unwrap(),
                &world,
                &key,
            ),
            "verify_session_view( &original, &cert, &serde_json::to_vec(&response).un",
        );
    }
    let mut altered = signed;
    altered.payload.electricity.0 = 3;
    assert_orthogonal_control_err(
        verify_session_view(
            &raw,
            &cert,
            &serde_json::to_vec(&altered).unwrap(),
            &world,
            &key,
        ),
        "verify_session_view( &raw, &cert, &serde_json::to_vec(&altered).unwrap()",
    );
}

fn assert_orthogonal_control_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected orthogonal control rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

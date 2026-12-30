use super::*;

pub(super) fn signed_authority_query(
    cert: &SessionDelegationCert,
    nonce: u64,
    valid: bool,
) -> Vec<u8> {
    let mut signed = sign_read_request(
        ControlKind::Authority.path(),
        AuthorityRequest {
            world_wire_id: cert.world_id,
            actor_pubkey: cert.actor_id,
            nonce: nonce.into(),
        },
        &hex::encode([72; 32]),
    )
    .unwrap();
    if !valid {
        signed.signature_hex = "00".repeat(64);
    }
    serde_json::to_vec(&signed).unwrap()
}

pub(super) fn authority_get(original: &[u8], extra_header: &str) -> Vec<u8> {
    format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\n{extra_header}\r\n",
        ControlKind::Authority.path(),
        hex::encode(original),
    )
    .into_bytes()
}

pub(super) fn assert_paged_authority(
    client: &Client,
    cert: &SessionDelegationCert,
    tick: u64,
    revoked: bool,
) -> u64 {
    let original = signed_authority_query(cert, tick, true);
    let expected = ExpectedResponse::new(
        ControlKind::Authority,
        client.world.clone(),
        hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
        &original,
    )
    .unwrap();
    let delivered = client.response(&authority_get(&original, ""));
    let verified = verify_response(&expected, &delivered)
        .unwrap()
        .into_authority(cert.actor_id)
        .unwrap();
    assert_eq!(verified.payload().current_tick.get(), tick);
    let ControlResult::Authority {
        next_registration_epoch,
        next_revocation_nonce,
        authority: Some(authority),
        ..
    } = &verified.payload().result
    else {
        panic!("retained Authority view")
    };
    assert_eq!(authority.active, !revoked);
    assert_eq!(
        authority.active_session_epoch,
        cert.session_epoch + u32::from(revoked)
    );
    assert_eq!(*next_registration_epoch, Some(cert.session_epoch + 1));
    assert_eq!(
        next_revocation_nonce.unwrap().get(),
        if revoked { 2 } else { 1 }
    );
    assert_eq!(authority.session_pubkey, cert.session_pubkey);
    assert_eq!(
        authority.certificate_digest,
        *blake3::hash(&cert.encode()).as_bytes()
    );
    assert_eq!(authority.allowed_scope_mask.get(), cert.allowed_scope_mask);
    assert_eq!(authority.max_quota_spend.get(), cert.max_quota_spend);
    authority.cumulative_quota_spend.get()
}

pub(crate) fn successor_session(
    cert: &SessionDelegationCert,
) -> (SessionDelegationCert, SessionRevocation) {
    let master = SigningKey::from_bytes(&[72; 32]);
    let mut successor = cert.clone();
    successor.session_epoch = 1;
    successor.session_pubkey = SigningKey::from_bytes(&[91; 32]).verifying_key().to_bytes();
    successor.issued_at_tick = 4;
    successor.sign(&master).unwrap();
    let mut revoke = SessionRevocation {
        world_id: successor.world_id,
        actor_id: successor.actor_id,
        revoked_epoch: successor.session_epoch,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&master).unwrap();
    (successor, revoke)
}

pub(super) fn authority_post(kind: ControlKind, original: &[u8]) -> Vec<u8> {
    let mut request = format!(
        "POST {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
        kind.path(),
        original.len()
    )
    .into_bytes();
    request.extend_from_slice(original);
    request
}

pub(super) fn finish(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(child.wait().unwrap().success());
}
pub(super) fn posts(originals: &[Vec<u8>], certificate: &str) -> Vec<Vec<u8>> {
    originals.iter().map(|wire| {
        let mut post = format!(
            "POST /v1/intents HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Oasis7-Session-Certificate: {certificate}\r\n\r\n",
            wire.len()
        ).into_bytes();
        post.extend_from_slice(wire);
        post
    }).collect()
}

// Each receipt came from the same physical commit. Sequence two expired
// with an unavailable blob; historical retry must not acquire that object.
pub(crate) fn retry_group(dir: &Path, child: &mut Child, wire: &[u8], expected: &[u8]) {
    let replacement = Client::ready(child, &dir.join("replacement"));
    let (cert, _) = group_tail::sign_original(
        world_wire_id(
            &replacement.world.world_id,
            &replacement.world.genesis_digest,
        ),
        true,
    );
    let originals: [Vec<u8>; 3] = serde_cbor::from_slice(wire).unwrap();
    let receipts: [IntentReceipt; 3] = serde_cbor::from_slice(expected).unwrap();
    for (i, receipt) in receipts.iter().enumerate() {
        assert_eq!(receipt.commit_tick.get(), COMMIT);
        assert_eq!(receipt.client_seq.get(), i as u64 + 1);
        assert_eq!(receipt.outcome_code, u16::from(i == 1));
        assert_eq!(
            receipt.original_intent_digest,
            *blake3::hash(&originals[i]).as_bytes()
        );
    }
    let posts = posts(&originals, &hex::encode(cert.encode()));
    verify_recovery(
        &replacement,
        &cert,
        &originals,
        &posts,
        &receipts,
        COMMIT,
        None,
    );
    finish(child);
}

pub(super) fn verify_recovery(
    replacement: &Client,
    cert: &SessionDelegationCert,
    originals: &[Vec<u8>],
    posts: &[Vec<u8>],
    receipts: &[IntentReceipt],
    height: u64,
    withheld: Option<&[u8]>,
) {
    let last = originals.len() - 1;
    let expected = |kind, original: &[u8]| {
        ExpectedResponse::new(
            kind,
            replacement.world.clone(),
            hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
            original,
        )
        .unwrap()
    };
    let proof = verified_resume(replacement, cert, [90; 32]);
    assert_eq!(proof.payload().current_tick.get(), height);
    let ControlResult::Resume(resume) = &proof.payload().result else {
        panic!("resume proof")
    };
    assert_eq!(resume.records.len(), originals.len());
    assert_eq!(resume.last_committed_seq.unwrap().get(), last as u64 + 1);
    for (index, receipt) in receipts.iter().enumerate() {
        assert_eq!(
            proof.proves(index as u64 + 1, &originals[index]),
            Some(receipt)
        );
    }
    let record = proof.proves(last as u64 + 1, &originals[last]).unwrap();
    assert_eq!(record.commit_tick.get(), height);
    assert_eq!(record.outcome_code, 0);
    for _ in 0..2 {
        for index in last.saturating_sub(2)..=last {
            let body = replacement.response(&posts[index]);
            let ack =
                verify_response(&expected(ControlKind::Intent, &originals[index]), &body).unwrap();
            assert_eq!(ack.payload().current_tick.get(), height);
            let prior = proof.proves(index as u64 + 1, &originals[index]).unwrap();
            assert_eq!(ack.payload().result, ControlResult::Intent(prior.clone()));
            if index == last
                && let Some(bytes) = withheld
            {
                assert_eq!(body, bytes);
            }
        }
    }
}

pub(super) fn verified_resume(
    replacement: &Client,
    cert: &SessionDelegationCert,
    key: [u8; 32],
) -> VerifiedResume {
    let certificate = hex::encode(cert.encode());
    let query = ResumeRequest {
        world_wire_id: cert.world_id,
        actor_pubkey: cert.actor_id,
        session_epoch: cert.session_epoch,
        requested_session_epoch: cert.session_epoch,
        nonce: 1u64.into(),
    };
    let raw = serde_json::to_vec(
        &sign_read_request(ControlKind::Resume.path(), query, &hex::encode(key)).unwrap(),
    )
    .unwrap();
    let get = format!(
        "GET /v1/sessions/resume HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Session-Certificate: {certificate}\r\nX-Oasis7-Signed-Request: {}\r\n\r\n",
        hex::encode(&raw)
    );
    let expected = ExpectedResponse::new(
        ControlKind::Resume,
        replacement.world.clone(),
        hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
        &raw,
    )
    .unwrap();
    verify_response(&expected, &replacement.response(get.as_bytes()))
        .unwrap()
        .into_resume(cert.actor_id, cert.session_epoch)
        .unwrap()
}

pub(super) fn resource_get(
    cert: &SessionDelegationCert,
    agent: &str,
    key: [u8; 32],
) -> (Vec<u8>, Vec<u8>) {
    use oasis7_client_api::{orthogonal_control::SessionViewRequest, world_service::VIEW_PATH};
    let signed = sign_read_request(
        VIEW_PATH,
        SessionViewRequest {
            world_wire_id: cert.world_id,
            actor_pubkey: cert.actor_id,
            session_epoch: cert.session_epoch,
            nonce: 17u64.into(),
            agent_id: agent.into(),
        },
        &hex::encode(key),
    )
    .unwrap();
    let raw = serde_json::to_vec(&signed).unwrap();
    let request=format!("GET {VIEW_PATH} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Session-Certificate: {}\r\nX-Oasis7-Signed-Request: {}\r\n\r\n",hex::encode(cert.encode()),hex::encode(&raw)).into_bytes();
    (raw, request)
}

/// Keep the process fixture's pinned certificate and TLS carrier. The SDK
/// prepares a separate nonce and checks the service response independently.
pub(super) fn check_native_view(
    client: &Client,
    cert: &SessionDelegationCert,
    expected: &oasis7_client_api::orthogonal_control::SessionView,
) {
    use oasis7_client_api::world_service::VIEW_PATH;
    use oasis7_game_client_sdk::orthogonal_native_client::{NativeViewQuery, NativeViewRequest};
    let config = NativeViewRequest {
        endpoint: "https://localhost".into(),
        world: client.world.clone(),
        service_public_key: hex::encode(
            SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes(),
        ),
        certificate_hex: hex::encode(cert.encode()),
        agent_id: BUILDER.into(),
        timeout_ms: Some(15000),
    };
    let query = NativeViewQuery::prepare(&config, &SigningKey::from_bytes(&[91; 32])).unwrap();
    let mut get = format!("GET {VIEW_PATH} HTTP/1.1\r\nHost: localhost\r\n");
    for (name, value) in query.headers() {
        get.push_str(&format!("{name}: {value}\r\n"));
    }
    get.push_str("\r\n");
    let view = query.verify(&client.response(get.as_bytes())).unwrap();
    let mut independent = expected.clone();
    independent.request.nonce = view.request.nonce;
    assert_eq!(view, independent);
}

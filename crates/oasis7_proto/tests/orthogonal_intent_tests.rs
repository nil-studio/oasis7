use ed25519_dalek::{Signer, SigningKey};
use oasis7_proto::orthogonal_intent::*;
#[test]
fn delegation_scope_epoch_and_signature_are_authoritative() {
    let master = SigningKey::from_bytes(&[3; 32]);
    let session = SigningKey::from_bytes(&[7; 32]);
    let mut cert = SessionDelegationCert {
        world_id: [1; 16],
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 4,
        issued_at_tick: 10,
        expires_at_tick: 20,
        allowed_scope_mask: 3,
        max_quota_spend: 50,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    let encoded = cert.encode();
    let signed = [
        SESSION_CERT_DOMAIN,
        cert.world_id.as_slice(),
        cert.actor_id.as_slice(),
        cert.session_pubkey.as_slice(),
        &4u32.to_le_bytes(),
        &10u64.to_le_bytes(),
        &20u64.to_le_bytes(),
        &3u64.to_le_bytes(),
        &50u64.to_le_bytes(),
    ]
    .concat();
    assert_eq!(&encoded[..signed.len()], signed.as_slice());
    assert_eq!(&encoded[signed.len()..], master.sign(&signed).to_bytes());
    let borrowed = SessionDelegationCert::decode_borrowed(&encoded).unwrap();
    assert_eq!(borrowed.certificate(), &cert);
    for (tick, epoch, scope, spend, valid) in [
        (10, 4, 1, 50, true),
        (20, 4, 1, 50, true),
        (9, 4, 1, 1, false),
        (21, 4, 1, 1, false),
        (11, 5, 1, 1, false),
        (11, 4, 0, 1, false),
        (11, 4, 4, 1, false),
        (11, 4, 1, 51, false),
    ] {
        let expected = cert.verify(tick, epoch, scope, spend);
        assert_eq!(expected.is_ok(), valid);
        assert_eq!(borrowed.verify(tick, epoch, scope, spend), expected);
    }
    assert_orthogonal_intent_err(
        SessionDelegationCert::decode_borrowed(&encoded[..encoded.len() - 1]),
        "SessionDelegationCert::decode_borrowed(&encoded[..encoded.len() - 1])",
    );
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert_orthogonal_intent_err(
        SessionDelegationCert::decode_borrowed(&trailing),
        "SessionDelegationCert::decode_borrowed(&trailing)",
    );
    let mut invalid = encoded.clone();
    invalid[0] ^= 1;
    assert_orthogonal_intent_err(
        SessionDelegationCert::decode_borrowed(&invalid),
        "SessionDelegationCert::decode_borrowed(&invalid)",
    );
    for offset in [SESSION_CERT_DOMAIN.len(), encoded.len() - 1] {
        let mut modified = encoded.clone();
        modified[offset] ^= 1;
        let borrowed = SessionDelegationCert::decode_borrowed(&modified).unwrap();
        let expected = borrowed.certificate().verify(11, 4, 1, 1);
        assert_eq!(expected, Err(WireError::Signature));
        assert_eq!(borrowed.verify(11, 4, 1, 1), expected);
    }
}
#[test]
fn intent_roundtrip_rejects_trailing_bytes_and_large_payload() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let mut intent = IntentEnvelope {
        world_id: [1; 16],
        actor_id: [2; 32],
        session_epoch: 1,
        client_seq: 1,
        max_tick_expiry: 100,
        action: oasis7_proto::viewer::GameplayActionRequest {
            action_id: "move".into(),
            target_agent_id: "agent".into(),
            actor_agent_id: None,
            player_id: "player".into(),
            public_key: None,
            auth: None,
        },
        blob_refs: BlobRefList::default(),
        signature: [0; 64],
    };
    let master = SigningKey::from_bytes(&[9; 32]);
    intent.actor_id = master.verifying_key().to_bytes();
    let mut cert = SessionDelegationCert {
        world_id: intent.world_id,
        actor_id: intent.actor_id,
        session_pubkey: key.verifying_key().to_bytes(),
        session_epoch: intent.session_epoch,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 10,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    intent.sign(&key).unwrap();
    intent
        .verify_authorized(&cert, 1, 1, SCOPE_GAMEPLAY, 1)
        .unwrap();
    intent
        .verify_session_signature_with_key(key.verifying_key().to_bytes())
        .unwrap();
    assert_orthogonal_intent_err(
        intent.verify_session_signature_with_key(master.verifying_key().to_bytes()),
        "intent .verify_session_signature_with_key(master.verifying_key().to_byte",
    );
    let target = intent.action.target_agent_id.clone();
    intent.action.target_agent_id.push('x');
    assert_orthogonal_intent_err(
        intent.verify_authorized(&cert, 1, 1, SCOPE_GAMEPLAY, 1),
        "intent .verify_authorized(&cert, 1, 1, SCOPE_GAMEPLAY, 1)",
    );
    intent.action.target_agent_id = target;
    let bytes = intent.encode().unwrap();
    assert_eq!(IntentEnvelope::decode(&bytes).unwrap(), intent);
    for major in [0x7b, 0x9b, 0xbb] {
        let mut hostile = bytes[..72].to_vec();
        hostile.extend_from_slice(&9u32.to_le_bytes());
        hostile.push(major);
        hostile.extend_from_slice(&[255; 8]);
        hostile.push(0);
        hostile.extend_from_slice(&[0; 64]);
        assert_eq!(IntentEnvelope::decode(&hostile), Err(WireError::Invalid));
    }
    for length in 0..bytes.len() {
        assert_orthogonal_intent_err(
            IntentEnvelope::decode(&bytes[..length]),
            "IntentEnvelope::decode(&bytes[..length])",
        );
    }
    let mut extra = bytes;
    extra.push(0);
    assert_orthogonal_intent_err(
        IntentEnvelope::decode(&extra),
        "IntentEnvelope::decode(&extra)",
    );
    intent.action.action_id = "x".repeat(4096);
    assert_eq!(intent.encode(), Err(WireError::Oversized));
    assert_eq!(
        IntentEnvelope::decode(&[0; 4097]),
        Err(WireError::Oversized)
    );
}

#[test]
fn wire_world_identity_binds_both_unambiguous_tuple_fields() {
    assert_eq!(
        world_wire_id("world", "genesis"),
        world_wire_id("world", "genesis")
    );
    assert_ne!(world_wire_id("ab", "c"), world_wire_id("a", "bc"));
    assert_ne!(
        world_wire_id("world", "genesis"),
        world_wire_id("world", "other")
    );
    assert_ne!(
        world_wire_id("world", "genesis"),
        world_wire_id("other", "genesis")
    );
}

#[test]
fn revocation_binds_world_actor_epoch_and_nonce() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let mut revoke = SessionRevocation {
        world_id: [1; 16],
        actor_id: key.verifying_key().to_bytes(),
        revoked_epoch: 2,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&key).unwrap();
    let encoded = revoke.encode();
    let original_signed_bytes = [SESSION_REVOKE_DOMAIN, &encoded[..64]].concat();
    assert_eq!(
        revoke.signature,
        key.sign(&original_signed_bytes).to_bytes()
    );
    revoke.verify_signature().unwrap();
    assert_eq!(SessionRevocation::decode(&encoded).unwrap(), revoke);
    for len in 0..128 {
        assert_orthogonal_intent_err(
            SessionRevocation::decode(&revoke.encode()[..len]),
            "SessionRevocation::decode(&revoke.encode()[..len])",
        );
    }
    revoke.revoked_epoch += 1;
    assert_orthogonal_intent_err(revoke.verify_signature(), "revoke.verify_signature()");
    revoke.revocation_nonce = 0;
    assert_orthogonal_intent_err(revoke.verify_signature(), "revoke.verify_signature()");
}

#[allow(dead_code)]
fn assert_orthogonal_intent_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected orthogonal intent validation rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

#[test]
fn session_delegation_and_revocation_reject_weak_ed25519_public_keys() {
    let mut weak_actor = [0_u8; 32];
    weak_actor[0] = 1;
    let session = SigningKey::from_bytes(&[7; 32]);
    let cert = SessionDelegationCert {
        world_id: [1; 16],
        actor_id: weak_actor,
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 4,
        issued_at_tick: 10,
        expires_at_tick: 20,
        allowed_scope_mask: 3,
        max_quota_spend: 50,
        master_signature: [0; 64],
    };
    assert_eq!(cert.verify(11, 4, 1, 1), Err(WireError::Signature));
    let encoded = cert.encode();
    let borrowed = SessionDelegationCert::decode_borrowed(&encoded).unwrap();
    assert_eq!(borrowed.verify(11, 4, 1, 1), Err(WireError::Signature));

    let revoke = SessionRevocation {
        world_id: [1; 16],
        actor_id: weak_actor,
        revoked_epoch: 2,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    assert_eq!(revoke.verify_signature(), Err(WireError::Signature));
}

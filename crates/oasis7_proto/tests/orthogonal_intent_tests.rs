use ed25519_dalek::SigningKey;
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
    assert!(cert.verify(10, 4, 1, 50).is_ok());
    for (tick, epoch, scope, spend) in [
        (9, 4, 1, 1),
        (21, 4, 1, 1),
        (11, 5, 1, 1),
        (11, 4, 4, 1),
        (11, 4, 1, 51),
    ] {
        assert!(cert.verify(tick, epoch, scope, spend).is_err());
    }
    assert_eq!(SessionDelegationCert::decode(&cert.encode()).unwrap(), cert);
    cert.world_id[0] ^= 1;
    assert!(cert.verify(11, 4, 1, 1).is_err());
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
    assert!(
        intent
            .verify_session_signature_with_key(master.verifying_key().to_bytes())
            .is_err()
    );
    let target = intent.action.target_agent_id.clone();
    intent.action.target_agent_id.push('x');
    assert!(
        intent
            .verify_authorized(&cert, 1, 1, SCOPE_GAMEPLAY, 1)
            .is_err()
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
        assert!(IntentEnvelope::decode(&bytes[..length]).is_err());
    }
    let mut extra = bytes;
    extra.push(0);
    assert!(IntentEnvelope::decode(&extra).is_err());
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
    revoke.verify_signature().unwrap();
    assert_eq!(SessionRevocation::decode(&revoke.encode()).unwrap(), revoke);
    for len in 0..128 {
        assert!(SessionRevocation::decode(&revoke.encode()[..len]).is_err());
    }
    revoke.revoked_epoch += 1;
    assert!(revoke.verify_signature().is_err());
    revoke.revocation_nonce = 0;
    assert!(revoke.verify_signature().is_err());
}

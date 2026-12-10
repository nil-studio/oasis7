use super::*;
use crate::CapabilityAuthorizationEvent;
use ed25519_dalek::SigningKey;
use oasis7_proto::orthogonal_intent::{SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation};

fn registered_world() -> World {
    let mut world = super::participant_tests::fixture();
    world
        .install_private_participant_fixture_policy(super::participant_tests::policy())
        .unwrap();
    let (owner, admission) = super::participant_tests::request("session-owner", "session-register");
    world
        .apply_participant_registration(&owner, &admission, "main", 0)
        .unwrap();
    world
}
pub(super) fn certificate(world: &World, seed: u8) -> SessionDelegationCert {
    let master = SigningKey::from_bytes(&[seed; 32]);
    let mut cert = SessionDelegationCert {
        world_id: super::session_delegation::wire_id(world).unwrap(),
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[90; 32]).verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 10,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    cert
}

#[test]
fn canonical_session_registration_revocation_and_original_replay_share_projection() {
    let mut world = registered_world();
    let checkpoint = world.snapshot();
    let cert = certificate(&world, 72);
    let event = CapabilityAuthorizationEvent::SessionDelegationRegistered {
        certificate_bytes: cert.encode(),
        host_tick: 1,
    };
    let before = world.snapshot();
    let _prepared = world
        .prepare_raw_capability_authorization_event(&event)
        .unwrap();
    assert_eq!(
        world.snapshot(),
        before,
        "immutable prepare must not publish authority"
    );
    world
        .append_capability_authorization_event_batch(vec![event])
        .unwrap();
    let row = world
        .capability_revocation_state
        .session_delegations
        .row(cert.actor_id)
        .unwrap();
    assert_eq!(row.certificate_bytes, cert.encode());
    assert!(row.active);
    let mut revoke = SessionRevocation {
        world_id: cert.world_id,
        actor_id: cert.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&SigningKey::from_bytes(&[72; 32])).unwrap();
    world
        .append_capability_authorization_event_batch(vec![
            CapabilityAuthorizationEvent::SessionDelegationRevoked {
                revocation_bytes: revoke.encode().to_vec(),
                host_tick: 2,
            },
        ])
        .unwrap();
    let row = world
        .capability_revocation_state
        .session_delegations
        .row(cert.actor_id)
        .unwrap();
    assert!(!row.active);
    assert_eq!(row.active_epoch, 1);
    let authority = world
        .stage_s1_session_authority(cert.world_id, cert.actor_id, 2)
        .unwrap()
        .unwrap();
    assert!(!authority.active);
    assert_eq!(authority.next_registration_epoch, Some(1));
    assert_eq!(authority.next_revocation_nonce, Some(2));
    let replayed = World::from_snapshot(checkpoint, world.journal().clone()).unwrap();
    let restored = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
    for actual in [replayed, restored] {
        assert_eq!(
            actual.capability_revocation_state.session_delegations,
            world.capability_revocation_state.session_delegations
        );
        assert_eq!(
            actual.capability_authorization_root(),
            world.capability_authorization_root()
        );
    }
}

#[test]
fn unknown_master_foreign_world_bad_signature_and_zero_sequence_are_atomic_rejections() {
    let mut world = registered_world();
    let before = world.snapshot();
    let known = certificate(&world, 72);
    let mut foreign = certificate(&world, 72);
    foreign.world_id[0] ^= 1;
    foreign.sign(&SigningKey::from_bytes(&[72; 32])).unwrap();
    // A valid master signature cannot confer authority in another World.
    foreign.verify(1, 0, SCOPE_GAMEPLAY, 0).unwrap();
    let mut damaged = known.encode();
    *damaged.last_mut().unwrap() ^= 1;
    for (certificate_bytes, host_tick) in [
        (certificate(&world, 73).encode(), 1),
        (foreign.encode(), 1),
        (damaged, 1),
        (known.encode(), 0),
    ] {
        assert!(
            world
                .append_capability_authorization_event_batch(vec![
                    CapabilityAuthorizationEvent::SessionDelegationRegistered {
                        certificate_bytes,
                        host_tick
                    }
                ])
                .is_err()
        );
        assert_eq!(world.snapshot(), before);
    }
}

#[test]
fn registered_delegation_is_rechecked_at_commit_sequence_even_for_expired_intents() {
    use crate::stage_s1::host_contract::{DelegationLimits, VerifiedIntent};
    use oasis7_proto::orthogonal_intent::{BlobRefList, IntentEnvelope};
    let mut world = registered_world();
    let cert = certificate(&world, 72);
    world
        .append_capability_authorization_event_batch(vec![
            CapabilityAuthorizationEvent::SessionDelegationRegistered {
                certificate_bytes: cert.encode(),
                host_tick: 1,
            },
        ])
        .unwrap();
    let agent = world.state().agents.keys().next().unwrap().clone();
    let owner = world.current_agent_owner(&agent).unwrap();
    let mut envelope = IntentEnvelope {
        world_id: cert.world_id,
        actor_id: cert.actor_id,
        session_epoch: 0,
        client_seq: 1,
        max_tick_expiry: 0,
        action: oasis7_proto::viewer::GameplayActionRequest {
            action_id: "claim_starter_oc".into(),
            target_agent_id: agent,
            actor_agent_id: None,
            player_id: owner.player_id,
            public_key: Some(hex::encode(cert.actor_id)),
            auth: None,
        },
        blob_refs: BlobRefList::default(),
        signature: [0; 64],
    };
    envelope.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
    envelope
        .verify_session_signature_with_key(cert.session_pubkey)
        .unwrap();
    let raw = envelope.encode().unwrap();
    let mut intent = VerifiedIntent {
        world_wire_id: cert.world_id,
        actor_pubkey: cert.actor_id,
        session_epoch: 0,
        client_seq: 1,
        max_tick_expiry: 0,
        signed_bytes: &raw,
        delegation: DelegationLimits {
            session_pubkey: cert.session_pubkey,
            certificate_digest: *blake3::hash(&cert.encode()).as_bytes(),
            allowed_scope_mask: cert.allowed_scope_mask,
            max_quota_spend: cert.max_quota_spend,
        },
    };
    let before = world.snapshot();
    let expired = world
        .stage_s1_session_authority(cert.world_id, cert.actor_id, 101)
        .unwrap()
        .unwrap();
    assert!(!expired.active);
    assert_eq!(expired.next_registration_epoch, Some(1));
    assert_eq!(expired.next_revocation_nonce, Some(1));
    assert!(
        !world
            .stage_s1_session_authority(cert.world_id, cert.actor_id, 0)
            .unwrap()
            .unwrap()
            .active
    );
    assert!(
        world
            .stage_s1_session_authority(cert.world_id, cert.actor_id, 100)
            .unwrap()
            .unwrap()
            .active
    );
    assert!(
        world
            .validate_stage_s1_prepared_delegation(&intent, 100, SCOPE_GAMEPLAY, 0)
            .is_ok()
    );
    // An expired intent is a no-op only while its registered certificate is
    // still valid at the actual next Host commit sequence.
    assert!(
        world
            .validate_stage_s1_prepared_delegation(&intent, 101, SCOPE_GAMEPLAY, 0)
            .is_err()
    );
    assert!(
        world
            .validate_stage_s1_prepared_delegation(&intent, 2, SCOPE_GAMEPLAY, 11)
            .is_err()
    );
    assert!(
        world
            .validate_stage_s1_prepared_delegation(&intent, 2, 1 << 63, 0)
            .is_err()
    );
    intent.delegation.certificate_digest[0] ^= 1;
    assert!(
        world
            .validate_stage_s1_prepared_delegation(&intent, 2, SCOPE_GAMEPLAY, 0)
            .is_err()
    );
    assert_eq!(world.snapshot(), before);
}

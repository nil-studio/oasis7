use crate::orthogonal_auth::*;
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_control::*, orthogonal_response::*, world_service::sign_read_request,
};
use oasis7_proto::orthogonal_intent::*;
use oasis7_runtime::{Action, CapabilityAuthorizationEvent, ChainResourceDerivationContext, World};
fn raw<T: serde::Serialize>(path: &str, request: T, seed: u8) -> Vec<u8> {
    serde_json::to_vec(&sign_read_request(path, request, &hex::encode([seed; 32])).unwrap())
        .unwrap()
}
// Exercise the public original-replay consumer, not a private publication hook
// or a fabricated snapshot registry/root. This is not Host/WAL durability proof.
fn replay(world: &mut World, event: CapabilityAuthorizationEvent) {
    let snapshot = world.snapshot();
    let mut journal = world.journal().clone();
    journal.append(oasis7_runtime::WorldEvent {
        id: snapshot.last_event_id + 1,
        time: snapshot.state.time,
        caused_by: None,
        body: oasis7_runtime::WorldEventBody::CapabilityAuthorization(event),
    });
    *world = World::from_snapshot(snapshot, journal).unwrap();
}
struct Fixture {
    world: World,
    cert: SessionDelegationCert,
}
impl Fixture {
    fn new() -> Self {
        Self::with_scope(SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ)
    }
    fn with_scope(scope: u64) -> Self {
        let master = SigningKey::from_bytes(&[7; 32]);
        let mut world = World::new();
        world.submit_action(Action::RegisterAgent {
            agent_id: "owner".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        let mut state = world.state().clone();
        state.starter_oc_claims.insert(
            "owner".into(),
            oasis7_world_state::gameplay_state::StarterOcClaimState {
                agent_id: "owner".into(),
                player_id: "player".into(),
                public_key: Some(hex::encode(master.verifying_key().to_bytes())),
                ..Default::default()
            },
        );
        let world = World::new_with_state(state);
        let snapshot = world.snapshot_with_chain_resource_context(
            ChainResourceDerivationContext {
                world_id: "world",
                chain_id: "test",
                genesis_ref: Some("genesis"),
                created_at_height: 0,
                manifest_height: 0,
                commit_block_hash: None,
                tick: 0,
            },
            "fixture",
            "fixture",
        );
        let mut world = World::from_snapshot(snapshot, world.journal().clone()).unwrap();
        world
            .install_capability_agent_identity("owner", "player", 1)
            .unwrap();
        let mut cert = SessionDelegationCert {
            world_id: world_wire_id("world", "genesis"),
            actor_id: master.verifying_key().to_bytes(),
            session_pubkey: SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes(),
            session_epoch: 0,
            issued_at_tick: 0,
            expires_at_tick: 100,
            allowed_scope_mask: scope,
            max_quota_spend: 10,
            master_signature: [0; 64],
        };
        cert.sign(&master).unwrap();
        replay(
            &mut world,
            CapabilityAuthorizationEvent::SessionDelegationRegistered {
                certificate_bytes: cert.encode(),
                host_tick: 1,
            },
        );
        Self { world, cert }
    }
    fn request(&self) -> PresignRequest {
        PresignRequest {
            world_wire_id: self.cert.world_id,
            actor_pubkey: self.cert.actor_id,
            session_epoch: 0,
            nonce: 1.into(),
            cid: [4; 32],
            byte_len: 16,
            kind: BlobKind::Blueprint as u8,
            proof_root: [5; 32],
        }
    }
}
#[test]
fn canonical_world_authority_and_exact_registered_certificate_are_required() {
    let mut f = Fixture::new();
    let a = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
    let request = f.request();
    let original = raw(PRESIGN_PATH, &request, 8);
    let authorized = a.authorize_blob(&original, &f.cert.encode()).unwrap();
    assert_eq!(
        authorized.original_digest(),
        *blake3::hash(&original).as_bytes()
    );
    for path in ["/wrong-route", ControlKind::Resume.path()] {
        assert!(
            a.authorize_blob(&raw(path, &request, 8), &f.cert.encode())
                .is_err()
        );
    }
    for field in [
        "actor_pubkey",
        "world_wire_id",
        "session_epoch",
        "kind",
        "nonce",
    ] {
        let mut changed = serde_json::to_value(&request).unwrap();
        changed[field] = match field {
            "actor_pubkey" => serde_json::to_value([9u8; 32]).unwrap(),
            "world_wire_id" => serde_json::to_value([9u8; 16]).unwrap(),
            "nonce" => serde_json::json!("0"),
            _ => serde_json::json!(99),
        };
        assert!(
            a.authorize_blob(
                &raw(
                    PRESIGN_PATH,
                    serde_json::from_value::<PresignRequest>(changed).unwrap(),
                    8
                ),
                &f.cert.encode()
            )
            .is_err(),
            "{field}"
        );
    }
    let mut other = f.cert.clone();
    other.max_quota_spend += 1;
    other.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    assert!(a.authorize_blob(&original, &other.encode()).is_err());
    let mut forged: serde_json::Value = serde_json::from_slice(&original).unwrap();
    forged["signature_hex"] = "00".repeat(64).into();
    assert!(
        a.authorize_blob(&serde_json::to_vec(&forged).unwrap(), &f.cert.encode())
            .is_err()
    );
    forged["subject_public_key"] = format!("01{}", "00".repeat(31)).into();
    forged["signature_hex"] = format!("01{}", "00".repeat(63)).into();
    assert!(
        a.authorize_blob(&serde_json::to_vec(&forged).unwrap(), &f.cert.encode())
            .is_err()
    );
    assert!(
        WorldAuthority::at_host_tick(&f.world, 100)
            .unwrap()
            .refresh_blob(&authorized)
            .is_ok()
    );
    assert!(
        WorldAuthority::at_host_tick(&f.world, 101)
            .unwrap()
            .authorize_blob(&original, &f.cert.encode())
            .is_err()
    );
    let mut revoke = SessionRevocation {
        world_id: f.cert.world_id,
        actor_id: f.cert.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    replay(
        &mut f.world,
        CapabilityAuthorizationEvent::SessionDelegationRevoked {
            revocation_bytes: revoke.encode().to_vec(),
            host_tick: 3,
        },
    );
    assert!(
        WorldAuthority::at_host_tick(&f.world, 3)
            .unwrap()
            .authorize_blob(&original, &f.cert.encode())
            .is_err()
    );
    assert!(
        WorldAuthority::at_host_tick(&f.world, 3)
            .unwrap()
            .refresh_blob(&authorized)
            .is_err()
    );
}

#[test]
fn resume_requires_current_read_authority_and_queries_do_not_invent_historical_proofs() {
    let f = Fixture::new();
    let a = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
    let mut request = ResumeRequest {
        world_wire_id: f.cert.world_id,
        actor_pubkey: f.cert.actor_id,
        session_epoch: 0,
        requested_session_epoch: 0,
        nonce: u64::MAX.into(),
    };
    let original = raw(ControlKind::Resume.path(), &request, 8);
    assert_eq!(
        a.authorize_resume(&original, &f.cert.encode()).unwrap(),
        request
    );
    assert!(
        a.authorize_resume(
            &raw(ControlKind::Resume.path(), &request, 7),
            &f.cert.encode()
        )
        .is_err()
    );
    request.requested_session_epoch = 1;
    assert!(
        a.authorize_resume(
            &raw(ControlKind::Resume.path(), request, 8),
            &f.cert.encode()
        )
        .is_err()
    );
    assert!(WorldAuthority::at_host_tick(&World::new(), 0).is_err());
    for scope in [SCOPE_BLOB_UPLOAD, SCOPE_PROJECTION_READ] {
        let f = Fixture::with_scope(scope);
        let a = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
        assert_eq!(
            a.authorize_resume(&original, &f.cert.encode()).is_ok(),
            scope == SCOPE_PROJECTION_READ
        );
        assert_eq!(
            a.authorize_blob(&raw(PRESIGN_PATH, f.request(), 8), &f.cert.encode())
                .is_ok(),
            scope == SCOPE_BLOB_UPLOAD
        );
    }
}

#[test]
fn master_query_returns_bound_signed_canonical_counters_without_mutation() {
    let f = Fixture::new();
    let a = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
    let service = hex::encode(SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes());
    let request = raw(
        ControlKind::Authority.path(),
        AuthorityRequest {
            world_wire_id: f.cert.world_id,
            actor_pubkey: f.cert.actor_id,
            nonce: u64::MAX.into(),
        },
        7,
    );
    let before = f.world.snapshot();
    let response = a
        .authority_response(&request, &service, &hex::encode([9; 32]))
        .unwrap();
    let expected = ExpectedResponse::new(
        ControlKind::Authority,
        a.identity().clone(),
        service.clone(),
        &request,
    )
    .unwrap();
    let verified = verify_response(&expected, &serde_json::to_vec(&response).unwrap())
        .unwrap()
        .into_authority(f.cert.actor_id)
        .unwrap();
    let ControlResult::Authority {
        next_registration_epoch,
        next_revocation_nonce,
        ..
    } = &verified.payload().result
    else {
        panic!("authority response");
    };
    assert_eq!(*next_registration_epoch, Some(1));
    assert_eq!(next_revocation_nonce.unwrap().get(), 1);
    assert_eq!(f.world.snapshot(), before);
    assert!(
        a.authority_response(
            &raw(
                ControlKind::Authority.path(),
                AuthorityRequest {
                    world_wire_id: f.cert.world_id,
                    actor_pubkey: f.cert.actor_id,
                    nonce: 1.into()
                },
                8
            ),
            &service,
            &hex::encode([9; 32])
        )
        .is_err()
    );
    for (tick, seed, next, active) in [(2, 6, 0, None), (101, 7, 1, Some(false))] {
        let a = WorldAuthority::at_host_tick(&f.world, tick).unwrap();
        let actor = SigningKey::from_bytes(&[seed; 32])
            .verifying_key()
            .to_bytes();
        let request = raw(
            ControlKind::Authority.path(),
            AuthorityRequest {
                world_wire_id: f.cert.world_id,
                actor_pubkey: actor,
                nonce: 1.into(),
            },
            seed,
        );
        let response = a
            .authority_response(&request, &service, &hex::encode([9; 32]))
            .unwrap();
        let expected = ExpectedResponse::new(
            ControlKind::Authority,
            a.identity().clone(),
            service.clone(),
            &request,
        )
        .unwrap();
        let verified = verify_response(&expected, &serde_json::to_vec(&response).unwrap())
            .unwrap()
            .into_authority(actor)
            .unwrap();
        let ControlResult::Authority {
            authority,
            next_registration_epoch,
            next_revocation_nonce,
            ..
        } = &verified.payload().result
        else {
            panic!("authority");
        };
        assert_eq!(*next_registration_epoch, Some(next));
        assert_eq!(next_revocation_nonce.unwrap().get(), 1);
        assert_eq!(authority.as_ref().map(|row| row.active), active);
    }
}

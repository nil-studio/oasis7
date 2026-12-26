use crate::orthogonal_auth::*;
use crate::orthogonal_world_fixture::{self as fixture_world, replay};
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_control::*, orthogonal_response::*, world_service::sign_read_request,
};
use oasis7_proto::orthogonal_intent::*;
use oasis7_runtime::{CapabilityAuthorizationEvent, World};
fn raw<T: serde::Serialize>(path: &str, request: T, seed: u8) -> Vec<u8> {
    serde_json::to_vec(&sign_read_request(path, request, &hex::encode([seed; 32])).unwrap())
        .unwrap()
}
// Exercise the public original-replay consumer, not a private publication hook
// or a fabricated snapshot registry/root. This is not Host/WAL durability proof.

struct Fixture {
    world: World,
    cert: SessionDelegationCert,
}
impl Fixture {
    fn new() -> Self {
        Self::with_scope(SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ)
    }
    fn with_scope(scope: u64) -> Self {
        Self::with_expiry(scope, 100)
    }
    fn with_expiry(scope: u64, expiry: u64) -> Self {
        let (world, cert) = fixture_world::registered_world(scope, expiry);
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
        assert_eq!(
            a.authorize_blob(&raw(path, &request, 8), &f.cert.encode())
                .err()
                .unwrap(),
            "invalid private goal owner signature"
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
        let expected_err = match field {
            "actor_pubkey" => "unregistered actor",
            "world_wire_id" | "session_epoch" => "registered session differs",
            _ => "presign metadata invalid",
        };
        assert_eq!(
            a.authorize_blob(
                &raw(
                    PRESIGN_PATH,
                    serde_json::from_value::<PresignRequest>(changed).unwrap(),
                    8,
                ),
                &f.cert.encode(),
            )
            .err()
            .unwrap(),
            expected_err,
            "{field}"
        );
    }
    let mut other = f.cert.clone();
    other.max_quota_spend += 1;
    other.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    assert_eq!(
        a.authorize_blob(&original, &other.encode()).err().unwrap(),
        "registered session differs"
    );
    let mut forged: serde_json::Value = serde_json::from_slice(&original).unwrap();
    forged["signature_hex"] = "00".repeat(64).into();
    let forged_sig_err = a
        .authorize_blob(&serde_json::to_vec(&forged).unwrap(), &f.cert.encode())
        .err()
        .unwrap();
    assert!(forged_sig_err.contains("private goal"), "{forged_sig_err}");
    forged["subject_public_key"] = format!("01{}", "00".repeat(31)).into();
    forged["signature_hex"] = format!("01{}", "00".repeat(63)).into();
    let weak_key_err = a
        .authorize_blob(&serde_json::to_vec(&forged).unwrap(), &f.cert.encode())
        .err()
        .unwrap();
    assert!(weak_key_err.contains("private goal"), "{weak_key_err}");
    assert!(
        WorldAuthority::at_host_tick(&f.world, 100)
            .unwrap()
            .refresh_blob(&authorized)
            .is_ok()
    );
    assert_eq!(
        WorldAuthority::at_host_tick(&f.world, 101)
            .unwrap()
            .authorize_blob(&original, &f.cert.encode())
            .err()
            .unwrap(),
        "registered session differs"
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
    assert_eq!(
        WorldAuthority::at_host_tick(&f.world, 3)
            .unwrap()
            .authorize_blob(&original, &f.cert.encode())
            .err()
            .unwrap(),
        "registered session differs"
    );
    assert_eq!(
        WorldAuthority::at_host_tick(&f.world, 3)
            .unwrap()
            .refresh_blob(&authorized)
            .unwrap_err(),
        "registered session differs"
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
    assert_eq!(
        a.authorize_resume(
            &raw(ControlKind::Resume.path(), &request, 7),
            &f.cert.encode()
        )
        .unwrap_err(),
        "resume subject differs"
    );
    request.requested_session_epoch = 1;
    assert_eq!(
        a.authorize_resume(
            &raw(ControlKind::Resume.path(), request, 8),
            &f.cert.encode()
        )
        .unwrap_err(),
        "resume subject differs"
    );
    assert_eq!(
        WorldAuthority::at_host_tick(&World::new(), 0)
            .err()
            .unwrap(),
        "missing World genesis"
    );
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

fn checked_authority(
    a: &WorldAuthority<'_>,
    request: &[u8],
    actor: [u8; 32],
    service: &str,
) -> VerifiedAuthority {
    let response = a
        .authority_response(request, service, &hex::encode([9; 32]))
        .unwrap();
    let expected = ExpectedResponse::new(
        ControlKind::Authority,
        a.identity().clone(),
        service.into(),
        request,
    )
    .unwrap();
    verify_response(&expected, &serde_json::to_vec(&response).unwrap())
        .unwrap()
        .into_authority(actor)
        .unwrap()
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
    let verified = checked_authority(&a, &request, f.cert.actor_id, &service);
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
    assert_eq!(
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
        .unwrap_err(),
        "authority subject differs"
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
        let verified = checked_authority(&a, &request, actor, &service);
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

#[cfg(unix)]
#[path = "orthogonal_blob_tests.rs"]
mod blob;

#[test]
fn session_resource_query_requires_projection_scope_live_epoch_and_view_domain() {
    use oasis7_client_api::world_service::VIEW_PATH;
    for scope in [SCOPE_GAMEPLAY, SCOPE_PROJECTION_READ] {
        let f = Fixture::with_scope(scope);
        let current = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
        let mut request = SessionViewRequest {
            world_wire_id: f.cert.world_id,
            actor_pubkey: f.cert.actor_id,
            session_epoch: f.cert.session_epoch,
            nonce: 1.into(),
            agent_id: "agent".into(),
        };
        let cert = f.cert.encode();
        let query = raw(VIEW_PATH, &request, 8);
        assert_eq!(
            current.authorize_session_view(&query, &cert).is_ok(),
            scope == SCOPE_PROJECTION_READ
        );
        assert_eq!(
            current
                .authorize_session_view(&raw(ControlKind::Resume.path(), &request, 8), &cert)
                .unwrap_err(),
            "invalid private goal owner signature"
        );
        let expired_view_err = WorldAuthority::at_host_tick(&f.world, 101)
            .unwrap()
            .authorize_session_view(&query, &cert)
            .unwrap_err();
        assert_eq!(expired_view_err, "registered session differs");
        request.session_epoch += 1;
        assert_eq!(
            current
                .authorize_session_view(&raw(VIEW_PATH, &request, 8), &cert)
                .unwrap_err(),
            "registered session differs"
        );
    }
}

#[test]
fn signed_views_and_blob_refresh_reject_detached_session_evidence() {
    use oasis7_client_api::world_service::VIEW_PATH;
    struct Detached<'a>(&'a World, fn(&mut SessionAuthorityView));

    impl OrthogonalSessionWorld for Detached<'_> {
        fn session_world_identity(&self) -> (&str, Option<&str>) {
            self.0.session_world_identity()
        }

        fn session_authority_view_at_host_tick(
            &self,
            world: [u8; 16],
            actor: [u8; 32],
            tick: u64,
        ) -> std::result::Result<Option<SessionAuthorityView>, String> {
            let mut row = self
                .0
                .session_authority_view_at_host_tick(world, actor, tick)?;
            if let Some(view) = row.as_mut() {
                (self.1)(view);
            }
            Ok(row)
        }

        fn as_dyn_session_world(&self) -> &dyn OrthogonalSessionWorld {
            self
        }
    }

    let f = Fixture::new();
    let current = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
    let cert = f.cert.encode();
    let presign = raw(PRESIGN_PATH, f.request(), 8);
    let ticket = current.authorize_blob(&presign, &cert).unwrap();
    let request = BlobReadRequest {
        world_wire_id: f.cert.world_id,
        actor_pubkey: f.cert.actor_id,
        session_epoch: f.cert.session_epoch,
        nonce: 1.into(),
        cid: f.request().cid,
        byte_len: f.request().byte_len,
    };
    let read = raw(&blob_read_path(&request.cid), &request, 8);
    let download = current.authorize_blob_read(&read, &cert).unwrap();
    let view = raw(
        VIEW_PATH,
        SessionViewRequest {
            world_wire_id: f.cert.world_id,
            actor_pubkey: f.cert.actor_id,
            session_epoch: f.cert.session_epoch,
            nonce: 1.into(),
            agent_id: "agent".into(),
        },
        8,
    );
    current.authorize_session_view(&view, &cert).unwrap();
    let cases = [
        Detached(&f.world, |row| row.current_tick -= 1),
        Detached(&f.world, |row| row.allowed_scope_mask |= SCOPE_GAMEPLAY),
        Detached(&f.world, |row| row.max_quota_spend ^= 1),
    ];
    for detached in cases {
        let invalid = WorldAuthority::at_host_tick(&detached, 2).unwrap();
        let reason = invalid.authorize_session_view(&view, &cert).unwrap_err();
        assert_eq!(invalid.refresh_blob(&ticket).unwrap_err(), reason);
        assert_eq!(invalid.refresh_blob_read(&download).unwrap_err(), reason);
        assert_eq!(
            invalid.authorize_blob_read(&read, &cert).err().unwrap(),
            reason
        );
        assert_eq!(
            invalid.authorize_blob(&presign, &cert).err().unwrap(),
            reason
        );
    }
    // A legitimate later host height must still refresh the same CAS ticket.
    let later = WorldAuthority::at_host_tick(&f.world, 3).unwrap();
    later.refresh_blob(&ticket).unwrap();
    later.refresh_blob_read(&download).unwrap();
}

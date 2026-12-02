use crate::{orthogonal_auth::*, orthogonal_blob::*};
use ed25519_dalek::SigningKey;
use oasis7_cas::{
    BlobStore, LocalCasStore, bao_stream::leaf_hash, verified_retention::INDEX_BYTES,
};
use oasis7_client_api::{
    orthogonal_control::*, orthogonal_response::*, world_service::sign_read_request,
};
use oasis7_proto::{memory_budget::MemoryBudget, orthogonal_intent::*};
use oasis7_runtime::{Action, CapabilityAuthorizationEvent, ChainResourceDerivationContext, World};
const DATA: &[u8] = b"verified service asset";
fn raw<T: serde::Serialize>(path: &str, request: T, seed: u8) -> Vec<u8> {
    serde_json::to_vec(&sign_read_request(path, request, &hex::encode([seed; 32])).unwrap())
        .unwrap()
}
struct Fixture {
    world: World,
    cert: SessionDelegationCert,
    store: LocalCasStore,
    budget: MemoryBudget,
}
impl Fixture {
    fn new() -> Self {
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
            allowed_scope_mask: SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ,
            max_quota_spend: 10,
            master_signature: [0; 64],
        };
        cert.sign(&master).unwrap();
        world
            .append_capability_authorization_event_batch(vec![
                CapabilityAuthorizationEvent::SessionDelegationRegistered {
                    certificate_bytes: cert.encode(),
                    host_tick: 1,
                },
            ])
            .unwrap();
        let mut unique = [0; 16];
        getrandom::fill(&mut unique).unwrap();
        Self {
            world,
            cert,
            store: LocalCasStore::new(
                std::env::temp_dir().join(format!("o7-auth-{}", hex::encode(unique))),
            ),
            budget: MemoryBudget::new(16 << 20, 0).unwrap(),
        }
    }
    fn request(&self) -> PresignRequest {
        PresignRequest {
            world_wire_id: self.cert.world_id,
            actor_pubkey: self.cert.actor_id,
            session_epoch: 0,
            nonce: 1.into(),
            cid: *blake3::hash(DATA).as_bytes(),
            byte_len: DATA.len() as u32,
            kind: BlobKind::Blueprint as u8,
            proof_root: leaf_hash(0, DATA),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.store.root());
    }
}

#[test]
fn canonical_world_authority_and_exact_registered_certificate_are_required() {
    let mut f = Fixture::new();
    let a = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
    let request = f.request();
    let original = raw(PRESIGN_PATH, &request, 8);
    assert!(a.authorize_blob(&original, &f.cert.encode()).is_ok());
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
            a.authorize_blob(&raw(PRESIGN_PATH, changed, 8), &f.cert.encode())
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
    f.world
        .append_capability_authorization_event_batch(vec![
            CapabilityAuthorizationEvent::SessionDelegationRevoked {
                revocation_bytes: revoke.encode().to_vec(),
                host_tick: 3,
            },
        ])
        .unwrap();
    assert!(
        WorldAuthority::at_host_tick(&f.world, 3)
            .unwrap()
            .authorize_blob(&original, &f.cert.encode())
            .is_err()
    );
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
}

#[test]
fn real_storage_publication_budget_capacity_gc_and_unknown_manifest_outcome() {
    let f = Fixture::new();
    let a = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
    let provider = BlobProvider::create_new(f.store.clone(), &f.budget, f.cert.world_id).unwrap();
    let raw = raw(PRESIGN_PATH, f.request(), 8);
    let mut uploads = Vec::new();
    for _ in 0..16 {
        let BlobAdmission::Upload(upload) = provider.begin(&a, &raw, &f.cert.encode()).unwrap()
        else {
            panic!("missing blob");
        };
        uploads.push(upload);
    }
    assert!(matches!(
        provider.begin(&a, &raw, &f.cert.encode()),
        Err(BlobError::Retention(
            oasis7_cas::verified_retention::RetentionError::Backpressure
        ))
    ));
    drop(uploads);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    let BlobAdmission::Upload(mut bad) = provider.begin(&a, &raw, &f.cert.encode()).unwrap() else {
        panic!("missing");
    };
    assert!(bad.push_chunk(&a, b"invalid", &[]).is_err());
    drop(bad);
    let BlobAdmission::Upload(mut upload) = provider.begin(&a, &raw, &f.cert.encode()).unwrap()
    else {
        panic!("missing");
    };
    upload.push_chunk(&a, DATA, &[]).unwrap();
    let stored = upload.finish(&a).unwrap();
    assert_eq!(stored.original_digest(), *blake3::hash(&raw).as_bytes());
    assert!(matches!(
        provider.begin(&a, &raw, &f.cert.encode()).unwrap(),
        BlobAdmission::Existing(_)
    ));
    f.store.prune_orphan_blobs().unwrap();
    assert_eq!(f.store.get(&hex::encode(f.request().cid)).unwrap(), DATA);
    let manifest = f.store.root().join(format!(
        ".orthogonal-leases-{}",
        hex::encode(f.cert.world_id)
    ));
    std::fs::rename(&manifest, manifest.with_extension("saved")).unwrap();
    std::fs::create_dir(&manifest).unwrap();
    assert!(provider.begin(&a, &raw, &f.cert.encode()).is_err());
    assert!(matches!(
        provider.expire(1000),
        Err(BlobError::Retention(
            oasis7_cas::verified_retention::RetentionError::RecoveryRequired
        ))
    ));
    f.store.prune_orphan_blobs().unwrap();
    assert_eq!(f.store.get(&hex::encode(f.request().cid)).unwrap(), DATA);
}

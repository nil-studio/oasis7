#![cfg(not(target_arch = "wasm32"))]
use ed25519_dalek::SigningKey;
use oasis7_proto::orthogonal_intent::{SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation};
use oasis7_world_state::session_delegation::SessionDelegationRegistry;
const WORLD: [u8; 16] = [6; 16];
fn cert(epoch: u32) -> SessionDelegationCert {
    let master = SigningKey::from_bytes(&[7; 32]);
    let mut value = SessionDelegationCert {
        world_id: WORLD,
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes(),
        session_epoch: epoch,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 3,
        master_signature: [0; 64],
    };
    value.sign(&master).unwrap();
    value
}
#[test]
fn authority_rows_enforce_scope_epoch_and_cumulative_quota() {
    let mut registry = SessionDelegationRegistry::default();
    assert_delegation_err(
        registry.register(WORLD, &cert(1).encode(), 1),
        "registry.register(WORLD, &cert(1).encode(), 1)",
    );
    let first = cert(0);
    let mut unknown = first.clone();
    unknown.allowed_scope_mask = 1 << 63;
    unknown.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    assert_delegation_err(
        registry.register(WORLD, &unknown.encode(), 1),
        "registry.register(WORLD, &unknown.encode(), 1)",
    );
    assert!(registry.is_empty());
    registry.register(WORLD, &first.encode(), 1).unwrap();
    let mut replacement = first.clone();
    replacement.max_quota_spend = 4;
    replacement.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    assert_delegation_err(
        registry.register(WORLD, &replacement.encode(), 2),
        "registry.register(WORLD, &replacement.encode(), 2)",
    );
    registry.spend(first.actor_id, 0, 0, 3).unwrap();
    assert_delegation_err(
        registry.spend(first.actor_id, 0, 3, 4),
        "registry.spend(first.actor_id, 0, 3, 4)",
    );
    assert_delegation_err(
        registry.spend(first.actor_id, 0, 0, 1),
        "registry.spend(first.actor_id, 0, 0, 1)",
    );
    assert_eq!(
        registry.row(first.actor_id).unwrap().cumulative_quota_spend,
        3
    );
    registry.validate(WORLD).unwrap();
}
#[test]
fn signed_revoke_retry_preserves_original_result_after_later_rotation_and_restore() {
    let first = cert(0);
    let mut registry = SessionDelegationRegistry::default();
    registry.register(WORLD, &first.encode(), 1).unwrap();
    let mut revoke = SessionRevocation {
        world_id: WORLD,
        actor_id: first.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    let original = registry.revoke(WORLD, &revoke.encode()).unwrap();
    assert_eq!(original.result_epoch, 1);
    assert!(!registry.row(first.actor_id).unwrap().active);
    assert!(
        registry
            .register(WORLD, &first.encode(), 200)
            .unwrap()
            .repeated
    );
    assert!(!registry.row(first.actor_id).unwrap().active);
    registry.register(WORLD, &cert(1).encode(), 2).unwrap();
    let mut second = revoke.clone();
    second.revoked_epoch = 1;
    second.revocation_nonce = 2;
    second.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    let newer = registry.revoke(WORLD, &second.encode()).unwrap();
    assert_eq!(newer.result_epoch, 2);
    registry.register(WORLD, &cert(2).encode(), 3).unwrap();
    let bytes = serde_cbor::to_vec(&registry).unwrap();
    let mut restored: SessionDelegationRegistry = serde_cbor::from_slice(&bytes).unwrap();
    restored.validate(WORLD).unwrap();
    let retry = restored.revoke(WORLD, &revoke.encode()).unwrap();
    assert!(retry.repeated);
    assert_eq!(retry.result_epoch, original.result_epoch);
    let recent_retry = restored.revoke(WORLD, &second.encode()).unwrap();
    assert!(recent_retry.repeated);
    assert_eq!(recent_retry.result_epoch, newer.result_epoch);
    assert_eq!(restored.row(first.actor_id).unwrap().active_epoch, 2);
    let mut conflicting = revoke.clone();
    conflicting.revoked_epoch = 1;
    conflicting.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    assert_delegation_err(
        restored.revoke(WORLD, &conflicting.encode()),
        "restored.revoke(WORLD, &conflicting.encode())",
    );
    let mut forged = serde_json::to_value(&restored).unwrap();
    forged["rows"][hex::encode(first.actor_id)]["revocation_history"]["1"]["result_epoch"] =
        serde_json::json!(99);
    let forged: SessionDelegationRegistry = serde_json::from_value(forged).unwrap();
    assert_delegation_err(forged.validate(WORLD), "forged.validate(WORLD)");
    let mut tampered = revoke.encode();
    *tampered.last_mut().unwrap() ^= 1;
    assert_delegation_err(
        restored.revoke(WORLD, &tampered),
        "restored.revoke(WORLD, &tampered)",
    );
    assert_eq!(restored.row(first.actor_id).unwrap().active_epoch, 2);
}

fn forged_inactive(
    registry: &SessionDelegationRegistry,
    actor: [u8; 32],
    epoch: u32,
) -> SessionDelegationRegistry {
    let mut value = serde_json::to_value(registry).unwrap();
    let row = &mut value["rows"][hex::encode(actor)];
    row["active"] = serde_json::json!(false);
    row["active_epoch"] = serde_json::json!(epoch);
    serde_json::from_value(value).unwrap()
}
#[test]
fn inactive_rows_require_the_current_certificate_signed_revocation() {
    let first = cert(0);
    let mut registry = SessionDelegationRegistry::default();
    registry.register(WORLD, &first.encode(), 1).unwrap();
    assert_delegation_err(
        forged_inactive(&registry, first.actor_id, 1).validate(WORLD),
        "forged_inactive(&registry, first.actor_id, 1) .validate(WORLD)",
    );
    let mut revoke = SessionRevocation {
        world_id: WORLD,
        actor_id: first.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
    registry.revoke(WORLD, &revoke.encode()).unwrap();
    registry.validate(WORLD).unwrap();
    registry.register(WORLD, &cert(1).encode(), 2).unwrap();
    registry.register(WORLD, &cert(2).encode(), 3).unwrap();
    registry.validate(WORLD).unwrap();
    assert_delegation_err(
        forged_inactive(&registry, first.actor_id, 3).validate(WORLD),
        "forged_inactive(&registry, first.actor_id, 3) .validate(WORLD)",
    );
}

#[test]
fn legacy_last_only_revoke_is_preserved_before_a_later_nonce_overwrites_it() {
    let first = cert(0);
    let master = SigningKey::from_bytes(&[7; 32]);
    let mut registry = SessionDelegationRegistry::default();
    registry.register(WORLD, &first.encode(), 1).unwrap();
    let mut revoke = SessionRevocation {
        world_id: WORLD,
        actor_id: first.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&master).unwrap();
    let original = revoke.encode();
    registry.revoke(WORLD, &original).unwrap();
    let actor = hex::encode(first.actor_id);
    let mut legacy = serde_json::to_value(&registry).unwrap();
    legacy["rows"][&actor]
        .as_object_mut()
        .unwrap()
        .remove("revocation_history");
    let mut restored: SessionDelegationRegistry = serde_json::from_value(legacy).unwrap();
    restored.validate(WORLD).unwrap();
    assert!(
        serde_json::to_value(&restored).unwrap()["rows"][&actor]
            .get("revocation_history")
            .is_none()
    );
    registry.register(WORLD, &cert(1).encode(), 2).unwrap();
    restored.register(WORLD, &cert(1).encode(), 2).unwrap();
    revoke.revoked_epoch = 1;
    revoke.revocation_nonce = 2;
    revoke.sign(&master).unwrap();
    registry.revoke(WORLD, &revoke.encode()).unwrap();
    restored.revoke(WORLD, &revoke.encode()).unwrap();
    assert_eq!(registry, restored);
    let bytes = serde_cbor::to_vec(&restored).unwrap();
    let mut restored: SessionDelegationRegistry = serde_cbor::from_slice(&bytes).unwrap();
    restored.validate(WORLD).unwrap();
    let before = restored.clone();
    let retry = restored.revoke(WORLD, &original).unwrap();
    assert!(retry.repeated);
    assert_eq!(retry.result_epoch, 1);
    assert_eq!(restored, before);
    let value = serde_json::to_value(&restored).unwrap();
    for fault in 0..4 {
        let mut forged = value.clone();
        let history = forged["rows"][&actor]["revocation_history"]
            .as_object_mut()
            .unwrap();
        match fault {
            0 => {
                history.remove("2");
            }
            1 => {
                let record = history.remove("1").unwrap();
                history.insert("3".into(), record);
            }
            2 => {
                let byte = history["1"]["original_bytes"][127].as_u64().unwrap();
                history["1"]["original_bytes"][127] = serde_json::json!(byte ^ 1);
            }
            _ => {
                let mut conflicting = revoke.clone();
                conflicting.revocation_nonce = 1;
                conflicting.sign(&master).unwrap();
                let bytes = conflicting.encode();
                history.insert(
                    "1".into(),
                    serde_json::json!({
                        "original_bytes": bytes.to_vec(),
                        "digest": blake3::hash(&bytes).as_bytes(),
                        "result_epoch": 2,
                    }),
                );
            }
        }
        let invalid: SessionDelegationRegistry = serde_json::from_value(forged).unwrap();
        assert_delegation_err(invalid.validate(WORLD), "invalid.validate(WORLD)");
    }
}

fn assert_delegation_err<T>(result: Result<T, String>, context: &str) {
    let Err(err) = result else {
        panic!("expected session delegation rejection ({context}), got Ok");
    };
    assert!(!err.is_empty(), "{context}: empty delegation error");
}

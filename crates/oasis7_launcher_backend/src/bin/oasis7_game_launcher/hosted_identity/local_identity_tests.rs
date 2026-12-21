use super::*;
use ed25519_dalek::{Signer, SigningKey};

fn fixture() -> IdentityService {
    let config = IdentityConfig {
        namespace: IdentityNamespace {
            identity_service_id: "local-test".into(),
            environment_id: "test".into(),
        },
        rp: RpConfig {
            rp_id: "localhost".into(),
            allowed_origins: vec!["https://localhost".into()],
            version: 1,
            identity_instance_epoch: 1,
        },
        sqlite_path: std::env::temp_dir().join(format!("native-{}.sqlite", random_token())),
        tablestore: None,
        trusted_proxy_loopback: false,
        registration_enabled: true,
        machine_registration_enabled: false,
        session_key: [71; 32],
        world_scope: "test".into(),
        runtime_live_bind: String::new(),
    };
    IdentityService::new(config).unwrap()
}

fn context() -> RequestContext<'static> {
    RequestContext {
        origin: "https://localhost",
        owner_digest: "browser-owner",
        source: "test",
        now: 1_000,
        sid: None,
        enrollment_enabled: true,
    }
}

fn proof(
    svc: &mut IdentityService,
    ctx: &RequestContext<'_>,
    key: &SigningKey,
    intent: Intent,
) -> Value {
    let options = svc
        .local_options(
            ctx,
            json!({
                "intent": intent,
                "public_key": hex::encode(key.verifying_key().to_bytes())
            }),
        )
        .unwrap();
    let c: Challenge = serde_json::from_value(options["challenge"].clone()).unwrap();
    assert_eq!(c.intent, intent);
    assert_eq!(c.origin, ctx.origin);
    assert_eq!(c.namespace, browser_namespace(&svc.config));
    assert_eq!(c.nonce.len(), 64);
    let sig = key.sign(&c.message().unwrap()).to_bytes();
    json!({"operation_id": c.operation_id, "signature": hex::encode(sig)})
}

#[test]
fn matches_browser_generated_signatures() {
    // Signed in Web Crypto by createBrowserLocalIdentity.signChallenge.
    let mut c = Challenge {
        intent: Intent::Enroll,
        origin: "https://game.example".into(),
        namespace: "preview:eu-1".into(),
        public_key: "af69a5f7abc54e7274d5dd2f1d2f3936e1879e7028e3b3222218f0d75b73638d".into(),
        operation_id: "local_operation-0".into(),
        nonce: "ab".repeat(32),
    };
    for (intent, signature) in [
        (
            Intent::Enroll,
            "50aa38fa2e0798b78b30cf6b494c78b8a2d9220fabc27b8e8454705aa4cac4ab0a8e2768103fbe790438ad90eaa6169674c3c74b79d0f35910759ad585351905",
        ),
        (
            Intent::Resume,
            "67cdc586077ab8776ce00b4305afdc25eea4f7d0adedc584cb839ba474f7f548278338ed445831048a6154029cede69c88ef86b803d2b65f294ca11f58b4860e",
        ),
        (
            Intent::FirstBind,
            "bb285b2c7add4b7a2aa3f7462c7559ce976dd9af47d78e10090da2b185a6d618aaabcf5bc23262b7425ba11ccd02df6d5bc3817c6a1459c316eb00cfa873960b",
        ),
    ] {
        c.intent = intent;
        assert_eq!(hex::encode(c.verify(signature).unwrap()), c.public_key);
        c.namespace.push('x');
        assert_local_identity_err(c.verify(signature), "c.verify(signature)");
        c.namespace.pop();
    }
    assert_local_identity_err(c.verify("50aa38fa2e0798b78b30cf6b494c78b8a2d9220fabc27b8e8454705aa4cac4ab0a8e2768103fbe790438ad90eaa6169674c3c74b79d0f35910759ad585351905"), "c.verify(\"50aa38fa2e0798b78b30cf6b494c78b8a2d9220fabc27b8e8454705aa4cac4");
}

#[test]
fn one_credential_one_account_and_receipts_never_issue_sessions() {
    let mut service = fixture();
    let ctx = context();
    let key = SigningKey::from_bytes(&[42; 32]);
    let first = proof(&mut service, &ctx, &key, Intent::Enroll);
    let concurrent = proof(&mut service, &ctx, &key, Intent::Enroll);
    let (created, token) = service.local_complete(&ctx, first.clone()).unwrap();
    let (account, session) = service.session(token.as_deref(), ctx.now).unwrap();
    assert!(account.has_ever_public_key);
    assert_eq!(session.auth_method, "browser_local");
    assert_eq!(created["world"]["state"], "not_requested");
    let (replayed, token) = service.local_complete(&ctx, first.clone()).unwrap();
    assert_eq!(replayed["phase"], "operation_committed");
    assert!(token.is_none());
    let mut other = first;
    other["signature"] = json!("00".repeat(64));
    assert_eq!(
        service.local_complete(&ctx, other).unwrap_err().to_string(),
        "idempotency_conflict"
    );
    assert_eq!(
        service
            .local_complete(&ctx, concurrent)
            .unwrap_err()
            .to_string(),
        "credential_conflict"
    );
    service
        .store
        .transaction(|tx| {
            assert_eq!(tx.all::<AccountRecord>("account", None)?.len(), 1);
            assert_eq!(tx.all::<AccountSession>("session", None)?.len(), 1);
            assert!(tx.all::<PlayerBinding>("binding", None)?.is_empty());
            assert!(super::super::service::active_keys(tx, &account.account_id)?.is_empty());
            let c = tx
                .get::<CredentialRecord>(&credential_key(&session.origin_credential_id))?
                .unwrap()
                .value;
            assert_eq!(c.public_material.credential_type(), "browser_local");
            assert!(!c.public_material.is_public_key());
            Ok(())
        })
        .unwrap();

    service.config.registration_enabled = false;
    let ctx = RequestContext {
        enrollment_enabled: false,
        ..ctx
    };
    let resume = proof(&mut service, &ctx, &key, Intent::Resume);
    let (_, token) = service.local_complete(&ctx, resume).unwrap();
    let (continued, _) = service.session(token.as_deref(), ctx.now).unwrap();
    assert_eq!(continued.account_id, account.account_id);
}

#[test]
fn an_unrecognized_or_retired_credential_cannot_resume() {
    let mut service = fixture();
    let ctx = context();
    let key = SigningKey::from_bytes(&[23; 32]);
    let missing = proof(&mut service, &ctx, &key, Intent::Resume);
    let enroll = proof(&mut service, &ctx, &key, Intent::Enroll);
    let (_, token) = service.local_complete(&ctx, enroll).unwrap();
    let (account, _) = service.session(token.as_deref(), ctx.now).unwrap();
    assert_local_identity_err(
        service.local_complete(&ctx, missing),
        "service.local_complete(&ctx, missing)",
    );
    let pending = proof(&mut service, &ctx, &key, Intent::Resume);
    service
        .store
        .transaction(|tx| {
            let k = format!("local-only:{}", account.account_id);
            let marker = tx.get::<LocalOnly>(&k)?.unwrap();
            tx.delete(&k, marker.row_version)
        })
        .unwrap();
    assert_local_identity_err(
        service.local_complete(&ctx, pending),
        "service.local_complete(&ctx, pending)",
    );
    let retry = proof(&mut service, &ctx, &key, Intent::Resume);
    assert_local_identity_err(
        service.local_complete(&ctx, retry),
        "service.local_complete(&ctx, retry)",
    );
    let enroll = proof(&mut service, &ctx, &key, Intent::Enroll);
    assert_local_identity_err(
        service.local_complete(&ctx, enroll),
        "service.local_complete(&ctx, enroll)",
    );
}

#[test]
fn context_validation_closure_and_expiry_leave_storage_unchanged() {
    let mut service = fixture();
    let key = SigningKey::from_bytes(&[7; 32]);
    let public = hex::encode(key.verifying_key().to_bytes());
    let ctx = context();
    for p in [
        json!({"intent":"first_bind", "public_key":public}),
        json!({"intent":"enroll", "public_key":public.to_ascii_uppercase()}),
        json!({"intent":"enroll", "public_key":public, "account_id":"ignored"}),
    ] {
        assert_local_identity_err(
            service.local_options(&ctx, p),
            "service.local_options(&ctx, p)",
        );
    }
    let original = proof(&mut service, &ctx, &key, Intent::Enroll);
    for other in [
        RequestContext {
            origin: "https://different.example",
            ..context()
        },
        RequestContext {
            owner_digest: "other",
            ..context()
        },
        RequestContext {
            sid: Some("existing"),
            ..context()
        },
        RequestContext {
            now: ctx.now + 120_000,
            ..context()
        },
        RequestContext {
            enrollment_enabled: false,
            ..context()
        },
    ] {
        assert_local_identity_err(
            service.local_complete(&other, original.clone()),
            "service.local_complete(&other, original.clone())",
        );
    }
    let mut invalid = original.clone();
    invalid["signature"] = json!("00".repeat(64));
    for _ in 0..5 {
        assert_local_identity_err(
            service.local_complete(&ctx, invalid.clone()),
            "service.local_complete(&ctx, invalid.clone())",
        );
    }
    assert_local_identity_err(
        service.local_complete(&ctx, original),
        "service.local_complete(&ctx, original)",
    );
    service
        .store
        .transaction(|tx| {
            assert!(tx.all::<AccountRecord>("account", None)?.is_empty());
            assert!(tx.all::<AccountSession>("session", None)?.is_empty());
            assert!(tx.all::<CredentialLookup>("lookup", None)?.is_empty());
            Ok(())
        })
        .unwrap();
}

fn assert_local_identity_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected local identity rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

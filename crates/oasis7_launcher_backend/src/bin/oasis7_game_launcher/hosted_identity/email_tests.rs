use super::*;
fn service() -> IdentityService {
    IdentityService::new(super::super::config::IdentityConfig {
        namespace: IdentityNamespace {
            identity_service_id: "email-test".into(),
            environment_id: "isolated".into(),
        },
        rp: RpConfig {
            rp_id: "example.test".into(),
            allowed_origins: vec!["https://example.test".into()],
            version: 1,
            identity_instance_epoch: 1,
        },
        sqlite_path: std::env::temp_dir()
            .join(format!("oasis7-email-{}.sqlite", uuid::Uuid::new_v4())),
        registration_enabled: true,
        machine_registration_enabled: false,
        session_key: [7; 32],
        world_scope: "world:test".into(),
        runtime_live_bind: "127.0.0.1:5023".into(),
        tablestore: None,
        trusted_proxy_loopback: false,
    })
    .unwrap()
}
fn issued(s: &mut IdentityService, owner: &str, at: u64) -> (String, String) {
    let result = s
        .issue_email_otp(
            "login",
            owner,
            " A+Tag@Example.test ",
            None,
            None,
            "test-source",
            at,
        )
        .unwrap();
    let body = &s.email.delivered.last().unwrap().2;
    let code = body.split("验证码：").nth(1).unwrap()[..6].to_owned();
    (result["otp_id"].as_str().unwrap().into(), code)
}
#[test]
fn otp_context_purpose_expiry_and_failure_limit_are_persistent() {
    let mut s = service();
    let (id, code) = issued(&mut s, "owner-a", 1000);
    assert!(
        s.otp_precheck(&id, &code, "login", "other-browser", None, None, 1001)
            .is_err()
    );
    assert!(
        s.otp_precheck(&id, &code, "recovery_start", "owner-a", None, None, 1001)
            .is_err()
    );
    assert!(
        s.otp_precheck(&id, &code, "login", "owner-a", None, None, 121000)
            .is_err()
    );
    let wrong_code = if code == "999999" { "000000" } else { "999999" };
    for _ in 0..5 {
        assert!(
            s.otp_precheck(&id, wrong_code, "login", "owner-a", None, None, 1002)
                .is_err()
        );
    }
    let otp = s
        .store
        .transaction(|tx| tx.get::<EmailOtp>(&format!("otp:{id}")))
        .unwrap()
        .unwrap()
        .value;
    assert_eq!(otp.failed_attempts, 5);
    assert_eq!(otp.state, "exhausted");
    assert!(otp.verifier.is_empty());
    assert!(
        s.otp_precheck(&id, &code, "login", "owner-a", None, None, 1003)
            .is_err()
    );
}
#[test]
fn email_login_preserves_account_when_registration_closed_and_does_not_allocate_world() {
    let mut s = service();
    let (id, code) = issued(&mut s, "owner", 1000);
    let payload = json!({"otp_id":id,"code":code,"operation_id":id});
    let (body, token) = s
        .email_login("owner", &payload, "test-source", 1001)
        .unwrap();
    let account = body["account"]["account_id"].as_str().unwrap().to_owned();
    assert_eq!(body["world"]["state"], "not_requested");
    assert!(token.is_some());
    let (retry, reissued) = s
        .email_login("owner", &payload, "test-source", 1002)
        .unwrap();
    assert!(reissued.is_none());
    assert_eq!(retry["phase"], "operation_committed");
    assert_eq!(retry["next_action"], "fresh_authentication");
    let different =
        json!({"otp_id":id,"code":if code=="999999"{"000000"}else{"999999"},"operation_id":id});
    assert!(
        matches!(s.email_login("owner",&different,"test-source",1002),Err(StoreError::Rejected(code)) if code=="idempotency_conflict")
    );
    s.config.registration_enabled = false;
    let (id, code) = issued(&mut s, "owner", 62000);
    let (body, token) = s
        .email_login(
            "owner",
            &json!({"otp_id":id,"code":code,"operation_id":id}),
            "test-source",
            62001,
        )
        .unwrap();
    assert_eq!(body["account"]["account_id"], account);
    let (a, session) = s.session(token.as_deref(), 62001).unwrap();
    assert!(!a.has_ever_public_key);
    assert_eq!(session.auth_method, "email");
    assert!(
        s.store
            .transaction(|tx| tx.list::<PlayerBinding>("player_binding", Some(&account), None, 10))
            .unwrap()
            .is_empty()
    );
}
#[test]
fn factor_encryption_authenticates_ciphertext_and_preserves_historical_normalization() {
    let e = EmailAdapter::from_env(&[7; 32]).unwrap();
    let address = normalize_email("A.B+Tag@Example.test").unwrap();
    assert_eq!(address, "a.b+tag@example.test");
    let cipher = e.encrypt(&address).unwrap();
    assert!(!cipher.contains(&address));
    assert_eq!(e.decrypt(&cipher).unwrap(), address);
    assert!(
        EmailAdapter::from_env(&[8; 32])
            .unwrap()
            .decrypt(&cipher)
            .is_err()
    );
    assert_ne!(e.lookup("ab@example.test"), e.lookup(&address));
}

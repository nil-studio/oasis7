use super::*;

#[test]
#[ignore = "requires the isolated account-registry workerd cutover fixture"]
fn workerd_cutover() {
    // Only loopback ports are configurable. All identifiers and credentials are synthetic.
    let root = TempPrivateDir::new("cutover");
    let client = |site: &str, name: &str, byte: &str| {
        let port: u16 = std::env::var(site).unwrap().parse().unwrap();
        AccountServiceClient::new(AccountServiceClientConfig {
            endpoint: format!("http://127.0.0.1:{port}"),
            bearer_token_file: root.write_private(name, byte.repeat(32).as_bytes()),
            connect_proxy: None,
            test_loopback: true,
        })
        .unwrap()
    };
    let old = client("OASIS7_TEST_RETIRED_PORT", "old", "80");
    assert!(old.list_accounts().is_err());
    let stale = client("OASIS7_TEST_FRESH_PORT", "stale", "80");
    assert_eq!(stale.list_accounts().unwrap_err().code, "unauthorized");
    let svc = client("OASIS7_TEST_FRESH_PORT", "fresh", "81");
    let other = client("OASIS7_TEST_OTHER_PORT", "other", "82");
    let wrong_site = client("OASIS7_TEST_OTHER_PORT", "cross", "81");
    assert_eq!(wrong_site.list_accounts().unwrap_err().code, "unauthorized");
    let peer = other.list_accounts().unwrap().accounts;
    assert_eq!(peer.len(), 2);
    assert!(peer.iter().all(|e| e.environment == "technical-preview-b1"));
    let entries = svc.list_accounts().unwrap().accounts;
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| e.environment == "test"));
    assert_eq!(
        svc.open_session_for_ttl("retired-grant", 60)
            .unwrap_err()
            .code,
        "grant_unavailable"
    );

    let cookie_a = "__Host-o7_sess=SYNTHETIC_A";
    let cookie_b = "__Host-o7_sess=SYNTHETIC_B";
    let server =
        LoopbackIdentityService::start(vec![(cookie_a, "test-id-a"), (cookie_b, "test-id-b")]);
    let op_a = URL_SAFE_NO_PAD.encode([0x11; 32]);
    let op_b = URL_SAFE_NO_PAD.encode([0x22; 32]);
    let identity = |name: &str, op, cookie| {
        make_identity_client(
            &root.0.join(name),
            &server.endpoint,
            "test",
            b"isolated-cutover-passphrase",
            op,
            name,
            cookie,
        )
    };
    let alice = identity("test-id-a", &op_a, cookie_a);
    let bob = identity("test-id-b", &op_b, cookie_b);
    let a = svc.open_session_for_ttl("grant-a", 60).unwrap();
    let b = svc.open_session_for_ttl("grant-b", 60).unwrap();
    let verify =
        |session, id, op| verify_oasis7_account_session(&svc, session, id, op, Some("test"));
    assert_eq!(
        verify(a.session_ref(), &bob, &op_b).unwrap_err().code,
        "account_mismatch"
    );
    assert_eq!(
        other.describe_session(a.session_ref()).unwrap_err().code,
        "session_unavailable"
    );
    let peer_session = other.open_session_for_ttl("grant-a", 60).unwrap();
    assert_eq!(
        verify_oasis7_account_session(
            &other,
            peer_session.session_ref(),
            &alice,
            &op_a,
            Some("test"),
        )
        .unwrap_err()
        .code,
        "environment_mismatch"
    );
    other.close_session(peer_session.session_ref()).unwrap();
    for (session, id, op, expected) in [
        (&a, &alice, &op_a, "test-id-a"),
        (&b, &bob, &op_b, "test-id-b"),
        (&a, &alice, &op_a, "test-id-a"),
    ] {
        let result = verify(session.session_ref(), id, op).unwrap();
        assert_eq!(result.account_id, expected);
        assert_eq!(result.public_key, id.public_key());
        assert!(!result.stages.world_admission_verified);
    }
    for session in [a, b] {
        svc.close_session(session.session_ref()).unwrap();
        assert_eq!(
            svc.describe_session(session.session_ref())
                .unwrap_err()
                .code,
            "session_unavailable"
        );
    }
}

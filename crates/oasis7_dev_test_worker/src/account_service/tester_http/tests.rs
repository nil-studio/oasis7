use super::*;

const TEST_TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ZERO_TOKEN: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn sample_config(env: &str) -> Config {
    let raw = json!({
        "version": 1,
        "generation": 1,
        "service_id": "svc-test-1",
        "origin": "https://accounts-test.example.workers.dev",
        "expires_at_unix": 2_000_000_000u64,
        "max_calls": 100,
        "credentials": [{
            "caller_id": "consumer",
            "token_secret": "ACCOUNT_SERVICE_CONSUMER_TOKEN",
            "expires_at_unix": 2_000_000_000u64,
            "revoked": false
        }],
        "accounts": {
            "acc1": {
                "alias": "Test Account 1",
                "account_id": "account-1",
                "provider": "oasis7",
                "environment": env,
                "credential_secret": "ACCOUNT_SERVICE_ACC1_SECRET",
                "credential_version": 1,
                "disabled": false
            }
        },
        "grants": [{
            "grant_ref": "grant-1",
            "caller_id": "consumer",
            "account_ref": "acc1",
            "authorization_version": 1,
            "expires_at_unix": 2_000_000_000u64,
            "enabled": true
        }]
    })
    .to_string();
    Config::parse(&raw).expect("valid config")
}

#[test]
fn route_parsing_covers_all_endpoints_and_rejects_traversal() {
    assert_eq!(
        parse_route("GET", "/accounts/tester/accounts"),
        Ok(TesterRoute::ListAccounts)
    );
    assert_eq!(
        parse_route("GET", "/accounts/tester/accounts/acc-1/credential"),
        Ok(TesterRoute::GetCredential {
            account_ref: "acc-1".into()
        })
    );
    assert_eq!(
        parse_route("POST", "/accounts/tester/accounts"),
        Ok(TesterRoute::CreateAccount)
    );
    assert_eq!(
        parse_route("POST", "/accounts/tester/accounts/acc-1/alias"),
        Ok(TesterRoute::UpdateAlias {
            account_ref: "acc-1".into()
        })
    );
    assert_eq!(
        parse_route("POST", "/accounts/tester/accounts/acc-1/credential"),
        Ok(TesterRoute::RotateCredential {
            account_ref: "acc-1".into()
        })
    );
    assert_eq!(
        parse_route("POST", "/accounts/tester/accounts/acc-1/status"),
        Ok(TesterRoute::SetAccountStatus {
            account_ref: "acc-1".into()
        })
    );
    assert_eq!(
        parse_route("POST", "/accounts/tester/grants"),
        Ok(TesterRoute::UpsertGrant)
    );
    assert_eq!(
        parse_route("POST", "/accounts/tester/grants/g-1/revoke"),
        Ok(TesterRoute::RevokeGrant {
            grant_ref: "g-1".into()
        })
    );
    assert_eq!(
        parse_route("GET", "/accounts/tester/receipts/op-123456"),
        Ok(TesterRoute::LookupReceipt {
            operation_id: "op-123456".into()
        })
    );
    assert_eq!(
        parse_route("GET", "/accounts/tester/accounts/test:alice/credential"),
        Ok(TesterRoute::GetCredential {
            account_ref: "test:alice".into()
        })
    );
    assert_eq!(
        parse_route("GET", "/accounts/tester/accounts/../credential"),
        Err("not_found")
    );
    assert_eq!(
        parse_route("DELETE", "/accounts/tester/accounts"),
        Err("not_found")
    );
    assert_eq!(
        tester_kek_name(&sample_config("test")),
        DEFAULT_TESTER_KEK_SECRET
    );
}

#[test]
fn tester_gate_hard_denies_production_and_invalid_auth() {
    let cfg = sample_config("test");
    let auth = format!("Bearer {TEST_TOKEN}");
    assert_eq!(
        verify_tester_gate(
            Some("test"),
            None,
            &cfg,
            Some(TEST_TOKEN),
            Some(&auth),
            None,
            &cfg.origin,
            Some(&cfg.origin),
            &[OTHER_TOKEN],
            1_700_000_000,
        ),
        Ok("test".into())
    );

    // Managed site resolving from control_env works when non-production.
    assert_eq!(
        verify_tester_gate(
            None,
            Some("technical-preview-b1"),
            &sample_config("technical-preview-b1"),
            Some(TEST_TOKEN),
            Some(&auth),
            None,
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Ok("technical-preview-b1".into())
    );

    // Conflicting worker_env and control_env fails closed.
    assert_eq!(
        verify_tester_gate(
            Some("test"),
            Some("technical-preview-b1"),
            &cfg,
            Some(TEST_TOKEN),
            Some(&auth),
            None,
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Err("tester_unconfigured")
    );

    // Production worker env is hard-denied.
    assert_eq!(
        verify_tester_gate(
            Some("production"),
            None,
            &sample_config("production"),
            Some(TEST_TOKEN),
            Some(&auth),
            None,
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Err("tester_forbidden")
    );
    // Case-insensitive production check.
    assert_eq!(
        verify_tester_gate(
            Some("PRODUCTION"),
            None,
            &cfg,
            Some(TEST_TOKEN),
            Some(&auth),
            None,
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Err("tester_forbidden")
    );
    // Missing both env labels fails closed.
    assert_eq!(
        verify_tester_gate(
            None,
            None,
            &cfg,
            Some(TEST_TOKEN),
            Some(&auth),
            None,
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Err("tester_unconfigured")
    );
    // All-zero token fails closed.
    assert_eq!(
        verify_tester_gate(
            Some("test"),
            None,
            &cfg,
            Some(ZERO_TOKEN),
            Some(&format!("Bearer {ZERO_TOKEN}")),
            None,
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Err("tester_unconfigured")
    );
    // Reused secret fails closed.
    assert_eq!(
        verify_tester_gate(
            Some("test"),
            None,
            &cfg,
            Some(TEST_TOKEN),
            Some(&auth),
            None,
            &cfg.origin,
            None,
            &[TEST_TOKEN],
            1_700_000_000,
        ),
        Err("tester_unconfigured")
    );
    // Mixed Access JWT is rejected.
    assert_eq!(
        verify_tester_gate(
            Some("test"),
            None,
            &cfg,
            Some(TEST_TOKEN),
            Some(&auth),
            Some("eyJ.eyJ.sig"),
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Err("tester_unauthorized")
    );
    // Wrong bearer token is rejected.
    assert_eq!(
        verify_tester_gate(
            Some("test"),
            None,
            &cfg,
            Some(TEST_TOKEN),
            Some(&format!("Bearer {OTHER_TOKEN}")),
            None,
            &cfg.origin,
            None,
            &[],
            1_700_000_000,
        ),
        Err("tester_unauthorized")
    );
}

#[test]
fn credential_target_enforces_exact_non_production_environment() {
    let cfg = sample_config("test");
    let state = State::load("").unwrap();
    let target = resolve_credential_target(&state, &cfg, "acc1", "test").unwrap();
    assert_eq!(target.account_ref, "acc1");
    assert_eq!(target.environment, "test");
    assert_eq!(
        target.credential,
        CredentialSource::WorkerSecret {
            secret_name: "ACCOUNT_SERVICE_ACC1_SECRET".into()
        }
    );

    // Cross-environment lookup is forbidden.
    assert_eq!(
        resolve_credential_target(&state, &cfg, "acc1", "technical-preview-b1"),
        Err("tester_forbidden")
    );

    let prod_cfg = sample_config("production");
    assert_eq!(
        resolve_credential_target(&state, &prod_cfg, "acc1", "production"),
        Err("tester_forbidden")
    );
}

#[test]
fn create_account_builder_seals_material_and_blocks_production_or_cross_env() {
    let cfg = sample_config("test");
    let mut state = State::load("").unwrap();
    state.reconcile(&cfg, "0".repeat(64).as_str()).unwrap();

    let body = json!({
        "account_ref": "e2e-1",
        "account_id": "acct-e2e-1",
        "alias": "E2E Tester 1",
        "provider": "oasis7",
        "material": "{\"seed\":\"deadbeef\"}"
    });
    let (req, seal) = build_mutation_request(
        &TesterRoute::CreateAccount,
        &body,
        &state,
        &cfg,
        "test",
        "tester-op-0001",
    )
    .unwrap();
    assert_eq!(req.operation_id, "tester-op-0001");
    assert_eq!(req.expected_generation, 1);
    let (record_id, version, raw) = seal.expect("pending seal");
    assert_eq!(version, 1);
    assert_eq!(raw, "{\"seed\":\"deadbeef\"}");
    match req.command {
        AdminCommand::CreateAccount {
            environment,
            credential: CredentialSource::SealedVault { record_id: rid },
            ..
        } => {
            assert_eq!(environment, "test");
            assert_eq!(rid, record_id);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // Explicitly specifying environment="production" or cross-env is denied.
    for bad_env in ["production", "staging"] {
        let bad_body = json!({
            "account_ref": "e2e-2",
            "account_id": "acct-e2e-2",
            "alias": "Bad Env",
            "provider": "oasis7",
            "environment": bad_env,
            "material": "secret"
        });
        assert_eq!(
            build_mutation_request(
                &TesterRoute::CreateAccount,
                &bad_body,
                &state,
                &cfg,
                "test",
                "tester-op-0002",
            ),
            Err("tester_forbidden")
        );
    }

    // Unknown fields (e.g. credential_secret) are rejected.
    let secret_oracle_body = json!({
        "account_ref": "e2e-3",
        "account_id": "acct-e2e-3",
        "alias": "Oracle",
        "provider": "oasis7",
        "credential_secret": "ACCOUNT_SERVICE_CONSUMER_TOKEN",
        "material": "secret"
    });
    assert_eq!(
        build_mutation_request(
            &TesterRoute::CreateAccount,
            &secret_oracle_body,
            &state,
            &cfg,
            "test",
            "tester-op-0003",
        ),
        Err("invalid_arguments")
    );
}

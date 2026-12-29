use super::{
    admin::{
        AdminHttpContext, decode_base64url_nopad, issue_csrf_token, verify_admin_http,
        verify_csrf_token,
    },
    admin_view::{AdminBanner, AdminPageModel, render_admin_page},
    config::{AdminRole, Config},
    dynamic::{
        AdminCommand, AdminMutationOutcome, AdminMutationRequest, AuditAction, CredentialSource,
        ReceiptLookup,
    },
    metadata::DirectoryLocale,
    state::{Request, State},
};
use serde_json::{Value, json};

const CANARY_MATERIAL_V1: &[u8] = b"PRIVATE_CANARY_CREDENTIAL_MATERIAL_V1_DO_NOT_EXPORT";
const CANARY_MATERIAL_V2: &[u8] = b"PRIVATE_CANARY_CREDENTIAL_MATERIAL_V2_DO_NOT_EXPORT";
const TEST_ADMIN: &str = "email:ops-admin@example.test";

fn base64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        }
    }
    out
}

pub(super) fn admin_policy_json() -> Value {
    let coord = "a".repeat(43);
    json!({
        "version": 1, "generation": 2, "service_id": "standalone-online",
        "origin": "https://worker.example.test", "environment": "test",
        "expires_at_unix": 2000, "max_calls": 30,
        "credentials": [
            {"caller_id": "caller", "token_secret": "ACCOUNT_SERVICE_CALLER_TOKEN", "expires_at_unix": 1900, "revoked": false},
            {"caller_id": "other", "token_secret": "ACCOUNT_SERVICE_OTHER_TOKEN", "expires_at_unix": 1900, "revoked": false}
        ],
        "accounts": {
            "A": {"alias": "Alice", "account_id": "id-A", "provider": "generic", "environment": "test", "credential_secret": "ACCOUNT_SERVICE_STATIC_A", "credential_version": 1, "disabled": false},
            "B": {"alias": "Bob", "account_id": "id-B", "provider": "oasis7", "environment": "test", "credential_secret": "ACCOUNT_SERVICE_STATIC_B", "credential_version": 1, "disabled": false}
        },
        "grants": [
            {"grant_ref": "grant-A", "caller_id": "caller", "account_ref": "A", "authorization_version": 1, "expires_at_unix": 1800, "enabled": true},
            {"grant_ref": "grant-B", "caller_id": "caller", "account_ref": "B", "authorization_version": 1, "expires_at_unix": 1800, "enabled": true}
        ],
        "admin": {
            "access_issuer": "https://team.cloudflareaccess.com",
            "access_audience": "aud-account-admin-test",
            "principals": [
                {"email": "ops-admin@example.test", "role": "admin"},
                {"subject": "svc-token-admin-1", "role": "admin"}
            ],
            "public_jwks": [{"kty": "EC", "kid": "kid-es256-1", "alg": "ES256", "crv": "P-256", "x": coord, "y": coord}],
            "credential_kek_secret": "ACCOUNT_SERVICE_CRED_KEK"
        }
    })
}

fn setup_static(v: &Value) -> (Config, State) {
    let raw = v.to_string();
    let cfg = Config::parse(&raw).expect("valid policy");
    let mut state = State::default();
    state
        .reconcile(&cfg, blake3::hash(raw.as_bytes()).to_hex().as_ref())
        .expect("initial reconcile");
    (cfg, state)
}

fn mcp_call(
    s: &mut State,
    c: &Config,
    caller: &str,
    args: Value,
    now: u64,
    n: u8,
) -> Result<Value, &'static str> {
    let req: Request = serde_json::from_value(args).unwrap();
    s.dispatch_with_credential(c, caller, &req, now, &format!("{n:064x}"), |_, _, _| true)
}

fn admin_exec_env(
    s: &mut State,
    c: &Config,
    env: Option<&str>,
    op: &str,
    expected_gen: u64,
    now: u64,
    command: AdminCommand,
) -> Result<AdminMutationOutcome, &'static str> {
    let req = AdminMutationRequest {
        operation_id: op.into(),
        expected_generation: expected_gen,
        command,
    };
    s.apply_admin(c, env, TEST_ADMIN, &req, now, |_, _, _| true)
}

fn exec(
    s: &mut State,
    c: &Config,
    op: &str,
    expected_gen: u64,
    now: u64,
    cmd: AdminCommand,
) -> Result<AdminMutationOutcome, &'static str> {
    admin_exec_env(s, c, Some("test"), op, expected_gen, now, cmd)
}

fn cmd_create(
    r: &str,
    id: &str,
    alias: &str,
    env: &str,
    credential: CredentialSource,
) -> AdminCommand {
    AdminCommand::CreateAccount {
        account_ref: r.into(),
        account_id: id.into(),
        alias: alias.into(),
        provider: "oasis7".into(),
        environment: env.into(),
        credential,
    }
}

fn cmd_grant(g: &str, caller: &str, acc: &str, exp: u64, enabled: bool) -> AdminCommand {
    AdminCommand::UpsertGrant {
        grant_ref: g.into(),
        caller_id: caller.into(),
        account_ref: acc.into(),
        expires_at_unix: exp,
        enabled,
    }
}

pub(super) fn make_jwt(header: Value, claims: Value, sig: &[u8]) -> String {
    format!(
        "{}.{}.{}",
        base64url_encode(header.to_string().as_bytes()),
        base64url_encode(claims.to_string().as_bytes()),
        base64url_encode(sig)
    )
}

#[test]
fn controlled_migration_preserves_sessions_usage_tombstones_and_blocks_legacy_static_writes() {
    let p = admin_policy_json();
    let cfg = Config::parse(&p.to_string()).unwrap();

    let mut uninit = State::default();
    assert_eq!(
        exec(
            &mut uninit,
            &cfg,
            "op-mig-uninit",
            2,
            50,
            AdminCommand::Migrate
        )
        .unwrap_err(),
        "migration_source_state_missing"
    );
    assert!(!uninit.is_dynamic());

    let (cfg, mut state) = setup_static(&p);
    let open_a = mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"open","grant_ref":"grant-A","expires_at_unix":500}),
        30,
        1,
    )
    .unwrap();
    let session_a = open_a["result"]["session_ref"].as_str().unwrap().to_owned();
    let open_b = mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"open","grant_ref":"grant-B","expires_at_unix":500}),
        30,
        2,
    )
    .unwrap();
    let session_b = open_b["result"]["session_ref"].as_str().unwrap().to_owned();
    mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"close","session_ref":session_b}),
        31,
        3,
    )
    .unwrap();

    let v1_snapshot = state.encode().unwrap();
    assert_eq!(
        admin_exec_env(
            &mut state,
            &cfg,
            Some("production"),
            "op-mig-wrong-env",
            2,
            40,
            AdminCommand::Migrate
        )
        .unwrap_err(),
        "account_configuration_unavailable"
    );
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-mig-stale",
            1,
            40,
            AdminCommand::Migrate
        )
        .unwrap_err(),
        "version_conflict"
    );
    assert_eq!(state.encode().unwrap(), v1_snapshot);

    let early = AdminCommand::UpdateAlias {
        account_ref: "A".into(),
        alias: "Early".into(),
    };
    assert_eq!(
        exec(&mut state, &cfg, "op-premature-alias", 2, 40, early).unwrap_err(),
        "migration_required"
    );
    assert_eq!(
        state.lookup_receipt("op-mig-1").unwrap(),
        ReceiptLookup::NotCommitted {
            policy_generation: 2,
            dynamic_active: false
        }
    );

    let outcome = exec(&mut state, &cfg, "op-mig-1", 2, 45, AdminCommand::Migrate).unwrap();
    assert!(matches!(outcome, AdminMutationOutcome::Committed(_)));
    assert!(state.is_dynamic());
    assert_eq!(state.generation(), 3);
    assert_eq!(state.platform_generation(), 2);

    state = State::load(&state.encode().unwrap()).unwrap();
    let desc_a = mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"describe","session_ref":session_a}),
        46,
        4,
    )
    .unwrap();
    assert_eq!(desc_a["policy_generation"], 3);
    assert_eq!(desc_a["result"]["account_ref"], "A");
    assert_eq!(desc_a["usage"]["used"], 3);
    assert_eq!(
        mcp_call(
            &mut state,
            &cfg,
            "caller",
            json!({"method":"describe","session_ref":session_b}),
            46,
            5
        )
        .unwrap_err(),
        "session_unavailable"
    );

    assert!(matches!(
        state.lookup_receipt("op-mig-1").unwrap(),
        ReceiptLookup::Committed { ref receipt } if receipt.action == AuditAction::MigrateFromStatic && receipt.to_generation == 3
    ));
    assert!(matches!(
        exec(&mut state, &cfg, "op-mig-1", 2, 47, AdminCommand::Migrate).unwrap(),
        AdminMutationOutcome::AlreadyCommitted(_)
    ));
    let conflict_cmd = AdminCommand::UpdateAlias {
        account_ref: "A".into(),
        alias: "Conflict".into(),
    };
    assert_eq!(
        exec(&mut state, &cfg, "op-mig-1", 3, 47, conflict_cmd).unwrap_err(),
        "operation_conflict"
    );
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-mig-second",
            3,
            47,
            AdminCommand::Migrate
        )
        .unwrap_err(),
        "migration_already_completed"
    );

    state
        .reconcile(
            &cfg,
            blake3::hash(p.to_string().as_bytes()).to_hex().as_ref(),
        )
        .unwrap();
    let mut legacy_write = p.clone();
    legacy_write["generation"] = json!(3);
    legacy_write["accounts"]["A"]["alias"] = json!("StaticBypass");
    let legacy_cfg = Config::parse(&legacy_write.to_string()).unwrap();
    assert_eq!(
        state.reconcile(&legacy_cfg, &"11".repeat(32)).unwrap_err(),
        "legacy_static_directory_retired"
    );

    let mut platform_update = p.clone();
    platform_update["generation"] = json!(3);
    platform_update["accounts"] = json!({});
    platform_update["grants"] = json!([]);
    platform_update["max_calls"] = json!(31);
    let expand_cfg = Config::parse(&platform_update.to_string()).unwrap();
    assert_eq!(
        state.reconcile(&expand_cfg, &"22".repeat(32)).unwrap_err(),
        "account_budget_expansion_denied"
    );

    platform_update["max_calls"] = json!(25);
    platform_update["credentials"][1]["revoked"] = json!(true);
    let raw_update = platform_update.to_string();
    let updated_cfg = Config::parse(&raw_update).unwrap();
    state
        .reconcile(
            &updated_cfg,
            blake3::hash(raw_update.as_bytes()).to_hex().as_ref(),
        )
        .unwrap();
    assert_eq!(state.platform_generation(), 3);
    assert_eq!(state.generation(), 4);

    let after_platform = mcp_call(
        &mut state,
        &updated_cfg,
        "caller",
        json!({"method":"describe","session_ref":session_a}),
        48,
        6,
    )
    .unwrap();
    assert_eq!(after_platform["usage"]["used"], 4);
    assert_eq!(after_platform["usage"]["limit"], 25);

    let mut rotate_service = platform_update;
    rotate_service["generation"] = json!(4);
    rotate_service["service_id"] = json!("standalone-online-v2");
    rotate_service["max_calls"] = json!(10);
    let raw_rot = rotate_service.to_string();
    let rot_cfg = Config::parse(&raw_rot).unwrap();
    state
        .reconcile(&rot_cfg, blake3::hash(raw_rot.as_bytes()).to_hex().as_ref())
        .unwrap();
    assert_eq!(
        mcp_call(
            &mut state,
            &rot_cfg,
            "caller",
            json!({"method":"describe","session_ref":session_a}),
            49,
            7
        )
        .unwrap_err(),
        "session_unavailable"
    );
    assert_eq!(
        mcp_call(
            &mut state,
            &rot_cfg,
            "caller",
            json!({"method":"open","grant_ref":"grant-A","expires_at_unix":200}),
            49,
            8
        )
        .unwrap_err(),
        "grant_unavailable"
    );
    rotate_service["generation"] = json!(5);
    rotate_service["service_id"] = json!("standalone-online");
    let reuse_cfg = Config::parse(&rotate_service.to_string()).unwrap();
    assert_eq!(
        state.reconcile(&reuse_cfg, &"33".repeat(32)).unwrap_err(),
        "account_service_retired"
    );
}

#[test]
fn public_environment_binding_cannot_supply_private_material() {
    let policy = admin_policy_json();
    assert!(Config::parse(&policy.to_string()).is_ok());
    for path in [
        "/credentials/0/token_secret",
        "/accounts/A/credential_secret",
        "/admin/credential_kek_secret",
    ] {
        let mut invalid = policy.clone();
        *invalid.pointer_mut(path).unwrap() = json!("ACCOUNT_SERVICE_ENVIRONMENT");
        assert!(Config::parse(&invalid.to_string()).is_err(), "{path}");
    }
}

#[test]
fn online_mutations_enforce_isolation_rotation_revocation_and_secret_free_exports() {
    let p = admin_policy_json();
    let (cfg, mut state) = setup_static(&p);
    let sa = mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"open","grant_ref":"grant-A","expires_at_unix":600}),
        20,
        1,
    )
    .unwrap()["result"]["session_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let sb = mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"open","grant_ref":"grant-B","expires_at_unix":600}),
        20,
        2,
    )
    .unwrap()["result"]["session_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &mut state,
        &cfg,
        "op-mig-main",
        2,
        25,
        AdminCommand::Migrate,
    )
    .unwrap();

    let sealed_c = CredentialSource::sealed_for_operation(
        "standalone-online",
        "op-create-c",
        CANARY_MATERIAL_V1,
    )
    .unwrap();
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-create-prod",
            3,
            26,
            cmd_create("C", "id-C", "Charlie", "production", sealed_c.clone())
        )
        .unwrap_err(),
        "environment_mismatch"
    );
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-create-dup",
            3,
            26,
            cmd_create("B-dup", "id-B", "Duplicate Bob", "test", sealed_c.clone())
        )
        .unwrap_err(),
        "duplicate_account"
    );
    for forbidden in [
        "ACCOUNT_SERVICE_CALLER_TOKEN",
        "ACCOUNT_SERVICE_CRED_KEK",
        "ACCOUNT_SERVICE_ENVIRONMENT",
    ] {
        let bad_cred = CredentialSource::WorkerSecret {
            secret_name: forbidden.into(),
        };
        assert_eq!(
            exec(
                &mut state,
                &cfg,
                "op-create-bad-sec",
                3,
                26,
                cmd_create("C", "id-C", "Charlie", "test", bad_cred)
            )
            .unwrap_err(),
            "credential_unavailable"
        );
    }

    exec(
        &mut state,
        &cfg,
        "op-create-c",
        3,
        26,
        cmd_create("C", "id-C", "Charlie <&> \"'", "test", sealed_c),
    )
    .unwrap();
    assert_eq!(state.generation(), 4);

    let rename_a = AdminCommand::UpdateAlias {
        account_ref: "A".into(),
        alias: "Alice Renamed".into(),
    };
    exec(&mut state, &cfg, "op-alias-a", 4, 27, rename_a).unwrap();
    let desc_a = mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"describe","session_ref":sa}),
        28,
        3,
    )
    .unwrap();
    assert_eq!(desc_a["result"]["alias"], "Alice Renamed");
    assert_eq!(desc_a["policy_generation"], 5);
    assert_eq!(desc_a["usage"]["used"], 3);

    let sealed_b_v2 = CredentialSource::sealed_for_operation(
        "standalone-online",
        "op-rotate-b",
        CANARY_MATERIAL_V2,
    )
    .unwrap();
    let rot_b = AdminCommand::RotateCredential {
        account_ref: "B".into(),
        credential: sealed_b_v2,
    };
    exec(&mut state, &cfg, "op-rotate-b", 5, 29, rot_b.clone()).unwrap();
    assert!(matches!(
        exec(&mut state, &cfg, "op-rotate-b", 5, 30, rot_b).unwrap(),
        AdminMutationOutcome::AlreadyCommitted(_)
    ));
    let retry_diff = CredentialSource::sealed_for_operation(
        "standalone-online",
        "op-rotate-b",
        CANARY_MATERIAL_V1,
    )
    .unwrap();
    let rot_diff = AdminCommand::RotateCredential {
        account_ref: "B".into(),
        credential: retry_diff,
    };
    assert_eq!(
        exec(&mut state, &cfg, "op-rotate-b", 5, 30, rot_diff).unwrap_err(),
        "operation_conflict"
    );

    assert_eq!(
        mcp_call(
            &mut state,
            &cfg,
            "caller",
            json!({"method":"describe","session_ref":sb}),
            30,
            4
        )
        .unwrap_err(),
        "session_scope_denied"
    );
    let sb2 = mcp_call(
        &mut state,
        &cfg,
        "caller",
        json!({"method":"open","grant_ref":"grant-B","expires_at_unix":600}),
        30,
        5,
    )
    .unwrap();
    assert_eq!(sb2["result"]["account"]["credential_version"], 2);
    assert_eq!(sb2["usage"]["used"], 4);

    exec(
        &mut state,
        &cfg,
        "op-disable-a",
        6,
        31,
        AdminCommand::SetAccountDisabled {
            account_ref: "A".into(),
            disabled: true,
        },
    )
    .unwrap();
    assert_eq!(
        mcp_call(
            &mut state,
            &cfg,
            "caller",
            json!({"method":"describe","session_ref":sa}),
            32,
            6
        )
        .unwrap_err(),
        "grant_unavailable"
    );
    exec(
        &mut state,
        &cfg,
        "op-enable-a",
        7,
        33,
        AdminCommand::SetAccountDisabled {
            account_ref: "A".into(),
            disabled: false,
        },
    )
    .unwrap();
    state = State::load(&state.encode().unwrap()).unwrap();
    assert_eq!(
        mcp_call(
            &mut state,
            &cfg,
            "caller",
            json!({"method":"describe","session_ref":sa}),
            34,
            7
        )
        .unwrap_err(),
        "session_scope_denied"
    );

    exec(
        &mut state,
        &cfg,
        "op-grant-c",
        8,
        35,
        cmd_grant("grant-C", "caller", "C", 1500, true),
    )
    .unwrap();
    assert_eq!(
        mcp_call(
            &mut state,
            &cfg,
            "caller",
            json!({"method":"accounts"}),
            36,
            8
        )
        .unwrap()["result"]["accounts"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-grant-c-expand",
            9,
            37,
            cmd_grant("grant-C", "caller", "C", 1600, true)
        )
        .unwrap_err(),
        "grant_expansion_denied"
    );
    exec(
        &mut state,
        &cfg,
        "op-grant-c-revoke",
        9,
        37,
        AdminCommand::SetGrantEnabled {
            grant_ref: "grant-C".into(),
            enabled: false,
        },
    )
    .unwrap();
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-grant-c-revive",
            10,
            38,
            AdminCommand::SetGrantEnabled {
                grant_ref: "grant-C".into(),
                enabled: true
            }
        )
        .unwrap_err(),
        "account_grant_retired"
    );
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-grant-c-revive2",
            10,
            38,
            cmd_grant("grant-C", "caller", "C", 1200, true)
        )
        .unwrap_err(),
        "account_grant_retired"
    );

    let csrf_key = state.ensure_csrf_key(&"ab".repeat(32)).unwrap().to_owned();
    let manifest = state
        .export_non_secret_manifest(&cfg, Some("test"))
        .unwrap();
    assert!(!manifest.contains_secrets);
    assert!(!manifest.recovery_backup);
    assert_eq!(manifest.directory.len(), 3);
    assert_eq!(manifest.directory.policy_generation(), 10);
    let manifest_json = serde_json::to_string(&manifest).unwrap();

    let snapshot = state.directory_snapshot(&cfg);
    let grants = state.non_secret_grants(&cfg);
    let audit = state.public_audit_receipts();
    let callers = vec!["caller".to_owned(), "other".to_owned()];
    let build_page = |locale, banner| {
        render_admin_page(&AdminPageModel {
            locale,
            environment: "test",
            service_id: "standalone-online",
            admin_principal: TEST_ADMIN,
            dynamic_active: true,
            state_initialized: true,
            policy_generation: state.generation(),
            platform_generation: state.platform_generation(),
            expires_at_unix: 2000,
            max_calls: 30,
            sealed_vault_configured: true,
            csrf_token: &"cd".repeat(32),
            suggested_operation_id: "op-ui-seed",
            directory: &snapshot,
            callers: &callers,
            grants: &grants,
            audit: &audit,
            banner: Some(banner),
        })
    };
    let zh_html = build_page(
        DirectoryLocale::Chinese,
        AdminBanner::Committed(audit.last().unwrap().clone()),
    );
    let en_html = build_page(
        DirectoryLocale::English,
        AdminBanner::Rejected {
            code: "version_conflict",
        },
    );

    assert!(zh_html.contains("Charlie &lt;&amp;&gt; &quot;&#39;"));
    assert!(!zh_html.contains("Charlie <&>"));
    assert!(!zh_html.contains("<script"));
    assert!(!en_html.contains("<script"));
    assert!(en_html.contains("Request rejected (state unchanged):"));

    let sb2_ref = sb2["result"]["session_ref"].as_str().unwrap();
    for output in [&manifest_json, &zh_html, &en_html] {
        for secret_leak in [
            "ACCOUNT_SERVICE_CALLER_TOKEN",
            "ACCOUNT_SERVICE_OTHER_TOKEN",
            "ACCOUNT_SERVICE_STATIC_A",
            "ACCOUNT_SERVICE_STATIC_B",
            "ACCOUNT_SERVICE_CRED_KEK",
            "PRIVATE_CANARY_CREDENTIAL_MATERIAL",
            "acct-cred:",
            "sealed:",
            "request_digest",
            &csrf_key,
            &sa,
            &sb,
            sb2_ref,
        ] {
            assert!(
                !output.contains(secret_leak),
                "leaked sensitive identifier `{secret_leak}`"
            );
        }
    }
}

#[test]
fn admin_access_jwt_origin_fetch_metadata_and_csrf_reject_spoofing_and_cross_site_requests() {
    let mut no_admin = admin_policy_json();
    no_admin.as_object_mut().unwrap().remove("admin");
    let cfg_no_admin = Config::parse(&no_admin.to_string()).unwrap();
    let ctx_get = AdminHttpContext {
        is_write: false,
        url_origin: "https://worker.example.test",
        origin_header: None,
        sec_fetch_site: Some("none"),
        access_jwt: Some("a.b.c"),
        unverified_email_header: None,
        authorization_header: None,
    };
    assert_eq!(
        verify_admin_http(
            cfg_no_admin.admin.as_ref(),
            &cfg_no_admin.origin,
            &ctx_get,
            100,
            |_, _, _| true
        )
        .unwrap_err(),
        "admin_unconfigured"
    );

    let cfg = Config::parse(&admin_policy_json().to_string()).unwrap();
    let valid_jwt = make_jwt(
        json!({"alg":"ES256","kid":"kid-es256-1","typ":"JWT"}),
        json!({"iss":"https://team.cloudflareaccess.com","aud":["other-app","aud-account-admin-test"],"sub":"user-123","email":"Ops-Admin@example.test","iat":100,"nbf":100,"exp":700}),
        b"valid-es256-signature",
    );
    let check_get = |jwt: Option<&str>,
                     email_hdr: Option<&str>,
                     auth_hdr: Option<&str>,
                     now: u64,
                     sig_ok: bool| {
        verify_admin_http(
            cfg.admin.as_ref(),
            &cfg.origin,
            &AdminHttpContext {
                access_jwt: jwt,
                unverified_email_header: email_hdr,
                authorization_header: auth_hdr,
                ..ctx_get
            },
            now,
            |_, _, _| sig_ok,
        )
    };

    assert_eq!(
        check_get(None, Some("ops-admin@example.test"), None, 200, true).unwrap_err(),
        "admin_unauthorized"
    );
    assert_eq!(
        check_get(
            Some(&valid_jwt),
            None,
            Some("Bearer 7171717171717171717171717171717171717171717171717171717171717171"),
            200,
            true
        )
        .unwrap_err(),
        "admin_unauthorized"
    );
    assert_eq!(
        check_get(
            Some(&valid_jwt),
            Some("spoofed@example.test"),
            None,
            200,
            true
        )
        .unwrap_err(),
        "admin_unauthorized"
    );

    let bad_jku = make_jwt(
        json!({"alg":"ES256","kid":"kid-es256-1","jku":"https://evil.example/jwks.json"}),
        json!({"iss":"https://team.cloudflareaccess.com","aud":"aud-account-admin-test","email":"ops-admin@example.test","iat":100,"exp":700}),
        b"sig",
    );
    assert_eq!(
        check_get(Some(&bad_jku), None, None, 200, true).unwrap_err(),
        "admin_unauthorized"
    );
    assert_eq!(
        check_get(Some(&valid_jwt), None, None, 200, false).unwrap_err(),
        "admin_unauthorized"
    );
    assert_eq!(
        check_get(Some(&valid_jwt), None, None, 700, true).unwrap_err(),
        "admin_unauthorized"
    );

    let stranger_jwt = make_jwt(
        json!({"alg":"ES256","kid":"kid-es256-1"}),
        json!({"iss":"https://team.cloudflareaccess.com","aud":"aud-account-admin-test","email":"viewer@example.test","iat":100,"exp":700}),
        b"sig",
    );
    assert_eq!(
        check_get(Some(&stranger_jwt), None, None, 200, true).unwrap_err(),
        "admin_forbidden"
    );

    let check_write = |origin: Option<&str>, site: Option<&str>, email: Option<&str>| {
        verify_admin_http(
            cfg.admin.as_ref(),
            &cfg.origin,
            &AdminHttpContext {
                is_write: true,
                url_origin: "https://worker.example.test",
                origin_header: origin,
                sec_fetch_site: site,
                access_jwt: Some(&valid_jwt),
                unverified_email_header: email,
                authorization_header: None,
            },
            200,
            |_, _, _| true,
        )
    };
    for (origin, site) in [
        (None, Some("same-origin")),
        (Some("https://evil.example"), Some("same-origin")),
        (Some("https://worker.example.test"), Some("cross-site")),
        (Some("https://worker.example.test"), Some("same-site")),
    ] {
        assert_eq!(
            check_write(origin, site, None).unwrap_err(),
            "origin_denied"
        );
    }

    let verified = check_write(
        Some("https://worker.example.test"),
        Some("same-origin"),
        Some("ops-admin@example.test"),
    )
    .unwrap();
    assert_eq!(verified.principal_id, TEST_ADMIN);
    assert_eq!(verified.role, AdminRole::Admin);

    let csrf_key = "ef".repeat(32);
    let csrf = issue_csrf_token(&csrf_key, &cfg.service_id, &verified, 1000).unwrap();
    verify_csrf_token(&csrf_key, &cfg.service_id, &verified, 1000, &csrf).unwrap();
    verify_csrf_token(&csrf_key, &cfg.service_id, &verified, 1850, &csrf).unwrap();
    assert_eq!(
        verify_csrf_token(&csrf_key, &cfg.service_id, &verified, 3000, &csrf).unwrap_err(),
        "csrf_denied"
    );
    assert_eq!(
        verify_csrf_token(&csrf_key, "other-service", &verified, 1000, &csrf).unwrap_err(),
        "csrf_denied"
    );
    let svc_admin = super::admin::VerifiedAdmin {
        principal_id: "sub:svc-token-admin-1".into(),
        role: AdminRole::Admin,
    };
    assert_eq!(
        verify_csrf_token(&csrf_key, &cfg.service_id, &svc_admin, 1000, &csrf).unwrap_err(),
        "csrf_denied"
    );
    assert_eq!(decode_base64url_nopad("AB"), Err("admin_unauthorized"));
}

#[test]
fn disabled_static_grants_platform_generation_jumps_and_removed_callers_stay_consistent() {
    let mut p = admin_policy_json();
    p["grants"].as_array_mut().unwrap().push(json!({
        "grant_ref": "other-A", "caller_id": "other", "account_ref": "A",
        "authorization_version": 2, "expires_at_unix": 1800, "enabled": false
    }));
    let (cfg, mut state) = setup_static(&p);

    let mut drifted = p.clone();
    drifted["max_calls"] = json!(29);
    let drifted_cfg = Config::parse(&drifted.to_string()).unwrap();
    assert_eq!(
        exec(
            &mut state,
            &drifted_cfg,
            "op-mig-drift",
            2,
            30,
            AdminCommand::Migrate
        )
        .unwrap_err(),
        "migration_source_state_missing"
    );

    exec(&mut state, &cfg, "op-mig-b1", 2, 30, AdminCommand::Migrate).unwrap();
    state = State::load(&state.encode().unwrap()).unwrap();
    assert_eq!(
        mcp_call(
            &mut state,
            &cfg,
            "other",
            json!({"method":"open","grant_ref":"other-A","expires_at_unix":100}),
            31,
            1
        )
        .unwrap_err(),
        "grant_unavailable"
    );
    assert_eq!(
        exec(
            &mut state,
            &cfg,
            "op-revive-static-disabled",
            3,
            32,
            AdminCommand::SetGrantEnabled {
                grant_ref: "other-A".into(),
                enabled: true
            }
        )
        .unwrap_err(),
        "account_grant_retired"
    );

    let mut jumped = p;
    jumped["generation"] = json!(20);
    jumped["accounts"] = json!({});
    jumped["grants"] = json!([]);
    jumped["credentials"]
        .as_array_mut()
        .unwrap()
        .retain(|c| c["caller_id"] == "caller");
    let raw_jumped = jumped.to_string();
    let jumped_cfg = Config::parse(&raw_jumped).unwrap();
    assert_eq!(
        exec(
            &mut state,
            &jumped_cfg,
            "op-before-reconcile",
            3,
            33,
            AdminCommand::UpdateAlias {
                account_ref: "A".into(),
                alias: "Blocked".into()
            }
        )
        .unwrap_err(),
        "account_policy_retired"
    );
    state
        .reconcile(
            &jumped_cfg,
            blake3::hash(raw_jumped.as_bytes()).to_hex().as_ref(),
        )
        .unwrap();
    assert_eq!(state.platform_generation(), 20);
    assert_eq!(state.generation(), 21);

    exec(
        &mut state,
        &jumped_cfg,
        "op-b3-disable-a",
        21,
        34,
        AdminCommand::SetAccountDisabled {
            account_ref: "A".into(),
            disabled: true,
        },
    )
    .unwrap();
    let rot_cred = CredentialSource::sealed_for_operation(
        "standalone-online",
        "op-b3-rot-a",
        CANARY_MATERIAL_V2,
    )
    .unwrap();
    exec(
        &mut state,
        &jumped_cfg,
        "op-b3-rot-a",
        22,
        35,
        AdminCommand::RotateCredential {
            account_ref: "A".into(),
            credential: rot_cred,
        },
    )
    .unwrap();
    state = State::load(&state.encode().unwrap()).unwrap();
    assert_eq!(state.generation(), 23);
}

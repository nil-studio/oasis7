use super::auth_and_limits::{
    MAX_TRACKED_IPS, PreAuthBlockReason, PreAuthIpLimiter, parse_token_sha256_hex,
    reject_query_credentials, resolve_client_ip, verify_bearer_token,
};
use super::collector::{
    DownloadQuery, LogSourceId, SourceBindings, collect_journal_unit, read_regular_file_tail,
    validate_safe_log_file_path, validate_safe_unit_name,
};
use super::redact_and_archive::{UstarBuilder, redact_log_bytes};
use super::{
    DEFAULT_MAX_RAW_MIB, DEFAULT_RATE_PER_10M, LogDownloadCliConfig, OpsLogDownloadService,
    OpsLogHttpResponse,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef_operator_secret_token";

fn test_token_digest_hex() -> String {
    hex::encode(Sha256::digest(TEST_TOKEN.as_bytes()))
}

fn test_token_digest_bytes() -> [u8; 32] {
    parse_token_sha256_hex(&test_token_digest_hex()).expect("valid test token digest")
}

fn unique_temp_dir(label: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "oasis7_ops_log_test_{label}_{}_{seq}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn build_get_request(target: &str, token: Option<&str>, real_ip: Option<&str>) -> String {
    let mut req = format!("GET {target} HTTP/1.1\r\nHost: preview.example.invalid\r\n");
    if let Some(tok) = token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    if let Some(ip) = real_ip {
        req.push_str(&format!("X-Real-IP: {ip}\r\n"));
    }
    req.push_str("\r\n");
    req
}

#[test]
fn startup_validation_supports_default_tokenless_and_fail_closed_digest() {
    let default_cli = LogDownloadCliConfig::default();
    assert!(
        default_cli.enabled,
        "diagnostic log download must be on by default"
    );
    let tokenless = OpsLogDownloadService::from_cli_and_env(&default_cli, None, "sess-def".into())
        .expect("default tokenless startup succeeds")
        .expect("service initialized by default");
    let sources_resp = tokenless.handle_request(
        "GET",
        "/api/ops/logs/sources",
        &build_get_request("/api/ops/logs/sources", None, None),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        Instant::now(),
    );
    match sources_resp {
        OpsLogHttpResponse::Json { status, body, .. } => {
            assert_eq!(status, 200);
            assert_eq!(body["auth_required"], false);
        }
        other => panic!("expected 200 JSON in tokenless mode, got {other:?}"),
    }

    // Empty/whitespace env also stays in tokenless mode.
    assert!(
        OpsLogDownloadService::from_cli_and_env(&default_cli, Some("   "), "sess-empty".into())
            .expect("whitespace env treated as unset")
            .is_some()
    );

    let disabled = LogDownloadCliConfig {
        enabled: false,
        ..LogDownloadCliConfig::default()
    };
    assert!(
        OpsLogDownloadService::from_cli_and_env(&disabled, None, "sess-0".into())
            .expect("disabled returns Ok(None)")
            .is_none()
    );

    for bad in [
        "short",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
    ] {
        assert!(
            parse_token_sha256_hex(bad).is_err(),
            "weak/invalid digest `{bad}` must be rejected"
        );
        assert!(
            OpsLogDownloadService::from_cli_and_env(&default_cli, Some(bad), "sess-bad".into())
                .is_err(),
            "non-empty malformed digest `{bad}` must fail closed instead of silently downgrading"
        );
    }

    let valid_hex = test_token_digest_hex();
    let authed =
        OpsLogDownloadService::from_cli_and_env(&default_cli, Some(&valid_hex), "sess-2".into())
            .expect("valid digest succeeds")
            .expect("authed service");
    let unauth_resp = authed.handle_request(
        "GET",
        "/api/ops/logs/sources",
        &build_get_request("/api/ops/logs/sources", None, None),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        Instant::now(),
    );
    assert!(matches!(
        unauth_resp,
        OpsLogHttpResponse::Json { status: 401, .. }
    ));

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let non_utf8 = std::ffi::OsStr::from_bytes(b"\xff\xfe\x80\x01");
        assert!(
            OpsLogDownloadService::from_cli_and_os_env(
                &default_cli,
                Some(non_utf8),
                "sess-non-utf8".into()
            )
            .is_err(),
            "non-UTF-8 OASIS7_LOG_DOWNLOAD_TOKEN_SHA256 must fail closed rather than downgrading to tokenless"
        );
    }
}

#[test]
fn auth_verifies_bearer_and_rejects_query_credentials_and_spoofed_real_ip() {
    let digest = test_token_digest_bytes();
    let ok_req = build_get_request(
        "/api/ops/logs/sources",
        Some(TEST_TOKEN),
        Some("203.0.113.9"),
    );
    assert!(verify_bearer_token(&ok_req, &digest).is_ok());

    let bad_req = build_get_request(
        "/api/ops/logs/sources",
        Some("wrong_0123456789abcdef0123456789abcdef_token"),
        None,
    );
    assert_eq!(
        verify_bearer_token(&bad_req, &digest),
        Err("invalid_bearer_token")
    );
    assert!(reject_query_credentials("/api/ops/logs/download?sources=all").is_ok());
    assert!(reject_query_credentials("/api/ops/logs/download?token=abc").is_err());
    assert!(reject_query_credentials("/api/ops/logs/download?sources=all&%74oken=abc").is_err());
    assert!(reject_query_credentials("/api/ops/logs/download?approval_code=123").is_err());

    // Loopback proxy honors single X-Real-IP; non-loopback peer ignores spoofed X-Real-IP.
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let direct_peer = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 42));
    assert_eq!(
        resolve_client_ip(loopback, &ok_req),
        IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9))
    );
    assert_eq!(resolve_client_ip(direct_peer, &ok_req), direct_peer);
}

#[test]
fn pre_auth_limiter_enforces_lockout_rate_limit_and_bounded_ip_table() {
    let mut limiter = PreAuthIpLimiter::new();
    let t0 = Instant::now();
    let attacker = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 77));

    // 5 failed auth attempts within 5 minutes trigger a 15-minute lockout.
    for i in 0..5 {
        let now = t0 + Duration::from_secs(i * 2);
        assert!(limiter.check_and_record_request(attacker, now).is_ok());
        let lock = limiter.record_auth_failure(attacker, now);
        if i < 4 {
            assert_eq!(lock, None);
        } else {
            assert_eq!(lock, Some(900));
        }
    }

    // Attempt #6 during the 15-minute window is immediately blocked with IpLockedOut.
    let blocked = limiter.check_and_record_request(attacker, t0 + Duration::from_secs(30));
    assert!(matches!(
        blocked,
        Err(PreAuthBlockReason::IpLockedOut { retry_after_secs }) if retry_after_secs > 800
    ));

    // After 15 minutes + 10s, lockout expires automatically.
    assert!(
        limiter
            .check_and_record_request(attacker, t0 + Duration::from_secs(16 * 60))
            .is_ok()
    );

    // Per-IP 10 requests/min rate ceiling.
    let rapid_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 88));
    for i in 0..10 {
        assert!(
            limiter
                .check_and_record_request(rapid_ip, t0 + Duration::from_millis(i * 50))
                .is_ok()
        );
    }
    assert!(matches!(
        limiter.check_and_record_request(rapid_ip, t0 + Duration::from_secs(1)),
        Err(PreAuthBlockReason::IpRateExceeded { .. })
    ));

    // Flooding 1,500 distinct synthetic IPs never exceeds MAX_TRACKED_IPS (1,024).
    for idx in 0..1500u32 {
        let ip = IpAddr::V4(Ipv4Addr::new(
            10,
            ((idx >> 16) & 0xff) as u8,
            ((idx >> 8) & 0xff) as u8,
            (idx & 0xff) as u8,
        ));
        let _ = limiter.check_and_record_request(ip, t0 + Duration::from_secs(20 * 60));
    }
    assert!(limiter.tracked_ip_count() <= MAX_TRACKED_IPS);
}

#[test]
fn bulkhead_and_post_auth_quota_enforce_concurrency_cooldown_and_counts() {
    let dir = unique_temp_dir("quota");
    let access_path = dir.join("access.log");
    fs::write(
        &access_path,
        b"127.0.0.1 - - [25/Dec/2026] \"GET /healthz HTTP/1.1\" 200\n",
    )
    .expect("write access fixture");

    let bindings = SourceBindings {
        chain_unit: None,
        chain_runtime_log: None,
        launcher_unit: None,
        gateway_unit: None,
        updater_unit: None,
        updater_status_json: None,
        nginx_access_log: Some(access_path),
        nginx_error_log: None,
        ..SourceBindings::default()
    };
    let svc = OpsLogDownloadService::with_bindings(
        Some(test_token_digest_bytes()),
        bindings,
        2, // max 2 exports per 10m
        4 * 1024 * 1024,
        1024 * 1024,
        "trace-quota-test".to_string(),
    );

    let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let req = build_get_request(
        "/api/ops/logs/download?sources=nginx_access",
        Some(TEST_TOKEN),
        Some("198.51.100.10"),
    );
    let t0 = Instant::now();

    // Hold bulkhead permit manually to simulate an in-flight download -> 2nd concurrent gets 429.
    {
        let _held = svc.bulkhead.try_acquire().expect("acquire first permit");
        let busy = svc.handle_request(
            "GET",
            "/api/ops/logs/download?sources=nginx_access",
            &req,
            peer,
            t0,
        );
        match busy {
            OpsLogHttpResponse::Json {
                status,
                retry_after_secs,
                body,
                ..
            } => {
                assert_eq!(status, 429);
                assert_eq!(retry_after_secs, Some(10));
                assert_eq!(body["error_code"], "export_in_progress");
            }
            _ => panic!("expected 429 JSON while bulkhead is occupied"),
        }
    }

    // Export #1 succeeds.
    assert!(matches!(
        svc.handle_request(
            "GET",
            "/api/ops/logs/download?sources=nginx_access",
            &req,
            peer,
            t0 + Duration::from_secs(1)
        ),
        OpsLogHttpResponse::GzipArchive { .. }
    ));

    // Immediate retry within 5s cooldown gets 429 cooldown_active.
    match svc.handle_request(
        "GET",
        "/api/ops/logs/download?sources=nginx_access",
        &req,
        peer,
        t0 + Duration::from_secs(3),
    ) {
        OpsLogHttpResponse::Json { status, body, .. } => {
            assert_eq!(status, 429);
            assert_eq!(body["error_code"], "cooldown_active");
        }
        _ => panic!("expected cooldown 429"),
    }

    // Export #2 after cooldown succeeds.
    assert!(matches!(
        svc.handle_request(
            "GET",
            "/api/ops/logs/download?sources=nginx_access",
            &req,
            peer,
            t0 + Duration::from_secs(10)
        ),
        OpsLogHttpResponse::GzipArchive { .. }
    ));

    // Export #3 within 10m exceeds rate_per_10m=2 -> 429 download_quota_exceeded.
    match svc.handle_request(
        "GET",
        "/api/ops/logs/download?sources=nginx_access",
        &req,
        peer,
        t0 + Duration::from_secs(20),
    ) {
        OpsLogHttpResponse::Json { status, body, .. } => {
            assert_eq!(status, 429);
            assert_eq!(body["error_code"], "download_quota_exceeded");
        }
        _ => panic!("expected count quota 429"),
    }

    // After 10m window slides past, exports are admitted again.
    assert!(matches!(
        svc.handle_request(
            "GET",
            "/api/ops/logs/download?sources=nginx_access",
            &req,
            peer,
            t0 + Duration::from_secs(620)
        ),
        OpsLogHttpResponse::GzipArchive { .. }
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reverse_tail_reader_truncates_large_logs_rejects_symlinks_and_forbidden_paths() {
    assert!(validate_safe_unit_name("oasis7-preview-chain.service", "chain_unit").is_ok());
    assert!(validate_safe_unit_name("-bad.service", "chain_unit").is_err());
    assert!(validate_safe_unit_name(".service", "chain_unit").is_err());
    assert!(validate_safe_unit_name("oasis7;id.service", "chain_unit").is_err());

    let dir = unique_temp_dir("tail");
    for rel_forbidden in [
        "log-download.env",
        "private/viewer.json",
        "owner.key",
        "node-keypair.toml",
        "existing-device.json",
    ] {
        let candidate = dir.join(rel_forbidden);
        assert!(
            validate_safe_log_file_path(&candidate, "test_path").is_err(),
            "forbidden path `{}` must be rejected",
            candidate.display()
        );
    }
    assert!(
        validate_safe_log_file_path(std::path::Path::new("relative/runtime.log"), "test_path")
            .is_err()
    );

    let big_log = dir.join("big.log");
    let mut content = String::new();
    for i in 0..3000 {
        content.push_str(&format!(
            "2026-12-25T08:00:00Z line-{i:04} payload=abcdef0123456789\n"
        ));
    }
    fs::write(&big_log, content.as_bytes()).expect("write big log");

    let (tail_bytes, line_count, truncated) =
        read_regular_file_tail(&big_log, 25, 1024 * 1024).expect("read last 25 lines");
    assert_eq!(line_count, 25);
    assert!(truncated);
    let tail_text = String::from_utf8(tail_bytes).expect("utf8 tail");
    assert!(tail_text.contains("line-2975"));
    assert!(tail_text.contains("line-2999"));
    assert!(!tail_text.contains("line-2974"));

    #[cfg(unix)]
    {
        let sym_path = dir.join("symlink.log");
        std::os::unix::fs::symlink(&big_log, &sym_path).expect("create symlink");
        assert!(
            read_regular_file_tail(&sym_path, 10, 4096).is_err(),
            "symlink log source must be rejected"
        );

        // Mock slow journalctl script to verify bounded timeout kill & cleanup.
        let slow_script = dir.join("slow-journalctl.sh");
        fs::write(&slow_script, b"#!/bin/sh\nexec sleep 10\n").expect("write slow script");
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&slow_script, fs::Permissions::from_mode(0o755))
            .expect("chmod slow script");
        let started = Instant::now();
        let err = collect_journal_unit(
            &slow_script,
            "oasis7-preview-chain.service",
            60,
            100,
            65536,
            Duration::from_millis(120),
        )
        .expect_err("slow journalctl must time out");
        assert!(err.contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn redactor_and_tar_gz_archive_strip_secrets_and_extract_cleanly() {
    let raw_sample = concat!(
        "2026-12-25T08:00:01Z INFO Authorization: Bearer super_secret_token_999 user=alice\n",
        "2026-12-25T08:00:01Z INFO Authorization: \"Bearer quoted_hdr_secret_111\" set-cookie=\"sid=kv_set_cookie_secret_333\"\n",
        "2026-12-25T08:00:02Z WARN Cookie: session_id=raw_cookie_value; theme=dark\n",
        "2026-12-25T08:00:03Z INFO payload={\"player_id\":\"p1\",\"release_token\":\"rel_secret_abc\",\"approval_code\":\"appr_777\"}\n",
        "2026-12-25T08:00:03Z DEBUG debug_payload=\"{\\\"player_id\\\":\\\"p1\\\",\\\"release_token\\\":\\\"escaped_rel_secret_444\\\"}\"\n",
        "2026-12-25T08:00:04Z DEBUG env OASIS7_HOSTED_LOGIN_SMTP_PASSWORD=smtp_pass_xyz private_key=ed25519_priv_seed\n",
        "2026-12-25T08:00:04Z DEBUG escaped password=\\\"escaped_pw_secret_555\\\" OASIS7_CUSTOM_SECRET=\\\"escaped_env_secret_666\\\"\n",
        "198.51.100.1 - - \"GET /api/ops/logs/download?sources=all&token=query_leak_123&lines=50 HTTP/1.1\" 400\n",
    );
    let redacted = String::from_utf8(redact_log_bytes(raw_sample.as_bytes())).expect("utf8");
    for forbidden in [
        "super_secret_token_999",
        "quoted_hdr_secret_111",
        "kv_set_cookie_secret_333",
        "raw_cookie_value",
        "rel_secret_abc",
        "escaped_rel_secret_444",
        "appr_777",
        "smtp_pass_xyz",
        "ed25519_priv_seed",
        "escaped_pw_secret_555",
        "escaped_env_secret_666",
        "query_leak_123",
    ] {
        assert!(
            !redacted.contains(forbidden),
            "secret `{forbidden}` leaked in redacted output:\n{redacted}"
        );
    }
    assert!(redacted.contains("\"player_id\":\"p1\""));
    assert!(redacted.contains("&lines=50"));
    assert!(redacted.contains("[REDACTED]"));

    let dir = unique_temp_dir("archive");
    let runtime_log = dir.join("runtime.log");
    let nginx_err = dir.join("error.log");
    fs::write(&runtime_log, raw_sample.as_bytes()).expect("write runtime.log");
    fs::write(
        &nginx_err,
        b"2026/12/25 08:00:05 [error] upstream timed out\n",
    )
    .expect("write error.log");

    let bindings = SourceBindings {
        chain_unit: None,
        chain_runtime_log: Some(runtime_log),
        launcher_unit: None,
        gateway_unit: None,
        updater_unit: None,
        updater_status_json: None,
        nginx_access_log: Some(dir.join("missing_access.log")),
        nginx_error_log: Some(nginx_err),
        ..SourceBindings::default()
    };

    let svc = OpsLogDownloadService::with_bindings(
        None,
        bindings,
        6,
        8 * 1024 * 1024,
        128 * 1024 * 1024,
        "trace-e2e-archive".to_string(),
    );
    let req = build_get_request(
        "/api/ops/logs/download?sources=chain,nginx_access,nginx_error&since_secs=600&lines=200",
        None,
        Some("198.51.100.55"),
    );
    let resp = svc.handle_request(
        "GET",
        "/api/ops/logs/download?sources=chain,nginx_access,nginx_error&since_secs=600&lines=200",
        &req,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        Instant::now(),
    );
    let gz_bytes = match resp {
        OpsLogHttpResponse::GzipArchive {
            filename,
            bytes,
            permit,
        } => {
            assert!(filename.starts_with("oasis7-ecs-logs-"));
            assert!(filename.ends_with(".tar.gz"));
            let concurrent = svc.handle_request(
                "GET",
                "/api/ops/logs/download?sources=chain",
                &req,
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                Instant::now() + Duration::from_secs(10),
            );
            assert!(
                matches!(concurrent, OpsLogHttpResponse::Json { status: 429, .. }),
                "bulkhead permit must remain engaged until GzipArchive streaming completes"
            );
            drop(permit);
            bytes
        }
        other => panic!("expected GzipArchive, got {other:?}"),
    };
    assert!(gz_bytes.len() > 18);
    assert_eq!(&gz_bytes[..3], &[0x1f, 0x8b, 0x08]);

    #[cfg(unix)]
    {
        let archive_file = dir.join("out.tar.gz");
        let extract_dir = dir.join("extracted");
        fs::create_dir_all(&extract_dir).expect("create extract dir");
        fs::write(&archive_file, &gz_bytes).expect("write archive file");

        let status = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(&archive_file)
            .arg("-C")
            .arg(&extract_dir)
            .status()
            .expect("invoke tar -xzf");
        assert!(
            status.success(),
            "system tar -xzf must extract generated archive cleanly"
        );

        let extracted_chain =
            fs::read_to_string(extract_dir.join("logs/chain.runtime.log")).expect("read chain log");
        assert!(!extracted_chain.contains("super_secret_token_999"));
        assert!(extracted_chain.contains("[REDACTED]"));

        let extracted_nginx_err =
            fs::read_to_string(extract_dir.join("logs/nginx.error.log")).expect("read nginx error");
        assert!(extracted_nginx_err.contains("upstream timed out"));

        let manifest_json: serde_json::Value = serde_json::from_slice(
            &fs::read(extract_dir.join("manifest.json")).expect("read manifest.json"),
        )
        .expect("parse manifest.json");
        assert_eq!(manifest_json["schema_version"], 1);
        assert_eq!(manifest_json["sources"]["chain"]["status"], "ok");
        assert_eq!(manifest_json["sources"]["nginx_error"]["status"], "ok");
        assert_eq!(
            manifest_json["sources"]["nginx_access"]["status"],
            "unavailable"
        );
        let unavail_err = manifest_json["sources"]["nginx_access"]["error"]
            .as_str()
            .unwrap_or_default();
        assert!(
            !unavail_err.contains("missing_access.log"),
            "manifest error must not disclose internal host filesystem paths: {unavail_err}"
        );
    }

    // Verify UstarBuilder standalone determinism and path traversal rejection.
    let mut builder = UstarBuilder::new(1_700_000_000);
    builder
        .add_regular_file("hello.txt", b"hello world\n")
        .expect("add hello.txt");
    assert!(builder.add_regular_file("../escape.txt", b"no").is_err());
    let small_gz = builder.finish_gzip();
    assert_eq!(&small_gz[..2], &[0x1f, 0x8b]);

    let query = DownloadQuery::parse_from_target(
        "/api/ops/logs/download?sources=all&since_secs=300&lines=100",
    )
    .expect("valid download query");
    assert_eq!(query.sources, LogSourceId::ALL);
    assert_eq!(query.since_secs, 300);
    assert_eq!(query.lines_per_source, 100);
    assert!(DownloadQuery::parse_from_target("/api/ops/logs/download?since_secs=999999").is_err());
    assert!(DownloadQuery::parse_from_target("/api/ops/logs/download?sources=etc_passwd").is_err());

    let _ = fs::remove_dir_all(&dir);
}

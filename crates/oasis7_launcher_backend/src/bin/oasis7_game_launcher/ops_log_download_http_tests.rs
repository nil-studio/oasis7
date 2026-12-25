use super::hosted_access::DeploymentMode;
use super::hosted_player_session::HostedPlayerSessionIssuer;
use super::ops_log_download::{
    LOG_DOWNLOAD_TOKEN_SHA256_ENV, LogDownloadCliConfig, OPS_LOG_DOWNLOAD_ROUTE,
    OPS_LOG_SOURCES_ROUTE, OpsLogDownloadService,
};
use super::{
    CliOptions, build_gateway_command, parse_options, start_static_http_server_with_ops_logs,
    static_http, stop_static_http_server,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const E2E_TOKEN: &str = "ecs_preview_operator_token_0123456789abcdef0123456789";

fn make_e2e_temp_dir(label: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "oasis7_ops_log_http_e2e_{label}_{}_{seq}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn send_raw_http(
    listener: &TcpListener,
    root: &Path,
    config: &static_http::StaticHttpRuntimeConfig,
    issuer: &Arc<Mutex<HostedPlayerSessionIssuer>>,
    raw_req: &str,
) -> Vec<u8> {
    let mut client = TcpStream::connect(listener.local_addr().expect("listener addr"))
        .expect("connect loopback");
    client
        .write_all(raw_req.as_bytes())
        .expect("write raw HTTP request");
    let (server_stream, _) = listener.accept().expect("accept loopback");
    static_http::handle_http_connection(
        server_stream,
        root,
        config,
        false,
        None,
        DeploymentMode::TrustedLocalOnly,
        issuer,
    )
    .expect("handle_http_connection");
    let mut resp = Vec::new();
    client.read_to_end(&mut resp).expect("read HTTP response");
    resp
}

#[test]
fn cli_flags_gateway_env_stripping_and_public_endpoint_isolation_hold() {
    let default_opts = parse_options(std::iter::empty()).expect("default options");
    assert!(
        default_opts.log_download.enabled,
        "log download must be enabled by default"
    );
    assert_eq!(default_opts.log_download.rate_per_10m, 6);
    assert_eq!(default_opts.log_download.max_raw_mib, 32);

    let disabled_opts = parse_options(["--disable-log-download"].into_iter())
        .expect("parse --disable-log-download");
    assert!(!disabled_opts.log_download.enabled);

    let parsed = parse_options(
        [
            "--disable-log-download",
            "--enable-log-download",
            "--log-download-config",
            "/etc/oasis7-preview/log-download.json",
            "--log-download-rate-per-10m",
            "12",
            "--log-download-max-raw-mib",
            "16",
        ]
        .into_iter(),
    )
    .expect("parse log download CLI flags");
    assert!(parsed.log_download.enabled);
    assert_eq!(
        parsed.log_download.config_path,
        Some(PathBuf::from("/etc/oasis7-preview/log-download.json"))
    );
    assert_eq!(parsed.log_download.rate_per_10m, 12);
    assert_eq!(parsed.log_download.max_raw_mib, 16);

    assert!(parse_options(["--log-download-rate-per-10m", "0"].into_iter()).is_err());
    assert!(parse_options(["--log-download-rate-per-10m", "61"].into_iter()).is_err());
    assert!(parse_options(["--log-download-max-raw-mib", "0"].into_iter()).is_err());
    assert!(parse_options(["--log-download-max-raw-mib", "65"].into_iter()).is_err());

    let cmd = build_gateway_command(
        Path::new("oasis7_service_gateway"),
        &CliOptions::default(),
        false,
        false,
    );
    assert!(
        cmd.get_envs()
            .any(|(name, val)| name == LOG_DOWNLOAD_TOKEN_SHA256_ENV && val.is_none()),
        "build_gateway_command must strip OASIS7_LOG_DOWNLOAD_TOKEN_SHA256 from child process"
    );

    #[cfg(feature = "hosted-custody")]
    {
        for endpoint in oasis7_hosted_access::web_launcher_public_endpoints() {
            assert!(
                !endpoint.starts_with("/api/ops"),
                "operator diagnostic route `{endpoint}` must never enter public player endpoints"
            );
        }
    }
}

#[test]
fn static_http_enforces_disabled_404_tokenless_default_and_optional_bearer_auth() {
    let dir = make_e2e_temp_dir("http");
    fs::write(dir.join("index.html"), b"<html>viewer</html>").expect("write index.html");
    let access_log = dir.join("access.log");
    fs::write(
        &access_log,
        b"198.51.100.2 - - \"GET /api/public/player-session/admission?release_token=secret_rel_99 HTTP/1.1\" 200\n",
    )
    .expect("write access.log");
    let cfg_path = dir.join("log-download.json");
    let cfg_json = serde_json::json!({
        "schema_version": 1,
        "chain_unit": "",
        "launcher_unit": "",
        "updater_unit": "",
        "updater_status_json": "",
        "nginx_access_log": access_log.to_string_lossy(),
        "nginx_error_log": ""
    });
    fs::write(&cfg_path, serde_json::to_vec(&cfg_json).unwrap()).expect("write config json");

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback listener");
    let issuer = Arc::new(Mutex::new(HostedPlayerSessionIssuer::default()));

    // 1. Explicitly disabled (--disable-log-download -> None) returns 404 Not Found on GET and POST.
    let disabled_cfg = static_http::StaticHttpRuntimeConfig::new(
        DeploymentMode::TrustedLocalOnly,
        "127.0.0.1:5023",
        "127.0.0.1:5011",
    )
    .expect("disabled runtime config");
    for req in [
        format!(
            "GET {OPS_LOG_SOURCES_ROUTE} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {E2E_TOKEN}\r\n\r\n"
        ),
        format!(
            "GET {OPS_LOG_DOWNLOAD_ROUTE} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {E2E_TOKEN}\r\n\r\n"
        ),
        format!(
            "POST {OPS_LOG_DOWNLOAD_ROUTE} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"
        ),
    ] {
        let raw = send_raw_http(&listener, &dir, &disabled_cfg, &issuer, &req);
        let head = String::from_utf8_lossy(&raw);
        assert!(
            head.starts_with("HTTP/1.1 404 Not Found"),
            "unexpected disabled reply: {head}"
        );
    }

    // 1b. Default tokenless mode (env unset) serves /sources and /download without Authorization header,
    // while still rejecting ?token= in query string (400) and non-GET methods (405).
    let cli_cfg = LogDownloadCliConfig {
        enabled: true,
        config_path: Some(cfg_path),
        rate_per_10m: 6,
        max_raw_mib: 8,
    };
    let tokenless_svc =
        OpsLogDownloadService::from_cli_and_env(&cli_cfg, None, "tokenless-e2e".into())
            .expect("build tokenless service")
            .expect("enabled tokenless service");
    let tokenless_cfg = static_http::StaticHttpRuntimeConfig::with_ops_log_download(
        DeploymentMode::TrustedLocalOnly,
        "127.0.0.1:5023",
        "127.0.0.1:5011",
        Some(Arc::new(tokenless_svc)),
    )
    .expect("tokenless runtime config");
    let tokenless_sources = String::from_utf8(send_raw_http(
        &listener,
        &dir,
        &tokenless_cfg,
        &issuer,
        &format!("GET {OPS_LOG_SOURCES_ROUTE} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    ))
    .unwrap();
    assert!(
        tokenless_sources.starts_with("HTTP/1.1 200 OK"),
        "{tokenless_sources}"
    );
    assert!(tokenless_sources.contains("\"auth_required\":false"));
    let tokenless_query_tok = String::from_utf8(send_raw_http(
        &listener,
        &dir,
        &tokenless_cfg,
        &issuer,
        &format!("GET {OPS_LOG_DOWNLOAD_ROUTE}?token=abc HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    ))
    .unwrap();
    assert!(tokenless_query_tok.starts_with("HTTP/1.1 400 Bad Request"));
    let tokenless_dl = send_raw_http(
        &listener,
        &dir,
        &tokenless_cfg,
        &issuer,
        &format!(
            "GET {OPS_LOG_DOWNLOAD_ROUTE}?sources=nginx_access HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ),
    );
    assert!(String::from_utf8_lossy(&tokenless_dl).starts_with("HTTP/1.1 200 OK"));

    // 2. When OASIS7_LOG_DOWNLOAD_TOKEN_SHA256 IS configured, enforces 405, 400 query guard, 401 -> 429 lockout, and 200 tar.gz stream.
    let digest_hex = hex::encode(Sha256::digest(E2E_TOKEN.as_bytes()));
    let svc =
        OpsLogDownloadService::from_cli_and_env(&cli_cfg, Some(&digest_hex), "e2e-trace".into())
            .expect("build service")
            .expect("enabled service");
    let enabled_cfg = static_http::StaticHttpRuntimeConfig::with_ops_log_download(
        DeploymentMode::TrustedLocalOnly,
        "127.0.0.1:5023",
        "127.0.0.1:5011",
        Some(Arc::new(svc)),
    )
    .expect("enabled runtime config");

    // Non-GET -> 405 Method Not Allowed with Allow: GET.
    let post_resp = String::from_utf8(send_raw_http(
        &listener,
        &dir,
        &enabled_cfg,
        &issuer,
        &format!(
            "POST {OPS_LOG_DOWNLOAD_ROUTE} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"
        ),
    ))
    .unwrap();
    assert!(post_resp.starts_with("HTTP/1.1 405 Method Not Allowed"));
    assert!(post_resp.contains("Allow: GET\r\n"));

    // Query token -> 400 Bad Request even with valid Authorization header.
    let query_tok_resp = String::from_utf8(send_raw_http(
        &listener,
        &dir,
        &enabled_cfg,
        &issuer,
        &format!(
            "GET {OPS_LOG_DOWNLOAD_ROUTE}?token={E2E_TOKEN} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {E2E_TOKEN}\r\n\r\n"
        ),
    ))
    .unwrap();
    assert!(query_tok_resp.starts_with("HTTP/1.1 400 Bad Request"));
    assert!(query_tok_resp.contains("query_credentials_forbidden"));

    // 5 failed auth attempts from X-Real-IP 203.0.113.200 -> 401 x 5, then attempt #6 (even with valid token!) -> 429.
    for _ in 0..5 {
        let unauth = String::from_utf8(send_raw_http(
            &listener,
            &dir,
            &enabled_cfg,
            &issuer,
            &format!(
                "GET {OPS_LOG_SOURCES_ROUTE} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Real-IP: 203.0.113.200\r\nAuthorization: Bearer wrong_0123456789abcdef0123456789abcdef\r\n\r\n"
            ),
        ))
        .unwrap();
        assert!(unauth.starts_with("HTTP/1.1 401 Unauthorized"));
    }
    let locked = String::from_utf8(send_raw_http(
        &listener,
        &dir,
        &enabled_cfg,
        &issuer,
        &format!(
            "GET {OPS_LOG_SOURCES_ROUTE} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Real-IP: 203.0.113.200\r\nAuthorization: Bearer {E2E_TOKEN}\r\n\r\n"
        ),
    ))
    .unwrap();
    assert!(
        locked.starts_with("HTTP/1.1 429 Too Many Requests"),
        "{locked}"
    );
    assert!(locked.contains("Retry-After:"));

    // Clean operator IP succeeds on live background StaticHttpServer too.
    let probe = TcpListener::bind(("127.0.0.1", 0)).expect("probe free port");
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let live_svc =
        OpsLogDownloadService::from_cli_and_env(&cli_cfg, Some(&digest_hex), "live-srv".into())
            .unwrap()
            .unwrap();
    let mut bg_server = start_static_http_server_with_ops_logs(
        DeploymentMode::TrustedLocalOnly,
        "127.0.0.1:0",
        "127.0.0.1:5011",
        "127.0.0.1",
        port,
        dir.as_path(),
        None,
        Some(Arc::new(live_svc)),
    )
    .expect("start live static server with ops logs");

    let mut dl_raw = Vec::new();
    for _ in 0..50 {
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            let req = format!(
                "GET {OPS_LOG_DOWNLOAD_ROUTE}?sources=nginx_access HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Real-IP: 198.51.100.77\r\nAuthorization: Bearer {E2E_TOKEN}\r\n\r\n"
            );
            stream
                .write_all(req.as_bytes())
                .expect("write download req");
            stream.read_to_end(&mut dl_raw).expect("read download resp");
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    stop_static_http_server(&mut bg_server);

    let split = dl_raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator")
        + 4;
    let headers = String::from_utf8_lossy(&dl_raw[..split]);
    assert!(headers.starts_with("HTTP/1.1 200 OK"), "{headers}");
    assert!(headers.contains("Content-Type: application/gzip\r\n"));
    assert!(headers.contains("Cache-Control: no-store\r\n"));
    let body_gz = &dl_raw[split..];
    assert_eq!(&body_gz[..2], &[0x1f, 0x8b]);

    #[cfg(unix)]
    {
        let tar_gz_path = dir.join("http.tar.gz");
        let unpack_dir = dir.join("unpacked");
        fs::create_dir_all(&unpack_dir).unwrap();
        fs::write(&tar_gz_path, body_gz).unwrap();
        let st = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(&tar_gz_path)
            .arg("-C")
            .arg(&unpack_dir)
            .status()
            .expect("tar -xzf");
        assert!(st.success());
        let access_extracted = fs::read_to_string(unpack_dir.join("logs/nginx.access.log"))
            .expect("read extracted access.log");
        assert!(!access_extracted.contains("secret_rel_99"));
        assert!(access_extracted.contains("release_token=[REDACTED]"));
    }

    let _ = fs::remove_dir_all(&dir);
}

use super::*;
use oasis7_client_storage::private_storage;
use std::{
    io::Write,
    net::TcpListener,
    sync::{Arc, Mutex, OnceLock},
    thread,
};

fn seed_empty_identity_vault(c: &IdentityClientConfig) {
    static TEMPLATE: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    let (verifier, envelope) = TEMPLATE.get_or_init(|| {
        let seed_dir = directory();
        let seed_cfg = config(&seed_dir);
        IdentityClient::initialize(&seed_cfg, PASSWORD).unwrap();
        let dir = private_storage::open_root(&seed_cfg.state_directory).unwrap();
        let verifier = private_storage::read_private(&dir, ".key-verifier-v1", 256).unwrap();
        let envelope =
            private_storage::read_private(&dir, "login-identity.encrypted-v1", 4096).unwrap();
        (verifier, envelope)
    });
    let dir = private_storage::open_root(&c.state_directory).unwrap();
    assert!(private_storage::publish_immutable(&dir, ".key-verifier-v1", verifier).unwrap());
    assert!(
        private_storage::publish_immutable(&dir, "login-identity.encrypted-v1", envelope).unwrap()
    );
}
struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn directory() -> Directory {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).unwrap();
    Directory(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("identity-sdk-{}", hex::encode(nonce))),
    )
}
const PASSWORD: &[u8] = b"synthetic identity test unlock";
fn config(root: &Directory) -> IdentityClientConfig {
    IdentityClientConfig {
        endpoint: "https://identity.example".into(),
        identity_service_id: "identity-test".into(),
        environment_id: "test".into(),
        audience: "https://identity.example".into(),
        state_directory: root.0.clone(),
        connect_proxy: None,
        test_loopback: false,
    }
}
fn challenge(client: &IdentityClient, purpose: NativeIdentityPurposeV1, operation: &str) -> Value {
    let now = http::now_ms();
    let key = client.signing_key.verifying_key().to_bytes();
    let nonce = [2; 32];
    let bytes = NativeIdentityChallengeV1 {
        identity_service_id: &client.config.identity_service_id,
        environment_id: &client.config.environment_id,
        audience: &client.config.audience,
        purpose,
        account_context: "",
        operation_id: operation,
        public_key: &key,
        nonce: &nonce,
        issued_at: now,
        expires_at: now + 120000,
    }
    .signing_bytes()
    .unwrap();
    json!({"api_version":2,"ok":true,"operation_id":operation,"ceremony_id":operation,"expires_at":now+120000,"options":{"identity_service_id":client.config.identity_service_id,"environment_id":client.config.environment_id,"audience":client.config.audience,"purpose":purpose.as_str(),"account_context":"","operation_id":operation,"public_key":client.public_key(),"nonce":URL_SAFE_NO_PAD.encode(nonce),"issued_at":now,"expires_at":now+120000,"signed_bytes":URL_SAFE_NO_PAD.encode(bytes)}})
}
#[test]
fn password_vault_preserves_identity_and_fails_closed_on_replacement_or_wrong_unlock() {
    let d = directory();
    let c = config(&d);
    let public = IdentityClient::initialize(&c, PASSWORD).unwrap();
    assert_identity_client_err(
        IdentityClient::initialize(&c, PASSWORD),
        "IdentityClient::initialize(&c, PASSWORD)",
    );
    assert_identity_client_err(
        IdentityClient::new(c.clone(), b"wrong synthetic password"),
        "IdentityClient::new(c.clone(), b\"wrong synthetic password\")",
    );
    let first = IdentityClient::new(c.clone(), PASSWORD).unwrap();
    assert_eq!(first.public_key(), public);
    let winner: Value = first
        .store
        .put_original(
            &first.scope,
            "op",
            "request",
            &json!({"signature":"synthetic-original-proof"}),
        )
        .unwrap();
    drop(first);
    let reopened = IdentityClient::new(c, PASSWORD).unwrap();
    assert_eq!(reopened.public_key(), public);
    assert_eq!(
        reopened
            .store
            .read_original::<Value>(&reopened.scope, "op", "request")
            .unwrap(),
        Some(winner)
    );
    assert!(
        reopened
            .store
            .read_original::<Value>("other-service", "op", "request")
            .unwrap()
            .is_none()
    );
    // Neither the seed nor the original proof occurs in plaintext on disk.
    for entry in std::fs::read_dir(&d.0).unwrap() {
        let p = entry.unwrap().path();
        if p.is_file() {
            let b = std::fs::read(p).unwrap();
            assert!(!b.windows(24).any(|w| w == b"synthetic-original-proof"));
            assert!(!b.windows(32).any(|w| w == reopened.store.login_seed()));
        }
    }
}
#[test]
fn client_recomputes_every_trusted_challenge_binding_before_signing() {
    let d = directory();
    let c = config(&d);
    seed_empty_identity_vault(&c);
    let client = IdentityClient::new(c, PASSWORD).unwrap();
    let id = URL_SAFE_NO_PAD.encode([9; 32]);
    let good = challenge(&client, NativeIdentityPurposeV1::Register, &id);
    let signed = client
        .proof(&good, NativeIdentityPurposeV1::Register, http::now_ms())
        .unwrap();
    let sig = ed25519_dalek::Signature::from_slice(
        &URL_SAFE_NO_PAD
            .decode(signed["signature"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    client
        .signing_key
        .verifying_key()
        .verify_strict(
            &URL_SAFE_NO_PAD
                .decode(good["options"]["signed_bytes"].as_str().unwrap())
                .unwrap(),
            &sig,
        )
        .unwrap();
    for (field, value) in [
        ("identity_service_id", json!("evil")),
        ("environment_id", json!("evil")),
        ("audience", json!("https://evil")),
        ("purpose", json!("login")),
        ("account_context", json!("victim")),
        ("public_key", json!("03".repeat(32))),
        ("operation_id", json!(URL_SAFE_NO_PAD.encode([3; 32]))),
        ("signed_bytes", json!("bad")),
        ("expires_at", json!(1)),
    ] {
        let mut bad = good.clone();
        bad["options"][field] = value;
        assert_identity_client_err(
            client.proof(&bad, NativeIdentityPurposeV1::Register, http::now_ms()),
            &format!("case {field}"),
        );
    }
}

#[test]
fn trust_configuration_and_plaintext_credentials_are_rejected_before_unlock_or_network() {
    let d = directory();
    let mut c = config(&d);
    for endpoint in [
        "http://identity.example",
        "https://user:secret@identity.example",
        "https://identity.example/other",
        "https://identity.example?token=secret",
        "https://identity.example#fragment",
    ] {
        c.endpoint = endpoint.into();
        assert_identity_client_err(
            IdentityClient::initialize(&c, PASSWORD),
            "IdentityClient::initialize(&c, PASSWORD)",
        );
        assert!(!d.0.exists());
    }
    let mut wire = serde_json::to_value(config(&d)).unwrap();
    wire["private_key"] = json!("forbidden");
    assert_identity_client_err(
        serde_json::from_value::<IdentityClientConfig>(wire),
        "serde_json::from_value::<IdentityClientConfig>(wire)",
    );
    let mut wire = serde_json::to_value(config(&d)).unwrap();
    wire["test_loopback"] = json!(true);
    assert_identity_client_err(
        serde_json::from_value::<IdentityClientConfig>(wire),
        "serde_json::from_value::<IdentityClientConfig>(wire)",
    );
}

#[test]
fn status_projects_known_login_without_exposing_cookie_or_claiming_current_authority() {
    let d = directory();
    let c = config(&d);
    seed_empty_identity_vault(&c);
    let client = IdentityClient::new(c, PASSWORD).unwrap();
    let session = IdentitySession {
        account_id: "stable-account".into(),
        cookie: "synthetic-private-session".into(),
    };
    let _: IdentitySession = client
        .store
        .put_original(&client.scope, "login-op", "login-session", &session)
        .unwrap();
    let result = client.status("login-op").unwrap();
    assert_eq!(result.state, "confirmed");
    assert_eq!(
        result.next_action,
        "revalidate_current_session_before_world_admission"
    );
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains(&session.cookie)
    );
}
#[test]
fn registration_lost_commit_reply_reuses_exact_original_after_client_restart() {
    let d = directory();
    let mut c = config(&d);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    c.endpoint = format!("http://{}", listener.local_addr().unwrap());
    c.test_loopback = true;
    seed_empty_identity_vault(&c);
    let client = IdentityClient::new(c.clone(), PASSWORD).unwrap();
    let id = URL_SAFE_NO_PAD.encode([9; 32]);
    let reply = challenge(&client, NativeIdentityPurposeV1::Register, &id);
    let public = client.public_key();
    let id2 = id.clone();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    let server = thread::spawn(move || {
        for n in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut input = Vec::new();
            let mut byte = [0];
            while !input.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                input.push(byte[0]);
                assert!(input.len() < 16384);
            }
            let headers = String::from_utf8(input).unwrap();
            let length = headers
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            recorded
                .lock()
                .unwrap()
                .push((headers.clone(), body.clone()));
            let (result, cookie) = match n {
                0 => (
                    json!({"api_version":2,"ok":true,"csrf_token":"a".repeat(64),"native_key":{"available":true,"algorithm":"Ed25519","identity_service_id":"identity-test","environment_id":"test"},"machine_registration":{"available":true}}),
                    format!(
                        "Set-Cookie: __Host-oasis7_pre={}; Secure; HttpOnly; Path=/\r\n",
                        URL_SAFE_NO_PAD.encode([4; 32])
                    ),
                ),
                1 => {
                    let p: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(p["public_key"], public);
                    assert_eq!(p["operation_id"], id2);
                    (reply.clone(), String::new())
                }
                2 => continue, // Authority accepted the request, but transport lost the reply.
                3 => (
                    json!({"api_version":2,"ok":true,"phase":"account_registered","operation_id":id2,"receipt":{"state":"committed","account_id":"stable-account"},"next_action":"fresh_authentication"}),
                    String::new(),
                ),
                _ => unreachable!(),
            };
            let text = serde_json::to_string(&result).unwrap();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{}",text.len(),cookie,text).unwrap();
        }
    });
    assert_identity_client_err(
        client.register(&id, "自主参与者"),
        "client.register(&id, \"自主参与者\")",
    );
    drop(client);
    let resumed = IdentityClient::new(c, PASSWORD).unwrap();
    let progress = resumed.register(&id, "自主参与者").unwrap();
    assert_eq!(progress.state, "confirmed");
    assert_eq!(progress.account_id.as_deref(), Some("stable-account"));
    assert_identity_client_err(
        resumed.register(&id, "different intent"),
        "resumed.register(&id, \"different intent\")",
    );
    server.join().unwrap();
    let log = requests.lock().unwrap();
    assert_eq!(log.len(), 4);
    assert_eq!(log[2], log[3]);
}

#[test]
fn current_account_requires_authority_session_subject_match() {
    let d = directory();
    let mut c = config(&d);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    c.endpoint = format!("http://{}", listener.local_addr().unwrap());
    c.test_loopback = true;
    seed_empty_identity_vault(&c);
    let client = IdentityClient::new(c, PASSWORD).unwrap();
    let _: IdentitySession = client
        .store
        .put_original(
            &client.scope,
            "login-op",
            "login-session",
            &IdentitySession {
                account_id: "account-a".into(),
                cookie: "synthetic-private-session".into(),
            },
        )
        .unwrap();
    let server = thread::spawn(move || {
        for account in ["account-a", "account-b"] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut input = Vec::new();
            let mut byte = [0];
            while !input.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                input.push(byte[0]);
            }
            assert!(String::from_utf8(input).unwrap().contains("/session"));
            let body =
                json!({"api_version":2,"ok":true,"account":{"account_id":account}}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    assert_eq!(client.current_account("login-op").unwrap(), "account-a");
    assert_eq!(
        client.current_account("login-op").unwrap_err(),
        "identity session subject changed"
    );
    server.join().unwrap();
}

#[test]
fn explicit_connect_uses_https_tunnel_for_hosted_discovery() {
    use std::io::{BufRead, BufReader};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let proxy = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("CONNECT not received: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut request = String::new();
        reader.read_line(&mut request).unwrap();
        assert_eq!(request.trim_end(), "CONNECT identity.example:443 HTTP/1.1");
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            assert!(
                !line
                    .to_ascii_lowercase()
                    .starts_with("proxy-authorization:")
            );
            if line == "\r\n" {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
    });

    let root = directory();
    let mut config = config(&root);
    config.connect_proxy = Some(format!("http://{address}"));
    let encoded = serde_json::to_vec(&config).unwrap();
    let reopened: IdentityClientConfig = serde_json::from_slice(&encoded).unwrap();
    assert_identity_client_err(
        IdentityClient::discover_entry(&reopened),
        "IdentityClient::discover_entry(&reopened)",
    );
    proxy.join().unwrap();
}

#[test]
fn connect_proxy_rejects_credentials_paths_and_insecure_targets() {
    for malformed in [
        "https://proxy.example:8080",
        "socks5://proxy.example:1080",
        "http://user:password@proxy.example:8080",
        "http://proxy.example:8080/",
        "http://proxy.example:8080?x=1",
        "http://proxy.example:8080#fragment",
        "http://proxy.example:8080 with space",
        "http://",
    ] {
        assert_identity_client_err(
            validate_connect_proxy("https://identity.example", malformed),
            "validate_connect_proxy(\"https://identity.example\", malformed)",
        );
    }
    assert_identity_client_err(
        validate_connect_proxy("http://identity.example", "http://proxy.example:8080"),
        "validate_connect_proxy(\"http://identity.example\", \"http://proxy.example:",
    );
    assert!(
        validate_connect_proxy("https://identity.example", "http://proxy.example:8080").is_ok()
    );
    assert!(validate_connect_proxy("https://identity.example", "http://[::1]:8080").is_ok());
    let root = directory();
    assert!(
        serde_json::to_value(config(&root))
            .unwrap()
            .get("connect_proxy")
            .is_none()
    );
}

#[test]
fn authenticated_entry_call_caches_session_and_csrf_and_refreshes_once_on_403() {
    use std::io::{BufRead, BufReader};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let d = directory();
    let mut c = config(&d);
    c.endpoint = format!("http://{}", listener.local_addr().unwrap());
    c.test_loopback = true;
    seed_empty_identity_vault(&c);
    let client = IdentityClient::new(c, PASSWORD).unwrap();
    let session = IdentitySession {
        account_id: "acct-cache-1".into(),
        cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([7; 32])),
    };
    let _: IdentitySession = client
        .store
        .put_original(&client.scope, "login-cache", "login-session", &session)
        .unwrap();

    let session_hits = Arc::new(AtomicUsize::new(0));
    let caps_hits = Arc::new(AtomicUsize::new(0));
    let post_hits = Arc::new(AtomicUsize::new(0));
    let (s_cnt, c_cnt, p_cnt) = (session_hits.clone(), caps_hits.clone(), post_hits.clone());

    // Expected request sequence:
    // Call 1 (cold): GET /session, GET /capabilities (csrf_1), POST (csrf_1 -> 200)
    // Call 2 (warm): POST (csrf_1 -> 200)
    // Call 3 (stale CSRF): POST (csrf_1 -> 403), GET /session, GET /capabilities (csrf_2), POST (csrf_2 -> 200)
    // Call 4 (rate-limited): POST (csrf_2 -> 429 Retry-After: 9, no retry)
    let csrf_1 = "a".repeat(64);
    let csrf_2 = "b".repeat(64);
    let server = thread::spawn(move || {
        for _ in 0..9 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap().to_owned();
            let mut content_len = 0usize;
            let mut csrf_header = String::new();
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h == "\r\n" || h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("x-oasis7-csrf") {
                        csrf_header = v.trim().to_owned();
                    }
                }
            }
            if content_len > 0 {
                let mut body = vec![0u8; content_len];
                reader.read_exact(&mut body).unwrap();
            }
            let (status, extra_header, reply) = if path.ends_with("/session") {
                s_cnt.fetch_add(1, Ordering::SeqCst);
                (
                    "200 OK",
                    "",
                    json!({"api_version": 2, "ok": true, "account": {"account_id": "acct-cache-1"}}),
                )
            } else if path.ends_with("/capabilities") {
                let n = c_cnt.fetch_add(1, Ordering::SeqCst);
                let token = if n == 0 { &csrf_1 } else { &csrf_2 };
                (
                    "200 OK",
                    "",
                    json!({"api_version": 2, "ok": true, "csrf_token": token}),
                )
            } else {
                let n = p_cnt.fetch_add(1, Ordering::SeqCst);
                match n {
                    0 | 1 => {
                        assert_eq!(csrf_header, csrf_1);
                        (
                            "200 OK",
                            "",
                            json!({"api_version": 2, "ok": true, "call": n}),
                        )
                    }
                    2 => {
                        assert_eq!(csrf_header, csrf_1);
                        (
                            "403 Forbidden",
                            "",
                            json!({"api_version": 2, "ok": false, "error_code": "authentication_failed"}),
                        )
                    }
                    3 => {
                        assert_eq!(csrf_header, csrf_2);
                        (
                            "200 OK",
                            "",
                            json!({"api_version": 2, "ok": true, "call": 3}),
                        )
                    }
                    4 => {
                        assert_eq!(csrf_header, csrf_2);
                        (
                            "429 Too Many Requests",
                            "Retry-After: 9\r\n",
                            json!({"api_version": 2, "ok": false, "error_code": "rate_limited"}),
                        )
                    }
                    other => panic!("unexpected POST #{other}"),
                }
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\n{extra_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(&bytes).unwrap();
        }
    });

    // Call 1 + Call 2: only 1 GET /session + 1 GET /capabilities for 2 POSTs.
    let first = client
        .authenticated_entry_call("login-cache", "/entry-executor/control", &json!({"n": 1}))
        .unwrap();
    assert_eq!(first["call"], 0);
    let second = client
        .authenticated_entry_call("login-cache", "/entry-executor/control", &json!({"n": 2}))
        .unwrap();
    assert_eq!(second["call"], 1);
    assert_eq!(session_hits.load(Ordering::SeqCst), 1);
    assert_eq!(caps_hits.load(Ordering::SeqCst), 1);
    assert_eq!(post_hits.load(Ordering::SeqCst), 2);

    // Call 3: 403 triggers single cache invalidation + refresh + retry.
    let third = client
        .authenticated_entry_call("login-cache", "/entry-executor/control", &json!({"n": 3}))
        .unwrap();
    assert_eq!(third["call"], 3);
    assert_eq!(session_hits.load(Ordering::SeqCst), 2);
    assert_eq!(caps_hits.load(Ordering::SeqCst), 2);
    assert_eq!(post_hits.load(Ordering::SeqCst), 4);

    // Call 4: 429 preserves status and Retry-After without retrying.
    let fourth = client
        .authenticated_entry_call("login-cache", "/entry-executor/control", &json!({"n": 4}))
        .unwrap_err();
    assert!(matches!(
        fourth,
        IdentityHttpError::HttpStatus {
            status: 429,
            retry_after: Some(d),
            ..
        } if d == Duration::from_secs(9)
    ));
    server.join().unwrap();
}

#[test]
fn discover_entry_reports_actionable_rate_limit_guidance_on_429() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let d = directory();
    let mut c = config(&d);
    c.endpoint = format!("http://{}", listener.local_addr().unwrap());
    c.test_loopback = true;
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        stream
            .write_all(
                b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 12\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
    });
    let err = IdentityClient::discover_entry(&c).unwrap_err();
    server.join().unwrap();
    assert!(
        err.contains("rate limited (HTTP 429)") && err.contains("12s"),
        "expected actionable 429 guidance, got: {err}"
    );
}

fn assert_identity_client_err<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) {
    let Err(err) = result else {
        panic!("expected identity client rejection ({context}), got Ok");
    };
    assert!(
        !err.to_string().is_empty(),
        "{context}: empty error message"
    );
}

#[test]
fn call_detailed_maps_csrf_already_authenticated_origin_and_401_fallback_codes() {
    let cases = [
        (
            403,
            r#"{"api_version":2,"ok":false,"error_code":"csrf_failed"}"#,
            "csrf_failed",
        ),
        (
            409,
            r#"{"api_version":2,"ok":false,"error_code":"already_authenticated"}"#,
            "already_authenticated",
        ),
        (
            403,
            r#"{"api_version":2,"ok":false,"error_code":"origin_rejected"}"#,
            "origin_rejected",
        ),
        (
            401,
            r#"{"api_version":2,"ok":false,"error":"session_expired"}"#,
            "authentication_failed",
        ),
        (
            401,
            r#"{"api_version":2,"ok":false}"#,
            "authentication_failed",
        ),
    ];
    let d = directory();
    let mut c = config(&d);
    c.test_loopback = true;
    seed_empty_identity_vault(&c);

    for (status, body, expected_code) in cases {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        c.endpoint = format!("http://{}", listener.local_addr().unwrap());
        let client = IdentityClient::new(c.clone(), PASSWORD).unwrap();
        let body = body.to_owned();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            write!(
                stream,
                "HTTP/1.1 {status} Rejected\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let err = client.call_detailed("GET", "/session", None).unwrap_err();
        server.join().unwrap();
        match err {
            IdentityHttpError::HttpStatus {
                status: observed,
                error_code,
                ..
            } => {
                assert_eq!(observed, status);
                assert_eq!(error_code, expected_code);
            }
            other => panic!("expected HttpStatus({expected_code}), got {other:?}"),
        }
    }
}

#[test]
fn authenticated_entry_call_retries_only_cached_csrf_failed_not_other_401_or_403() {
    let d = directory();
    let mut c = config(&d);
    c.test_loopback = true;
    seed_empty_identity_vault(&c);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    c.endpoint = format!("http://{}", listener.local_addr().unwrap());
    let client = IdentityClient::new(c, PASSWORD).unwrap();
    client
        .store
        .put_original(
            &client.scope,
            "login-op",
            "login-session",
            &IdentitySession {
                account_id: "account-a".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([7; 32])),
            },
        )
        .unwrap();

    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        // 1. Prime cache: /session -> /capabilities (csrf-1) -> POST /entry-executor/control (200)
        // 2. Cached POST -> 403 csrf_failed -> refresh /session + /capabilities (csrf-2) -> retry POST (200)
        // 3. Cached POST -> 403 origin_rejected -> immediate return (no extra /session or POST)
        let responses = [
            (
                "200 OK",
                json!({"api_version":2,"ok":true,"account":{"account_id":"account-a"}}),
            ),
            (
                "200 OK",
                json!({"api_version":2,"ok":true,"csrf_token":"a".repeat(64)}),
            ),
            (
                "200 OK",
                json!({"api_version":2,"ok":true,"world_response":{"primed":true}}),
            ),
            (
                "403 Forbidden",
                json!({"api_version":2,"ok":false,"error_code":"csrf_failed"}),
            ),
            (
                "200 OK",
                json!({"api_version":2,"ok":true,"account":{"account_id":"account-a"}}),
            ),
            (
                "200 OK",
                json!({"api_version":2,"ok":true,"csrf_token":"b".repeat(64)}),
            ),
            (
                "200 OK",
                json!({"api_version":2,"ok":true,"world_response":{"retried":true}}),
            ),
            (
                "403 Forbidden",
                json!({"api_version":2,"ok":false,"error_code":"origin_rejected"}),
            ),
        ];
        for (status, reply) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut input = Vec::new();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap();
            input.extend_from_slice(&buf[..n]);
            let head = String::from_utf8_lossy(&input)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            requests.push(head);
            let body = reply.to_string();
            write!(
                stream,
                "HTTP/1.1 {status}
Content-Type: application/json
Content-Length: {}
Connection: close

{body}",
                body.len()
            )
            .unwrap();
        }
        requests
    });

    let primed = client
        .authenticated_entry_call("login-op", "/entry-executor/control", &json!({"op": 1}))
        .unwrap();
    assert_eq!(primed["world_response"]["primed"], true);

    let retried = client
        .authenticated_entry_call("login-op", "/entry-executor/control", &json!({"op": 2}))
        .unwrap();
    assert_eq!(retried["world_response"]["retried"], true);

    let err = client
        .authenticated_entry_call("login-op", "/entry-executor/control", &json!({"op": 3}))
        .unwrap_err();
    match err {
        IdentityHttpError::HttpStatus {
            status,
            error_code,
            message,
            ..
        } => {
            assert_eq!(status, 403);
            assert_eq!(error_code, "origin_rejected");
            assert!(message.starts_with("origin_rejected;"));
            assert!(!message.contains("retain original operation"));
        }
        other => panic!("expected HttpStatus(origin_rejected), got {other:?}"),
    }

    let observed = server.join().unwrap();
    assert_eq!(observed.len(), 8);
}

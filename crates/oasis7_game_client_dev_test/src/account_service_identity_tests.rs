use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

struct TempPrivateDir(PathBuf);

impl TempPrivateDir {
    fn new(prefix: &str) -> Self {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).unwrap();
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("oasis7-{prefix}-{}", hex::encode(nonce)));
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn write_private(&self, name: &str, content: &[u8]) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, content).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        p
    }
}

impl Drop for TempPrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read_http_request(
    stream: &mut TcpStream,
) -> Option<(String, BTreeMap<String, String>, Vec<u8>)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => {
                head.push(byte[0]);
                if head.len() > 16384 {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let head_str = String::from_utf8(head).ok()?;
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next()?.to_owned();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut body).ok()?;
    }
    Some((req_line, headers, body))
}

fn write_http_json(stream: &mut TcpStream, status: u16, reason: &str, body: &Value) {
    let payload = serde_json::to_vec(body).unwrap();
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&payload);
    let _ = stream.flush();
}

#[derive(Clone)]
struct MockDirEntry {
    grant_ref: String,
    account_ref: String,
    account_id: String,
    alias: String,
    provider: String,
    environment: String,
    credential_version: u64,
    disabled: bool,
    grant_enabled: bool,
}

struct MockSession {
    grant_ref: String,
    bound_version: u64,
    expires_at_unix: u64,
    closed: bool,
}

struct MockAccountServiceState {
    policy_generation: u64,
    expected_token: String,
    expected_origin: String,
    used: u64,
    limit: u64,
    next_session_idx: u8,
    entries: BTreeMap<String, MockDirEntry>,
    sessions: BTreeMap<String, MockSession>,
}

struct LoopbackAccountService {
    endpoint: String,
    state: Arc<Mutex<MockAccountServiceState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackAccountService {
    fn start(token: &str, limit: u64, entries: Vec<MockDirEntry>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let mut map = BTreeMap::new();
        for e in entries {
            map.insert(e.grant_ref.clone(), e);
        }
        let state = Arc::new(Mutex::new(MockAccountServiceState {
            policy_generation: 3,
            expected_token: token.to_owned(),
            expected_origin: endpoint.clone(),
            used: 0,
            limit,
            next_session_idx: 1,
            entries: map,
            sessions: BTreeMap::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st_cl, stop_cl) = (state.clone(), stop.clone());
        let handle = thread::spawn(move || {
            while !stop_cl.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let Some((req_line, headers, body)) = read_http_request(&mut stream) else {
                            continue;
                        };
                        if req_line != "POST /accounts/mcp HTTP/1.1" {
                            write_http_json(
                                &mut stream,
                                404,
                                "Not Found",
                                &json!({"code":"not_found"}),
                            );
                            continue;
                        }
                        let mut st = st_cl.lock().unwrap();
                        if headers.get("origin").map(String::as_str)
                            != Some(st.expected_origin.as_str())
                        {
                            write_http_json(
                                &mut stream,
                                403,
                                "Forbidden",
                                &json!({"status":"unavailable","code":"origin_denied"}),
                            );
                            continue;
                        }
                        let want_auth = format!("Bearer {}", st.expected_token);
                        if headers.get("authorization").map(String::as_str)
                            != Some(want_auth.as_str())
                        {
                            write_http_json(
                                &mut stream,
                                401,
                                "Unauthorized",
                                &json!({"status":"unavailable","code":"unauthorized"}),
                            );
                            continue;
                        }
                        let env: Value = serde_json::from_slice(&body).unwrap();
                        let id = env["id"].clone();
                        let args = &env["params"]["arguments"];
                        let reply_val = dispatch_mock(&mut st, args);
                        let structured = match reply_val {
                            Ok(v) => json!({"status":"ok","value":v}),
                            Err(code) => json!({"status":"unavailable","code":code}),
                        };
                        write_http_json(
                            &mut stream,
                            200,
                            "OK",
                            &json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "structuredContent": structured }
                            }),
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            endpoint,
            state,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for LoopbackAccountService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.endpoint.trim_start_matches("http://"));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn entry_json(e: &MockDirEntry) -> Value {
    json!({
        "grant_ref": e.grant_ref,
        "account_ref": e.account_ref,
        "account_id": e.account_id,
        "alias": e.alias,
        "provider": e.provider,
        "environment": e.environment,
        "credential_version": e.credential_version,
    })
}

fn dispatch_mock(st: &mut MockAccountServiceState, args: &Value) -> Result<Value, &'static str> {
    let now = now_unix();
    match args["method"].as_str().unwrap_or("") {
        "accounts" => {
            if st.used >= st.limit {
                return Err("call_limit_exhausted");
            }
            st.used += 1;
            let list: Vec<Value> = st
                .entries
                .values()
                .filter(|e| e.grant_enabled && !e.disabled)
                .map(entry_json)
                .collect();
            Ok(json!({
                "policy_generation": st.policy_generation,
                "result": { "accounts": list },
                "usage": { "used": st.used, "limit": st.limit }
            }))
        }
        "open" => {
            let gref = args["grant_ref"].as_str().ok_or("grant_unavailable")?;
            let exp = args["expires_at_unix"].as_u64().ok_or("invalid_expiry")?;
            let entry = st.entries.get(gref).ok_or("grant_unavailable")?.clone();
            if !entry.grant_enabled || entry.disabled {
                return Err("grant_unavailable");
            }
            if exp <= now {
                return Err("invalid_expiry");
            }
            if st.used >= st.limit {
                return Err("call_limit_exhausted");
            }
            st.used += 1;
            let sref = format!("{:02x}", st.next_session_idx).repeat(32);
            st.next_session_idx += 1;
            st.sessions.insert(
                sref.clone(),
                MockSession {
                    grant_ref: gref.to_owned(),
                    bound_version: entry.credential_version,
                    expires_at_unix: exp,
                    closed: false,
                },
            );
            Ok(json!({
                "policy_generation": st.policy_generation,
                "result": {
                    "session_ref": sref,
                    "account": entry_json(&entry),
                    "expires_at_unix": exp
                },
                "usage": { "used": st.used, "limit": st.limit }
            }))
        }
        "describe" | "close" => {
            let sref = args["session_ref"].as_str().ok_or("session_unavailable")?;
            let sess = st.sessions.get(sref).ok_or("session_unavailable")?;
            if sess.closed || now >= sess.expires_at_unix {
                return Err("session_unavailable");
            }
            let gref = sess.grant_ref.clone();
            let bound_ver = sess.bound_version;
            let entry = st.entries.get(&gref).ok_or("grant_unavailable")?.clone();
            if !entry.grant_enabled || entry.disabled {
                return Err("grant_unavailable");
            }
            if entry.credential_version != bound_ver {
                return Err("session_scope_denied");
            }
            if args["method"] == "close" {
                st.sessions.get_mut(sref).unwrap().closed = true;
                return Ok(json!({
                    "policy_generation": st.policy_generation,
                    "result": { "closed": true },
                    "usage": { "used": st.used, "limit": st.limit }
                }));
            }
            if st.used >= st.limit {
                return Err("call_limit_exhausted");
            }
            st.used += 1;
            Ok(json!({
                "policy_generation": st.policy_generation,
                "result": entry_json(&entry),
                "usage": { "used": st.used, "limit": st.limit }
            }))
        }
        _ => Err("method_unavailable"),
    }
}

struct LoopbackIdentityService {
    endpoint: String,
    active_cookies: Arc<Mutex<BTreeMap<String, String>>>,
    available: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackIdentityService {
    fn start(cookies: Vec<(&str, &str)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let mut map = BTreeMap::new();
        for (c, acct) in cookies {
            map.insert(c.to_owned(), acct.to_owned());
        }
        let active_cookies = Arc::new(Mutex::new(map));
        let available = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let (ck_cl, av_cl, st_cl) = (active_cookies.clone(), available.clone(), stop.clone());
        let handle = thread::spawn(move || {
            while !st_cl.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let Some((req_line, headers, _)) = read_http_request(&mut stream) else {
                            continue;
                        };
                        if !av_cl.load(Ordering::Relaxed) {
                            write_http_json(
                                &mut stream,
                                503,
                                "Service Unavailable",
                                &json!({"ok":false,"error":"identity_offline"}),
                            );
                            continue;
                        }
                        if req_line != "GET /api/public/hosted-account/v2/session HTTP/1.1" {
                            write_http_json(&mut stream, 404, "Not Found", &json!({"ok":false}));
                            continue;
                        }
                        let cookie = headers.get("cookie").cloned().unwrap_or_default();
                        let guard = ck_cl.lock().unwrap();
                        if let Some(account_id) = guard.get(&cookie) {
                            write_http_json(
                                &mut stream,
                                200,
                                "OK",
                                &json!({"api_version": 2, "ok": true, "account": {"account_id": account_id}}),
                            );
                        } else {
                            write_http_json(
                                &mut stream,
                                401,
                                "Unauthorized",
                                &json!({"api_version": 2, "ok": false, "error": "session_expired"}),
                            );
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            endpoint,
            active_cookies,
            available,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for LoopbackIdentityService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.endpoint.trim_start_matches("http://"));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn make_identity_client(
    dir: &Path,
    endpoint: &str,
    env_id: &str,
    passphrase: &[u8],
    op_id: &str,
    account_id: &str,
    cookie: &str,
) -> IdentityClient {
    let cfg = IdentityClientConfig {
        endpoint: endpoint.to_owned(),
        identity_service_id: "oasis7-identity-test".into(),
        environment_id: env_id.to_owned(),
        audience: "https://identity.oasis7.example".into(),
        state_directory: dir.to_path_buf(),
        connect_proxy: None,
        test_loopback: true,
    };
    IdentityClient::initialize(&cfg, passphrase).unwrap();
    let client = IdentityClient::new(cfg, passphrase).unwrap();
    client
        .seed_test_login_session(op_id, account_id, cookie)
        .unwrap();
    client
}

#[test]
fn authorized_isolated_identities_a_to_b_to_a_and_enrollment_stage_separation() {
    let root = TempPrivateDir::new("acct-id-ab");
    let bearer_canary = "a7".repeat(32);
    let cookie_a = "__Host-o7_sess=SECRET_COOKIE_ALPHA_DO_NOT_LEAK";
    let cookie_b = "__Host-o7_sess=SECRET_COOKIE_BETA_DO_NOT_LEAK";
    let pass_a = b"isolated-test-passphrase-alpha";
    let pass_b = b"isolated-test-passphrase-beta!";
    let op_a = URL_SAFE_NO_PAD.encode([0x11; 32]);
    let op_b = URL_SAFE_NO_PAD.encode([0x22; 32]);

    let id_srv = LoopbackIdentityService::start(vec![
        (cookie_a, "o7-acct-alpha"),
        (cookie_b, "o7-acct-beta"),
    ]);
    let acct_srv = LoopbackAccountService::start(
        &bearer_canary,
        20,
        vec![
            MockDirEntry {
                grant_ref: "grant-alpha".into(),
                account_ref: "dir-alpha".into(),
                account_id: "o7-acct-alpha".into(),
                alias: "Oasis7 QA Alpha".into(),
                provider: "oasis7".into(),
                environment: "test".into(),
                credential_version: 1,
                disabled: false,
                grant_enabled: true,
            },
            MockDirEntry {
                grant_ref: "grant-beta".into(),
                account_ref: "dir-beta".into(),
                account_id: "o7-acct-beta".into(),
                alias: "Oasis7 QA Beta".into(),
                provider: "oasis7".into(),
                environment: "[\"oasis7-identity-test\",\"test\"]".into(),
                credential_version: 1,
                disabled: false,
                grant_enabled: true,
            },
        ],
    );

    let id_a = make_identity_client(
        &root.0.join("vault-a"),
        &id_srv.endpoint,
        "test",
        pass_a,
        &op_a,
        "o7-acct-alpha",
        cookie_a,
    );
    let id_b = make_identity_client(
        &root.0.join("vault-b"),
        &id_srv.endpoint,
        "test",
        pass_b,
        &op_b,
        "o7-acct-beta",
        cookie_b,
    );
    assert_ne!(id_a.public_key(), id_b.public_key());

    let enroll_a = prepare_oasis7_enrollment_descriptor(&id_a, &op_a).unwrap();
    assert_eq!(enroll_a.provider, "oasis7");
    assert_eq!(enroll_a.account_id, "o7-acct-alpha");
    assert!(enroll_a.stages.official_identity_authenticated);
    assert!(!enroll_a.stages.directory_registered);
    assert!(!enroll_a.stages.account_service_session_active);
    assert!(!enroll_a.stages.world_admission_verified);
    assert!(!enroll_a.stages.world_execution_authorized);

    let token_path = root.write_private("bearer.tok", format!("{bearer_canary}\n").as_bytes());
    let svc = AccountServiceClient::new(AccountServiceClientConfig {
        endpoint: acct_srv.endpoint.clone(),
        bearer_token_file: token_path,
        connect_proxy: None,
        test_loopback: true,
    })
    .unwrap();

    let listed = svc.list_accounts().unwrap();
    assert_eq!(listed.accounts.len(), 2);

    let sess_a = svc.open_session_for_ttl("grant-alpha", 600).unwrap();
    let sess_b = svc.open_session_for_ttl("grant-beta", 600).unwrap();
    assert_ne!(sess_a.session_ref(), sess_b.session_ref());

    // A -> B -> A strict session isolation without global mutable current_account state.
    let ver_a1 =
        verify_oasis7_account_session(&svc, sess_a.session_ref(), &id_a, &op_a, Some("test"))
            .unwrap();
    let ver_b =
        verify_oasis7_account_session(&svc, sess_b.session_ref(), &id_b, &op_b, Some("test"))
            .unwrap();
    let ver_a2 =
        verify_oasis7_account_session(&svc, sess_a.session_ref(), &id_a, &op_a, Some("test"))
            .unwrap();

    assert_eq!(ver_a1.account_id, "o7-acct-alpha");
    assert_eq!(ver_b.account_id, "o7-acct-beta");
    assert_eq!(ver_a2.account_id, "o7-acct-alpha");
    assert_eq!(ver_a2.public_key, id_a.public_key());
    assert!(ver_a2.stages.official_identity_authenticated);
    assert!(ver_a2.stages.account_service_session_active);
    assert!(!ver_a2.stages.world_admission_verified);
    assert!(!ver_a2.stages.world_execution_authorized);

    // Non-secret output invariant: zero tokens, cookies, passphrases, or raw session_refs.
    for serialized in [
        serde_json::to_string(&enroll_a).unwrap(),
        serde_json::to_string(&ver_a1).unwrap(),
        serde_json::to_string(&ver_b).unwrap(),
        serde_json::to_string(&sess_a.public_summary()).unwrap(),
        format!("{svc:?} {sess_a:?}"),
    ] {
        for secret_material in [
            bearer_canary.as_str(),
            cookie_a,
            cookie_b,
            "isolated-test-passphrase",
            sess_a.session_ref(),
            sess_b.session_ref(),
        ] {
            assert!(
                !serialized.contains(secret_material),
                "leaked secret material in output: {serialized}"
            );
        }
    }
}

#[test]
fn rejects_cross_account_cross_environment_non_oasis7_provider_and_untrusted_files() {
    let root = TempPrivateDir::new("acct-id-reject");
    let token = "b8".repeat(32);
    let cookie_a = "__Host-o7_sess=COOKIE_A";
    let cookie_b = "__Host-o7_sess=COOKIE_B";
    let op_a = URL_SAFE_NO_PAD.encode([0x31; 32]);
    let op_b = URL_SAFE_NO_PAD.encode([0x32; 32]);

    let id_srv = LoopbackIdentityService::start(vec![
        (cookie_a, "o7-acct-alpha"),
        (cookie_b, "o7-acct-beta"),
    ]);
    let acct_srv = LoopbackAccountService::start(
        &token,
        20,
        vec![
            MockDirEntry {
                grant_ref: "grant-alpha".into(),
                account_ref: "dir-alpha".into(),
                account_id: "o7-acct-alpha".into(),
                alias: "Alpha".into(),
                provider: "oasis7".into(),
                environment: "test".into(),
                credential_version: 1,
                disabled: false,
                grant_enabled: true,
            },
            MockDirEntry {
                grant_ref: "grant-generic".into(),
                account_ref: "dir-generic".into(),
                account_id: "o7-acct-alpha".into(),
                alias: "Generic Non-Oasis7".into(),
                provider: "generic".into(),
                environment: "test".into(),
                credential_version: 1,
                disabled: false,
                grant_enabled: true,
            },
        ],
    );

    // Rejects world-readable bearer token file (0644) and non-HTTPS remote endpoint.
    let bad_tok = root.write_private("bad.tok", token.as_bytes());
    std::fs::set_permissions(&bad_tok, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        AccountServiceClient::new(AccountServiceClientConfig {
            endpoint: acct_srv.endpoint.clone(),
            bearer_token_file: bad_tok,
            connect_proxy: None,
            test_loopback: true,
        })
        .unwrap_err()
        .kind,
        AccountServiceErrorKind::InvalidConfiguration
    );

    let ok_tok = root.write_private("ok.tok", token.as_bytes());
    assert_eq!(
        AccountServiceClient::new(AccountServiceClientConfig {
            endpoint: "http://worker.example.test".into(),
            bearer_token_file: ok_tok.clone(),
            connect_proxy: None,
            test_loopback: false,
        })
        .unwrap_err()
        .kind,
        AccountServiceErrorKind::InvalidConfiguration
    );

    let svc = AccountServiceClient::new(AccountServiceClientConfig {
        endpoint: acct_srv.endpoint.clone(),
        bearer_token_file: ok_tok,
        connect_proxy: None,
        test_loopback: true,
    })
    .unwrap();

    assert_eq!(
        svc.open_session_for_ttl("grant-alpha", 0).unwrap_err().kind,
        AccountServiceErrorKind::InvalidExpiry
    );
    assert_eq!(
        svc.open_session_for_ttl("grant-alpha", MAX_SHORT_SESSION_TTL_SECS + 1)
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::InvalidExpiry
    );

    let id_a = make_identity_client(
        &root.0.join("vault-a"),
        &id_srv.endpoint,
        "test",
        b"passphrase-alpha-123",
        &op_a,
        "o7-acct-alpha",
        cookie_a,
    );
    let id_b = make_identity_client(
        &root.0.join("vault-b"),
        &id_srv.endpoint,
        "test",
        b"passphrase-beta-1234",
        &op_b,
        "o7-acct-beta",
        cookie_b,
    );
    let id_prod = make_identity_client(
        &root.0.join("vault-prod"),
        &id_srv.endpoint,
        "production",
        b"passphrase-prod-1234",
        &op_a,
        "o7-acct-alpha",
        cookie_a,
    );

    let sess_alpha = svc.open_session_for_ttl("grant-alpha", 300).unwrap();
    let sess_generic = svc.open_session_for_ttl("grant-generic", 300).unwrap();

    // Cross-account mismatch (Identity B attempting to claim Account A's session).
    assert_eq!(
        verify_oasis7_account_session(&svc, sess_alpha.session_ref(), &id_b, &op_b, Some("test"))
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::AccountMismatch
    );
    // Cross-environment mismatch.
    assert_eq!(
        verify_oasis7_account_session(
            &svc,
            sess_alpha.session_ref(),
            &id_a,
            &op_a,
            Some("production")
        )
        .unwrap_err()
        .kind,
        AccountServiceErrorKind::EnvironmentMismatch
    );
    assert_eq!(
        verify_oasis7_account_session(&svc, sess_alpha.session_ref(), &id_prod, &op_a, None)
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::EnvironmentMismatch
    );
    // Non-oasis7 provider rejection.
    assert_eq!(
        verify_oasis7_account_session(&svc, sess_generic.session_ref(), &id_a, &op_a, Some("test"))
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::ProviderMismatch
    );
}

#[test]
fn rejects_rotated_disabled_closed_expired_quota_and_preserves_standalone_independence() {
    let root = TempPrivateDir::new("acct-id-lifecycle");
    let token = "c9".repeat(32);
    let cookie_a = "__Host-o7_sess=COOKIE_LIVE_A";
    let op_a = URL_SAFE_NO_PAD.encode([0x41; 32]);

    let id_srv = LoopbackIdentityService::start(vec![(cookie_a, "o7-acct-alpha")]);
    let acct_srv = LoopbackAccountService::start(
        &token,
        7,
        vec![MockDirEntry {
            grant_ref: "grant-alpha".into(),
            account_ref: "dir-alpha".into(),
            account_id: "o7-acct-alpha".into(),
            alias: "Alpha".into(),
            provider: "oasis7".into(),
            environment: "test".into(),
            credential_version: 1,
            disabled: false,
            grant_enabled: true,
        }],
    );

    let tok_path = root.write_private("service.tok", token.as_bytes());
    let svc = AccountServiceClient::new(AccountServiceClientConfig {
        endpoint: acct_srv.endpoint.clone(),
        bearer_token_file: tok_path,
        connect_proxy: None,
        test_loopback: true,
    })
    .unwrap();
    let id_a = make_identity_client(
        &root.0.join("vault-a"),
        &id_srv.endpoint,
        "test",
        b"passphrase-lifecycle-a",
        &op_a,
        "o7-acct-alpha",
        cookie_a,
    );

    let sess_v1 = svc.open_session_for_ttl("grant-alpha", 300).unwrap(); // used = 1
    assert_eq!(
        verify_oasis7_account_session(&svc, sess_v1.session_ref(), &id_a, &op_a, Some("test"))
            .unwrap()
            .credential_version,
        1
    ); // used = 2

    // 1) Credential rotation invalidates old session (`session_scope_denied`); fresh session gets v2.
    acct_srv
        .state
        .lock()
        .unwrap()
        .entries
        .get_mut("grant-alpha")
        .unwrap()
        .credential_version = 2;
    assert_eq!(
        verify_oasis7_account_session(&svc, sess_v1.session_ref(), &id_a, &op_a, Some("test"))
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::SessionScopeDenied
    );
    let sess_v2 = svc.open_session_for_ttl("grant-alpha", 300).unwrap(); // used = 3
    assert_eq!(
        verify_oasis7_account_session(&svc, sess_v2.session_ref(), &id_a, &op_a, Some("test"))
            .unwrap()
            .credential_version,
        2
    ); // used = 4

    // 2) Official OASIS7 identity session expiry (401) & outage (503) fail closed WITHOUT fallback,
    //    while standalone `AccountServiceClient` continues working independently!
    id_srv.active_cookies.lock().unwrap().clear();
    assert_eq!(
        verify_oasis7_account_session(&svc, sess_v2.session_ref(), &id_a, &op_a, Some("test"))
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::OfficialIdentityUnavailable
    ); // describe succeeded (used = 5), then live /session returned 401 -> no fallback!
    id_srv.available.store(false, Ordering::Relaxed);
    // Standalone account-service-v1 calls remain 100% operational while OASIS7 identity is offline:
    assert_eq!(
        svc.describe_session(sess_v2.session_ref())
            .unwrap()
            .account
            .account_id,
        "o7-acct-alpha"
    ); // used = 6
    assert_eq!(svc.list_accounts().unwrap().usage.used, 7); // used = 7 (quota now at limit!)

    // 3) Quota exhaustion rejects further charged reads/opens, while `close` still succeeds!
    assert_eq!(
        svc.describe_session(sess_v2.session_ref())
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::CallLimitExhausted
    );
    assert!(svc.close_session(sess_v2.session_ref()).unwrap().closed);
    assert_eq!(
        svc.describe_session(sess_v2.session_ref())
            .unwrap_err()
            .kind,
        AccountServiceErrorKind::SessionUnavailable
    );
}

#[cfg(feature = "hosted-custody")]
#[test]
fn catalog_cross_check_and_private_session_file_boundaries_fail_closed() {
    let root = TempPrivateDir::new("acct-id-catalog");
    let token = "d4".repeat(32);
    let cookie = "__Host-o7_sess=COOKIE_CATALOG_A";
    let op_a = URL_SAFE_NO_PAD.encode([0x51; 32]);
    let id_srv = LoopbackIdentityService::start(vec![(cookie, "o7-acct-cat")]);
    let acct_srv = LoopbackAccountService::start(
        &token,
        10,
        vec![MockDirEntry {
            grant_ref: "grant-cat".into(),
            account_ref: "dir-cat".into(),
            account_id: "o7-acct-cat".into(),
            alias: "Catalog QA".into(),
            provider: "oasis7".into(),
            environment: "test".into(),
            credential_version: 1,
            disabled: false,
            grant_enabled: true,
        }],
    );
    let tok_path = root.write_private("svc.tok", token.as_bytes());
    let svc = AccountServiceClient::new(AccountServiceClientConfig {
        endpoint: acct_srv.endpoint.clone(),
        bearer_token_file: tok_path,
        connect_proxy: None,
        test_loopback: true,
    })
    .unwrap();
    let id_a = make_identity_client(
        &root.0.join("vault-cat"),
        &id_srv.endpoint,
        "test",
        b"passphrase-catalog-alpha",
        &op_a,
        "o7-acct-cat",
        cookie,
    );
    let opened = svc.open_session_for_ttl("grant-cat", 300).unwrap();

    // Exclusive 0600 session output file creation refuses overwrite and round-trips cleanly.
    let sfile = root.0.join("active.sess");
    write_exclusive_private_secret(&sfile, opened.session_ref()).unwrap();
    assert!(write_exclusive_private_secret(&sfile, opened.session_ref()).is_err());
    assert_eq!(
        read_private_hex_secret(&sfile, "bad").unwrap().as_str(),
        opened.session_ref()
    );

    let cat_dir = root.0.join("catalog-dir");
    std::fs::create_dir(&cat_dir).unwrap();
    std::fs::set_permissions(&cat_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let tuple =
        canonical_identity_environment_tuple(id_a.identity_service_id(), id_a.environment_id())
            .unwrap();
    let cat_json = json!([{
        "account_ref": "cat-ref-1",
        "account_id": "o7-acct-cat",
        "environment": tuple,
        "public_key": id_a.public_key(),
        "alias": "Catalog QA",
        "disabled": false,
        "credential_ref": root.0.join("unused.json").to_string_lossy(),
        "login_operation": op_a,
    }]);
    let cat_path = cat_dir.join("catalog.json");
    std::fs::write(&cat_path, serde_json::to_vec(&cat_json).unwrap()).unwrap();
    std::fs::set_permissions(&cat_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let ok = verify_oasis7_account_session_with_catalog(
        &svc,
        opened.session_ref(),
        &id_a,
        &op_a,
        &cat_dir,
        "cat-ref-1",
    )
    .unwrap();
    assert_eq!(ok.account_id, "o7-acct-cat");

    crate::dev_test_catalog::set_disabled(&cat_dir, "cat-ref-1", true).unwrap();
    assert_eq!(
        verify_oasis7_account_session_with_catalog(
            &svc,
            opened.session_ref(),
            &id_a,
            &op_a,
            &cat_dir,
            "cat-ref-1",
        )
        .unwrap_err()
        .kind,
        AccountServiceErrorKind::GrantUnavailable
    );
}

#[test]
fn http_429_without_service_code_maps_to_call_limit_exhausted() {
    let err_rate = map_service_code("rate_limited");
    assert_eq!(err_rate.kind, AccountServiceErrorKind::CallLimitExhausted);
    assert_eq!(err_rate.code, "call_limit_exhausted");

    let root = TempPrivateDir::new("http-429");
    let token_path = root.write_private("token.secret", "ab".repeat(32).as_bytes());

    for raw_body in ["Too Many Requests", r#"{"error":"gateway throttled"}"#] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let body = raw_body.to_owned();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            write!(
                stream,
                "HTTP/1.1 429 Too Many Requests
Content-Type: text/plain
Content-Length: {}
Connection: close

{body}",
                body.len()
            )
            .unwrap();
        });
        let client = AccountServiceClient::new(AccountServiceClientConfig {
            endpoint,
            bearer_token_file: token_path.clone(),
            connect_proxy: None,
            test_loopback: true,
        })
        .unwrap();
        let err = client.list_accounts().unwrap_err();
        handle.join().unwrap();
        assert_eq!(err.kind, AccountServiceErrorKind::CallLimitExhausted);
        assert_eq!(err.code, "call_limit_exhausted");
    }
}

#[path = "account_service_cutover_tests.rs"]
mod cutover;

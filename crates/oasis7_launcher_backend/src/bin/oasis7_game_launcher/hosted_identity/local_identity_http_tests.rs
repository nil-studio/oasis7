use super::{
    IdentityService,
    model::{CeremonyRecord, PlayerBinding},
    service::{PREFIX, local_registration_flag},
};
use crate::{
    DeploymentMode,
    hosted_player_session::HostedPlayerSessionIssuer,
    static_http::{StaticHttpRuntimeConfig, handle_http_connection},
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, Mutex},
};

const OPTIONS: &str = "/local-identity/options";
const COMPLETE: &str = "/local-identity/complete";

struct Server {
    root: PathBuf,
    config: StaticHttpRuntimeConfig,
    issuer: Arc<Mutex<HostedPlayerSessionIssuer>>,
}

struct Response {
    status: u16,
    cookie: Option<String>,
    body: Value,
}

impl Server {
    fn new(service: IdentityService) -> Self {
        let root = service.config.sqlite_path.parent().unwrap().to_owned();
        let config = StaticHttpRuntimeConfig::new(
            DeploymentMode::TrustedLocalOnly,
            "127.0.0.1:0",
            "127.0.0.1:5011",
        )
        .unwrap();
        *config.identity.lock().unwrap() = Some(service);
        let issuer = HostedPlayerSessionIssuer::with_ledger_path(root.join("issuer.json")).unwrap();
        Self {
            root,
            config,
            issuer: Arc::new(Mutex::new(issuer)),
        }
    }

    fn registration(&self, global: bool, local: bool) {
        let mut guard = self.config.identity.lock().unwrap();
        let service = guard.as_mut().unwrap();
        service.config.registration_enabled = global;
        service.local_registration_enabled = local;
    }

    fn request(&self, method: &str, path: &str, headers: &str, body: &str) -> Response {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        write!(
            client,
            "{method} {PREFIX}{path} HTTP/1.1\r\nHost: localhost\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let (stream, _) = listener.accept().unwrap();
        handle_http_connection(
            stream,
            &self.root,
            &self.config,
            false,
            None,
            DeploymentMode::HostedPublicJoin,
            &self.issuer,
        )
        .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let cookie = head
            .lines()
            .find_map(|line| line.strip_prefix("Set-Cookie: "))
            .map(|cookie| {
                assert!(cookie.contains("Secure; HttpOnly; Path=/; SameSite=Lax"));
                cookie.split_once(';').unwrap().0.to_owned()
            });
        Response {
            status: head.split_whitespace().nth(1).unwrap().parse().unwrap(),
            cookie,
            body: serde_json::from_str(body).unwrap(),
        }
    }

    fn get(&self, path: &str, cookies: &str) -> Response {
        self.request("GET", path, &format!("Cookie: {cookies}\r\n"), "")
    }

    fn post(&self, path: &str, headers: &str, payload: &Value) -> Response {
        self.request("POST", path, headers, &payload.to_string())
    }
}

fn headers(cookies: &str, caps: &Value) -> String {
    let csrf = caps["csrf_token"].as_str().unwrap();
    format!(
        "Origin: https://localhost\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\nX-Oasis7-CSRF: {csrf}\r\nCookie: {cookies}\r\n"
    )
}

fn options(key: &SigningKey, intent: &str) -> Value {
    json!({"intent":intent,"public_key":hex::encode(key.verifying_key().to_bytes())})
}

fn sign(key: &SigningKey, started: Response) -> Value {
    assert_eq!(started.status, 200);
    let c = &started.body["challenge"];
    let message = serde_json::to_vec(&json!([
        "oasis7.local-identity.v1",
        c["intent"],
        c["origin"],
        c["namespace"],
        c["public_key"],
        c["operation_id"],
        c["nonce"]
    ]))
    .unwrap();
    json!({
        "operation_id":c["operation_id"],
        "signature":hex::encode(key.sign(&message).to_bytes())
    })
}

#[test]
fn local_registration_defaults_closed_and_rechecks_both_switches() {
    assert!(!local_registration_flag(Err(std::env::VarError::NotPresent)).unwrap());
    assert!(!local_registration_flag(Ok("0".into())).unwrap());
    assert!(local_registration_flag(Ok("1".into())).unwrap());
    assert!(local_registration_flag(Ok("yes".into())).is_err());
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    let caps = server.get("/capabilities", "");
    let local = &caps.body["local_identity"];
    assert_eq!(local["available"], true);
    assert_eq!(local["enrollment_enabled"], false);
    assert_eq!(local["session_cookie_present"], false);
    assert_eq!(local["options_path"], format!("{PREFIX}{OPTIONS}"));
    assert_eq!(local["complete_path"], format!("{PREFIX}{COMPLETE}"));
    let h = headers(caps.cookie.as_deref().unwrap(), &caps.body);
    let key = SigningKey::from_bytes(&[51; 32]);
    let enroll = options(&key, "enroll");
    for (global, local) in [(true, false), (false, true)] {
        server.registration(true, true);
        let p = sign(&key, server.post(OPTIONS, &h, &enroll));
        server.registration(global, local);
        assert_eq!(server.post(OPTIONS, &h, &enroll).status, 403);
        assert_eq!(server.post(COMPLETE, &h, &p).status, 403);
    }
}

#[test]
fn browser_enroll_and_resume_share_one_account_without_world_admission() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let caps = server.get("/capabilities", "");
    let pre = caps.cookie.unwrap();
    let h = headers(&pre, &caps.body);
    let key = SigningKey::from_bytes(&[52; 32]);
    let start = server.post(OPTIONS, &h, &options(&key, "enroll"));
    assert_eq!(
        start.body["challenge"]["namespace"],
        caps.body["local_identity"]["namespace"]
    );
    let proof = sign(&key, start);
    let original = server.post(COMPLETE, &h, &proof);
    assert_eq!(original.status, 200);
    assert_eq!(original.body["world"]["state"], "not_requested");
    let sid = original.cookie.unwrap();
    assert!(sid.starts_with("__Host-oasis7_sid="));
    let cookies = format!("{pre}; {sid}");
    let session = server.get("/session", &cookies).body;
    assert_eq!(session["authentication"]["method"], "browser_local");
    let account = &session["account"]["account_id"];
    assert_eq!(account, &original.body["account"]["account_id"]);
    let path = format!("/operations/{}", proof["operation_id"].as_str().unwrap());
    let receipt = server.get(&path, &cookies);
    assert_eq!(receipt.body["session_matches"], true);
    assert_eq!(receipt.body["phase"], "consumed");
    assert!(receipt.cookie.is_none());
    let other = format!("{pre}; __Host-oasis7_sid={}", fixture.token);
    assert_eq!(server.get(&path, &other).body["session_matches"], false);
    assert_eq!(server.get(&path, &pre).body["session_matches"], false);
    let replay = server.post(COMPLETE, &headers(&cookies, &session), &proof);
    assert!(replay.cookie.is_none());
    assert_eq!(replay.body["phase"], "operation_committed");

    let logout = server.post("/logout", &headers(&cookies, &session), &json!({}));
    assert_eq!(logout.cookie.as_deref(), Some("__Host-oasis7_sid="));
    server.registration(false, false);
    let caps = server.get("/capabilities", &pre);
    let h = headers(&pre, &caps.body);
    let proof = sign(&key, server.post(OPTIONS, &h, &options(&key, "resume")));
    let resumed = server.post(COMPLETE, &h, &proof);
    assert_eq!(resumed.status, 200);
    assert_ne!(resumed.cookie.as_deref().unwrap(), sid);
    assert_eq!(account, &resumed.body["account"]["account_id"]);
    let mut guard = server.config.identity.lock().unwrap();
    guard
        .as_mut()
        .unwrap()
        .store
        .transaction(|tx| {
            assert!(tx.all::<PlayerBinding>("binding", None)?.is_empty());
            Ok(())
        })
        .unwrap();
}

#[test]
fn existing_sessions_require_explicit_logout_including_stale_cookies() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let caps = server.get("/capabilities", "");
    let pre = caps.cookie.unwrap();
    let key = SigningKey::from_bytes(&[53; 32]);
    let req = options(&key, "enroll");
    let original = sign(&key, server.post(OPTIONS, &headers(&pre, &caps.body), &req));
    let cookies = format!("{pre}; __Host-oasis7_sid={}", fixture.token);
    let active = server.get("/capabilities", &cookies);
    assert_eq!(
        active.body["local_identity"]["session_cookie_present"],
        true
    );
    let h = headers(&cookies, &active.body);
    for (path, p) in [(OPTIONS, &req), (COMPLETE, &original)] {
        let refused = server.post(path, &h, p);
        assert_eq!(refused.status, 409);
        assert_eq!(refused.body["error_code"], "already_authenticated");
        assert!(refused.cookie.is_none());
    }
    assert_eq!(
        server.get("/session", &cookies).body["account"]["account_id"],
        "a"
    );
    let stale = format!("{pre}; __Host-oasis7_sid={}", super::random_token());
    let caps = server.get("/capabilities", &stale);
    let h = headers(&stale, &caps.body);
    let refused = server.post(OPTIONS, &h, &req);
    assert_eq!(refused.status, 401);
    assert_eq!(refused.body["error_code"], "session_expired");
    assert!(refused.cookie.is_none());
    // Logging out a stale tab with its old CSRF token cannot clear a newer login.
    let wrong = h.replace(&stale, &cookies);
    let aborted = server.post("/logout", &wrong, &json!({}));
    assert_eq!(aborted.status, 403);
    assert!(aborted.cookie.is_none());
    let cleared = server.post("/logout", &h, &json!({}));
    assert_eq!(cleared.cookie.as_deref(), Some("__Host-oasis7_sid="));
    assert_eq!(server.get("/session", &cookies).status, 200);
}

#[test]
fn local_routes_require_pre_auth_origin_csrf_strict_json_and_limits() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let caps = server.get("/capabilities", "");
    let pre = caps.cookie.unwrap();
    let h = headers(&pre, &caps.body);
    let req = options(&SigningKey::from_bytes(&[54; 32]), "resume");
    for bad in [
        h.replace("https://localhost", "https://other.example"),
        h.replace("same-origin", "cross-site"),
        h.replace("application/json", "text/plain"),
        h.replace("X-Oasis7-CSRF:", "X-Other:"),
        h.replace(&pre, ""),
    ] {
        assert_eq!(server.post(OPTIONS, &bad, &req).status, 403);
    }
    let invalid = r#"{"intent":"enroll","intent":"resume"}"#;
    assert_eq!(server.request("POST", OPTIONS, &h, invalid).status, 400);
    let key = SigningKey::from_bytes(&[54; 32]);
    let held = server.post(OPTIONS, &h, &options(&key, "first_bind"));
    assert_eq!(held.body["error_code"], "unsupported_intent");
    {
        let mut guard = server.config.identity.lock().unwrap();
        let service = guard.as_mut().unwrap();
        let source = super::digest(&service.config.session_key, "source", "127.0.0.1");
        let now = super::now_ms();
        service
            .store
            .transaction(|tx| {
                for epoch in [now, now + 60_000] {
                    for _ in 0..60 {
                        super::service::consume_quota(
                            tx,
                            "local-login-source",
                            &source,
                            epoch,
                            60_000,
                            60,
                        )?;
                    }
                }
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(server.post(OPTIONS, &h, &req).status, 429);
}

#[test]
fn expired_challenge_keeps_a_short_lookup_window_without_extending_proof() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let caps = server.get("/capabilities", "");
    let pre = caps.cookie.unwrap();
    let h = headers(&pre, &caps.body);
    let key = SigningKey::from_bytes(&[55; 32]);
    let proof = sign(&key, server.post(OPTIONS, &h, &options(&key, "enroll")));
    let id = proof["operation_id"].as_str().unwrap();
    let now = super::now_ms();
    {
        let mut guard = server.config.identity.lock().unwrap();
        let service = guard.as_mut().unwrap();
        service
            .store
            .transaction(|tx| {
                let key = format!("ceremony:{id}");
                let mut c = tx.get::<CeremonyRecord>(&key)?.unwrap();
                c.value.expires_at = now - 1;
                tx.replace(
                    &key,
                    c.row_version,
                    "ceremony",
                    c.value.target_account_id.as_deref(),
                    Some(super::service::ceremony_storage_expiry(&c.value)),
                    &c.value,
                )
            })
            .unwrap();
        service.store.cleanup_expired(now).unwrap();
    }
    let path = format!("/operations/{id}");
    assert_eq!(server.get(&path, &pre).body["phase"], "expired");
    assert_eq!(server.get(&path, "").status, 401);
    assert_eq!(server.post(COMPLETE, &h, &proof).status, 410);
}

#[path = "local_identity_first_bind_tests.rs"]
mod first_bind;

fn preauth(server: &Server) -> (String, String) {
    let caps = server.get("/capabilities", "");
    let cookie = caps.cookie.unwrap();
    let h = headers(&cookie, &caps.body);
    (cookie, h)
}

fn recover(key: &SigningKey, original: &Value) -> Value {
    let mut body = options(key, "resume");
    body["enrollment_operation_id"] = original["operation_id"].clone();
    body
}

#[test]
fn verified_recovery_fences_all_old_attempts_and_replays_only_a_non_login_receipt() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let key = SigningKey::from_bytes(&[81; 32]);
    let (pre, h) = preauth(&server);
    let enroll = options(&key, "enroll");
    let old = sign(&key, server.post(OPTIONS, &h, &enroll));
    let other = sign(&key, server.post(OPTIONS, &h, &enroll));
    let (fresh, new_h) = preauth(&server);
    let query = sign(&key, server.post(OPTIONS, &new_h, &recover(&key, &old)));
    let path = format!("/operations/{}", query["operation_id"].as_str().unwrap());
    let expected = json!({"api_version":2,"ok":true,"phase":"enrollment_retry_available",
        "account_retained":false,"operation_id":query["operation_id"],
        "enrollment_operation_id":old["operation_id"]});
    server.registration(false, false);
    for r in [
        server.post(COMPLETE, &new_h, &query),
        server.get(&path, &fresh),
        server.post(COMPLETE, &new_h, &query),
    ] {
        assert_eq!(r.status, 200);
        assert_eq!(r.body, expected);
        assert!(r.cookie.is_none());
    }
    assert_eq!(server.get(&path, &pre).status, 401);
    assert_eq!(server.get("/session", &fresh).status, 401);
    let mut altered = query.clone();
    altered["signature"] = json!("00".repeat(64));
    assert_eq!(
        server.post(COMPLETE, &new_h, &altered).body["error_code"],
        "idempotency_conflict"
    );
    assert_eq!(server.post(OPTIONS, &new_h, &enroll).status, 403);
    server.registration(true, true);
    let retry = sign(&key, server.post(OPTIONS, &new_h, &enroll));
    let concurrent = sign(&key, server.post(OPTIONS, &h, &enroll));
    for original in [old, other] {
        assert_eq!(
            server.post(COMPLETE, &h, &original).body["error_code"],
            "state_changed"
        );
    }
    assert!(server.post(COMPLETE, &new_h, &retry).cookie.is_some());
    assert_eq!(
        server.post(COMPLETE, &h, &concurrent).body["error_code"],
        "credential_conflict"
    );
    assert_eq!(server.get(&path, &fresh).body, expected);

    // Even when GC lags, neither lookup nor signed replay may extend the window.
    {
        let mut guard = server.config.identity.lock().unwrap();
        let service = guard.as_mut().unwrap();
        service
            .store
            .transaction(|tx| {
                let key = format!("receipt:{}", query["operation_id"].as_str().unwrap());
                let mut r = tx.get::<super::model::OperationReceipt>(&key)?.unwrap();
                let expired = super::now_ms() - 1;
                r.value.result_ids = vec![r.value.result_ids[0].clone(), expired.to_string()];
                tx.replace(
                    &key,
                    r.row_version,
                    "receipt",
                    None,
                    Some(expired),
                    &r.value,
                )
            })
            .unwrap();
    }
    for denied in [
        server.get(&path, &fresh),
        server.post(COMPLETE, &new_h, &query),
    ] {
        assert_eq!(denied.status, 401);
        assert!(denied.cookie.is_none());
    }
}

#[test]
fn recovery_does_not_invalidate_later_enrollments_or_report_account_absence_on_races() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let (_, h) = preauth(&server);
    let key = SigningKey::from_bytes(&[82; 32]);
    let old = sign(&key, server.post(OPTIONS, &h, &options(&key, "enroll")));
    let opts = recover(&key, &old);
    let stale = sign(&key, server.post(OPTIONS, &h, &opts));
    let newer = sign(&key, server.post(OPTIONS, &h, &options(&key, "enroll")));
    assert_eq!(
        server.post(COMPLETE, &h, &stale).body["error_code"],
        "state_changed"
    );
    let race = sign(&key, server.post(OPTIONS, &h, &opts));
    let created = server.post(COMPLETE, &h, &newer);
    assert!(created.cookie.is_some());
    assert_eq!(server.post(COMPLETE, &h, &race).status, 401);
    let proof = sign(&key, server.post(OPTIONS, &h, &opts));
    let restored = server.post(COMPLETE, &h, &proof);
    assert!(restored.cookie.is_some());
    assert_eq!(restored.body["account"], created.body["account"]);
}

#[test]
fn ordinary_resume_bad_proofs_and_unrelated_ceremonies_never_grant_retry() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let (_, h) = preauth(&server);
    let key = SigningKey::from_bytes(&[83; 32]);
    let foreign = SigningKey::from_bytes(&[84; 32]);
    let old = sign(&key, server.post(OPTIONS, &h, &options(&key, "enroll")));
    let login = sign(&key, server.post(OPTIONS, &h, &options(&key, "resume")));
    assert_eq!(server.post(COMPLETE, &h, &login).status, 401);
    let base_recover = recover(&key, &old);
    let mut invalid = base_recover.clone();
    invalid["intent"] = json!("enroll");
    assert_eq!(server.post(OPTIONS, &h, &invalid).status, 400);
    for invalid_id in [Value::Null, json!("a".repeat(42)), json!("!".repeat(43))] {
        let mut malformed = base_recover.clone();
        malformed["enrollment_operation_id"] = invalid_id;
        assert_eq!(server.post(OPTIONS, &h, &malformed).status, 400);
    }
    for (signer, req) in [
        (&foreign, base_recover),
        (&foreign, recover(&foreign, &old)),
        (&key, recover(&key, &login)),
    ] {
        let denied = sign(signer, server.post(OPTIONS, &h, &req));
        assert_eq!(server.post(COMPLETE, &h, &denied).status, 401);
    }
    assert!(server.post(COMPLETE, &h, &old).cookie.is_some());
}

#[test]
fn explicit_recovery_checks_the_raw_index_even_when_local_login_is_disabled() {
    use super::model::{AccountRecord, CredentialLookup};
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let (_, h) = preauth(&server);
    for seed in 85..89 {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let original = sign(&key, server.post(OPTIONS, &h, &options(&key, "enroll")));
        let created = server.post(COMPLETE, &h, &original);
        assert!(created.cookie.is_some());
        let id = created.body["account"]["account_id"].as_str().unwrap();
        let lookup = super::native_key::lookup_key(&key.verifying_key().to_bytes());
        server
            .config
            .identity
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .store
            .transaction(|tx| match seed {
                85 => {
                    let k = format!("account:{id}");
                    let mut a = tx.get::<AccountRecord>(&k)?.unwrap();
                    a.value.status = "frozen".into();
                    tx.replace(&k, a.row_version, "account", Some(id), None, &a.value)
                }
                86 => {
                    let k = format!("local-only:{id}");
                    let marker = tx.get::<Value>(&k)?.unwrap();
                    tx.delete(&k, marker.row_version)
                }
                _ => {
                    let mut index = tx.get::<CredentialLookup>(&lookup)?.unwrap();
                    if seed == 87 {
                        index.value.state = "revoked".into();
                    } else {
                        index.value.scope = "foreign".into();
                    }
                    tx.replace(
                        &lookup,
                        index.row_version,
                        "lookup",
                        Some(id),
                        None,
                        &index.value,
                    )
                }
            })
            .unwrap();
        // Unknown operation simulates a collected ceremony, so the index is the only evidence.
        let missing = json!({"operation_id":super::random_token()});
        let query = sign(&key, server.post(OPTIONS, &h, &recover(&key, &missing)));
        assert_eq!(server.post(COMPLETE, &h, &query).status, 401);
    }
}

#[test]
fn recovery_after_collection_never_fences_a_new_generation_from_an_absent_snapshot() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let key = SigningKey::from_bytes(&[89; 32]);
    let (_, h) = preauth(&server);
    let old = sign(&key, server.post(OPTIONS, &h, &options(&key, "enroll")));
    server
        .config
        .identity
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .store
        .cleanup_expired(super::now_ms() + 900_000)
        .unwrap();
    let (pre, h) = preauth(&server);
    assert_eq!(
        server.get("/capabilities", &pre).body["local_identity"]["enrollment_recovery"],
        true
    );
    let check = recover(&key, &old);
    let query = sign(&key, server.post(OPTIONS, &h, &check));
    let stale = sign(&key, server.post(OPTIONS, &h, &check));
    assert_eq!(
        server.post(COMPLETE, &h, &query).body["phase"],
        "enrollment_retry_available"
    );
    let new = sign(&key, server.post(OPTIONS, &h, &options(&key, "enroll")));
    assert_eq!(
        server.post(COMPLETE, &h, &stale).body["error_code"],
        "state_changed"
    );
    assert!(server.post(COMPLETE, &h, &new).cookie.is_some());
}

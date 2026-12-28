use super::{
    IdentityConfig, IdentityService, digest,
    model::{AccountSession, CeremonyRecord, IdentityNamespace, RpConfig},
    now_ms, random_token,
    service::{PREFIX, session_key},
};
use crate::{
    DeploymentMode,
    hosted_player_session::HostedPlayerSessionIssuer,
    static_http::{StaticHttpRuntimeConfig, handle_http_connection},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer as _, SigningKey};
use openssl::{
    bn::BigNumContext,
    ec::{EcGroup, EcKey, PointConversionForm},
    hash::MessageDigest,
    nid::Nid,
    pkey::{PKey, Private},
    sha::sha256,
    sign::Signer as OpensslSigner,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, Mutex},
};

const REG_OPTIONS: &str = "/passkeys/registration/options";
const REG_COMPLETE: &str = "/passkeys/registration/complete";
const AUTH_OPTIONS: &str = "/passkeys/authentication/options";
const AUTH_COMPLETE: &str = "/passkeys/authentication/complete";

struct HttpServer {
    root: PathBuf,
    config: StaticHttpRuntimeConfig,
    issuer: Arc<Mutex<HostedPlayerSessionIssuer>>,
}

struct HttpResponse {
    status: u16,
    cookies: Vec<String>,
    body: Value,
}

impl HttpResponse {
    fn cookie_pair(&self, name: &str) -> Option<String> {
        self.cookies.iter().find_map(|raw| {
            let pair = raw.split_once(';')?.0;
            let (k, _) = pair.split_once('=')?;
            (k == name).then(|| pair.to_owned())
        })
    }

    fn clears_sid(&self) -> bool {
        self.cookies
            .iter()
            .any(|raw| raw.starts_with("__Host-oasis7_sid=;") && raw.contains("Max-Age=0"))
    }
}

impl HttpServer {
    fn from_config(identity_config: IdentityConfig) -> Self {
        let root = identity_config.sqlite_path.parent().unwrap().to_owned();
        let issuer_path = root.join("issuer.json");
        let service = IdentityService::new(identity_config).unwrap();
        let config = StaticHttpRuntimeConfig::new(
            DeploymentMode::TrustedLocalOnly,
            "127.0.0.1:0",
            "127.0.0.1:5011",
        )
        .unwrap();
        *config.identity.lock().unwrap() = Some(service);
        let issuer = HostedPlayerSessionIssuer::with_ledger_path(issuer_path).unwrap();
        Self {
            root,
            config,
            issuer: Arc::new(Mutex::new(issuer)),
        }
    }

    fn redeploy(&self, identity_config: IdentityConfig) {
        // Drop existing service handle first so SQLite WAL locks release cleanly before reopen.
        *self.config.identity.lock().unwrap() = None;
        let next = IdentityService::new(identity_config).unwrap();
        *self.config.identity.lock().unwrap() = Some(next);
    }

    fn rotate_session_key(&self, next_secret: [u8; 32]) {
        let mut guard = self.config.identity.lock().unwrap();
        guard.as_mut().unwrap().config.session_key = next_secret;
    }

    fn set_registration(&self, global: bool, local: bool) {
        let mut guard = self.config.identity.lock().unwrap();
        let service = guard.as_mut().unwrap();
        service.config.registration_enabled = global;
        service.local_registration_enabled = local;
    }

    fn request(&self, method: &str, path: &str, headers: &str, body: &str) -> HttpResponse {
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
        let cookies = head
            .lines()
            .filter_map(|line| line.strip_prefix("Set-Cookie: "))
            .map(|cookie| {
                assert!(cookie.contains("Secure; HttpOnly; Path=/; SameSite=Lax"));
                cookie.to_owned()
            })
            .collect();
        HttpResponse {
            status: head.split_whitespace().nth(1).unwrap().parse().unwrap(),
            cookies,
            body: serde_json::from_str(body).unwrap(),
        }
    }

    fn get(&self, path: &str, cookies: &str) -> HttpResponse {
        let header = if cookies.is_empty() {
            String::new()
        } else {
            format!("Cookie: {cookies}\r\n")
        };
        self.request("GET", path, &header, "")
    }

    fn post(&self, path: &str, headers: &str, payload: &Value) -> HttpResponse {
        self.request("POST", path, headers, &payload.to_string())
    }
}

fn base_identity_config(
    sqlite_path: PathBuf,
    runtime_live_bind: &str,
    session_secret: [u8; 32],
    epoch: u64,
) -> IdentityConfig {
    IdentityConfig {
        namespace: IdentityNamespace {
            identity_service_id: "hosted-identity-11254".into(),
            environment_id: "isolated-test".into(),
        },
        rp: RpConfig {
            rp_id: "localhost".into(),
            allowed_origins: vec!["https://localhost".into()],
            version: 1,
            identity_instance_epoch: epoch,
        },
        sqlite_path,
        registration_enabled: true,
        machine_registration_enabled: false,
        session_key: session_secret,
        world_scope: "world-11254".into(),
        runtime_live_bind: runtime_live_bind.into(),
        tablestore: None,
        trusted_proxy_loopback: false,
    }
}

fn write_headers(cookies: &str, csrf: &str) -> String {
    let cookie_line = if cookies.is_empty() {
        String::new()
    } else {
        format!("Cookie: {cookies}\r\n")
    };
    format!(
        "Origin: https://localhost\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\nX-Oasis7-CSRF: {csrf}\r\n{cookie_line}"
    )
}

struct VirtualPasskey {
    credential_id: [u8; 16],
    user_handle_b64: String,
    key: PKey<Private>,
    counter: u32,
}

impl VirtualPasskey {
    fn generate(credential_id: [u8; 16], options_reply: &Value) -> (Self, Value) {
        let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
        let ec_key = EcKey::generate(&group).unwrap();
        let point = ec_key
            .public_key()
            .to_bytes(
                &group,
                PointConversionForm::UNCOMPRESSED,
                &mut BigNumContext::new().unwrap(),
            )
            .unwrap();
        let key = PKey::from_ec_key(ec_key).unwrap();
        let mut auth = sha256(b"localhost").to_vec();
        auth.push(0x45); // UP | UV | AT
        auth.extend_from_slice(&1u32.to_be_bytes());
        auth.extend_from_slice(&[0; 16]); // AAGUID
        auth.extend_from_slice(&[0, 16]);
        auth.extend_from_slice(&credential_id);
        auth.extend(hex::decode("a5010203262001215820").unwrap());
        auth.extend_from_slice(&point[1..33]);
        auth.extend_from_slice(&[0x22, 0x58, 0x20]);
        auth.extend_from_slice(&point[33..]);
        let mut attestation = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
        attestation.push(u8::try_from(auth.len()).unwrap());
        attestation.extend(auth);
        let client = json!({
            "type": "webauthn.create",
            "origin": "https://localhost",
            "challenge": options_reply["options"]["publicKey"]["challenge"],
            "crossOrigin": false,
        });
        let raw = URL_SAFE_NO_PAD.encode(credential_id);
        let user_handle_b64 = options_reply["options"]["publicKey"]["user"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let payload = json!({
            "ceremony_id": options_reply["ceremony_id"],
            "operation_id": options_reply["operation_id"],
            "response": {
                "id": raw,
                "rawId": raw,
                "type": "public-key",
                "extensions": {},
                "response": {
                    "clientDataJSON": URL_SAFE_NO_PAD.encode(client.to_string()),
                    "attestationObject": URL_SAFE_NO_PAD.encode(attestation),
                }
            }
        });
        (
            Self {
                credential_id,
                user_handle_b64,
                key,
                counter: 1,
            },
            payload,
        )
    }

    fn sign_assertion(&mut self, options_reply: &Value) -> Value {
        self.counter += 1;
        let mut auth_data = sha256(b"localhost").to_vec();
        auth_data.push(0x05); // UP | UV
        auth_data.extend_from_slice(&self.counter.to_be_bytes());
        let client = json!({
            "type": "webauthn.get",
            "origin": "https://localhost",
            "challenge": options_reply["options"]["publicKey"]["challenge"],
            "crossOrigin": false,
        });
        let client_bytes = client.to_string().into_bytes();
        let client_hash = sha256(&client_bytes);
        let mut signed = auth_data.clone();
        signed.extend_from_slice(&client_hash);
        let mut signer = OpensslSigner::new(MessageDigest::sha256(), &self.key).unwrap();
        signer.update(&signed).unwrap();
        let signature = signer.sign_to_vec().unwrap();
        let raw = URL_SAFE_NO_PAD.encode(self.credential_id);
        json!({
            "ceremony_id": options_reply["ceremony_id"],
            "operation_id": options_reply["operation_id"],
            "response": {
                "id": raw,
                "rawId": raw,
                "type": "public-key",
                "extensions": {},
                "response": {
                    "authenticatorData": URL_SAFE_NO_PAD.encode(auth_data),
                    "clientDataJSON": URL_SAFE_NO_PAD.encode(client_bytes),
                    "signature": URL_SAFE_NO_PAD.encode(signature),
                    "userHandle": self.user_handle_b64,
                }
            }
        })
    }
}

fn register_passkey_account(
    server: &HttpServer,
    pre_cookie: &str,
    cred_id: [u8; 16],
) -> (VirtualPasskey, String, String) {
    let caps = server.get("/capabilities", pre_cookie);
    assert_eq!(caps.status, 200);
    assert_eq!(caps.body["local_identity"]["session_cookie_present"], false);
    let csrf = caps.body["csrf_token"].as_str().unwrap();
    let started = server.post(
        REG_OPTIONS,
        &write_headers(pre_cookie, csrf),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(started.status, 200);
    let (passkey, complete_payload) = VirtualPasskey::generate(cred_id, &started.body);
    let finished = server.post(
        REG_COMPLETE,
        &write_headers(pre_cookie, csrf),
        &complete_payload,
    );
    assert_eq!(finished.status, 200);
    let sid_pair = finished.cookie_pair("__Host-oasis7_sid").unwrap();
    let account_id = finished.body["account"]["account_id"]
        .as_str()
        .unwrap()
        .to_owned();
    (passkey, format!("{pre_cookie}; {sid_pair}"), account_id)
}

fn sign_native_challenge(key: &SigningKey, started: &Value) -> Value {
    let bytes = URL_SAFE_NO_PAD
        .decode(started["options"]["signed_bytes"].as_str().unwrap())
        .unwrap();
    let sig = key.sign(&bytes);
    json!({
        "ceremony_id": started["ceremony_id"],
        "operation_id": started["operation_id"],
        "signature": URL_SAFE_NO_PAD.encode(sig.to_bytes()),
    })
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oasis7-11254-{tag}-{}", random_token()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn count_ceremonies(server: &HttpServer) -> usize {
    let mut guard = server.config.identity.lock().unwrap();
    guard
        .as_mut()
        .unwrap()
        .store
        .transaction(|tx| Ok(tx.all::<CeremonyRecord>("ceremony", None)?.len()))
        .unwrap()
}

#[test]
fn anonymous_passkey_registration_respects_open_and_closed_switch_without_stale_prompt() {
    let dir = temp_dir("anon");
    let server = HttpServer::from_config(base_identity_config(
        dir.join("identity.sqlite"),
        "127.0.0.1:9",
        [11; 32],
        1,
    ));
    let caps = server.get("/capabilities", "");
    assert_eq!(caps.status, 200);
    assert_eq!(caps.body["local_identity"]["session_cookie_present"], false);
    let pre = caps.cookie_pair("__Host-oasis7_pre").unwrap();
    let anon_session = server.get("/session", &pre);
    assert_eq!(anon_session.status, 401);
    assert_eq!(anon_session.body["error_code"], "session_expired");

    // Closed registration rejects anonymous new_account without touching cookies.
    server.set_registration(false, false);
    let closed_caps = server.get("/capabilities", &pre);
    let closed = server.post(
        REG_OPTIONS,
        &write_headers(&pre, closed_caps.body["csrf_token"].as_str().unwrap()),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(closed.status, 403);
    assert_eq!(closed.body["error_code"], "registration_closed");
    assert!(closed.cookies.is_empty());

    // Open registration issues challenge and registers cleanly.
    server.set_registration(true, false);
    let (_passkey, authed_cookies, account_id) = register_passkey_account(&server, &pre, [1; 16]);
    let session = server.get("/session", &authed_cookies);
    assert_eq!(session.status, 200);
    assert_eq!(session.body["account"]["account_id"], account_id);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn valid_session_blocks_new_account_options_and_complete_without_mutating_session_or_bind_flows() {
    let dir = temp_dir("valid-sid");
    let server = HttpServer::from_config(base_identity_config(
        dir.join("identity.sqlite"),
        "127.0.0.1:9",
        [22; 32],
        1,
    ));
    server.set_registration(true, true);
    let initial = server.get("/capabilities", "");
    let pre = initial.cookie_pair("__Host-oasis7_pre").unwrap();

    // Tab A prepares an anonymous registration ceremony BEFORE Tab B signs in.
    let anon_started = server.post(
        REG_OPTIONS,
        &write_headers(&pre, initial.body["csrf_token"].as_str().unwrap()),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(anon_started.status, 200);
    let (_pending_pk, anon_complete_payload) =
        VirtualPasskey::generate([2; 16], &anon_started.body);

    // Tab B registers / signs in, establishing a valid __Host-oasis7_sid in the shared browser jar.
    let (mut tab_b_pk, active_cookies, active_account_id) =
        register_passkey_account(&server, &pre, [3; 16]);
    let ceremonies_before = count_ceremonies(&server);

    let active_caps = server.get("/capabilities", &active_cookies);
    assert_eq!(
        active_caps.body["local_identity"]["session_cookie_present"],
        true
    );
    let active_csrf = active_caps.body["csrf_token"].as_str().unwrap();

    // 1. Valid SID + new_account options -> 409 already_authenticated, zero new ceremony, session intact.
    let refused_opts = server.post(
        REG_OPTIONS,
        &write_headers(&active_cookies, active_csrf),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(refused_opts.status, 409);
    assert_eq!(refused_opts.body["error_code"], "already_authenticated");
    assert!(refused_opts.cookies.is_empty());
    assert_eq!(count_ceremonies(&server), ceremonies_before);

    // 2. Valid SID + late new_account complete from Tab A -> 409 already_authenticated, active session never overwritten.
    let refused_complete = server.post(
        REG_COMPLETE,
        &write_headers(&active_cookies, active_csrf),
        &anon_complete_payload,
    );
    assert_eq!(refused_complete.status, 409);
    assert_eq!(refused_complete.body["error_code"], "already_authenticated");
    assert!(refused_complete.cookies.is_empty());
    assert_eq!(
        server.get("/session", &active_cookies).body["account"]["account_id"],
        active_account_id
    );

    // 3. Authenticated backup passkey bind (intent == "bind") still works under step-up action rules.
    let action = server.post(
        "/actions",
        &write_headers(&active_cookies, active_csrf),
        &json!({"action_type": "bind"}),
    );
    assert_eq!(action.status, 200);
    let action_id = action.body["action_id"].as_str().unwrap();
    let reauth_opts = server.post(
        &format!("/actions/{action_id}/reauth/options"),
        &write_headers(&active_cookies, active_csrf),
        &json!({}),
    );
    assert_eq!(reauth_opts.status, 200);
    let reauth_assertion = tab_b_pk.sign_assertion(&reauth_opts.body);
    let reauth_done = server.post(
        &format!("/actions/{action_id}/reauth/complete"),
        &write_headers(&active_cookies, active_csrf),
        &reauth_assertion,
    );
    assert_eq!(reauth_done.status, 200);
    let bind_opts = server.post(
        REG_OPTIONS,
        &write_headers(&active_cookies, active_csrf),
        &json!({"intent": "bind", "action_id": action_id}),
    );
    assert_eq!(bind_opts.status, 200);
    let (_backup_pk, bind_complete) = VirtualPasskey::generate([4; 16], &bind_opts.body);
    let bound = server.post(
        REG_COMPLETE,
        &write_headers(&active_cookies, active_csrf),
        &bind_complete,
    );
    assert_eq!(bound.status, 200);
    assert!(bound.cookies.is_empty());
    assert_eq!(
        server.get("/credentials", &active_cookies).body["credentials"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 4. Browser-local account first_bind (intent == "first_bind") still works under its authorization rules.
    let local_caps = server.get("/capabilities", "");
    let local_pre = local_caps.cookie_pair("__Host-oasis7_pre").unwrap();
    let local_csrf = local_caps.body["csrf_token"].as_str().unwrap();
    let local_key = SigningKey::from_bytes(&[71; 32]);
    let local_started = server.post(
        "/local-identity/options",
        &write_headers(&local_pre, local_csrf),
        &json!({"intent": "enroll", "public_key": hex::encode(local_key.verifying_key().to_bytes())}),
    );
    assert_eq!(local_started.status, 200);
    let c = &local_started.body["challenge"];
    let local_msg = serde_json::to_vec(&json!([
        "oasis7.local-identity.v1",
        c["intent"],
        c["origin"],
        c["namespace"],
        c["public_key"],
        c["operation_id"],
        c["nonce"]
    ]))
    .unwrap();
    let local_done = server.post(
        "/local-identity/complete",
        &write_headers(&local_pre, local_csrf),
        &json!({
            "operation_id": c["operation_id"],
            "signature": hex::encode(local_key.sign(&local_msg).to_bytes()),
        }),
    );
    assert_eq!(local_done.status, 200);
    let local_cookies = format!(
        "{local_pre}; {}",
        local_done.cookie_pair("__Host-oasis7_sid").unwrap()
    );
    let local_session_caps = server.get("/capabilities", &local_cookies);
    let local_session_csrf = local_session_caps.body["csrf_token"].as_str().unwrap();
    let fb_action = server.post(
        "/actions",
        &write_headers(&local_cookies, local_session_csrf),
        &json!({"action_type": "first_bind"}),
    );
    assert_eq!(fb_action.status, 200);
    let fb_id = fb_action.body["action_id"].as_str().unwrap();
    let fb_local_opts = server.post(
        "/local-identity/options",
        &write_headers(&local_cookies, local_session_csrf),
        &json!({
            "intent": "first_bind",
            "action_id": fb_id,
            "public_key": hex::encode(local_key.verifying_key().to_bytes()),
        }),
    );
    assert_eq!(fb_local_opts.status, 200);
    let fbc = &fb_local_opts.body["challenge"];
    let fb_msg = serde_json::to_vec(&json!([
        "oasis7.local-identity.v1",
        fbc["intent"],
        fbc["origin"],
        fbc["namespace"],
        fbc["public_key"],
        fbc["operation_id"],
        fbc["nonce"]
    ]))
    .unwrap();
    let fb_auth = server.post(
        "/local-identity/complete",
        &write_headers(&local_cookies, local_session_csrf),
        &json!({
            "operation_id": fbc["operation_id"],
            "signature": hex::encode(local_key.sign(&fb_msg).to_bytes()),
        }),
    );
    assert_eq!(fb_auth.status, 200);
    let fb_reg_opts = server.post(
        REG_OPTIONS,
        &write_headers(&local_cookies, local_session_csrf),
        &json!({"intent": "first_bind", "action_id": fb_id}),
    );
    assert_eq!(fb_reg_opts.status, 200);

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn all_stale_session_variants_return_401_session_expired_and_recover_after_explicit_logout() {
    #[derive(Clone, Copy, Debug)]
    enum Variant {
        MissingRecord,
        Revoked,
        AbsoluteExpired,
        IdleExpired,
        EpochChanged,
        SessionKeyRotated,
        MalformedCookie,
    }

    for (idx, variant) in [
        Variant::MissingRecord,
        Variant::Revoked,
        Variant::AbsoluteExpired,
        Variant::IdleExpired,
        Variant::EpochChanged,
        Variant::SessionKeyRotated,
        Variant::MalformedCookie,
    ]
    .into_iter()
    .enumerate()
    {
        let dir = temp_dir(&format!("stale-{idx}"));
        let sqlite_path = dir.join("identity.sqlite");
        let secret = [33; 32];
        let server = HttpServer::from_config(base_identity_config(
            sqlite_path.clone(),
            "127.0.0.1:9",
            secret,
            1,
        ));
        let initial = server.get("/capabilities", "");
        let pre = initial.cookie_pair("__Host-oasis7_pre").unwrap();
        let seed_byte = u8::try_from(20 + idx).unwrap();
        let (_pk, mut browser_cookies, _old_account) =
            register_passkey_account(&server, &pre, [seed_byte; 16]);
        let sid_token = browser_cookies
            .split("__Host-oasis7_sid=")
            .nth(1)
            .unwrap()
            .to_owned();
        let skey = session_key(&secret, &sid_token);

        match variant {
            Variant::MissingRecord => {
                let mut guard = server.config.identity.lock().unwrap();
                guard
                    .as_mut()
                    .unwrap()
                    .store
                    .transaction(|tx| {
                        let row = tx.get::<AccountSession>(&skey)?.unwrap();
                        tx.delete(&skey, row.row_version)
                    })
                    .unwrap();
            }
            Variant::Revoked => {
                let mut guard = server.config.identity.lock().unwrap();
                guard
                    .as_mut()
                    .unwrap()
                    .store
                    .transaction(|tx| {
                        let mut row = tx.get::<AccountSession>(&skey)?.unwrap();
                        row.value.revoked_at = Some(now_ms());
                        tx.replace(
                            &skey,
                            row.row_version,
                            "session",
                            Some(&row.value.account_id),
                            Some(row.value.expires_at),
                            &row.value,
                        )
                    })
                    .unwrap();
            }
            Variant::AbsoluteExpired => {
                let mut guard = server.config.identity.lock().unwrap();
                guard
                    .as_mut()
                    .unwrap()
                    .store
                    .transaction(|tx| {
                        let mut row = tx.get::<AccountSession>(&skey)?.unwrap();
                        row.value.expires_at = now_ms().saturating_sub(1);
                        tx.replace(
                            &skey,
                            row.row_version,
                            "session",
                            Some(&row.value.account_id),
                            Some(row.value.expires_at),
                            &row.value,
                        )
                    })
                    .unwrap();
            }
            Variant::IdleExpired => {
                let mut guard = server.config.identity.lock().unwrap();
                guard
                    .as_mut()
                    .unwrap()
                    .store
                    .transaction(|tx| {
                        let mut row = tx.get::<AccountSession>(&skey)?.unwrap();
                        row.value.idle_expires_at = now_ms().saturating_sub(1);
                        tx.replace(
                            &skey,
                            row.row_version,
                            "session",
                            Some(&row.value.account_id),
                            Some(row.value.expires_at),
                            &row.value,
                        )
                    })
                    .unwrap();
            }
            Variant::EpochChanged => {
                let mut guard = server.config.identity.lock().unwrap();
                guard.as_mut().unwrap().config.rp.identity_instance_epoch = 2;
            }
            Variant::SessionKeyRotated => {
                server.redeploy(base_identity_config(
                    sqlite_path.clone(),
                    "127.0.0.1:9",
                    secret,
                    1,
                ));
                server.rotate_session_key([44; 32]);
            }
            Variant::MalformedCookie => {
                browser_cookies = format!("{pre}; __Host-oasis7_sid=malformed-short-cookie");
            }
        }

        let ceremonies_before = count_ceremonies(&server);
        let stale_caps = server.get("/capabilities", &browser_cookies);
        assert_eq!(stale_caps.status, 200, "{variant:?}");
        assert_eq!(
            stale_caps.body["local_identity"]["session_cookie_present"], true,
            "{variant:?}"
        );
        let stale_csrf = stale_caps.body["csrf_token"].as_str().unwrap();

        let session_reply = server.get("/session", &browser_cookies);
        assert_eq!(session_reply.status, 401, "{variant:?}");
        assert_eq!(
            session_reply.body["error_code"], "session_expired",
            "{variant:?}"
        );
        assert!(session_reply.cookies.is_empty(), "{variant:?}");

        // Registration with residual invalid SID returns 401 session_expired (never 409, never 200, never Set-Cookie).
        let reg_attempt = server.post(
            REG_OPTIONS,
            &write_headers(&browser_cookies, stale_csrf),
            &json!({"intent": "new_account"}),
        );
        assert_eq!(reg_attempt.status, 401, "{variant:?}");
        assert_eq!(
            reg_attempt.body["error_code"], "session_expired",
            "{variant:?}"
        );
        assert!(reg_attempt.cookies.is_empty(), "{variant:?}");
        assert_eq!(count_ceremonies(&server), ceremonies_before, "{variant:?}");

        // Explicit /logout clears __Host-oasis7_sid, after which fresh capabilities + registration succeed.
        let cleared = server.post(
            "/logout",
            &write_headers(&browser_cookies, stale_csrf),
            &json!({}),
        );
        assert_eq!(cleared.status, 200, "{variant:?}");
        assert!(cleared.clears_sid(), "{variant:?}");

        let (_new_pk, recovered_cookies, new_account_id) =
            register_passkey_account(&server, &pre, [u8::try_from(80 + idx).unwrap(); 16]);
        let recovered_session = server.get("/session", &recovered_cookies);
        assert_eq!(recovered_session.status, 200, "{variant:?}");
        assert_eq!(
            recovered_session.body["account"]["account_id"], new_account_id,
            "{variant:?}"
        );

        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn store_fault_origin_csrf_and_multitab_logout_race_protect_cookies_and_active_sessions() {
    let dir = temp_dir("faults-and-multitab");
    let sqlite_path = dir.join("identity.sqlite");
    let server = HttpServer::from_config(base_identity_config(
        sqlite_path.clone(),
        "127.0.0.1:9",
        [55; 32],
        1,
    ));
    let initial = server.get("/capabilities", "");
    let pre = initial.cookie_pair("__Host-oasis7_pre").unwrap();
    let (_pk, active_cookies, active_account_id) =
        register_passkey_account(&server, &pre, [91; 16]);

    let active_caps = server.get("/capabilities", &active_cookies);
    let active_csrf = active_caps.body["csrf_token"].as_str().unwrap();

    // 1. Wrong Origin and expired/wrong CSRF reject registration without clearing cookies.
    let bad_origin = write_headers(&active_cookies, active_csrf)
        .replace("https://localhost", "https://attacker.example");
    let origin_refused = server.post(REG_OPTIONS, &bad_origin, &json!({"intent": "new_account"}));
    assert_eq!(origin_refused.status, 403);
    assert_eq!(origin_refused.body["error_code"], "origin_rejected");
    assert!(origin_refused.cookies.is_empty());

    let csrf_refused = server.post(
        REG_OPTIONS,
        &write_headers(&active_cookies, "expired-or-wrong-csrf"),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(csrf_refused.status, 403);
    assert_eq!(csrf_refused.body["error_code"], "csrf_failed");
    assert!(csrf_refused.cookies.is_empty());

    // 2. Multi-tab stale logout race: Tab A captured stale_csrf for a stale SID, then Tab B signed in
    // replacing the browser cookie with active_cookies. Tab A's /logout carrying stale_csrf MUST fail 403
    // without clearing active_cookies or revoking Tab B's session.
    let stale_sid = random_token();
    let stale_csrf = digest(&[55; 32], "csrf", &stale_sid);
    let multitab_logout = server.post(
        "/logout",
        &write_headers(&active_cookies, &stale_csrf),
        &json!({}),
    );
    assert_eq!(multitab_logout.status, 403);
    assert_eq!(multitab_logout.body["error_code"], "csrf_failed");
    assert!(multitab_logout.cookies.is_empty());
    assert_eq!(
        server.get("/session", &active_cookies).body["account"]["account_id"],
        active_account_id
    );

    // 3. Storage fault (identity_records temporarily unavailable -> 503 identity_store_unavailable):
    // must not downgrade to anonymous registration and must not clear cookies.
    let fault_conn = rusqlite::Connection::open(&sqlite_path).unwrap();
    fault_conn
        .execute_batch("ALTER TABLE identity_records RENAME TO identity_records_offline;")
        .unwrap();

    let store_fault_with_sid = server.post(
        REG_OPTIONS,
        &write_headers(&active_cookies, active_csrf),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(store_fault_with_sid.status, 503);
    assert_eq!(
        store_fault_with_sid.body["error_code"],
        "identity_store_unavailable"
    );
    assert!(store_fault_with_sid.cookies.is_empty());

    let anon_caps = server.get("/capabilities", &pre);
    let store_fault_anon = server.post(
        REG_OPTIONS,
        &write_headers(&pre, anon_caps.body["csrf_token"].as_str().unwrap()),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(store_fault_anon.status, 503);
    assert_eq!(
        store_fault_anon.body["error_code"],
        "identity_store_unavailable"
    );
    assert!(store_fault_anon.cookies.is_empty());

    fault_conn
        .execute_batch("ALTER TABLE identity_records_offline RENAME TO identity_records;")
        .unwrap();
    drop(fault_conn);

    // Once storage recovers, original session is still valid!
    let restored = server.get("/session", &active_cookies);
    assert_eq!(restored.status, 200);
    assert_eq!(restored.body["account"]["account_id"], active_account_id);

    std::fs::remove_dir_all(dir).unwrap();
}

#[path = "passkey_stale_session_redeploy_tests.rs"]
mod redeploy;

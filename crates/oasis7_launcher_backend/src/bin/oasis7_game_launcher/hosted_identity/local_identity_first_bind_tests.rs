use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openssl::{
    bn::BigNumContext,
    ec::{EcGroup, EcKey, PointConversionForm},
    nid::Nid,
    sha::sha256,
};

const REGISTER: &str = "/passkeys/registration/options";
const FINISH: &str = "/passkeys/registration/complete";

fn login(server: &Server, pre: &str, key: &SigningKey, intent: &str) -> String {
    let h = headers(pre, &server.get("/capabilities", pre).body);
    let proof = sign(key, server.post(OPTIONS, &h, &options(key, intent)));
    let reply = server.post(COMPLETE, &h, &proof);
    assert_eq!(reply.status, 200);
    format!("{pre}; {}", reply.cookie.unwrap())
}

fn start(server: &Server, h: &str, key: &SigningKey) -> (Value, Value) {
    let action = server.post("/actions", h, &json!({"action_type":"first_bind"}));
    assert_eq!(action.status, 200);
    let mut req = options(key, "first_bind");
    req["action_id"] = action.body["action_id"].clone();
    let binding = json!({"action_id":req["action_id"],"intent":"first_bind"});
    assert_eq!(server.post(REGISTER, h, &binding).status, 403);
    let proof = sign(key, server.post(OPTIONS, h, &req));
    (binding, proof)
}

fn authorize(server: &Server, h: &str, key: &SigningKey) -> Value {
    let (binding, proof) = start(server, h, key);
    let reply = server.post(COMPLETE, h, &proof);
    assert_eq!(reply.body["phase"], "first_bind_authorized");
    assert_eq!(reply.body["action_id"], binding["action_id"]);
    assert!(reply.cookie.is_none());
    let replay = server.post(COMPLETE, h, &proof);
    assert_eq!(replay.body["phase"], "operation_committed");
    assert!(replay.cookie.is_none());
    let registration = server.post(REGISTER, h, &binding);
    assert_eq!(registration.status, 200);
    assert_eq!(server.post(REGISTER, h, &binding).status, 403);
    registration.body
}

// Localhost-only WebAuthn test vector. An ephemeral ES256 public key and a
// CBOR 'none' attestation exercise the production registration verifier.
fn registration(r: &Value, id: [u8; 16]) -> Value {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = EcKey::generate(&group).unwrap();
    let point = key
        .public_key()
        .to_bytes(
            &group,
            PointConversionForm::UNCOMPRESSED,
            &mut BigNumContext::new().unwrap(),
        )
        .unwrap();
    let mut auth = sha256(b"localhost").to_vec();
    auth.push(0x45); // UP, UV, AT.
    auth.extend_from_slice(&[0; 20]); // counter, AAGUID
    auth.extend_from_slice(&[0, 16]);
    auth.extend_from_slice(&id);
    // COSE EC2 key: ES256, P-256, x, y.
    auth.extend(hex::decode("a5010203262001215820").unwrap());
    auth.extend_from_slice(&point[1..33]);
    auth.extend_from_slice(&[0x22, 0x58, 0x20]);
    auth.extend_from_slice(&point[33..]);
    let mut attestation = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
    attestation.push(u8::try_from(auth.len()).unwrap());
    attestation.extend(auth);
    let client = json!({"type":"webauthn.create","origin":"https://localhost",
        "challenge":r["options"]["publicKey"]["challenge"],"crossOrigin":false});
    let raw = URL_SAFE_NO_PAD.encode(id);
    json!({"ceremony_id":r["ceremony_id"],"operation_id":r["operation_id"],
        "response":{"id":raw,"rawId":raw,"type":"public-key","extensions":{},"response":{
            "clientDataJSON":URL_SAFE_NO_PAD.encode(client.to_string()),
            "attestationObject":URL_SAFE_NO_PAD.encode(attestation)}}})
}

#[test]
fn protection_rotates_only_the_current_sid_and_does_not_change_the_player() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let caps = server.get("/capabilities", "");
    assert_eq!(caps.body["local_identity"]["first_bind_available"], true);
    let pre = caps.cookie.unwrap();
    let key = SigningKey::from_bytes(&[62; 32]);
    let original = login(&server, &pre, &key, "enroll");
    server.registration(false, false);
    let peer = login(&server, &pre, &key, "resume");
    let before = server.get("/session", &original).body;
    assert_eq!(before["account"]["protection"], "local_only");
    let h = headers(&original, &before);
    let account = before["account"]["account_id"].as_str().unwrap();
    let binding = PlayerBinding {
        account_id: account.into(),
        world_identity_scope: "w".into(),
        player_id: "p1".into(),
        source: "test".into(),
        binding_version: 1,
    };
    let session = |cookie: &str| {
        let mut lock = server.config.identity.lock().unwrap();
        lock.as_mut()
            .unwrap()
            .session(
                cookie.split("__Host-oasis7_sid=").nth(1),
                super::super::now_ms(),
            )
            .unwrap()
    };
    let (a, s) = session(&original);
    server
        .config
        .identity
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .store
        .transaction(|tx| tx.create("binding:w:p1", "binding", Some(account), None, &binding))
        .unwrap();
    let begin = authorize(&server, &h, &key);
    let contest = authorize(&server, &h, &key);
    assert_eq!(
        begin["options"]["publicKey"]["user"]["id"],
        URL_SAFE_NO_PAD.encode(&a.user_handle)
    );
    let submitted = registration(&begin, [1; 16]);
    let response = server.post(FINISH, &h, &submitted);
    assert_eq!(
        response.body["phase"], "account_protected",
        "{}",
        response.body
    );
    let current = format!("{pre}; {}", response.cookie.unwrap());
    let after = server.get("/session", &current).body;
    assert_eq!(after["account"]["protection"], "protected");
    assert_eq!(after["account"]["account_id"], account);
    assert_eq!(after["authentication"]["method"], "browser_local");
    assert_eq!(server.get("/session", &original).status, 401);
    assert_eq!(server.get("/session", &peer).status, 401);
    let (now, rotated) = session(&current);
    assert_eq!(now.user_handle, a.user_handle);
    assert_eq!(now.policy_version, a.policy_version + 1);
    assert_eq!(rotated.session_id, s.session_id);
    assert_eq!(rotated.origin_credential_id, s.origin_credential_id);
    assert_eq!(
        rotated.origin_credential_version,
        s.origin_credential_version
    );
    assert_eq!(rotated.expires_at, s.expires_at);
    assert_eq!(rotated.idle_expires_at, s.idle_expires_at);
    assert_eq!(rotated.auth_time, s.auth_time);
    let h = headers(&current, &after);
    let replay = server.post(FINISH, &h, &submitted);
    assert_eq!(replay.body["phase"], "operation_committed");
    assert!(replay.cookie.is_none());
    let status = server.get(
        &format!("/operations/{}", begin["operation_id"].as_str().unwrap()),
        &current,
    );
    assert_eq!(status.body["session_matches"], true);
    assert_eq!(
        server
            .post(FINISH, &h, &registration(&contest, [2; 16]))
            .status,
        403
    );
    assert_eq!(
        server
            .post("/actions", &h, &json!({"action_type":"first_bind"}))
            .status,
        403
    );
    let h = headers(&pre, &caps.body);
    let denied = sign(&key, server.post(OPTIONS, &h, &options(&key, "resume")));
    assert_eq!(server.post(COMPLETE, &h, &denied).status, 401);
    server
        .config
        .identity
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .store
        .transaction(|tx| {
            let players = tx.all::<PlayerBinding>("binding", Some(account))?;
            assert_eq!(players.len(), 1);
            assert_eq!(players[0].1.value.player_id, "p1");
            assert_eq!(super::super::service::active_keys(tx, account)?.len(), 1);
            Ok(())
        })
        .unwrap();
}

#[test]
fn first_binding_requires_the_specific_action_account_proof_and_session() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let pre = server.get("/capabilities", "").cookie.unwrap();
    let legacy = format!("{pre}; __Host-oasis7_sid={}", fixture.token);
    let h = headers(&legacy, &server.get("/session", &legacy).body);
    let action = json!({"action_type":"first_bind"});
    assert_eq!(server.post("/actions", &h, &action).status, 403);
    let key = SigningKey::from_bytes(&[63; 32]);
    let original = login(&server, &pre, &key, "enroll");
    let peer = login(&server, &pre, &key, "resume");
    let with_recovery = format!(
        "{original}; __Host-oasis7_recovery={}",
        super::super::random_token()
    );
    let h = headers(&with_recovery, &server.get("/session", &original).body);
    let (binding, proof) = start(&server, &h, &key);
    let aid = binding["action_id"].as_str().unwrap();
    let other = headers(&peer, &server.get("/session", &peer).body);
    assert_eq!(server.post(COMPLETE, &other, &proof).status, 403);
    let mut bad = proof.clone();
    bad["signature"] = json!("00".repeat(64));
    assert_eq!(server.post(COMPLETE, &h, &bad).status, 401);
    assert_eq!(server.post(REGISTER, &h, &binding).status, 403);
    let ordinary = json!({"intent":"bind","action_id":aid});
    assert_eq!(server.post(COMPLETE, &h, &proof).status, 200);
    assert_eq!(server.post(REGISTER, &h, &ordinary).status, 403);
    assert_eq!(
        server
            .post(&format!("/actions/{aid}/reauth/options"), &h, &json!({}))
            .status,
        403
    );
    assert_eq!(server.post(REGISTER, &other, &binding).status, 403);
    let registration_options = server.post(REGISTER, &h, &binding);
    assert_eq!(registration_options.status, 200);
    let id = registration_options.body["operation_id"].as_str().unwrap();
    let mut invalid = registration(&registration_options.body, [3; 16]);
    invalid["response"]["response"]["clientDataJSON"] = json!("invalid");
    assert_eq!(server.post(FINISH, &h, &invalid).status, 401);
    assert_eq!(
        server
            .post(&format!("/ceremonies/{id}/cancel"), &h, &json!({}))
            .body["phase"],
        "cancelled"
    );
    assert_eq!(
        server
            .post(
                FINISH,
                &h,
                &registration(&registration_options.body, [3; 16])
            )
            .status,
        401
    );
    let status = server.get("/session", &original).body;
    assert_eq!(status["account"]["protection"], "local_only");
    assert_eq!(status["account"]["first_bind_pending"], false);
    assert_eq!(server.get("/session", &peer).status, 200);
}

#[test]
fn protected_account_and_device_status_survive_context_expiry_and_cleanup() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let pre = server.get("/capabilities", "").cookie.unwrap();
    let key = SigningKey::from_bytes(&[64; 32]);
    let original = login(&server, &pre, &key, "enroll");
    let h = headers(&original, &server.get("/session", &original).body);
    let begun = authorize(&server, &h, &key);
    let id = begun["operation_id"].as_str().unwrap();
    let path = format!("/operations/{id}");
    let fresh = server.get("/capabilities", "").cookie.unwrap();
    let same = original.replace(&pre, &fresh);
    let other = format!("{fresh}; __Host-oasis7_sid={}", fixture.token);
    assert_eq!(server.get(&path, &other).status, 401);
    assert_eq!(server.get(&path, &fresh).status, 401);
    let pending_body = server.get(&path, &same).body;
    assert_eq!(pending_body["phase"], "pending");
    assert_eq!(pending_body["next_action"], "retry_original_ceremony");
    assert_eq!(
        server.get("/session", &same).body["account"]["first_bind_pending"],
        true
    );
    let now = super::super::now_ms();
    {
        let mut lock = server.config.identity.lock().unwrap();
        lock.as_mut()
            .unwrap()
            .store
            .transaction(|tx| {
                let key = format!("ceremony:{id}");
                let mut row = tx.get::<CeremonyRecord>(&key)?.unwrap();
                row.value.expires_at = now - 601_000;
                tx.replace(
                    &key,
                    row.row_version,
                    "ceremony",
                    row.value.target_account_id.as_deref(),
                    Some(super::super::service::ceremony_storage_expiry(&row.value)),
                    &row.value,
                )
            })
            .unwrap();
    }
    let expired_body = server.get(&path, &same).body;
    assert_eq!(expired_body["phase"], "expired");
    assert_eq!(expired_body["next_action"], "start_new_ceremony");
    assert_eq!(
        server.get("/session", &same).body["account"]["first_bind_pending"],
        false
    );
    let late = registration(&begun, [4; 16]);
    assert_eq!(server.post(FINISH, &h, &late).status, 410);
    server
        .config
        .identity
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .store
        .cleanup_expired(now)
        .unwrap();
    assert_eq!(server.get(&path, &same).status, 401);
    assert_eq!(server.post(FINISH, &h, &late).status, 401);
    assert_eq!(
        server.get("/session", &same).body["account"]["protection"],
        "local_only"
    );
    let h = headers(&same, &server.get("/session", &same).body);
    let begin = authorize(&server, &h, &key);
    let ok = server.post(FINISH, &h, &registration(&begin, [5; 16]));
    let new_sid = ok.cookie.unwrap();
    let path = format!("/operations/{}", begin["operation_id"].as_str().unwrap());
    let renewed = format!("{pre}; {new_sid}");
    let status = server.get(&path, &renewed);
    assert!(status.cookie.is_none());
    assert_eq!(status.body["session_matches"], true);
    assert_eq!(
        server
            .get(
                &path,
                &format!("{pre}; __Host-oasis7_sid={}", fixture.token)
            )
            .status,
        401
    );
    assert_eq!(
        server.get("/session", &renewed).body["account"]["protection"],
        "protected"
    );
}

#[test]
fn duplicate_passkey_does_not_move_accounts_or_retire_the_other_device() {
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let mut first = String::new();
    for seed in [65, 66] {
        let pre = server.get("/capabilities", "").cookie.unwrap();
        let key = SigningKey::from_bytes(&[seed; 32]);
        let cookies = login(&server, &pre, &key, "enroll");
        let h = headers(&cookies, &server.get("/session", &cookies).body);
        let begin = authorize(&server, &h, &key);
        let result = server.post(FINISH, &h, &registration(&begin, [6; 16]));
        if seed == 65 {
            first = format!("{pre}; {}", result.cookie.unwrap());
        } else {
            assert_eq!(result.status, 409);
            assert_eq!(result.body["error_code"], "credential_conflict");
            assert!(result.cookie.is_none());
            assert_eq!(
                server.get("/session", &cookies).body["account"]["protection"],
                "local_only"
            );
            assert_eq!(
                server.get("/session", &first).body["account"]["protection"],
                "protected"
            );
            login(&server, &pre, &key, "resume");
        }
    }
}

#[test]
fn retired_device_revocation_still_requires_formal_approval_and_invalidates_its_session() {
    use super::super::{
        model::SensitiveAction,
        now_ms, random_token,
        service::{active_keys, create_session},
    };
    let fixture = IdentityService::model_executor_test_fixture();
    let server = Server::new(fixture.service);
    server.registration(true, true);
    let pre = server.get("/capabilities", "").cookie.unwrap();
    let key = SigningKey::from_bytes(&[67; 32]);
    let cookies = login(&server, &pre, &key, "enroll");
    let h = headers(&cookies, &server.get("/session", &cookies).body);
    let begin = authorize(&server, &h, &key);
    let result = server.post(FINISH, &h, &registration(&begin, [7; 16]));
    let rotated = result.cookie.unwrap();
    let current = format!("{pre}; {rotated}");
    let token = random_token();
    let (device, proof_id) = {
        let mut guard = server.config.identity.lock().unwrap();
        let service = guard.as_mut().unwrap();
        let now = now_ms();
        let (a, s) = service
            .session(rotated.split_once('=').map(|p| p.1), now)
            .unwrap();
        let config = &service.config;
        // Begin at the normal formal-credential authentication boundary.
        let proof = service
            .store
            .transaction(|tx| {
                let credential = active_keys(tx, &a.account_id)?.pop().unwrap();
                create_session(tx, config, &a, &credential, &token, now)?;
                Ok(credential.credential_record_id)
            })
            .unwrap();
        (s.origin_credential_id, proof)
    };
    let formal = format!("{pre}; __Host-oasis7_sid={token}");
    let h = headers(&formal, &server.get("/session", &formal).body);
    let action = server.post(
        "/actions",
        &h,
        &json!({"action_type":"revoke_credential","target":device}),
    );
    let id = action.body["action_id"].as_str().unwrap();
    let path = format!("/credentials/{device}/revoke");
    let payload = json!({"action_id":id,"operation_id":id,"expected_version":1});
    assert_eq!(server.post(&path, &h, &payload).status, 403);
    // Isolate revocation policy from WebAuthn ceremony tests by supplying
    // the ordinary action's authorized fixture, tied to the new Passkey.
    server
        .config
        .identity
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .store
        .transaction(|tx| {
            let key = format!("action:{id}");
            let mut v = tx.get::<SensitiveAction>(&key)?.unwrap();
            v.value.proof_credential_id = Some(proof_id);
            v.value.proof_time = Some(now_ms());
            v.value.state = "authorized".into();
            tx.replace(
                &key,
                v.row_version,
                "action",
                Some(&v.value.account_id),
                Some(v.value.expires_at),
                &v.value,
            )
        })
        .unwrap();
    assert_eq!(server.post(&path, &h, &payload).status, 200);
    assert_eq!(server.get("/session", &current).status, 401);
    assert_eq!(server.get("/session", &formal).status, 200);
}

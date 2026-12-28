use super::*;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

struct RuntimeSlot {
    key: Option<String>,
    epoch: u64,
}

struct MockRuntimeWorld {
    addr: String,
    slots: Arc<Mutex<HashMap<String, RuntimeSlot>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockRuntimeWorld {
    fn start(world_id: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let slots: Arc<Mutex<HashMap<String, RuntimeSlot>>> = Arc::new(Mutex::new(HashMap::new()));
        let thread_slots = slots.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let handle = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let hello: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(hello["type"], "hello_v2");
                writeln!(
                    stream,
                    "{}",
                    json!({"type": "hello_ack", "world_id": world_id})
                )
                .unwrap();
                line.clear();
                reader.read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let mode = request["command"]["mode"].as_str().unwrap();
                let mut map = thread_slots.lock().unwrap();
                let ack = if mode == "reconnect_sync" {
                    let pid = request["command"]["request"]["player_id"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    let slot = map.entry(pid.clone()).or_insert(RuntimeSlot {
                        key: None,
                        epoch: 0,
                    });
                    json!({
                        "player_id": pid,
                        "session_pubkey": slot.key,
                        "session_epoch": slot.epoch,
                    })
                } else {
                    assert_eq!(mode, "release_hosted_session");
                    let grant = request["command"]["request"]["authorization_grant"]
                        .as_str()
                        .unwrap();
                    let payload = hex::decode(grant.split('.').nth(1).unwrap()).unwrap();
                    let context: Value = serde_json::from_slice(&payload).unwrap();
                    let pid = context["player_id"].as_str().unwrap().to_owned();
                    let slot = map.get_mut(&pid).unwrap();
                    slot.key = None;
                    slot.epoch += 1;
                    json!({
                        "status": "session_revoked",
                        "player_id": pid,
                        "session_epoch": slot.epoch,
                    })
                };
                writeln!(
                    stream,
                    "{}",
                    json!({"type": "authoritative_recovery_ack", "ack": ack})
                )
                .unwrap();
            }
        });
        Self {
            addr,
            slots,
            stop,
            handle: Some(handle),
        }
    }

    fn commit_registered_player(&self, player_id: &str, pubkey: &str, epoch: u64) {
        self.slots.lock().unwrap().insert(
            player_id.to_owned(),
            RuntimeSlot {
                key: Some(pubkey.to_owned()),
                epoch,
            },
        );
    }
}

impl Drop for MockRuntimeWorld {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            handle.join().unwrap();
        }
    }
}

fn post_with_csrf(
    server: &HttpServer,
    path: &str,
    cookies: &str,
    csrf: &str,
    body: &Value,
) -> HttpResponse {
    server.post(path, &write_headers(cookies, csrf), body)
}

fn bind_native_key(
    server: &HttpServer,
    cookies: &str,
    passkey: &mut VirtualPasskey,
    native_key: &SigningKey,
) {
    let caps = server.get("/capabilities", cookies);
    let csrf = caps.body["csrf_token"].as_str().unwrap();
    let action = post_with_csrf(
        server,
        "/actions",
        cookies,
        csrf,
        &json!({"action_type": "bind"}),
    );
    assert_eq!(action.status, 200);
    let aid = action.body["action_id"].as_str().unwrap();
    let ro = post_with_csrf(
        server,
        &format!("/actions/{aid}/reauth/options"),
        cookies,
        csrf,
        &json!({}),
    );
    assert_eq!(ro.status, 200);
    let rd = post_with_csrf(
        server,
        &format!("/actions/{aid}/reauth/complete"),
        cookies,
        csrf,
        &passkey.sign_assertion(&ro.body),
    );
    assert_eq!(rd.status, 200);
    let pub_hex = hex::encode(native_key.verifying_key().to_bytes());
    let no = post_with_csrf(
        server,
        "/native-key/options",
        cookies,
        csrf,
        &json!({"intent": "bind", "action_id": aid, "public_key": pub_hex}),
    );
    assert_eq!(no.status, 200);
    let nd = post_with_csrf(
        server,
        "/native-key/complete",
        cookies,
        csrf,
        &sign_native_challenge(native_key, &no.body),
    );
    assert_eq!(nd.status, 200);
}

fn join_and_bind_world(
    server: &HttpServer,
    world: &MockRuntimeWorld,
    cookies: &str,
    device_seed: u8,
    expected_epoch: Option<u64>,
) -> (String, String, u64) {
    let caps = server.get("/capabilities", cookies);
    let csrf = caps.body["csrf_token"].as_str().unwrap();
    let device_pub = hex::encode(
        SigningKey::from_bytes(&[device_seed; 32])
            .verifying_key()
            .to_bytes(),
    );
    let mut req = json!({
        "public_key": device_pub,
        "join_attempt_id": random_token(),
    });
    if let Some(ep) = expected_epoch {
        req["takeover"] = json!(true);
        req["expected_epoch"] = json!(ep);
    }
    let joined = server.post("/world/join", &write_headers(cookies, csrf), &req);
    assert_eq!(joined.status, 200, "world join body: {}", joined.body);
    assert_eq!(joined.body["world"]["state"], "registration_pending");
    let player_id = joined.body["grant"]["player_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let device_session_id = joined.body["grant"]["device_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let epoch = joined.body["grant"]["world_session_epoch"]
        .as_u64()
        .unwrap();
    world.commit_registered_player(&player_id, &device_pub, epoch);
    let refreshed = server.post(
        "/world/refresh",
        &write_headers(cookies, csrf),
        &json!({
            "public_key": device_pub,
            "device_session_id": device_session_id,
            "expected_epoch": epoch,
        }),
    );
    assert_eq!(refreshed.status, 200);
    assert_eq!(refreshed.body["world"]["state"], "bound");
    (player_id, device_session_id, epoch)
}

fn wipe_sqlite_files(sqlite_path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let candidate = PathBuf::from(format!("{}{suffix}", sqlite_path.display()));
        let _ = std::fs::remove_file(candidate);
    }
}

#[test]
fn isolated_same_origin_redeploy_verifies_restart_retained_store_and_rebuilt_store_with_world_entry()
 {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "hosted_identity::passkey_stale_session_http_tests::redeploy::isolated_same_origin_redeploy_child",
            "--nocapture",
        ])
        .env("OASIS7_TEST_11254_REDEPLOY_CHILD", "1")
        .env("OASIS7_HOSTED_WORLD_ADMISSION_MODE", "open_preview")
        .env("OASIS7_HOSTED_WORLD_ID", "world-11254")
        .env("OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY", hex::encode([7; 32]))
        .env_remove("OASIS7_HOSTED_EMAIL_ENABLED")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated redeploy child failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn isolated_same_origin_redeploy_child() {
    if std::env::var("OASIS7_TEST_11254_REDEPLOY_CHILD")
        .ok()
        .as_deref()
        != Some("1")
    {
        return;
    }
    let dir = temp_dir("e2e-redeploy");
    let sqlite_path = dir.join("identity.sqlite");
    let world = MockRuntimeWorld::start("world-11254");
    let secret_v1 = [66; 32];
    let server = HttpServer::from_config(base_identity_config(
        sqlite_path.clone(),
        &world.addr,
        secret_v1,
        1,
    ));

    let init_caps = server.get("/capabilities", "");
    let pre = init_caps.cookie_pair("__Host-oasis7_pre").unwrap();
    let (mut passkey, mut browser_cookies, original_account_id) =
        register_passkey_account(&server, &pre, [101; 16]);
    let imported_key = SigningKey::from_bytes(&[102; 32]);
    bind_native_key(&server, &browser_cookies, &mut passkey, &imported_key);
    let (original_player_id, initial_device_session, epoch1) =
        join_and_bind_world(&server, &world, &browser_cookies, 1, None);
    let initial_device_pub =
        hex::encode(SigningKey::from_bytes(&[1; 32]).verifying_key().to_bytes());

    server.redeploy(base_identity_config(
        sqlite_path.clone(),
        &world.addr,
        secret_v1,
        1,
    ));
    let after_restart_session = server.get("/session", &browser_cookies);
    assert_eq!(after_restart_session.status, 200);
    assert_eq!(
        after_restart_session.body["account"]["account_id"],
        original_account_id
    );
    let restart_caps = server.get("/capabilities", &browser_cookies);
    let restart_refresh = server.post(
        "/world/refresh",
        &write_headers(
            &browser_cookies,
            restart_caps.body["csrf_token"].as_str().unwrap(),
        ),
        &json!({
            "public_key": initial_device_pub,
            "device_session_id": initial_device_session,
            "expected_epoch": epoch1,
        }),
    );
    assert_eq!(restart_refresh.status, 200);
    assert_eq!(restart_refresh.body["world"]["state"], "bound");

    server.redeploy(base_identity_config(
        sqlite_path.clone(),
        &world.addr,
        secret_v1,
        1,
    ));
    server
        .config
        .identity
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .config
        .rp
        .identity_instance_epoch = 2;
    let retained_caps = server.get("/capabilities", &browser_cookies);
    assert_eq!(
        retained_caps.body["local_identity"]["session_cookie_present"],
        true
    );
    assert_eq!(server.get("/session", &browser_cookies).status, 401);
    let retained_csrf = retained_caps.body["csrf_token"].as_str().unwrap();
    let reg_blocked = server.post(
        REG_OPTIONS,
        &write_headers(&browser_cookies, retained_csrf),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(reg_blocked.status, 401);
    assert_eq!(reg_blocked.body["error_code"], "session_expired");

    let auth_opts = server.post(
        AUTH_OPTIONS,
        &write_headers(&browser_cookies, retained_csrf),
        &json!({}),
    );
    assert_eq!(auth_opts.status, 200);
    let auth_done = server.post(
        AUTH_COMPLETE,
        &write_headers(&browser_cookies, retained_csrf),
        &passkey.sign_assertion(&auth_opts.body),
    );
    assert_eq!(auth_done.status, 200);
    assert_eq!(auth_done.body["account"]["account_id"], original_account_id);
    let rotated_sid = auth_done.cookie_pair("__Host-oasis7_sid").unwrap();
    let stale_browser_cookies = browser_cookies.clone();
    browser_cookies = format!("{pre}; {rotated_sid}");
    let (retained_player_id, _, epoch2) =
        join_and_bind_world(&server, &world, &browser_cookies, 2, Some(epoch1));
    assert_eq!(retained_player_id, original_player_id);
    assert_eq!(epoch2, 2);

    let stale_caps_again = server.get("/capabilities", &stale_browser_cookies);
    let stale_csrf_again = stale_caps_again.body["csrf_token"].as_str().unwrap();
    let nk_login_opts = server.post(
        "/native-key/options",
        &write_headers(&stale_browser_cookies, stale_csrf_again),
        &json!({
            "intent": "login",
            "public_key": hex::encode(imported_key.verifying_key().to_bytes()),
        }),
    );
    assert_eq!(nk_login_opts.status, 200);
    let nk_login_done = server.post(
        "/native-key/complete",
        &write_headers(&stale_browser_cookies, stale_csrf_again),
        &sign_native_challenge(&imported_key, &nk_login_opts.body),
    );
    assert_eq!(nk_login_done.status, 200);
    assert_eq!(
        nk_login_done.body["account"]["account_id"],
        original_account_id
    );

    *server.config.identity.lock().unwrap() = None;
    wipe_sqlite_files(&sqlite_path);
    server.redeploy(base_identity_config(
        sqlite_path.clone(),
        &world.addr,
        [88; 32],
        1,
    ));

    let wiped_caps = server.get("/capabilities", &browser_cookies);
    assert_eq!(
        wiped_caps.body["local_identity"]["session_cookie_present"],
        true
    );
    let wiped_session = server.get("/session", &browser_cookies);
    assert_eq!(wiped_session.status, 401);
    assert_eq!(wiped_session.body["error_code"], "session_expired");
    let wiped_csrf = wiped_caps.body["csrf_token"].as_str().unwrap();

    let wiped_pk_opts = server.post(
        AUTH_OPTIONS,
        &write_headers(&browser_cookies, wiped_csrf),
        &json!({}),
    );
    assert_eq!(wiped_pk_opts.status, 200);
    let wiped_pk_complete = server.post(
        AUTH_COMPLETE,
        &write_headers(&browser_cookies, wiped_csrf),
        &passkey.sign_assertion(&wiped_pk_opts.body),
    );
    assert_eq!(wiped_pk_complete.status, 401);
    assert_eq!(
        wiped_pk_complete.body["error_code"],
        "authentication_failed"
    );

    let wiped_nk_opts = server.post(
        "/native-key/options",
        &write_headers(&browser_cookies, wiped_csrf),
        &json!({
            "intent": "login",
            "public_key": hex::encode(imported_key.verifying_key().to_bytes()),
        }),
    );
    assert_eq!(wiped_nk_opts.status, 200);
    let wiped_nk_complete = server.post(
        "/native-key/complete",
        &write_headers(&browser_cookies, wiped_csrf),
        &sign_native_challenge(&imported_key, &wiped_nk_opts.body),
    );
    assert_eq!(wiped_nk_complete.status, 401);
    assert_eq!(
        wiped_nk_complete.body["error_code"],
        "authentication_failed"
    );

    let wiped_reg_before_clear = server.post(
        REG_OPTIONS,
        &write_headers(&browser_cookies, wiped_csrf),
        &json!({"intent": "new_account"}),
    );
    assert_eq!(wiped_reg_before_clear.status, 401);
    assert_eq!(wiped_reg_before_clear.body["error_code"], "session_expired");

    let logout_reply = server.post(
        "/logout",
        &write_headers(&browser_cookies, wiped_csrf),
        &json!({}),
    );
    assert_eq!(logout_reply.status, 200);
    assert!(logout_reply.clears_sid());

    let (_new_pk, rebuilt_cookies, rebuilt_account_id) =
        register_passkey_account(&server, &pre, [103; 16]);
    assert_ne!(rebuilt_account_id, original_account_id);
    let (rebuilt_player_id, _, rebuilt_epoch) =
        join_and_bind_world(&server, &world, &rebuilt_cookies, 3, None);
    assert!(!rebuilt_player_id.is_empty());
    assert_eq!(rebuilt_epoch, 1);

    std::fs::remove_dir_all(dir).unwrap();
}

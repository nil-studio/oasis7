use super::*;

#[test]
fn encrypted_slot_token_cannot_move_between_accounts_or_be_tampered() {
    let secret = [9; 32];
    let value = seal_slot_token(&secret, "control:account:a", "private-slot-token").unwrap();
    assert!(!value.contains("private-slot-token"));
    assert_eq!(
        open_slot_token(&secret, "control:account:a", &value).unwrap(),
        "private-slot-token"
    );
    assert_hosted_world_err(
        open_slot_token(&secret, "control:account:b", &value),
        "open_slot_token(&secret, \"control:account:b\", &value)",
    );
    assert_hosted_world_err(
        open_slot_token(&[8; 32], "control:account:a", &value),
        "open_slot_token(&[8; 32], \"control:account:a\", &value)",
    );
    let mut tampered = value.clone();
    tampered.push('0');
    assert_hosted_world_err(
        open_slot_token(&secret, "control:account:a", &tampered),
        "open_slot_token(&secret, \"control:account:a\", &tampered)",
    );
}

#[test]
fn world_rpc_rejects_non_loopback_and_wrong_world_before_issuing_authority() {
    assert_hosted_world_err(
        runtime::query("192.0.2.1:5023", "world", "player"),
        "runtime::query(\"192.0.2.1:5023\", \"world\", \"player\")",
    );
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        writeln!(
            stream,
            "{}",
            json!({"type":"hello_ack","world_id":"another-world"})
        )
        .unwrap();
    });
    assert_hosted_world_err(
        runtime::query(&addr, "world", "player"),
        "runtime::query(&addr, \"world\", \"player\")",
    );
    server.join().unwrap();
}

fn session() -> AccountSession {
    AccountSession {
        session_id: "parent".into(),
        token_digest: "digest".into(),
        account_id: "account".into(),
        origin_credential_id: "credential".into(),
        origin_credential_version: 1,
        issued_security_epoch: 1,
        identity_instance_epoch: 1,
        auth_method: "webauthn".into(),
        auth_time: 1000,
        expires_at: u64::MAX,
        idle_expires_at: u64::MAX,
        revoked_at: None,
        recovery_context: None,
        csrf_digest: "csrf".into(),
    }
}
fn control() -> WorldControl {
    WorldControl {
        account_id: "account".into(),
        player_id: "player".into(),
        world_id: "world".into(),
        encrypted_slot_token: "ciphertext".into(),
        current: Some(WorldLease {
            parent_session_id: "old-parent".into(),
            public_key: "old-key".into(),
            device_session_id: "old-device".into(),
            join_attempt_id: random_token(),
            world_epoch: 7,
            created_at: 1,
        }),
        pending: None,
        releasing: false,
        retired_attempts: Default::default(),
        last_release: None,
    }
}

#[test]
fn takeover_requires_confirmation_fresh_factor_and_exact_epoch_and_preserves_old_control() {
    let s = session();
    let mut c = control();
    let old = c.current.as_ref().unwrap().device_session_id.clone();
    let fence = runtime::RuntimeFence {
        key: Some("old-key".into()),
        epoch: 7,
    };
    let attempt = random_token();
    let mut p = json!({"join_attempt_id":attempt,"expected_epoch":7});
    assert_hosted_world_err(
        prepare_join(&mut c, &s, &p, "new-key", &fence, 2000),
        "prepare_join(&mut c, &s, &p, \"new-key\", &fence, 2000)",
    );
    p["takeover"] = json!(true);
    p["expected_epoch"] = json!(6);
    assert_hosted_world_err(
        prepare_join(&mut c, &s, &p, "new-key", &fence, 2000),
        "prepare_join(&mut c, &s, &p, \"new-key\", &fence, 2000)",
    );
    p["expected_epoch"] = json!(7);
    assert_hosted_world_err(
        prepare_join(&mut c, &s, &p, "new-key", &fence, 302_000),
        "prepare_join(&mut c, &s, &p, \"new-key\", &fence, 302_000)",
    );
    prepare_join(&mut c, &s, &p, "new-key", &fence, 2000).unwrap();
    assert_eq!(c.current.as_ref().unwrap().device_session_id, old);
    assert_eq!(c.pending.as_ref().unwrap().world_epoch, 8);
    assert_hosted_world_err(
        prepare_join(&mut c, &s, &p, "different-key", &fence, 2000),
        "prepare_join(&mut c, &s, &p, \"different-key\", &fence, 2000)",
    );
}

#[test]
fn stale_release_request_cannot_target_new_controller() {
    let s = session();
    let mut c = control();
    c.current.as_mut().unwrap().parent_session_id = s.session_id.clone();
    let request = json!({"device_session_id":"old-device","expected_epoch":7});
    assert!(validate_control_request(&c, &s, &request, "old-key").is_ok());
    c.current.as_mut().unwrap().world_epoch = 8;
    c.current.as_mut().unwrap().device_session_id = "new-device".into();
    assert_hosted_world_err(
        validate_control_request(&c, &s, &request, "old-key"),
        "validate_control_request(&c, &s, &request, \"old-key\")",
    );
}

#[test]
fn world_cookie_adapter_protocol_child() {
    let Ok(mode) = std::env::var("OASIS7_TEST_WORLD_ADAPTER_CHILD") else {
        return;
    };
    let first: Option<FirstWorld> =
        (mode == "email-b").then(|| serde_json::from_reader(std::io::stdin().lock()).unwrap());
    let world_id = if first.is_some() {
        "second-world"
    } else {
        "world"
    };
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    listener.set_nonblocking(true).unwrap();
    let state = Arc::new(Mutex::new(runtime::RuntimeFence {
        key: None,
        epoch: 0,
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let thread_state = state.clone();
    let thread_stop = stop.clone();
    let server = std::thread::spawn(move || {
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
            assert_eq!(hello["type"], "hello");
            writeln!(
                stream,
                "{}",
                json!({"type":"hello_ack","world_id":world_id})
            )
            .unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let mode = request["command"]["mode"].as_str().unwrap();
            let mut fence = thread_state.lock().unwrap();
            let ack = if mode == "reconnect_sync" {
                json!({"player_id":request["command"]["request"]["player_id"],"session_pubkey":fence.key,"session_epoch":fence.epoch})
            } else {
                assert_eq!(mode, "release_hosted_session");
                let grant = request["command"]["request"]["authorization_grant"]
                    .as_str()
                    .unwrap();
                let payload = hex::decode(grant.split('.').nth(1).unwrap()).unwrap();
                let context: HostedAuthContextV2 = serde_json::from_slice(&payload).unwrap();
                assert_eq!(context.world_id, world_id);
                assert_eq!(context.capabilities, vec!["player_session_release"]);
                assert_eq!(context.session_public_key, fence.key.as_deref().unwrap());
                assert_eq!(context.world_session_epoch, fence.epoch);
                fence.key = None;
                fence.epoch += 1;
                json!({"status":"session_revoked","player_id":context.player_id,"session_epoch":fence.epoch})
            };
            writeln!(
                stream,
                "{}",
                json!({"type":"authoritative_recovery_ack","ack":ack})
            )
            .unwrap();
        }
    });
    let temp = first.as_ref().map(|a| a.temp.clone()).unwrap_or_else(|| {
        std::env::temp_dir().join(format!("oasis7-world-adapter-{}", random_token()))
    });
    std::fs::create_dir_all(&temp).unwrap();
    let config = super::super::config::IdentityConfig {
        namespace: IdentityNamespace {
            identity_service_id: "identity".into(),
            environment_id: "test".into(),
        },
        rp: RpConfig {
            rp_id: "world.test".into(),
            allowed_origins: vec!["https://world.test".into()],
            version: 1,
            identity_instance_epoch: 1,
        },
        sqlite_path: temp.join("identity.sqlite"),
        registration_enabled: true,
        machine_registration_enabled: false,
        session_key: [9; 32],
        world_scope: if first.is_some() {
            "second-scope"
        } else {
            "scope"
        }
        .into(),
        runtime_live_bind: addr,
        tablestore: None,
        trusted_proxy_loopback: false,
    };
    let mut service = IdentityService::new(config).unwrap();
    if mode == "1" {
        passkey_roundtrip(&mut service, &state);
    } else {
        email_world_roundtrip(&mut service, &state, temp.clone(), first);
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    drop(service);
    if mode != "email-b" {
        std::fs::remove_dir_all(temp).unwrap();
    }
}

fn passkey_roundtrip(
    service: &mut IdentityService,
    state: &std::sync::Mutex<runtime::RuntimeFence>,
) {
    let token = random_token();
    let second_token = random_token();
    let now = now_ms();
    let account = AccountRecord {
        account_id: "account".into(),
        user_handle: vec![1; 16],
        display_name: "player".into(),
        status: "active".into(),
        policy_version: 1,
        security_epoch: 1,
        has_ever_public_key: true,
        created_at: now,
        last_authenticated_at: Some(now),
        last_recovery_id: None,
    };
    let credential = CredentialRecord {
        credential_record_id: "credential".into(),
        account_id: "account".into(),
        state: "active".into(),
        version: 1,
        label: "passkey".into(),
        created_at: now,
        last_used_at: Some(now),
        public_material: CredentialMaterial::WebAuthn {
            rp_id: "world.test".into(),
            credential_id: vec![2; 32],
            user_handle: vec![1; 16],
            library_record: json!({}),
            library_record_version: 1,
        },
        registered_via: "new_account".into(),
    };
    service
        .store
        .transaction(|tx| {
            tx.create(
                "account:account",
                "account",
                Some("account"),
                None,
                &account,
            )?;
            tx.create(
                "credential:credential",
                "credential",
                Some("account"),
                None,
                &credential,
            )?;
            for (token, id) in [(&token, "parent"), (&second_token, "second-parent")] {
                let mut s = session();
                s.session_id = id.into();
                s.auth_time = now;
                s.expires_at = now + 86_400_000;
                s.idle_expires_at = s.expires_at;
                tx.create(
                    &session_key(&[9; 32], token),
                    "session",
                    Some("account"),
                    Some(s.expires_at),
                    &s,
                )?;
            }
            Ok(())
        })
        .unwrap();
    let key1 = hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[3; 32])
            .verifying_key()
            .to_bytes(),
    );
    let key2 = hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[4; 32])
            .verifying_key()
            .to_bytes(),
    );
    let mut issuer = HostedPlayerSessionIssuer::default();
    let request = json!({"public_key":key1,"join_attempt_id":random_token()});
    let join = service
        .world_route(
            "POST",
            "/world/join",
            Some(&token),
            &request,
            &mut issuer,
            now_ms(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(join["world"]["state"], "registration_pending");
    assert!(join["grant"].get("release_token").is_none());
    let device1 = join["grant"]["device_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(join["grant"]["world_session_epoch"], 1);
    *state.lock().unwrap() = runtime::RuntimeFence {
        key: Some(key1.clone()),
        epoch: 1,
    };
    let refresh1 = json!({"public_key":key1,"device_session_id":device1,"expected_epoch":1});
    assert_eq!(
        service
            .world_route(
                "POST",
                "/world/refresh",
                Some(&token),
                &refresh1,
                &mut issuer,
                now_ms()
            )
            .unwrap()
            .unwrap()["world"]["state"],
        "bound"
    );
    let takeover = json!({"public_key":key2,"join_attempt_id":random_token(),"takeover":true,"expected_epoch":1});
    let candidate = service
        .world_route(
            "POST",
            "/world/join",
            Some(&second_token),
            &takeover,
            &mut issuer,
            now_ms(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(candidate["grant"]["world_session_epoch"], 2);
    // Pending candidates reconcile only by replaying their original join.
    // Refresh is intentionally current-only, including before runtime registration.
    let pending_refresh = json!({"public_key":key2,"device_session_id":candidate["grant"]["device_session_id"],"expected_epoch":2});
    assert_hosted_world_err(
        service
            .world_route(
                "POST",
                "/world/refresh",
                Some(&second_token),
                &pending_refresh,
                &mut issuer,
                now_ms(),
            )
            .unwrap(),
        "service .world_route( \"POST\", \"/world/refresh\", Some(&second_token), &pe",
    );
    let replay = service
        .world_route(
            "POST",
            "/world/join",
            Some(&second_token),
            &takeover,
            &mut issuer,
            now_ms(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(replay["world"]["state"], "registration_pending");
    assert_eq!(
        replay["grant"]["device_session_id"],
        candidate["grant"]["device_session_id"]
    );
    // The candidate has not bound: original controller and slot still work.
    assert!(
        service
            .world_route(
                "POST",
                "/world/refresh",
                Some(&token),
                &refresh1,
                &mut issuer,
                now_ms()
            )
            .unwrap()
            .is_ok()
    );
    *state.lock().unwrap() = runtime::RuntimeFence {
        key: Some(key2.clone()),
        epoch: 2,
    };
    assert_hosted_world_err(
        service
            .world_route(
                "POST",
                "/world/release",
                Some(&token),
                &refresh1,
                &mut issuer,
                now_ms(),
            )
            .unwrap(),
        "service .world_route( \"POST\", \"/world/release\", Some(&token), &refresh1,",
    );
    assert_eq!(state.lock().unwrap().key.as_deref(), Some(key2.as_str()));
    // Lost register ACK: original attempt now reports authoritative bound.
    let recovered = service
        .world_route(
            "POST",
            "/world/join",
            Some(&second_token),
            &takeover,
            &mut issuer,
            now_ms(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(recovered["world"]["state"], "bound");
    assert_eq!(recovered["join_attempt_id"], takeover["join_attempt_id"]);
    assert_eq!(
        recovered["grant"]["device_session_id"],
        candidate["grant"]["device_session_id"]
    );
    let refresh2 = json!({"public_key":key2,"device_session_id":candidate["grant"]["device_session_id"],"expected_epoch":2});
    assert!(
        service
            .world_route(
                "POST",
                "/world/refresh",
                Some(&second_token),
                &refresh2,
                &mut issuer,
                now_ms()
            )
            .unwrap()
            .is_ok()
    );
    assert_eq!(
        service
            .world_route(
                "POST",
                "/world/release",
                Some(&second_token),
                &refresh2,
                &mut issuer,
                now_ms()
            )
            .unwrap()
            .unwrap()["world"]["state"],
        "released"
    );
    assert!(state.lock().unwrap().key.is_none());
    assert!(
        service
            .world_route(
                "POST",
                "/world/release",
                Some(&second_token),
                &refresh2,
                &mut issuer,
                now_ms()
            )
            .unwrap()
            .is_ok()
    );
}

#[test]
fn world_adapter_roundtrip_keeps_parent_and_fences_late_release() {
    run_adapter_child("1", "world", None);
}

#[test]
fn email_account_cannot_refresh_or_release_another_worlds_control() {
    run_adapter_child("email-a", "world", None);
}

#[derive(Serialize, Deserialize)]
struct FirstWorld {
    temp: std::path::PathBuf,
    token: String,
    account: String,
    player: String,
    refresh: Value,
}

fn email_session(service: &mut IdentityService) -> String {
    let login = |service: &mut IdentityService, path, payload: Value| {
        service
            .email_route(
                "POST",
                path,
                None,
                "mail-owner",
                &payload,
                "test-source",
                now_ms(),
            )
            .unwrap()
            .unwrap()
    };
    let (options, _) = login(
        service,
        "/email/login/options",
        json!({"email":"qa@example.test"}),
    );
    let id = &options["otp_id"];
    // The test adapter delivers to memory only.
    let body = &service.email.delivered.last().unwrap().2;
    let code = body.split("验证码：").nth(1).unwrap()[..6].to_owned();
    let (result, token) = login(
        service,
        "/email/login/complete",
        json!({"otp_id":id,"operation_id":id,"code":code}),
    );
    assert_eq!(result["world"]["state"], "not_requested");
    assert!(result.get("grant").is_none());
    token.unwrap()
}

fn email_world_roundtrip(
    service: &mut IdentityService,
    state: &std::sync::Mutex<runtime::RuntimeFence>,
    temp: std::path::PathBuf,
    first: Option<FirstWorld>,
) {
    let token = first
        .as_ref()
        .map(|a| a.token.clone())
        .unwrap_or_else(|| email_session(service));
    let mut issuer = HostedPlayerSessionIssuer::default();
    let mut request = |path: &str, data: &Value| {
        service
            .world_route("POST", path, Some(&token), data, &mut issuer, now_ms())
            .unwrap()
    };
    // Both worlds share one identity database, account session, key and epoch.
    let key = hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[3; 32])
            .verifying_key()
            .to_bytes(),
    );
    let join = request(
        "/world/join",
        &json!({"public_key":key,"join_attempt_id":random_token()}),
    )
    .unwrap();
    assert_eq!(join["world"]["state"], "registration_pending");
    assert_eq!(join["grant"]["world_session_epoch"], 1);
    let account = join["account"]["account_id"].as_str().unwrap();
    let player = join["grant"]["player_id"].as_str().unwrap();
    let device = join["grant"]["device_session_id"].as_str().unwrap();
    *state.lock().unwrap() = runtime::RuntimeFence {
        key: Some(key.clone()),
        epoch: 1,
    };
    let refresh = json!({"public_key":key,"device_session_id":device,"expected_epoch":1});
    assert_eq!(
        request("/world/refresh", &refresh).unwrap()["world"]["state"],
        "bound"
    );
    if let Some(a) = first {
        assert_eq!(account, a.account);
        assert_ne!(player, a.player);
        assert_ne!(refresh["device_session_id"], a.refresh["device_session_id"]);
        for path in ["/world/refresh", "/world/release"] {
            assert!(
                matches!(request(path,&a.refresh),Err(StoreError::Rejected(code)) if code=="control_replaced")
            );
        }
    } else {
        // World selection is process-wide. Send only test data through stdin.
        run_adapter_child(
            "email-b",
            "second-world",
            Some(FirstWorld {
                temp,
                token: token.clone(),
                account: account.into(),
                player: player.into(),
                refresh: refresh.clone(),
            }),
        );
    }
    // B survives foreign commands, and A survives the release in B.
    let current = request("/world/refresh", &refresh).unwrap();
    assert_eq!(current["world"]["state"], "bound");
    assert_eq!(current["grant"]["player_id"], player);
    assert_eq!(current["grant"]["device_session_id"], device);
    assert_eq!(
        request("/world/release", &refresh).unwrap()["world"]["state"],
        "released"
    );
    assert!(state.lock().unwrap().key.is_none());
}

fn run_adapter_child(mode: &str, world_id: &str, first: Option<FirstWorld>) {
    use std::process::Stdio;
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "hosted_identity::world::tests::world_cookie_adapter_protocol_child",
            "--nocapture",
        ])
        .env("OASIS7_TEST_WORLD_ADAPTER_CHILD", mode)
        .env("OASIS7_HOSTED_WORLD_ID", world_id)
        .env("OASIS7_HOSTED_WORLD_ADMISSION_MODE", "open_preview")
        .env(
            "OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY",
            hex::encode([7; 32]),
        )
        .env_remove("OASIS7_HOSTED_IDENTITY_LEGACY_SNAPSHOT")
        .env_remove("OASIS7_HOSTED_IDENTITY_LEGACY_WRITERS_FENCED")
        .env_remove("OASIS7_HOSTED_ACCOUNT_STORE_PATH")
        .env_remove("OASIS7_HOSTED_EMAIL_ENABLED")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(data) = first {
        serde_json::to_writer(child.stdin.take().unwrap(), &data).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_hosted_world_err<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) {
    let Err(err) = result else {
        panic!("expected hosted world identity rejection ({context}), got Ok");
    };
    assert!(
        !err.to_string().is_empty(),
        "{context}: empty error message"
    );
}

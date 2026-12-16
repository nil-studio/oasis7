use super::*;

#[test]
fn open_self_owned_client_auto_relogins_same_account_and_rejects_cross_account_or_world_drift() {
    // Case A: missing session cookie -> automatic same-account re-login succeeds and updates state.
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let seeded = seed_self_owned_dir("relogin-ok", &endpoint, false);
        let old_login_op = seeded.state.active_login_operation_id.clone();
        let service_pk = seeded.state.pin.world_service_public_key.clone();
        let id_pk = seeded.identity_pk.clone();

        let server = thread::spawn(move || {
            let mut active_op = String::new();
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                let (path, body) = read_http(&mut stream);
                if path.ends_with("/entry/discovery") {
                    write_http(
                        &mut stream,
                        200,
                        &discovery_json("world", "genesis", &service_pk, "1"),
                        None,
                    );
                } else if path.ends_with("/capabilities") {
                    write_login_capabilities(&mut stream);
                } else if path.ends_with("/native-key/options") {
                    active_op = write_login_options(&mut stream, &id_pk, [5u8; 32]);
                } else if path.ends_with("/native-key/complete") {
                    let parsed: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(parsed["operation_id"].as_str(), Some(active_op.as_str()));
                    write_http(
                        &mut stream,
                        200,
                        &json!({
                            "api_version": 2,
                            "ok": true,
                            "phase": "authenticated",
                            "account": {"account_id": "acc-self-1"}
                        }),
                        Some(&format!(
                            "__Host-oasis7_sid={}",
                            URL_SAFE_NO_PAD.encode([10u8; 32])
                        )),
                    );
                } else if path.ends_with("/session") {
                    write_http(
                        &mut stream,
                        200,
                        &json!({"api_version":2,"ok":true,"account":{"account_id":"acc-self-1"}}),
                        None,
                    );
                } else {
                    panic!("unexpected path: {path}");
                }
            }
        });

        let client = open_self_owned_client_with_test_loopback(&seeded.root.0, true).unwrap();
        server.join().unwrap();
        assert_eq!(client.public_key, seeded.executor_pk);
        assert!(client.key_hex.is_empty());

        let root_dir = private_storage::open_root(&seeded.root.0).unwrap();
        let updated: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE).unwrap();
        assert_ne!(updated.active_login_operation_id, old_login_op);
    }

    // Case B: cross-account drift during auto-relogin MUST fail closed without updating state.
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let seeded = seed_self_owned_dir("relogin-drift", &endpoint, false);
        let old_login_op = seeded.state.active_login_operation_id.clone();
        let service_pk = seeded.state.pin.world_service_public_key.clone();
        let id_pk = seeded.identity_pk.clone();

        let server = thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let (path, _) = read_http(&mut stream);
                if path.ends_with("/entry/discovery") {
                    write_http(
                        &mut stream,
                        200,
                        &discovery_json("world", "genesis", &service_pk, "1"),
                        None,
                    );
                } else if path.ends_with("/capabilities") {
                    write_login_capabilities(&mut stream);
                } else if path.ends_with("/native-key/options") {
                    let _ = write_login_options(&mut stream, &id_pk, [6u8; 32]);
                } else if path.ends_with("/native-key/complete") {
                    write_http(
                        &mut stream,
                        200,
                        &json!({
                            "api_version": 2,
                            "ok": true,
                            "phase": "authenticated",
                            "account": {"account_id": "acc-different-hijacked"}
                        }),
                        Some(&format!(
                            "__Host-oasis7_sid={}",
                            URL_SAFE_NO_PAD.encode([11u8; 32])
                        )),
                    );
                } else {
                    panic!("unexpected path: {path}");
                }
            }
        });

        let err = open_self_owned_client_with_test_loopback(&seeded.root.0, true)
            .err()
            .expect("cross-account drift must fail closed");
        server.join().unwrap();
        assert!(
            err.contains("auto-relogin account differs from original registration"),
            "unexpected error: {err}"
        );
        let root_dir = private_storage::open_root(&seeded.root.0).unwrap();
        let persisted: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE).unwrap();
        assert_eq!(persisted.active_login_operation_id, old_login_op);
    }

    // Case C: world identity drift on discovery during auto-relogin MUST fail closed immediately.
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let seeded = seed_self_owned_dir("world-drift", &endpoint, false);
        let service_pk = seeded.state.pin.world_service_public_key.clone();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, _) = read_http(&mut stream);
            assert!(path.ends_with("/entry/discovery"));
            write_http(
                &mut stream,
                200,
                &discovery_json("different-world", "genesis", &service_pk, "1"),
                None,
            );
        });

        let err = open_self_owned_client_with_test_loopback(&seeded.root.0, true)
            .err()
            .expect("world drift must fail closed");
        server.join().unwrap();
        assert!(
            err.contains("drifted from immutable trust pin"),
            "unexpected error: {err}"
        );
    }
}

#[test]
fn self_directory_retains_the_encrypted_plan_proxy_and_rejects_changes() {
    let proxy = "http://proxy.example:8080";
    let endpoint = "https://identity.example";
    let seeded =
        seed_self_owned_dir_with_proxy("persisted-proxy", endpoint, true, Some(proxy.to_owned()));

    let (_, lock, loaded) =
        open_locked_self_state(&seeded.root.0, &seeded.seal, false, false).unwrap();
    assert_eq!(
        loaded
            .executor_device_config(false)
            .identity
            .connect_proxy
            .as_deref(),
        Some(proxy)
    );
    assert!(
        !serde_json::to_value(&loaded)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("connect_proxy")
    );
    drop(lock);

    let result = self_entry(SelfEntryRequest {
        endpoint: endpoint.into(),
        state_dir: seeded.root.0.clone(),
        display_name: "test agent".into(),
        goal: GoalContentV1 {
            goal_text: "keep the original route".into(),
            soft_constraints: vec![],
        },
        claim_starter: false,
        executor_id: None,
        explicit_pin: None,
        expected_service_public_key: None,
        connect_proxy: Some("http://other.example:8080".into()),
    });
    assert_eq!(
        result.unwrap_err(),
        "action_required: proxy differs from original self-entry plan"
    );
}

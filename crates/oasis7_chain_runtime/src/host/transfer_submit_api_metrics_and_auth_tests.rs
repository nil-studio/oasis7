use super::*;

#[test]
fn parse_transfer_submit_request_rejects_non_main_token_asset_id() {
    let _guard = lock_transfer_test_state();
    let (public_key, private_key) = transfer_test_signer(21);
    let (to_public_key, _) = transfer_test_signer(22);
    let mut request = build_signed_transfer_request_with_accounts(
        main_token_account_id_from_node_public_key(public_key.as_str()),
        main_token_account_id_from_node_public_key(to_public_key.as_str()),
        5,
        3,
        public_key,
        private_key.clone(),
    );
    request.asset_id = Some("oc_usdc".to_string());
    request.memo = Some("unsupported-asset".to_string());
    request.chain_id = Some("oasis7-main".to_string());
    request.tx_version = Some(2);
    request.tx_type = Some("asset_transfer".to_string());
    resign_transfer_request(&mut request, private_key.as_str());

    let body = serialize_transfer_request(&request);
    let err =
        parse_transfer_submit_request(body.as_slice()).expect_err("non-main asset should fail");
    assert!(err.contains("asset_id must be `main_token`"));
}

#[test]
fn transfer_submit_handler_returns_invalid_request_for_bad_payload() {
    let _guard = lock_transfer_test_state();
    let runtime = Arc::new(Mutex::new(NodeRuntime::new(
        NodeConfig::new(
            "node-transfer-submit-bad",
            "world-transfer-submit-bad",
            NodeRole::Sequencer,
        )
        .expect("node config"),
    )));

    let (mut server_stream, mut client_stream) = tcp_stream_pair();
    let (public_key, private_key) = transfer_test_signer(9);
    let account_id = main_token_account_id_from_node_public_key(public_key.as_str());
    let request = build_signed_transfer_request_with_accounts(
        account_id.clone(),
        account_id,
        7,
        2,
        public_key,
        private_key,
    );
    let body = serde_json::to_string(&request).expect("serialize request");
    let request = format!(
        "POST /v1/chain/transfer/submit HTTP/1.1\r\nHost: 127.0.0.1:5121\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let handled = maybe_handle_transfer_submit_request(
        &mut server_stream,
        request.as_bytes(),
        &runtime,
        "POST",
        "/v1/chain/transfer/submit",
        "node-transfer-submit-bad",
        "world-transfer-submit-bad",
        Path::new("."),
    )
    .expect("handler should process request");
    assert!(handled);
    drop(server_stream);

    client_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set client timeout");
    let mut response_bytes = Vec::new();
    client_stream
        .read_to_end(&mut response_bytes)
        .expect("read handler response");
    let (status, response): (u16, ChainTransferSubmitResponse) =
        decode_http_json_response(&response_bytes);
    assert_eq!(status, 400);
    assert!(!response.ok);
    assert_eq!(response.error_code.as_deref(), Some("invalid_request"));
}

#[test]
fn preflight_transfer_rejects_restricted_only_balance() {
    let _guard = lock_transfer_test_state();
    let temp_dir = env::temp_dir().join(format!(
        "oasis7-transfer-preflight-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos()
    ));
    fs::create_dir_all(&temp_dir).expect("create temp dir");
    let mut world = oasis7_runtime_world_host::world::new();
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: 125,
        circulating_supply: 125,
        ..MainTokenSupplyState::default()
    });
    world
        .set_main_token_account_balance_with_restricted(
            "oc:pk:1111111111111111111111111111111111111111111111111111111111111111",
            0,
            0,
            125,
        )
        .expect("seed restricted-only account");
    world
        .save_to_dir(temp_dir.as_path())
        .expect("save execution world");

    let request = ChainTransferSubmitRequest {
        from_account_id: "oc:pk:1111111111111111111111111111111111111111111111111111111111111111"
            .to_string(),
        to_account_id: "oc:pk:2222222222222222222222222222222222222222222222222222222222222222"
            .to_string(),
        amount: 1,
        nonce: 1,
        asset_id: None,
        memo: None,
        chain_id: None,
        network_id: None,
        tx_version: None,
        tx_type: None,
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        public_key: "test-public-key".to_string(),
        signature: "test-signature".to_string(),
    };

    let err = preflight_validate_transfer_request(temp_dir.as_path(), &request)
        .expect_err("restricted-only transfer should fail");
    assert_eq!(err.0, "insufficient_balance");
    assert!(err.1.contains("transferable_balance=0"));
    assert!(err.1.contains("restricted_starter_claim_balance=125"));
    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn transfer_accounts_endpoint_exposes_restricted_balance_separately() {
    let _guard = lock_transfer_test_state();
    let temp_dir = make_temp_dir("transfer_accounts_restricted");
    seed_world_for_explorer_p1(temp_dir.as_path());
    let runtime = Arc::new(Mutex::new(NodeRuntime::new(
        NodeConfig::new(
            "node-transfer-accounts-restricted",
            "world-transfer-accounts-restricted",
            NodeRole::Sequencer,
        )
        .expect("node config"),
    )));

    let (mut server, mut client) = tcp_stream_pair();
    let request = "GET /v1/chain/transfer/accounts HTTP/1.1\r\nHost: 127.0.0.1:5121\r\n\r\n";
    let handled = maybe_handle_transfer_submit_request(
        &mut server,
        request.as_bytes(),
        &runtime,
        "GET",
        "/v1/chain/transfer/accounts",
        "node-transfer-accounts-restricted",
        "world-transfer-accounts-restricted",
        temp_dir.as_path(),
    )
    .expect("accounts request should be handled");
    assert!(handled);
    drop(server);

    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set timeout");
    let mut response_bytes = Vec::new();
    client
        .read_to_end(&mut response_bytes)
        .expect("read accounts response");
    let (status, response): (u16, ChainTransferAccountsResponse) =
        decode_http_json_response(&response_bytes);
    assert_eq!(status, 200);
    assert!(response.ok);
    let alice = response
        .accounts
        .iter()
        .find(|account| account.account_id == "player:alice")
        .expect("alice account entry");
    assert_eq!(alice.liquid_balance, 1200);
    assert_eq!(alice.vested_balance, 300);
    assert_eq!(alice.restricted_starter_claim_balance, 125);

    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn transfer_tracker_metrics_status_summarizes_lifecycle_and_latency() {
    let _guard = lock_transfer_test_state();
    super::super::with_transfer_tracker(|tracker| {
        tracker.by_action_id.insert(
            11,
            super::super::TrackedTransfer {
                action_id: 11,
                from_account_id: "player:a".to_string(),
                to_account_id: "player:b".to_string(),
                amount: 10,
                nonce: 1,
                asset_id: None,
                memo: None,
                chain_id: None,
                network_id: None,
                tx_version: None,
                tx_type: None,
                valid_until_unix_ms: None,
                max_fee: None,
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: None,
                status: TransferLifecycleStatus::Accepted,
                submitted_at_unix_ms: 1_500,
                updated_at_unix_ms: 1_500,
                error_code: None,
                error: None,
            },
        );
        tracker.by_action_id.insert(
            12,
            super::super::TrackedTransfer {
                action_id: 12,
                from_account_id: "player:a".to_string(),
                to_account_id: "player:c".to_string(),
                amount: 20,
                nonce: 2,
                asset_id: None,
                memo: None,
                chain_id: None,
                network_id: None,
                tx_version: None,
                tx_type: None,
                valid_until_unix_ms: None,
                max_fee: None,
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: None,
                status: TransferLifecycleStatus::Pending,
                submitted_at_unix_ms: 800,
                updated_at_unix_ms: 1_200,
                error_code: None,
                error: None,
            },
        );
        tracker.by_action_id.insert(
            13,
            super::super::TrackedTransfer {
                action_id: 13,
                from_account_id: "player:a".to_string(),
                to_account_id: "player:d".to_string(),
                amount: 30,
                nonce: 3,
                asset_id: None,
                memo: None,
                chain_id: None,
                network_id: None,
                tx_version: None,
                tx_type: None,
                valid_until_unix_ms: None,
                max_fee: None,
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: None,
                status: TransferLifecycleStatus::Confirmed,
                submitted_at_unix_ms: 100,
                updated_at_unix_ms: 200,
                error_code: None,
                error: None,
            },
        );
        tracker.by_action_id.insert(
            14,
            super::super::TrackedTransfer {
                action_id: 14,
                from_account_id: "player:a".to_string(),
                to_account_id: "player:e".to_string(),
                amount: 40,
                nonce: 4,
                asset_id: None,
                memo: None,
                chain_id: None,
                network_id: None,
                tx_version: None,
                tx_type: None,
                valid_until_unix_ms: None,
                max_fee: None,
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: None,
                status: TransferLifecycleStatus::Confirmed,
                submitted_at_unix_ms: 100,
                updated_at_unix_ms: 500,
                error_code: None,
                error: None,
            },
        );
        tracker.by_action_id.insert(
            15,
            super::super::TrackedTransfer {
                action_id: 15,
                from_account_id: "player:a".to_string(),
                to_account_id: "player:f".to_string(),
                amount: 50,
                nonce: 5,
                asset_id: None,
                memo: None,
                chain_id: None,
                network_id: None,
                tx_version: None,
                tx_type: None,
                valid_until_unix_ms: None,
                max_fee: None,
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: None,
                status: TransferLifecycleStatus::Confirmed,
                submitted_at_unix_ms: 100,
                updated_at_unix_ms: 1_000,
                error_code: None,
                error: None,
            },
        );
        tracker.by_action_id.insert(
            16,
            super::super::TrackedTransfer {
                action_id: 16,
                from_account_id: "player:a".to_string(),
                to_account_id: "player:g".to_string(),
                amount: 60,
                nonce: 6,
                asset_id: None,
                memo: None,
                chain_id: None,
                network_id: None,
                tx_version: None,
                tx_type: None,
                valid_until_unix_ms: None,
                max_fee: None,
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: None,
                status: TransferLifecycleStatus::Timeout,
                submitted_at_unix_ms: 50,
                updated_at_unix_ms: 1_500,
                error_code: Some("timeout".to_string()),
                error: Some("expired".to_string()),
            },
        );
        tracker.action_order.extend([11, 12, 13, 14, 15, 16]);
        let metrics = tracker.metrics_status(2_000);
        assert_eq!(metrics.tracked_records, 6);
        assert_eq!(metrics.accepted_count, 1);
        assert_eq!(metrics.pending_count, 1);
        assert_eq!(metrics.confirmed_count, 3);
        assert_eq!(metrics.failed_count, 0);
        assert_eq!(metrics.timeout_count, 1);
        assert_eq!(metrics.inflight_count, 2);
        assert_eq!(metrics.oldest_inflight_age_ms, Some(1_200));
        assert_eq!(metrics.recent_confirmation_latency.sample_count, 3);
        assert_eq!(
            metrics.recent_confirmation_latency.avg_latency_ms,
            Some(466)
        );
        assert_eq!(
            metrics.recent_confirmation_latency.max_latency_ms,
            Some(900)
        );
        assert_eq!(
            metrics.recent_confirmation_latency.p50_latency_ms,
            Some(400)
        );
        assert_eq!(
            metrics.recent_confirmation_latency.p95_latency_ms,
            Some(900)
        );
    });
}

#[test]
fn transfer_metrics_status_ignores_future_inflight_timestamps() {
    let _guard = lock_transfer_test_state();
    super::super::with_transfer_tracker(|tracker| {
        tracker.by_action_id.insert(
            21,
            super::super::TrackedTransfer {
                action_id: 21,
                from_account_id: "player:a".to_string(),
                to_account_id: "player:b".to_string(),
                amount: 10,
                nonce: 1,
                asset_id: None,
                memo: None,
                chain_id: None,
                network_id: None,
                tx_version: None,
                tx_type: None,
                valid_until_unix_ms: None,
                max_fee: None,
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: None,
                status: TransferLifecycleStatus::Accepted,
                submitted_at_unix_ms: 2_500,
                updated_at_unix_ms: 2_500,
                error_code: None,
                error: None,
            },
        );
        tracker.action_order.push_back(21);
        let metrics = tracker.metrics_status(2_000);
        assert_eq!(metrics.inflight_count, 1);
        assert_eq!(metrics.oldest_inflight_age_ms, None);
    });
}

#[test]
fn summarize_transfer_latency_samples_sorts_and_rounds_percentiles() {
    let summary = super::super::summarize_transfer_latency_samples(vec![900, 100, 400]);
    assert_eq!(summary.sample_count, 3);
    assert_eq!(summary.avg_latency_ms, Some(466));
    assert_eq!(summary.max_latency_ms, Some(900));
    assert_eq!(summary.p50_latency_ms, Some(400));
    assert_eq!(summary.p95_latency_ms, Some(900));
}

#[test]
fn transfer_submit_handler_rejects_missing_signature() {
    let _guard = lock_transfer_test_state();
    let runtime = Arc::new(Mutex::new(NodeRuntime::new(
        NodeConfig::new(
            "node-transfer-submit-missing-signature",
            "world-transfer-submit-missing-signature",
            NodeRole::Sequencer,
        )
        .expect("node config"),
    )));

    let (public_key, _) = transfer_test_signer(11);
    let from_account_id = main_token_account_id_from_node_public_key(public_key.as_str());
    let (to_public_key, _) = transfer_test_signer(12);
    let to_account_id = main_token_account_id_from_node_public_key(to_public_key.as_str());
    let body = format!(
        r#"{{"from_account_id":"{from_account_id}","to_account_id":"{to_account_id}","amount":7,"nonce":2,"public_key":"{public_key}"}}"#
    );

    let (mut server_stream, mut client_stream) = tcp_stream_pair();
    let request = format!(
        "POST /v1/chain/transfer/submit HTTP/1.1\r\nHost: 127.0.0.1:5121\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    maybe_handle_transfer_submit_request(
        &mut server_stream,
        request.as_bytes(),
        &runtime,
        "POST",
        "/v1/chain/transfer/submit",
        "node-transfer-submit-missing-signature",
        "world-transfer-submit-missing-signature",
        Path::new("."),
    )
    .expect("handler should process request");
    drop(server_stream);

    client_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set client timeout");
    let mut response_bytes = Vec::new();
    client_stream
        .read_to_end(&mut response_bytes)
        .expect("read handler response");
    let (status, response): (u16, ChainTransferSubmitResponse) =
        decode_http_json_response(&response_bytes);
    assert_eq!(status, 400);
    assert!(!response.ok);
    assert_eq!(response.error_code.as_deref(), Some("invalid_request"));
}

#[test]
fn transfer_submit_handler_rejects_invalid_signature_and_account_auth_mismatch() {
    let _guard = lock_transfer_test_state();
    for (suffix, seed_from, seed_to, expected_error) in [
        ("invalid-signature", 13_u8, 14_u8, "invalid_signature"),
        ("auth-mismatch", 15_u8, 16_u8, "account_auth_mismatch"),
    ] {
        let node_id = format!("node-transfer-submit-{suffix}");
        let world_id = format!("world-transfer-submit-{suffix}");
        let runtime = Arc::new(Mutex::new(NodeRuntime::new(
            NodeConfig::new(node_id.as_str(), world_id.as_str(), NodeRole::Sequencer)
                .expect("node config"),
        )));

        let mut request = build_signed_transfer_request(seed_from, seed_to, 7, 2);
        let (_, from_private_key) = transfer_test_signer(seed_from);
        request.chain_id = Some(world_id.clone());
        resign_transfer_request(&mut request, from_private_key.as_str());
        if expected_error == "invalid_signature" {
            request.signature = format!("octransferauth:v2:{}", "f".repeat(128));
        } else {
            let (mismatch_public_key, _) = transfer_test_signer(17);
            request.from_account_id =
                main_token_account_id_from_node_public_key(mismatch_public_key.as_str());
        }
        let body = serde_json::to_string(&request).expect("serialize request");

        let (mut server_stream, mut client_stream) = tcp_stream_pair();
        let raw_http = format!(
            "POST /v1/chain/transfer/submit HTTP/1.1\r\nHost: 127.0.0.1:5121\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        maybe_handle_transfer_submit_request(
            &mut server_stream,
            raw_http.as_bytes(),
            &runtime,
            "POST",
            "/v1/chain/transfer/submit",
            node_id.as_str(),
            world_id.as_str(),
            Path::new("."),
        )
        .expect("handler should process request");
        drop(server_stream);

        client_stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set client timeout");
        let mut response_bytes = Vec::new();
        client_stream
            .read_to_end(&mut response_bytes)
            .expect("read handler response");
        let (status, response): (u16, ChainTransferSubmitResponse) =
            decode_http_json_response(&response_bytes);
        assert_eq!(status, 400);
        assert!(!response.ok);
        assert_eq!(response.error_code.as_deref(), Some(expected_error));
    }
}

#[test]
fn transfer_submit_handler_rejects_non_canonical_recipient_and_sender_keys() {
    let _guard = lock_transfer_test_state();
    let runtime = Arc::new(Mutex::new(NodeRuntime::new(
        NodeConfig::new("node-transfer-bad-key", "oasis7-main", NodeRole::Sequencer)
            .expect("node config"),
    )));
    let (pk, sk) = transfer_test_signer(31);
    let canonical_from = main_token_account_id_from_node_public_key(pk.as_str());
    for bad_to in [
        "agent-1",
        "alice",
        "player:bob",
        "treasury:ecosystem",
        "mtctrl:oc:pk:1111111111111111111111111111111111111111111111111111111111111111",
        "oc:pk:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let req = build_signed_transfer_request_with_accounts(
            canonical_from.clone(),
            bad_to.to_string(),
            5,
            1,
            pk.clone(),
            sk.clone(),
        );
        let body = serde_json::to_string(&req).expect("serialize");
        assert!(
            parse_transfer_submit_request(body.as_bytes()).is_err(),
            "illegal to_account_id `{bad_to}` must be rejected at parse"
        );
        let raw_http = format!(
            "POST /v1/chain/transfer/submit HTTP/1.1\r\nHost: 127.0.0.1:5121\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (mut srv, mut cli) = tcp_stream_pair();
        maybe_handle_transfer_submit_request(
            &mut srv,
            raw_http.as_bytes(),
            &runtime,
            "POST",
            "/v1/chain/transfer/submit",
            "node-transfer-bad-key",
            "oasis7-main",
            Path::new("."),
        )
        .expect("handled");
        drop(srv);
        let mut resp_bytes = Vec::new();
        cli.read_to_end(&mut resp_bytes).expect("read");
        let (status, resp): (u16, ChainTransferSubmitResponse) =
            decode_http_json_response(&resp_bytes);
        assert_eq!(status, 400, "{bad_to}");
        assert_eq!(
            resp.error_code.as_deref(),
            Some("invalid_request"),
            "{bad_to}"
        );
    }
}

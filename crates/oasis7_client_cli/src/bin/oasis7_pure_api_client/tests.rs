use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::*;

fn governance_snapshot_response() -> Value {
    serde_json::json!({"type":"snapshot", "snapshot":{"version":1,"time":0,"config":{},"model":{},"runtime_snapshot":{"governance_finality_epoch_snapshots":{"0":{"epoch_id":0}}}}})
}

#[test]
fn snapshot_response_preserves_numeric_governance_epoch_keys() {
    let raw = governance_snapshot_response();
    let before = raw.clone();
    // Presentation decoding keeps original numeric JSON keys without restoring
    // an authoritative Runtime snapshot.
    assert!(serde_json::from_value::<ViewerResponse>(raw.clone()).is_ok());
    assert!(
        serde_json::from_str::<ViewerResponse>(&serde_json::to_string(&raw).expect("wire JSON"))
            .is_ok()
    );
    let ViewerResponse::Snapshot { snapshot } = decode_viewer_response(&raw).expect("decode")
    else {
        panic!("expected snapshot");
    };
    assert!(
        snapshot.runtime_snapshot.expect("runtime")["governance_finality_epoch_snapshots"]
            .get("0")
            .is_some()
    );
    assert_eq!(raw, before);
}

#[test]
fn snapshot_response_rejects_invalid_envelopes_and_numeric_values() {
    for raw in [
        serde_json::json!({"type":"snapshot"}),
        serde_json::json!({"type":"snapshot","snapshot":null}),
        serde_json::json!({"type":"snapshot","snapshot":{}}),
        serde_json::json!({"type":"unknown"}),
    ] {
        assert_viewer_decode_err(
            &decode_viewer_response(&raw),
            "decode_viewer_response(&raw)",
        );
    }
    for value in [
        serde_json::json!("0"),
        serde_json::json!(true),
        serde_json::json!(0.0),
        serde_json::json!(-1),
    ] {
        let mut raw = governance_snapshot_response();
        raw["snapshot"]["runtime_snapshot"]["governance_finality_epoch_snapshots"]["0"]["epoch_id"] =
            value;
        assert_viewer_decode_err(
            &decode_viewer_response(&raw),
            "decode_viewer_response(&raw)",
        );
    }
    let mut raw = governance_snapshot_response();
    let epochs = raw["snapshot"]["runtime_snapshot"]["governance_finality_epoch_snapshots"]
        .as_object_mut()
        .expect("epoch map");
    let epoch = epochs.remove("0").expect("epoch");
    epochs.insert("invalid-u64".into(), epoch);
    assert_viewer_decode_err(
        &decode_viewer_response(&raw),
        "decode_viewer_response(&raw)",
    );
}

fn fixed_private_key_hex(seed: u8) -> String {
    hex::encode([seed; 32])
}

#[test]
fn session_registration_signs_binding_without_force_or_secret_output() {
    let private = fixed_private_key_hex(77);
    let request = build_signed_session_register_request(
        "player-local",
        &private,
        None,
        Some("agent-0".to_string()),
        None,
    )
    .expect("signed registration");
    assert!(!request.force_rebind);
    let proof = request.auth.as_ref().expect("proof");
    oasis7_client_api::viewer_auth::verify_session_register_auth_proof_signature(&request, proof)
        .expect("valid binding");
    let mut changed = request.clone();
    changed.requested_agent_id = Some("other-agent".to_string());
    assert_viewer_decode_err(
        &oasis7_client_api::viewer_auth::verify_session_register_auth_proof_signature(
            &changed, proof,
        ),
        "oasis7_client_api::viewer_auth::verify_session_register_auth_proof_si...",
    );
    let serialized = serde_json::to_string(&request).expect("serialize");
    assert!(!serialized.contains(&private));
}

#[test]
fn session_registration_hosted_identity_still_requires_grant() {
    let request = build_signed_session_register_request(
        "hosted-player-no-grant",
        &fixed_private_key_hex(78),
        None,
        None,
        None,
    )
    .expect("signed registration");
    assert_viewer_decode_err(
        &oasis7_client_api::viewer_auth::verify_session_register_auth_proof_signature(
            &request,
            request.auth.as_ref().expect("proof"),
        ),
        "oasis7_client_api::viewer_auth::verify_session_register_auth_proof_si...",
    );
}

#[test]
fn session_registration_cli_rejects_force_rebind() {
    let mut args = ArgCursor {
        args: vec!["register-session".to_string(), "--force-rebind".to_string()],
        pos: 0,
    };
    assert_viewer_decode_err(&parse_cli(&mut args), "parse_cli(&mut args)");
}

#[test]
fn agency_control_cli_accepts_one_exact_tagged_json_request() {
    let mut args = ArgCursor {
        args: vec![
            "agency-control".to_string(),
            "--request-json".to_string(),
            r#"{"type":"agency_control_request","request_id":"r1"}"#.to_string(),
        ],
        pos: 0,
    };
    let config = parse_cli(&mut args).expect("parse agency-control command");
    assert!(matches!(config.command, Command::AgencyControl { .. }));
    assert!(!args.has_more());
}

#[test]
fn agency_control_pure_client_sends_and_reads_matching_json_line() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test socket");
    let address = listener.local_addr().expect("socket address");
    let client_stream = TcpStream::connect(address).expect("connect test client");
    let (server_stream, _) = listener.accept().expect("accept test client");
    let mut conn = ViewerConnection {
        reader: BufReader::new(client_stream.try_clone().expect("clone client stream")),
        writer: BufWriter::new(client_stream),
        hello_ack: Value::Null,
        pending_line: String::new(),
        endpoint: "fixture".into(),
    };
    let server = thread::spawn(move || {
        let server_reader = server_stream.try_clone().expect("clone server stream");
        let mut reader = BufReader::new(server_reader);
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .expect("read request line");
        let request: Value = serde_json::from_str(request_line.trim()).expect("decode request");
        assert_eq!(request["type"], "agency_control_request");
        assert_eq!(request["request_id"], "r1");
        let mut writer = server_stream;
        serde_json::to_writer(
            &mut writer,
            &json!({"type":"agency_control_response","request_id":"r1","status":"ok"}),
        )
        .expect("write response");
        writer.write_all(b"\n").expect("write response newline");
        writer.flush().expect("flush response");
    });
    let request = json!({"type":"agency_control_request","request_id":"r1"});
    oasis7_pure_api_client_support::send_raw_json_line(&mut conn, &request)
        .expect("send agency command");
    let response =
        oasis7_pure_api_client_support::read_raw_json_line(&mut conn, Duration::from_secs(1))
            .expect("read agency response");
    assert_eq!(response["type"], "agency_control_response");
    assert_eq!(response["request_id"], "r1");
    server.join().expect("server thread");
}

#[test]
fn derive_public_key_hex_matches_signing_key() {
    let private_key_hex = fixed_private_key_hex(7);
    let derived = derive_public_key_hex(private_key_hex.as_str()).expect("derive public key");
    let signing_key = SigningKey::from_bytes(&[7; 32]);
    assert_eq!(derived, hex::encode(signing_key.verifying_key().to_bytes()));
}

#[test]
fn build_signed_agent_chat_request_attaches_auth_and_intent_seq() {
    let private_key_hex = fixed_private_key_hex(8);
    let request = build_signed_agent_chat_request(
        "agent-0",
        "player-1",
        "hello",
        private_key_hex.as_str(),
        None,
        Some(42),
        Some(9),
    )
    .expect("signed chat request");
    assert_eq!(request.player_id.as_deref(), Some("player-1"));
    assert_eq!(request.intent_tick, Some(42));
    assert_eq!(request.intent_seq, Some(9));
    assert!(request.auth.is_some());
    assert!(request.public_key.is_some());
}

#[test]
fn build_signed_prompt_apply_request_supports_clear_and_set() {
    let private_key_hex = fixed_private_key_hex(9);
    let request = build_signed_prompt_apply_request(
        "agent-0",
        "player-1",
        private_key_hex.as_str(),
        None,
        Some("tester".to_string()),
        Some(Some("system".to_string())),
        Some(None),
        None,
        false,
        &prompt_write::PromptIdentity {
            request_id: "apply-clear-set".into(),
            authority_epoch: "authority-A".into(),
            session_epoch: 7,
            binding_epoch: 9,
            expected_version: 3,
            strong_auth_grant: None,
        },
    )
    .expect("signed prompt apply request");
    assert_eq!(request.request_id.as_deref(), Some("apply-clear-set"));
    assert_eq!(request.expected_version, Some(3));
    assert_eq!(request.updated_by.as_deref(), Some("tester"));
    assert_eq!(
        request.system_prompt_override,
        Some(Some("system".to_string()))
    );
    assert_eq!(request.short_term_goal_override, Some(None));
    assert!(request.auth.is_some());
}

#[test]
fn build_signed_gameplay_action_request_attaches_auth() {
    let private_key_hex = fixed_private_key_hex(10);
    let request = build_signed_gameplay_action_request(
        "build_factory_smelter_mk1",
        "runtime-agent-0",
        None,
        "player-1",
        private_key_hex.as_str(),
        None,
    )
    .expect("signed gameplay action request");
    assert_eq!(request.action_id, "build_factory_smelter_mk1");
    assert_eq!(request.target_agent_id, "runtime-agent-0");
    assert_eq!(request.player_id, "player-1");
    assert!(request.public_key.is_some());
    assert!(request.auth.is_some());
}

#[test]
fn terminal_agent_chat_waits_past_ack_for_reply_or_error() {
    let ack = ViewerResponse::AgentChatAck {
        ack: oasis7_proto::viewer::AgentChatAck {
            auth_nonce: None,
            agent_id: "agent-0".to_string(),
            accepted_at_tick: 7,
            message_len: 5,
            player_id: Some("player-1".to_string()),
            intent_tick: Some(7),
            intent_seq: Some(9),
            idempotent_replay: false,
            intent_id: None,
            accepted_event_seq: None,
            status: None,
            receipt_ref: None,
            replaced_by: None,
        },
    };
    assert!(!terminal_agent_chat(&ack));

    let spoke = ViewerResponse::Event {
        event: serde_json::from_value(serde_json::json!({"id":1,"time":8,"kind":{"type":"AgentSpoke","data":{"agent_id":"agent-0","location_id":"loc-1","message":"reply","target_agent_id":"agent-0"}}})).unwrap(),
    };
    assert!(terminal_agent_chat(&spoke));

    let error = ViewerResponse::AgentChatError {
        error: oasis7_proto::viewer::AgentChatError {
            code: "provider_unreachable".to_string(),
            message: "provider failed".to_string(),
            agent_id: Some("agent-0".to_string()),
        },
    };
    assert!(terminal_agent_chat(&error));
}

#[test]
fn collect_until_reports_timeout_when_peer_stays_open() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let addr = listener.local_addr().expect("listener addr");
    let (request_seen_tx, request_seen_rx) = mpsc::channel();
    let (release_server_tx, release_server_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept client");
        let reader_stream = stream.try_clone().expect("clone reader stream");
        let writer_stream = stream.try_clone().expect("clone writer stream");
        let mut reader = BufReader::new(reader_stream);
        let mut writer = writer_stream;
        let mut line = String::new();
        reader.read_line(&mut line).expect("read hello");
        let hello = ViewerResponse::HelloAck {
            server: "oasis7".to_string(),
            version: VIEWER_PROTOCOL_VERSION,
            min_version: 1,
            max_version: VIEWER_PROTOCOL_VERSION,
            capabilities: Vec::new(),
            world_id: "test-world".to_string(),
            control_profile: oasis7_proto::viewer::ViewerControlProfile::Live,
            authority_epoch: None,
        };
        writeln!(
            writer,
            "{}",
            serde_json::to_string(&hello).expect("serialize hello")
        )
        .expect("write hello");
        line.clear();
        reader.read_line(&mut line).expect("read request");
        request_seen_tx.send(()).expect("signal request observed");
        release_server_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("wait for timeout assertion to finish");
    });

    let mut conn = ViewerConnection::connect(
        addr.to_string().as_str(),
        "timeout-test-client",
        Duration::from_millis(50),
    )
    .expect("connect viewer");
    conn.send(&ViewerRequest::RequestSnapshot)
        .expect("request snapshot");
    request_seen_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("server observed request");
    let err = conn
        .collect_until(
            Duration::from_millis(50),
            terminal_snapshot,
            "waiting for snapshot response",
        )
        .expect_err("collect_until should time out");
    assert!(err.contains("timeout after"), "unexpected error: {err}");
    release_server_tx
        .send(())
        .expect("release server after timeout assertion");
    server.join().expect("server join");
}

#[cfg(unix)]
#[test]
fn pure_api_negotiates_canonical_chat_with_shipped_viewer() {
    use oasis7_legacy_viewer_host::viewer::{
        ViewerRuntimeLiveServer, ViewerRuntimeLiveServerConfig,
    };
    use oasis7_world_service::{WorldIdentity, client::WorldServiceClientConfig};
    use std::sync::{Arc, Mutex};
    let private = fixed_private_key_hex(73);
    let mut config = ViewerRuntimeLiveServerConfig::new(oasis7_simulator::WorldScenario::Minimal);
    config.world_id = "canonical-cli-fixture".into();
    config.world_service = Some(WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: "http://127.0.0.1:9".into(),
        trusted_service_public_key: derive_public_key_hex(&private).unwrap(),
        expected_world: WorldIdentity {
            world_id: config.world_id.clone(),
            genesis_digest: "fixture".into(),
        },
        scope_id: "public".into(),
        read_private_key_hex: private,
        timeout: Duration::from_millis(50),
        max_response_bytes: 1024 * 1024,
    });
    let server = Arc::new(Mutex::new(ViewerRuntimeLiveServer::new(config).unwrap()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let serving = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        ViewerRuntimeLiveServer::test_serve_shared_stream(server, socket)
    });
    let conn = ViewerConnection::connect(
        &addr.to_string(),
        "pure-api-canonical-qa",
        Duration::from_secs(2),
    )
    .unwrap();
    let capabilities = conn.hello_ack["capabilities"].as_array().unwrap().clone();
    conn.writer
        .get_ref()
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    assert!(serving.join().unwrap().is_ok());
    assert!(
        capabilities.iter().any(|v| v == "canonical_agent_chat_v1"),
        "pure API must negotiate the actual canonical chat contract: {capabilities:?}"
    );
}

#[test]
fn quote_transfer_material_cli_signs_and_projects_colocated_handoff_parity() {
    let key = fixed_private_key_hex(19);
    let raw_args = [
        "quote-transfer-material",
        "--requester-agent-id",
        "starter-agent-0",
        "--from-ledger",
        "site:site-smelter",
        "--to-ledger",
        "site:site-assembler",
        "--kind",
        "iron_ingot",
        "--amount",
        "4",
        "--distance-km",
        "0",
        "--player-id",
        "player-1",
        "--private-key-hex",
        key.as_str(),
    ];
    let mut args = ArgCursor {
        args: raw_args.into_iter().map(str::to_owned).collect(),
        pos: 0,
    };
    let Command::QuoteTransferMaterial {
        request,
        private_key_hex,
    } = parse_cli(&mut args)
        .expect("parse quote-transfer-material")
        .command
    else {
        panic!("expected QuoteTransferMaterial");
    };
    assert_eq!((request.amount, request.distance_km), (4, 0));
    let signed = build_signed_transfer_material_quote_request(request, &private_key_hex)
        .expect("sign transfer quote request");
    verify_transfer_material_quote_auth_proof(&signed, signed.auth.as_ref().expect("auth proof"))
        .expect("signature verifies against client_api contract");

    let colocated = enrich_transfer_material_quote_response(
        &Value::Null,
        json!({"type": "transfer_material_quote_preflight", "quote": {
            "path_id": "direct_colocated:site-assembler",
            "recommendation": "submit_direct_colocated_handoff",
            "distance_km": 0, "expected_loss_amount": 0, "ticks_until_arrival": 0,
        }}),
    )
    .expect("enrich colocated quote");
    assert_eq!(
        colocated["response"]["quote"]["handoff_mode"],
        "direct_colocated"
    );
    assert_eq!(
        colocated["response"]["quote"]["colocated_slot_exempt"],
        true
    );

    let transit = enrich_transfer_material_quote_response(
        &Value::Null,
        json!({"type": "transfer_material_quote_preflight", "quote": {
            "path_id": null, "recommendation": "wait_for_transit_capacity", "distance_km": 200,
        }}),
    )
    .expect("enrich transit quote");
    assert_eq!(
        transit["response"]["quote"]["handoff_mode"],
        "transit_logistics"
    );
    assert_eq!(transit["response"]["quote"]["colocated_slot_exempt"], false);
}

#[test]
fn quote_schedule_recipe_cli_signs_and_preserves_three_tier_liquidity_presets() {
    let key = "22".repeat(32);
    let raw = [
        "quote-schedule-recipe",
        "--factory-id",
        "factory.smelter.mk1",
        "--recipe-id",
        "recipe.smelter.iron_ingot",
        "--batches",
        "6",
        "--player-id",
        "player-1",
        "--private-key-hex",
        key.as_str(),
    ];
    let mut args = ArgCursor {
        args: raw.into_iter().map(str::to_owned).collect(),
        pos: 0,
    };
    let Command::QuoteScheduleRecipe {
        request,
        private_key_hex,
    } = parse_cli(&mut args).unwrap().command
    else {
        panic!("expected QuoteScheduleRecipe");
    };
    assert_eq!(request.batches, 6);
    let signed = build_signed_schedule_recipe_quote_request(request, &private_key_hex).unwrap();
    verify_schedule_recipe_quote_auth_proof(&signed, signed.auth.as_ref().unwrap()).unwrap();
    let out = enrich_schedule_recipe_quote_response(&Value::Null, json!({"type": "schedule_recipe_quote_preflight", "quote": {"durability_power_surcharge": 12, "batch_presets": [1, 2, 3]}})).unwrap();
    assert_eq!(
        out["response"]["quote"]["batch_presets"]
            .as_array()
            .map(Vec::len),
        Some(3)
    );
    assert_eq!(out["response"]["quote"]["durability_power_surcharge"], 12);
}

#[test]
fn capability_action_cli_signs_and_projects_dual_clearance_parity() {
    let k = fixed_private_key_hex(29);
    for id in [
        "commission_capability_module_rack",
        "clear_byproduct_to_sink:factory.smelter.mk1:slag:4",
        "build_factory_assembler_mk1_slag_backfill",
    ] {
        let cmd = format!(
            "gameplay-action --action-id {id} --target-agent-id a0 --player-id p1 --private-key-hex {k}"
        );
        let args = cmd.split_whitespace().map(str::to_owned).collect();
        assert!(
            matches!(parse_cli(&mut ArgCursor { args, pos: 0 }).unwrap().command, Command::GameplayAction { action_id, .. } if action_id == id)
        );
        let req = build_signed_gameplay_action_request(id, "a0", None, "p1", &k, None).unwrap();
        verify_gameplay_action_auth_proof(&req, req.auth.as_ref().unwrap()).unwrap();
    }
    let raw_gp = json!({
        "available_actions": [{"action_id": "commission_capability_logistics_drone", "label": "Mount"}, {"action_id": "clear_byproduct_to_sink", "label": "[BACKPRESSURE] Clear"}, {"action_id": "build_factory_assembler_mk1_slag_backfill", "label": "Backfill"}],
        "preflight_intent_echo": {"risk_posture": "balanced", "readiness": {"phase": "draft_preview_only"}},
        "preflight_intent_echo_presets": {"halt_on_risk": {"risk_posture": "halt_on_risk"}, "balanced": {"risk_posture": "balanced"}, "sprint_to_cap": {"risk_posture": "sprint_to_cap"}},
        "latest_outcome_dispatch": {"receipt_id": "recipe_receipt:77", "primary_causal_pivot": "steady_batch_completed", "issues_ledger_reward": false},
        "harvest_unpack_header": {"display_priority": "top_harvest_first", "yielded_to_safety_reconciliation": false, "last_acknowledged_seq": 4},
        "agent_service_record": {"agent_id": "a0", "canonical_label": "Agent a0", "visible_custom_callsign": "Iron Vanguard", "badges": [{"kind": "first_ingot_founder"}, {"kind": "high_radiation_completions", "value": 2}]}
    });
    let gp = oasis7_pure_api_client_support::enrich_player_gameplay_capability_summary(raw_gp);
    assert_eq!(gp["capability_backpressure"]["is_backpressured"], true);
    assert_eq!(
        gp["capability_backpressure"]["clearance_paths"]["slag_subgrade_backfill"][0]["action_id"],
        "build_factory_assembler_mk1_slag_backfill"
    );
    assert_eq!(
        gp["preflight_intent_echo"]["readiness"]["phase"],
        "draft_preview_only"
    );
    assert_eq!(
        gp["preflight_intent_echo_presets"]["sprint_to_cap"]["risk_posture"],
        "sprint_to_cap"
    );
    assert_eq!(
        gp["latest_outcome_dispatch"]["receipt_id"],
        "recipe_receipt:77"
    );
    assert_eq!(
        gp["harvest_unpack_header"]["display_priority"],
        "top_harvest_first"
    );
    assert_eq!(
        gp["agent_service_record"]["visible_custom_callsign"],
        "Iron Vanguard"
    );
    assert_eq!(
        gp["agent_service_record"]["badges"][0]["kind"],
        "first_ingot_founder"
    );
    let sub_gp = oasis7_pure_api_client_support::enrich_player_gameplay_capability_summary(json!({
        "available_actions": [],
        "subsurface_site_masks": {
            "site.alpha": {
                "unrevealed_subsurface_layer": true,
                "reward_tier": "ancient_salvage_cache",
                "bonus_stacks": [{"kind": "hardware_part", "amount": 2}],
                "reveal_mining_cycles_threshold": 4
            }
        },
        "subsurface_pocket_reveals": [{"site_id": "site.beta", "reward_tier": "rich_ore_pocket"}],
        "latest_outcome_dispatch": {"receipt_id": "subsurface_reveal:site.beta", "primary_causal_pivot": "subsurface_pocket_revealed"}
    }));
    let alpha_mask = &sub_gp["subsurface_site_masks"]["site.alpha"];
    assert_eq!(alpha_mask["unrevealed_subsurface_layer"], true);
    for secret in [
        "reward_tier",
        "bonus_stacks",
        "bonus_kind",
        "bonus_qty",
        "reveal_mining_cycles_threshold",
        "reveal_threshold_batches",
    ] {
        assert!(alpha_mask.get(secret).is_none(), "CLI leaked `{secret}`");
    }
    assert_eq!(
        sub_gp["subsurface_pocket_reveals"][0]["reward_tier"],
        "rich_ore_pocket"
    );
    assert_eq!(
        sub_gp["latest_outcome_dispatch"]["primary_causal_pivot"],
        "subsurface_pocket_revealed"
    );
}

#[test]
fn cliffhanger_and_relief_echo_parity_preserves_window_and_strips_forbidden_keys() {
    for (bps, should_show) in [
        (6_900_u32, false),
        (7_000, true),
        (9_500, true),
        (10_000, false),
    ] {
        let raw_gp = json!({
            "available_actions": [],
            "next_dispatch_cliffhanger": {"milestone_id": "job-1", "progress_bps": bps, "completed_units": bps / 100, "target_units": 100},
            "async_relief_echoes": [{"settlement_id": "r-1", "crisis_context_tag": "dust_storm", "cumulative_unique_assisted_count": 2, "issues_ledger_reward": false, "taker_balance": 99, "custom_callsign": "secret", "taker_agent_id": "t-1"}]
        });
        let gp = oasis7_pure_api_client_support::enrich_player_gameplay_capability_summary(raw_gp);
        assert_eq!(gp.get("next_dispatch_cliffhanger").is_some(), should_show);
        if should_show {
            assert_eq!(gp["next_dispatch_cliffhanger"]["progress_bps"], bps);
        }
        let echo_text = gp["async_relief_echoes"].to_string();
        for key in [
            "taker_balance",
            "taker_electricity",
            "taker_route",
            "taker_intent",
            "custom_callsign",
            "provider_custom_callsign",
            "taker_custom_callsign",
            "taker_agent_id",
            "taker_material_ledger",
            "taker_private_state",
        ] {
            assert!(!echo_text.contains(key), "forbidden key leaked: {key}");
        }
    }
    let cf_gp = oasis7_pure_api_client_support::enrich_player_gameplay_capability_summary(json!({
        "available_actions": [],
        "latest_outcome_dispatch": {
            "receipt_id": "recipe_receipt:9",
            "policy_credit": {"preserved_electricity_units": 10},
            "posture_tradeoff": {"tradeoff_kind": "electricity_drawdown_near_floor"}
        },
        "async_relief_echoes": [{"settlement_id": "r-2", "relief_kind": "micro_depot_resupply_served", "crisis_context_tag": "dust_storm", "cumulative_unique_assisted_count": 1, "issues_ledger_reward": false}]
    }));
    assert_eq!(
        cf_gp["latest_outcome_dispatch"]["policy_credit"]["preserved_electricity_units"],
        10
    );
    assert_eq!(
        cf_gp["latest_outcome_dispatch"]["posture_tradeoff"]["tradeoff_kind"],
        "electricity_drawdown_near_floor"
    );
    assert_eq!(
        cf_gp["async_relief_echoes"][0]["relief_kind"],
        "micro_depot_resupply_served"
    );
}

#[test]
fn quote_declare_war_cli_signs_request_and_preserves_logistics_runway_response() {
    let priv_hex = fixed_private_key_hex(81);
    let mut args = ArgCursor {
        args: vec![
            "quote-declare-war".into(),
            "--aggressor-alliance-id".into(),
            "alliance.red".into(),
            "--defender-alliance-id".into(),
            "alliance.blue".into(),
            "--intensity".into(),
            "2".into(),
            "--player-id".into(),
            "player-a".into(),
            "--private-key-hex".into(),
            priv_hex.clone(),
        ],
        pos: 0,
    };
    let cfg = parse_cli(&mut args).expect("parse quote-declare-war");
    let Command::QuoteDeclareWar {
        request,
        private_key_hex,
    } = cfg.command
    else {
        panic!("expected QuoteDeclareWar");
    };
    let signed =
        build_signed_war_declaration_quote_request(request, &private_key_hex).expect("sign");
    oasis7_client_api::viewer_auth::verify_war_declaration_quote_auth_proof(
        &signed,
        signed.auth.as_ref().expect("proof"),
    )
    .expect("valid signature");
    let out = enrich_war_declaration_quote_response(
        &json!({"type":"hello_ack"}),
        json!({"type":"war_declaration_quote_preflight","quote":{"settlement_path":"checkpoint_logistics_v1","estimated_supply_runway_windows":3,"defender_hold_threshold":15}}),
    )
    .expect("enrich war quote");
    assert_eq!(
        out["response"]["quote"]["estimated_supply_runway_windows"],
        3
    );
}

#[test]
fn set_agent_custom_callsign_agency_control_cli_and_service_record_enrichment_parity() {
    let req_json = json!({
        "type": "agency_control_request",
        "request_id": "callsign-req-1",
        "player_id": "player-a",
        "agent_id": "agent-a",
        "world_id": "world-a",
        "reorg_epoch": 0,
        "command": {"operation": "set_agent_custom_callsign", "custom_callsign": "Ironclad-1"}
    })
    .to_string();
    let mut args = ArgCursor {
        args: vec!["agency-control".into(), "--request-json".into(), req_json],
        pos: 0,
    };
    let cfg = parse_cli(&mut args).expect("parse set_agent_custom_callsign agency-control");
    assert!(matches!(cfg.command, Command::AgencyControl { .. }));
    let gp = oasis7_pure_api_client_support::enrich_player_gameplay_capability_summary(json!({
        "available_actions": [],
        "agent_service_record": {
            "agent_id": "agent-a",
            "visible_custom_callsign": "Ironclad-1",
            "badges": [
                {"kind": "first_ingot_founder"},
                {"kind": "high_radiation_veteran"},
                {"kind": "low_battery_clutch_return"},
                {"kind": "zero_loss_courier_streak"}
            ]
        }
    }));
    assert_eq!(
        gp["agent_service_record"]["visible_custom_callsign"],
        "Ironclad-1"
    );
    assert_eq!(
        gp["agent_service_record"]["badges"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

fn assert_viewer_decode_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

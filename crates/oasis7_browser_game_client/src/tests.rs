use super::*;
#[path = "owner_industry_tests.rs"]
mod owner_industry;
#[test]
fn canonical_codec_and_digest_match_shared_contract() {
    let value =
        serde_json::json!({"negative":-7,"fraction":1.5,"large":18_446_744_073_709_551_615_u64});
    let json = value.to_string();
    assert_eq!(
        signing("view", &json).unwrap(),
        ws::signing_bytes("view", &value).unwrap()
    );
    assert_eq!(
        digest("view", &json).unwrap(),
        ws::request_digest("view", &value).unwrap()
    );
}
#[test]
fn signed_response_rejects_wrong_request_domain_key_and_tampering() {
    let secret = "07".repeat(32);
    let request = serde_json::json!({"world":"test"});
    let signed_request = ws::sign_read_request("view", request.clone(), &secret).unwrap();
    let response = ws::sign_service_response(
        "view",
        ws::request_digest("view", &request).unwrap(),
        serde_json::json!({"ok":true}),
        &secret,
    )
    .unwrap();
    let json = serde_json::to_string(&response).unwrap();
    assert_eq!(
        verify(
            "view",
            &request.to_string(),
            &json,
            &signed_request.subject_public_key
        )
        .unwrap(),
        "{\"ok\":true}"
    );
    assert_browser_game_client_err(
        &verify("view", "{}", &json, &signed_request.subject_public_key),
        "verify(\"view\", \"{}\", &json, &signed_request.subject_public_key)",
    );
    assert_browser_game_client_err(
        &verify(
            "other",
            &request.to_string(),
            &json,
            &signed_request.subject_public_key,
        ),
        "verify( \"other\", &request.to_string(), &json, &signed_request.subje...",
    );
    assert_browser_game_client_err(
        &verify("view", &request.to_string(), &json, &"00".repeat(32)),
        "verify(\"view\", &request.to_string(), &json, &\"00\".repeat(32))",
    );
    let altered = json.replace("true", "false");
    assert_browser_game_client_err(
        &verify(
            "view",
            &request.to_string(),
            &altered,
            &signed_request.subject_public_key,
        ),
        "verify( \"view\", &request.to_string(), &altered, &signed_request.sub...",
    );
}
#[test]
fn bounded_and_unsupported_input_fails_closed() {
    assert_eq!(
        parse::<Value>(&" ".repeat(MAX_JSON_BYTES + 1)),
        Err("input_limit")
    );
    assert_eq!(validate("unknown", "{}", "{}"), Err("unsupported_contract"));
    assert_eq!(validate("view", "{}", "{}"), Err("invalid_json"));
    assert_eq!(signing("", "{}"), Err("invalid_domain"));
}

#[test]
fn typed_describe_binds_the_trusted_world() {
    let payload = serde_json::json!({
        "contract_version":1,"world":{"world_id":"w","genesis_digest":"g"},
        "binding":{"provider_world_id":"w","branch_id":"b","finality_ref":"f",
            "reorg_generation":0,"governing_manifest_ref":"m","authority_generation":1,"permission_generation":1},
        "capabilities":[],"availability":{"readable":true,"writable":true,"recovering":false,"reason":null,"retry_after_ms":null},
        "current_view":null
    }).to_string();
    assert!(
        validate(
            "describe",
            r#"{"world_id":"w","genesis_digest":"g"}"#,
            &payload
        )
        .is_ok()
    );
    assert_eq!(
        validate(
            "describe",
            r#"{"world_id":"other","genesis_digest":"g"}"#,
            &payload
        ),
        Err("contract_mismatch")
    );
}

#[test]
fn typed_builder_verifies_signed_delegation_before_correlation() {
    use oasis7_client_api::world_service_wire::{
        AgentSignerDelegationChangeV1, WorldServicePayloadV1,
    };
    let request = AgentSignerDelegationChangeV1 {
        world_id: "w".into(),
        branch_id: "b".into(),
        agent_id: "a".into(),
        owner_binding: "o".into(),
        agent_identity_generation: 1,
        generation: 1,
        delegate_public_key: "08".repeat(32),
        revoked: false,
        nonce: 1,
    };
    let signed = ws::sign_read_request("delegation", request, &"07".repeat(32)).unwrap();
    let payload: WorldServicePayloadV1 = WorldServicePayloadV1::Delegation(signed);
    let input =
        serde_json::json!({"world":{"world_id":"w","genesis_digest":"g"},"payload":payload});
    let correlation = build::build("correlation", &input.to_string()).unwrap();
    let parsed: ws::RequestCorrelation = serde_json::from_str(&correlation).unwrap();
    assert_eq!(parsed.key.world.world_id, "w");
    let mut altered = input;
    altered["payload"]["payload"]["signature_hex"] = serde_json::json!("00".repeat(64));
    assert_eq!(
        build::build("correlation", &altered.to_string()),
        Err("contract_mismatch")
    );
    assert_eq!(build::build("prefix", "{}"), Err("invalid_json"));
    assert_eq!(build::build("arbitrary", "{}"), Err("unsupported_contract"));
}

#[test]
fn gateway_and_raw_fields_preserve_float_and_u64_signed_values() {
    let request = r#"{"amount":18446744073709551615,"ratio":1.0}"#;
    let key = ws::sign_read_request("view", (), &"07".repeat(32))
        .unwrap()
        .subject_public_key;
    let payload: Value = parse(request).unwrap();
    let response = ws::sign_service_response(
        "view",
        digest("view", request).unwrap(),
        payload,
        &"07".repeat(32),
    )
    .unwrap();
    let gateway =
        serde_json::json!({"ok":true,"api_version":2,"world_response":response}).to_string();
    let verified = verify_gateway("view", request, &gateway, &key).unwrap();
    assert!(verified.contains("18446744073709551615"));
    assert!(verified.contains("1.0"));
    let field = build::build(
        "field",
        &serde_json::json!({"json":verified,"path":["amount"]}).to_string(),
    )
    .unwrap();
    assert_eq!(field, "18446744073709551615");
    let failure = serde_json::json!({"ok":true,"world_response":response,"upstream_read_error":{}})
        .to_string();
    assert_eq!(
        verify_gateway("view", request, &failure, &key),
        Err("gateway_rejected")
    );
}

#[test]
fn participant_admission_pins_issuer_and_namespace() {
    use oasis7_agent_api::game::*;
    let namespace = GameIdentityNamespaceV1 {
        service_id: "s".into(),
        environment_id: "e".into(),
        instance_epoch: DecimalU64(1),
    };
    let key = ws::sign_read_request("unused", (), &"07".repeat(32))
        .unwrap()
        .subject_public_key;
    let registration = GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: "op".into(),
        identity_namespace: namespace.clone(),
        account_id: "acct".into(),
        world_id: "w".into(),
        genesis_digest: "g".into(),
        owner_public_key: key.clone(),
        owner_key_version: DecimalU64(1),
    };
    let owner = ws::sign_read_request(
        GAME_PARTICIPANT_REGISTER_DOMAIN,
        registration.clone(),
        &"07".repeat(32),
    )
    .unwrap();
    let admission = GameParticipantAdmissionV1 {
        api_rev: 1,
        business_digest: oasis7_client_api::world_service_correlation::participant_business_digest(
            &registration,
        )
        .unwrap(),
        identity_namespace: namespace.clone(),
        account_id: "acct".into(),
        world_id: "w".into(),
        genesis_digest: "g".into(),
        owner_public_key: key,
        branch_id: "b".into(),
        reorg_epoch: DecimalU64(0),
        policy_generation: DecimalU64(1),
        valid_from_tick: DecimalU64(1),
        valid_until_tick: DecimalU64(20),
    };
    let admission = ws::sign_read_request(
        GAME_PARTICIPANT_ADMISSION_DOMAIN,
        admission,
        &"08".repeat(32),
    )
    .unwrap();
    let mut request = serde_json::json!({"owner":owner,"namespace":namespace,"issuerPublicKey":admission.subject_public_key});
    let payload = serde_json::to_string(&admission).unwrap();
    assert!(validate("participant_admission", &request.to_string(), &payload).is_ok());
    request["issuerPublicKey"] = serde_json::json!("00".repeat(32));
    assert_eq!(
        validate("participant_admission", &request.to_string(), &payload),
        Err("contract_mismatch")
    );
}

#[test]
fn raw_replace_preserves_unrelated_protocol_numbers() {
    let value = build::build("replace", &serde_json::json!({
        "json":r#"{"current_public_context":{"tick":1},"proof":{"n":18446744073709551615,"f":1.0}}"#,
        "path":["current_public_context"],"value_json":r#"{"tick":2}"#
    }).to_string()).unwrap();
    assert!(value.contains("18446744073709551615"));
    assert!(value.contains("1.0"));
    assert!(value.contains("\"tick\":2"));
}

#[test]
fn formal_owner_lookup_verifies_the_entire_request_and_only_qualified_terminal_results() {
    use oasis7_client_api::world_service::participant_discovery::formal_issuer::OWNER_LOOKUP_PATH;
    let (q, correlation) = signed_task_lookup();
    let domain = OWNER_LOOKUP_PATH;
    let key = ws::sign_read_request("service", (), &"09".repeat(32))
        .unwrap()
        .subject_public_key;
    let mut result = ws::IntentResponse::<Value> {
        contract_version: 1,
        formal_profile: Some(ws::FormalReadProfileV1::controlled()),
        execution_evidence_scope: None,
        gameplay_submit_tick: None,
        terminal_recovery_authority: None,
        correlation,
        outcome: ws::IntentOutcome::Rejected {
            reason: ws::WorldServiceErrorKind::Unauthorized,
            rejection_code: None,
        },
    };
    let sign = |reply: &ws::IntentResponse<Value>| {
        encode(
            &ws::sign_service_response(
                domain,
                ws::request_digest(domain, &q).unwrap(),
                reply,
                &"09".repeat(32),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let wire = encode(&q).unwrap();
    let response = sign(&result);
    assert!(verify(domain, &wire, &response, &key).is_ok());
    let mut changed = q.clone();
    changed.publication.checkpoint_digest = "bb".repeat(32);
    assert_browser_game_client_err(
        &verify(domain, &encode(&changed).unwrap(), &response, &key),
        "verify(domain, &encode(&changed).unwrap(), &response, &key)",
    );
    assert_browser_game_client_err(
        &verify(ws::LOOKUP_PATH, &wire, &response, &key),
        "verify(ws::LOOKUP_PATH, &wire, &response, &key)",
    );
    result.formal_profile = None;
    assert_browser_game_client_err(
        &verify(domain, &wire, &sign(&result), &key),
        "verify(domain, &wire, &sign(&result), &key)",
    );
    result.formal_profile = Some(ws::FormalReadProfileV1::controlled());
    result.outcome = ws::IntentOutcome::Unknown;
    assert_browser_game_client_err(
        &verify(domain, &wire, &sign(&result), &key),
        "verify(domain, &wire, &sign(&result), &key)",
    );
}

fn signed_task_lookup() -> (
    ws::participant_discovery::formal_issuer::OwnerLookupV1,
    ws::RequestCorrelation,
) {
    use oasis7_agent_api::game::{DecimalU64, GAME_TASK_CREATE_DOMAIN, GameTaskCreateV1};
    use oasis7_client_api::world_service::participant_discovery::formal_issuer::{
        OwnerLookupV1, PublicationV1,
    };
    use oasis7_client_api::world_service_wire::{AuthenticatedLookup, WorldServicePayloadV1};
    let secret = "07".repeat(32);
    let world = ws::WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    };
    let task = GameTaskCreateV1 {
        api_rev: 1,
        client_operation_id: "op".into(),
        world_id: world.world_id.clone(),
        genesis_digest: world.genesis_digest.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: "agent".into(),
        owner_binding: "player".into(),
        owner_generation: DecimalU64(1),
    };
    let original = WorldServicePayloadV1::GameTaskCreate(
        ws::sign_read_request(GAME_TASK_CREATE_DOMAIN, task, &secret).unwrap(),
    );
    let correlation =
        oasis7_client_api::world_service_correlation::derive_correlation(world.clone(), &original)
            .unwrap();
    let publication = PublicationV1 {
        anchor: ws::FormalReadAnchorRefV1 {
            position: 2,
            record_id: "ab".repeat(32),
            active_authority_id: "cd".repeat(32),
        },
        checkpoint_digest: "ef".repeat(32),
        authority_context: "dd".repeat(32),
    };
    let read = ws::sign_read_request(
        ws::VIEW_PATH,
        ws::ReadWorldViewRequest {
            contract_version: 1,
            world,
            observation_nonce: Some("aa".repeat(32)),
            scope_id: "agent:agent".into(),
            formal_anchor: Some(publication.anchor.clone()),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        },
        &secret,
    )
    .unwrap();
    let q = OwnerLookupV1 {
        schema_version: 1,
        publication,
        read,
        lookup: AuthenticatedLookup {
            request: ws::LookupIntentRequest {
                contract_version: 1,
                key: correlation.key.clone(),
            },
            original,
        },
    };
    (q, correlation)
}

fn assert_browser_game_client_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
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

#[test]
fn retire_context_enforces_reason_specific_tick_window() {
    use oasis7_agent_api::game::{GameTaskControlV1, GameTaskFenceV1, TaskContextIdentityV1};
    use oasis7_client_api::world_service_wire::{TaskSchedulerIntentV1, TaskSchedulerOperationV1};
    let public = ws::sign_read_request("key", (), &"07".repeat(32))
        .unwrap()
        .subject_public_key;
    let control: GameTaskControlV1 = serde_json::from_value(serde_json::json!({
        "schema_revision": 1,
        "task_id": "task",
        "world_id": "world",
        "genesis_digest": "genesis",
        "branch_id": "main",
        "reorg_epoch": "0",
        "agent_id": "a",
        "owner_binding": "owner",
        "owner_generation": "1",
        "owner_public_key": public,
        "task_revision": "3",
        "task_status": "active",
        "latest_goal_revision": "1",
        "active_goal_revision": "1",
        "active_goal_reference": {
            "goal_revision": "1",
            "goal_ref": "cd".repeat(32),
            "prepare_operation_id": "goal",
            "publish_operation_id": "publish",
            "activation_committed_height": "2"
        },
        "executor_epoch": "1",
        "executor_id": "executor",
        "executor_binding": {
            "executor_id": "executor",
            "executor_public_key": public,
            "delegation_generation": "1",
            "executor_epoch": "1"
        },
        "created_operation_id": "create"
    }))
    .unwrap();
    let context: TaskContextIdentityV1 = serde_json::from_value(serde_json::json!({
        "schema_revision": 1,
        "fence": GameTaskFenceV1::from_control(&control),
        "agent_session_id": "session",
        "agent_turn_id": "turn",
        "decision_request_id": "request",
        "retry_seq": 1,
        "transport_attempt": 1,
        "request_commitment": format!("blake3:{}", "11".repeat(32)),
        "context_commitment": format!("blake3:{}", "22".repeat(32)),
        "provider_invocation_commitment": format!("blake3:{}", "33".repeat(32)),
        "valid_until_tick": "16"
    }))
    .unwrap();
    let view_at = |tick: u64| {
        let commit = ws::CommitRef {
            world: ws::WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            binding: ws::ExecutionBinding {
                provider_world_id: "world".into(),
                branch_id: "main".into(),
                finality_ref: "finality".into(),
                reorg_generation: 0,
                governing_manifest_ref: "manifest".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: tick,
            execution_block_hash: "block".into(),
            state_root_ref: "root".into(),
        };
        ws::ReadWorldViewResponse::<Value> {
            formal_profile: None,
            formal_proof: None,
            contract_version: 1,
            execution_evidence_scope: None,
            version: ws::ProjectionVersion {
                commit: commit.clone(),
                projection_revision: "v1".into(),
                visibility_scope: "agent:a".into(),
            },
            logical_tick: tick,
            continuation: ws::EventCursor {
                stream_id: "events".into(),
                scope_id: "agent:a".into(),
                era: 0,
                sequence: 0,
                commit,
            },
            view: serde_json::json!({
                "game_task_control": control,
                "runtime_binding": {
                    "world_id": "world",
                    "branch_id": "main",
                    "finality_epoch": 0,
                    "finality_block_hash": null,
                    "finality_status": "pending",
                    "base_tick": tick,
                    "base_world_hash": format!("blake3:{}", "1".repeat(64)),
                    "reorg_epoch": 0,
                    "runtime_manifest_hash": format!("blake3:{}", "2".repeat(64))
                }
            }),
        }
    };
    let context_json = serde_json::to_string(&context).unwrap();
    let unexpired_view = serde_json::to_string(&view_at(4)).unwrap();
    let expired_view = serde_json::to_string(&view_at(17)).unwrap();

    // Unexpired executor_aborted succeeds at tick 4 and fails after tick 16.
    let aborted: TaskSchedulerIntentV1 = serde_json::from_str(
        &build::build(
            "retire_context",
            &serde_json::json!({
                "context_json": context_json,
                "view_json": unexpired_view,
                "reason": "executor_aborted"
            })
            .to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        aborted.operation,
        TaskSchedulerOperationV1::TaskProviderFailure { ref reason, .. } if reason == "executor_aborted"
    ));
    assert_eq!(
        build::build(
            "retire_context",
            &serde_json::json!({
                "context_json": context_json,
                "view_json": expired_view,
                "reason": "executor_aborted"
            })
            .to_string(),
        ),
        Err("contract_mismatch")
    );

    // Default (omitted reason) remains context_expired and requires tick > 16.
    assert_eq!(
        build::build(
            "retire_context",
            &serde_json::json!({
                "context_json": context_json,
                "view_json": unexpired_view
            })
            .to_string(),
        ),
        Err("contract_mismatch")
    );
    let retired: TaskSchedulerIntentV1 = serde_json::from_str(
        &build::build(
            "retire_context",
            &serde_json::json!({
                "context_json": context_json,
                "view_json": expired_view
            })
            .to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        retired.operation,
        TaskSchedulerOperationV1::TaskProviderFailure { ref reason, .. } if reason == "context_expired"
    ));
}

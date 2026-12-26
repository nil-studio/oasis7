use super::*;

#[test]
fn tofu_pin_creation_explicit_override_https_enforcement_and_drift_rejection() {
    let root = temp_state_dir("tofu");
    let _seal = machine_seal::load_or_create(&root.0).unwrap();
    let (_, service_pk) = service_key_pair();

    // Non-HTTPS endpoints must be rejected when test_loopback is false.
    assert!(
        pin_or_verify_trust_with_test_loopback(&root.0, "http://entry.example", None, None, false)
            .is_err(),
        "plaintext HTTP endpoint must fail closed"
    );
    assert!(
        pin_or_verify_trust_with_test_loopback(&root.0, "http://127.0.0.1:8080", None, None, false)
            .is_err(),
        "loopback HTTP without test_loopback must fail closed"
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let alt_service_pk = hex::encode(
        SigningKey::from_bytes(&[88u8; 32])
            .verifying_key()
            .to_bytes(),
    );
    let view_ok = discovery_json("world", "genesis", &service_pk, "1");
    let view_drift = discovery_json("world", "genesis", &alt_service_pk, "1");

    let server = thread::spawn(move || {
        // 1. Mismatched explicit pin check -> discovery ok, pin rejected, no file written
        // 2. First TOFU pin creation -> discovery ok, file written
        // 3. Subsequent verification -> discovery ok, succeeds
        // 4. Subsequent verification with drifted service public key -> fails closed
        for (idx, body) in [&view_ok, &view_ok, &view_ok, &view_drift]
            .into_iter()
            .enumerate()
        {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, _) = read_http(&mut stream);
            assert!(
                path.ends_with("/entry/discovery"),
                "call {idx} unexpected path {path}"
            );
            write_http(&mut stream, 200, body, None);
        }
    });

    // 1. Explicit pin mismatch fails closed without persisting trust-pin.v1.json
    let wrong_explicit = TrustPinV1 {
        endpoint: endpoint.clone(),
        audience: "https://identity.example".into(),
        identity_service_id: "identity".into(),
        environment_id: "test".into(),
        identity_instance_epoch: DecimalU64(1),
        world: WorldIdentity {
            world_id: "other-world".into(),
            genesis_digest: "genesis".into(),
        },
        world_service_public_key: service_pk.clone(),
    };
    assert!(
        pin_or_verify_trust_with_test_loopback(
            &root.0,
            &endpoint,
            Some(&wrong_explicit),
            Some("https://identity.example"),
            true
        )
        .is_err()
    );
    assert!(!root.0.join(TRUST_PIN_FILE).exists());

    // 2. First TOFU pin persists mode-0600 trust-pin.v1.json
    let pinned = pin_or_verify_trust_with_test_loopback(
        &root.0,
        &endpoint,
        None,
        Some("https://identity.example"),
        true,
    )
    .unwrap();
    assert_eq!(pinned.world_service_public_key, service_pk);
    let pin_mode = std::fs::symlink_metadata(root.0.join(TRUST_PIN_FILE))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(pin_mode, 0o600);

    // 3. Matching subsequent discovery succeeds
    let verified = pin_or_verify_trust_with_test_loopback(
        &root.0,
        &endpoint,
        Some(&pinned),
        Some("https://identity.example"),
        true,
    )
    .unwrap();
    assert_eq!(verified, pinned);

    // 4. Drifted service public key fails closed
    let drift_err = pin_or_verify_trust_with_test_loopback(
        &root.0,
        &endpoint,
        None,
        Some("https://identity.example"),
        true,
    )
    .unwrap_err();
    assert!(
        drift_err.contains("drifted from immutable trust pin"),
        "unexpected drift error: {drift_err}"
    );

    server.join().unwrap();
}

#[test]
fn self_goal_blocks_when_unsettled_operation_store_write_original_exists() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("goal-blocked", &endpoint, true);

    // Populate OperationStore with a valid Prefix write original.
    let client = Client::from_authenticated_config(
        seeded.state.executor_device_config(true),
        seeded.seal.as_bytes(),
    )
    .unwrap();
    let prefix_req: TaskSchedulerIntentV1 = SchedulerIntentV1 {
        task_prefix_binding_revision: 0,
        agent_id: seeded.state.active_fence.agent_id.clone(),
        request_id: "unsettled-prefix-1".into(),
        delegation_generation: 1,
        captured_base_binding: RuntimeCognitionBaseBindingV1 {
            world_id: "world".into(),
            branch_id: "main".into(),
            finality_epoch: 1,
            finality_block_hash: None,
            finality_status: "provisional".into(),
            base_tick: 1,
            base_world_hash: format!("blake3:{}", "a".repeat(64)),
            reorg_epoch: 0,
            runtime_manifest_hash: format!("blake3:{}", "b".repeat(64)),
        },
        operation: SchedulerOperationV1::TaskProviderPrefix {
            context: TaskContextIdentityV1 {
                authority_mode: None,
                native_authorization_root: None,
                schema_revision: 1,
                fence: seeded.state.active_fence.clone(),
                agent_session_id: "session-1".into(),
                agent_turn_id: "turn-1".into(),
                decision_request_id: "decision-1".into(),
                retry_seq: 1,
                transport_attempt: 1,
                request_commitment: format!("blake3:{}", "1".repeat(64)),
                context_commitment: format!("blake3:{}", "2".repeat(64)),
                provider_invocation_commitment: format!("blake3:{}", "3".repeat(64)),
                valid_until_tick: DecimalU64(17),
            },
        },
    };
    let signed_prefix = WorldServicePayloadV1::Scheduler(
        ws::sign_read_request("scheduler", prefix_req, &hex::encode(seeded.executor_seed)).unwrap(),
    );
    let correlation = derive_correlation(seeded.state.pin.world.clone(), &signed_prefix).unwrap();
    let submit = ws::SubmitIntentRequest {
        contract_version: 1,
        correlation,
        signed_payload: signed_prefix,
        deadline_unix_ms: None,
    };
    client
        .state
        .put_client_state(
            ClientStateKind::Prefix,
            "unsettled-op-1",
            &ClientStateV1::PublicIntent(Box::new(submit)),
        )
        .unwrap();
    drop(client);

    let service_pk = seeded.state.pin.world_service_public_key.clone();
    let service_priv = seeded.service_private_hex.clone();
    let owner_calls = Arc::new(Mutex::new(0usize));
    let owner_calls_srv = owner_calls.clone();

    let server = thread::spawn(move || {
        // Expect: discovery, session (ensure_valid_self_session), session+capabilities+entry-executor/control (poll_original)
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
            } else if path.ends_with("/session") {
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version":2,"ok":true,"account":{"account_id":"acc-self-1"}}),
                    None,
                );
            } else if path.ends_with("/capabilities") {
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)}),
                    None,
                );
            } else if path.ends_with("/entry-executor/control") {
                let outer: EntryExecutorControlRequestV1 = serde_json::from_str(&body).unwrap();
                let EntryExecutorOperationV1::Lookup(lookup) = outer.operation else {
                    panic!("expected lookup for OperationStore write original");
                };
                let intent_resp: IntentResponse<Value> = IntentResponse {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation: derive_correlation(
                        WorldIdentity {
                            world_id: "world".into(),
                            genesis_digest: "genesis".into(),
                        },
                        &lookup.original,
                    )
                    .unwrap(),
                    outcome: IntentOutcome::Pending,
                };
                let signed = ws::sign_service_response(
                    LOOKUP_PATH,
                    ws::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                    intent_resp,
                    &service_priv,
                )
                .unwrap();
                write_world_response(&mut stream, &signed);
            } else if path.ends_with("/entry-owner/control") {
                *owner_calls_srv.lock().unwrap() += 1;
                panic!("self_goal must not call owner control when unsettled originals exist");
            } else {
                panic!("unexpected path: {path}");
            }
        }
    });

    let err = self_goal_with_test_loopback(
        &seeded.root.0,
        GoalContentV1 {
            goal_text: "Updated goal that must be blocked".into(),
            soft_constraints: vec![],
        },
        true,
    )
    .unwrap_err();
    assert!(
        err.contains("unsettled OperationStore write original"),
        "unexpected error: {err}"
    );
    server.join().unwrap();
    assert_eq!(*owner_calls.lock().unwrap(), 0);

    // Persisted active_fence must remain unchanged.
    let root_dir = private_storage::open_root(&seeded.root.0).unwrap();
    let persisted: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE).unwrap();
    assert_eq!(persisted.active_fence, seeded.state.active_fence);
}

#[test]
fn self_goal_prepares_publishes_verifies_and_atomically_updates_active_fence() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("goal-update", &endpoint, true);

    let new_goal = GoalContentV1 {
        goal_text: "Build smelter and produce 10 iron ingots".into(),
        soft_constraints: vec!["preserve power reserve".into()],
    };
    let service_pk = seeded.state.pin.world_service_public_key.clone();
    let service_priv = seeded.service_private_hex.clone();
    let receipt = seeded.receipt.clone();
    let control_v1 = seeded.control_v1.clone();
    let owner_pk = seeded.owner_pk.clone();
    let executor_pk = seeded.executor_pk.clone();

    let server = thread::spawn(move || {
        let mut prepared_receipt: Option<PreparedGoalReceiptV1> = None;
        let mut current_task = control_v1;
        let mut published = false;
        loop {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = read_http(&mut stream);
            if path.ends_with("/entry/discovery") {
                let disc = discovery_json("world", "genesis", &service_pk, "1");
                write_http(&mut stream, 200, &disc, None);
            } else if path.ends_with("/session") {
                let sess = json!({"api_version":2,"ok":true,"account":{"account_id":"acc-self-1"}});
                write_http(&mut stream, 200, &sess, None);
            } else if path.ends_with("/capabilities") {
                let caps = json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)});
                write_http(&mut stream, 200, &caps, None);
            } else if path.ends_with("/participant/authorize") {
                let admission = GameParticipantAdmissionV1 {
                    api_rev: 1,
                    business_digest: receipt.business_digest.clone(),
                    identity_namespace: receipt.identity_namespace.clone(),
                    account_id: receipt.account_id.clone(),
                    world_id: receipt.world_id.clone(),
                    genesis_digest: receipt.genesis_digest.clone(),
                    owner_public_key: owner_pk.clone(),
                    branch_id: "main".into(),
                    reorg_epoch: DecimalU64(0),
                    policy_generation: DecimalU64(1),
                    valid_from_tick: DecimalU64(0),
                    valid_until_tick: DecimalU64(1000),
                };
                let signed_adm = ws::sign_read_request(
                    "game_participant_admission/v1",
                    admission,
                    &service_priv,
                )
                .unwrap();
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version":2,"ok":true,"admission":signed_adm}),
                    None,
                );
            } else if path.ends_with("/participant/owner-view") {
                let req: ParticipantOwnerViewRequestV1 = serde_json::from_str(&body).unwrap();
                let resp = signed_owner_view(&req, &receipt, &current_task, &service_priv);
                write_http(&mut stream, 200, &resp, None);
            } else if path.ends_with("/entry-owner/control") {
                let outer: EntryOwnerControlRequestV1 = serde_json::from_str(&body).unwrap();
                match outer.operation {
                    EntryOwnerOperationV1::PrepareGoal(signed_prepare) => {
                        let salt = [0x42u8; 32];
                        let goal_ref = prepared_goal_commitment(&salt, &signed_prepare).unwrap();
                        let prep = PreparedGoalReceiptV1 {
                            schema_revision: 1,
                            goal_ref: goal_ref.clone(),
                            reference_salt: hex::encode(salt),
                            owner_proof: signed_prepare.clone(),
                        };
                        prepared_receipt = Some(prep.clone());
                        let signed = ws::sign_service_response(
                            GOAL_PREPARE_PATH,
                            ws::request_digest(GOAL_PREPARE_PATH, &signed_prepare).unwrap(),
                            prep,
                            &service_priv,
                        )
                        .unwrap();
                        write_world_response(&mut stream, &signed);
                    }
                    EntryOwnerOperationV1::Lookup(lookup) => {
                        let outcome = if published {
                            IntentOutcome::Committed {
                                commit: Box::new(commit_ref(11)),
                                receipt: json!({"status": "committed"}),
                            }
                        } else {
                            IntentOutcome::Unknown
                        };
                        let intent_resp: IntentResponse<Value> = IntentResponse {
                            gameplay_submit_tick: None,
                            terminal_recovery_authority: None,
                            formal_profile: None,
                            execution_evidence_scope: None,
                            contract_version: 1,
                            correlation: derive_correlation(
                                WorldIdentity {
                                    world_id: "world".into(),
                                    genesis_digest: "genesis".into(),
                                },
                                &lookup.original,
                            )
                            .unwrap(),
                            outcome,
                        };
                        let signed = ws::sign_service_response(
                            LOOKUP_PATH,
                            ws::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                            intent_resp,
                            &service_priv,
                        )
                        .unwrap();
                        write_world_response(&mut stream, &signed);
                    }
                    EntryOwnerOperationV1::Submit(submit) => {
                        published = true;
                        let prep = prepared_receipt.as_ref().unwrap();
                        let pub_op = match &submit.signed_payload {
                            WorldServicePayloadV1::GameGoalPublish(p) => {
                                p.request.client_operation_id.clone()
                            }
                            _ => panic!("expected GameGoalPublish"),
                        };
                        current_task.task_revision = DecimalU64(4);
                        current_task.latest_goal_revision = DecimalU64(2);
                        current_task.active_goal_revision = DecimalU64(2);
                        current_task.active_goal_reference = Some(GameGoalReferenceV1 {
                            goal_revision: DecimalU64(2),
                            goal_ref: prep.goal_ref.clone(),
                            prepare_operation_id: prep
                                .owner_proof
                                .request
                                .client_operation_id
                                .clone(),
                            publish_operation_id: pub_op,
                            activation_committed_height: DecimalU64(11),
                        });
                        // Keep executor binding intact across goal update
                        assert_eq!(
                            current_task
                                .executor_binding
                                .as_ref()
                                .unwrap()
                                .executor_public_key,
                            executor_pk
                        );
                        let pub_receipt = serde_json::to_value(
                            oasis7_client_api::legacy_task_results::PublishReceipt {
                                task_id: current_task.task_id.clone(),
                                task_revision: current_task.task_revision,
                                goal_reference: current_task.active_goal_reference.clone().unwrap(),
                            },
                        )
                        .unwrap();
                        let intent_resp: IntentResponse<Value> = IntentResponse {
                            gameplay_submit_tick: None,
                            terminal_recovery_authority: None,
                            formal_profile: None,
                            execution_evidence_scope: None,
                            contract_version: 1,
                            correlation: submit.correlation.clone(),
                            outcome: IntentOutcome::Committed {
                                commit: Box::new(commit_ref(11)),
                                receipt: pub_receipt,
                            },
                        };
                        let signed = ws::sign_service_response(
                            SUBMIT_PATH,
                            ws::request_digest(SUBMIT_PATH, &submit).unwrap(),
                            intent_resp,
                            &service_priv,
                        )
                        .unwrap();
                        write_world_response(&mut stream, &signed);
                    }
                    EntryOwnerOperationV1::ReadGoal(req) => {
                        let resp = CurrentGoalResponse {
                            schema_revision: 1,
                            control: current_task.clone(),
                            read_commit: commit_ref(11),
                            activation_commit: Some(commit_ref(11)),
                            active_goal: prepared_receipt.clone(),
                        };
                        let signed = ws::sign_service_response(
                            GOAL_CURRENT_PATH,
                            ws::request_digest(GOAL_CURRENT_PATH, &req).unwrap(),
                            resp,
                            &service_priv,
                        )
                        .unwrap();
                        write_world_response(&mut stream, &signed);
                        break;
                    }
                    _ => panic!("unexpected owner operation"),
                }
            } else {
                panic!("unexpected path: {path}");
            }
        }
    });

    let outcome = self_goal_with_test_loopback(&seeded.root.0, new_goal, true).unwrap();
    server.join().unwrap();
    assert_eq!(outcome.state, "confirmed");
    let new_fence = outcome.active_fence.expect("active fence must be returned");
    assert_eq!(new_fence.active_goal_revision, DecimalU64(2));
    assert_eq!(new_fence.task_revision, DecimalU64(4));

    // Verify self-state.v1.json was atomically updated with mode 0600.
    let root_dir = private_storage::open_root(&seeded.root.0).unwrap();
    let persisted: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE).unwrap();
    assert_eq!(persisted.active_fence, new_fence);
    let state_mode = std::fs::symlink_metadata(seeded.root.0.join(SELF_STATE_FILE))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(state_mode, 0o600);
}

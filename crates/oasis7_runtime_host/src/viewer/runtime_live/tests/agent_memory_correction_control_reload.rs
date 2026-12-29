use super::*;

#[test]
fn owner_signed_memory_correction_applies_to_matching_provider_receipt_and_reloads() {
    let _provider_lock = runtime_provider_env_lock()
        .lock()
        .expect("provider env lock");
    clear_runtime_provider_env();
    let _provider_env_cleanup = ProviderEnvironmentCleanup;
    let decision_count = std::sync::Arc::new(AtomicUsize::new(0));
    let feedback_statuses = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mock_server: RuntimeLiveMockHttpServer = spawn_runtime_live_mock_http_server_until_drop({
        let decision_count = std::sync::Arc::clone(&decision_count);
        let feedback_statuses = std::sync::Arc::clone(&feedback_statuses);
        move |request| match request.path.as_str() {
            "/v1/world-simulator/decision-context" => {
                let decoded: crate::simulator::ContinuousAgentRequestContextV1 =
                    serde_json::from_slice(request.body.as_slice())
                        .expect("decode provider decision context");
                let ordinal = decision_count.fetch_add(1, Ordering::SeqCst) + 1;
                let response = if ordinal == 4 {
                    crate::simulator::DecisionResponse {
                        decision: crate::simulator::ProviderDecision::Wait,
                        module_command: None,
                        provider_error: Some(crate::simulator::ProviderErrorEnvelope {
                            code: "provider_unauthorized".to_string(),
                            message: "test provider rejects the next decision".to_string(),
                            retryable: false,
                        }),
                        diagnostics: crate::simulator::ProviderDiagnostics::default(),
                        trace_payload: crate::simulator::ProviderTraceEnvelope::default(),
                        memory_write_intents: Vec::new(),
                    }
                } else {
                    crate::simulator::DecisionResponse {
                        decision: crate::simulator::ProviderDecision::Act {
                            action_ref: "move_agent".to_string(),
                            action: oasis7_simulator::Action::MoveAgent {
                                agent_id: decoded
                                    .base_decision_request
                                    .observation
                                    .agent_id
                                    .clone(),
                                to: format!("runtime:{ordinal}:0:0"),
                            },
                        },
                        module_command: None,
                        provider_error: None,
                        diagnostics: crate::simulator::ProviderDiagnostics::default(),
                        trace_payload: crate::simulator::ProviderTraceEnvelope::default(),
                        memory_write_intents: if ordinal == 1 {
                            vec![crate::simulator::MemoryWriteIntent {
                                scope: "session_private".to_string(),
                                summary: "initial committed observation".to_string(),
                                tags: vec!["agency-test".to_string()],
                            }]
                        } else {
                            Vec::new()
                        },
                    }
                };
                MockHttpResponse {
                    status_code: 200,
                    body: serde_json::to_string(&provider_context_response(&decoded, response))
                        .expect("encode provider decision response"),
                }
            }
            "/v1/world-simulator/feedback-context" => {
                let feedback: crate::simulator::FeedbackEnvelopeV1 =
                    serde_json::from_slice(request.body.as_slice()).expect("decode feedback");
                feedback_statuses
                    .lock()
                    .expect("feedback status lock")
                    .push(feedback.status);
                MockHttpResponse {
                    status_code: 200,
                    body: serde_json::json!({"ok": true}).to_string(),
                }
            }
            _ => MockHttpResponse {
                status_code: 404,
                body: serde_json::json!({"ok": false, "error": "not_found"}).to_string(),
            },
        }
    });
    // SAFETY: the shared provider environment lock serializes this test lane.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_DECISION_SOURCE_ENV,
            "provider_backed",
        );
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_PROVIDER_URL_ENV,
            mock_server.base_url(),
        );
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_PROVIDER_PROFILE_ENV,
            "oasis7_p0_low_freq_npc",
        );
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_EXECUTION_LANE_ENV,
            "player_parity",
        );
    }

    let lineage_path = std::env::temp_dir().join(format!(
        "oasis7-owner-memory-correction-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let world_id = format!("live-runtime-{}", WorldScenario::Minimal.as_str());
    let finality_hash =
        crate::simulator::h_v1("oasis7.viewer.test.finality-block.v1", &world_id).to_string();
    let config = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
        .with_decision_mode(ViewerLiveDecisionMode::Llm)
        .with_provider_lineage_store(lineage_path.clone())
        .with_test_cognition_runtime_binding(
            "agency-correction-branch",
            0,
            Some(finality_hash.clone()),
            "verified",
            0,
        );
    let (mut server, agent_id, public_key, private_key) = owner_server_with_config(97, config);
    super::super::provider_continuation_drains::install_cognition_scheduler(&mut server);
    server
        .world
        .test_world_mut()
        .install_test_provider_capability_fixture(agent_id.as_str())
        .expect("install Runtime provider capability fixture");

    drive_provider_action(&mut server, false).expect("first provider action commits memory");
    assert_eq!(
        server.llm_sidecar.provider_memory_store().entries().len(),
        1
    );
    drive_provider_action(&mut server, false).expect("second provider action reads the memory");
    let committed_context = server
        .llm_sidecar
        .agent_referenced_memory_context(agent_id.as_str())
        .expect("owner private context used by second decision");
    assert_eq!(committed_context["used_for_decision"], true);
    assert_eq!(
        committed_context["current_use"],
        "committed_decision_context"
    );
    let target_memory_id = committed_context["sources"][0]["memory_id"]
        .as_str()
        .expect("retrieval source identity")
        .to_string();
    let expected_revision = committed_context["revision"]
        .as_u64()
        .expect("memory revision");

    let first_correction = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-memory-correction-success-r1",
        AgencyControlOperation::CorrectMemory {
            correction_id: "correction-applied".to_string(),
            target_memory_id: target_memory_id.clone(),
            expected_revision,
            replacement_summary: "  the initial observation was inaccurate cafe\u{301}  "
                .to_string(),
        },
        1_003,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let accepted = server.handle_agency_control_request(first_correction.clone());
    assert_eq!(accepted.status, "ok", "{accepted:?}");
    assert_eq!(
        accepted.data.as_ref().unwrap()["correction"]["status"],
        "accepted"
    );
    assert!(accepted.data.as_ref().unwrap()["correction"]["runtime_receipt_id"].is_null());
    let accepted_spend = server
        .world
        .test_world()
        .agent_delegation_authorizations(agent_id.as_str())
        .expect("delegation usage")
        .first()
        .expect("owner grant")
        .spent_units;
    let replay = server.handle_agency_control_request(first_correction.clone());
    assert_eq!(replay.status, "ok", "{replay:?}");
    assert_eq!(replay.data.as_ref().unwrap()["idempotent_replay"], true);
    assert_eq!(
        server
            .world
            .test_world()
            .agent_delegation_authorizations(agent_id.as_str())
            .expect("delegation usage after replay")[0]
            .spent_units,
        accepted_spend,
        "correction replay does not debit the world grant"
    );

    let spend_before_matching_commit = accepted_spend;
    drive_provider_action(&mut server, false).expect("corrected-memory provider action commits");
    let applied_context = server
        .llm_sidecar
        .agent_referenced_memory_context(agent_id.as_str())
        .expect("committed corrected retrieval context");
    assert_eq!(applied_context["used_for_decision"], true);
    assert_eq!(
        applied_context["entries"][0]["summary"],
        "the initial observation was inaccurate café"
    );
    assert!(
        applied_context["sources"][0]["correction_refs"]
            .as_array()
            .is_some_and(|refs| refs.iter().any(|id| id == "correction-applied"))
    );
    let corrections = server
        .llm_sidecar
        .agent_memory_corrections(agent_id.as_str());
    let applied = corrections
        .iter()
        .find(|row| row.correction_id == "correction-applied")
        .expect("applied correction");
    assert_eq!(applied.status, "applied");
    let applied_receipt_id = applied
        .runtime_receipt_id
        .as_deref()
        .expect("actual committed Runtime receipt");
    let runtime_receipts = server
        .world
        .test_world()
        .agent_causal_receipts(agent_id.as_str())
        .expect("committed causal receipts");
    let applied_receipt = runtime_receipts
        .iter()
        .find(|receipt| receipt.receipt_id == applied_receipt_id)
        .expect("receipt joined to correction");
    assert_eq!(applied_receipt.disposition, "applied");
    assert!(!applied_receipt.domain_event_refs.is_empty());
    assert!(
        applied_receipt
            .correction_refs
            .iter()
            .any(|id| id == "correction-applied")
    );
    let spent_after_matching_commit = server
        .world
        .test_world()
        .agent_delegation_authorizations(agent_id.as_str())
        .expect("delegation usage after corrected action")[0]
        .spent_units;
    assert_eq!(
        spent_after_matching_commit, spend_before_matching_commit,
        "native MoveAgent authorization quotes zero electricity units"
    );
    assert_eq!(
        applied_receipt.authorization.as_ref().unwrap().cost_units,
        0
    );

    let inspect_applied = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-memory-inspect-applied-r1",
        AgencyControlOperation::Inspect,
        1_004,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let inspected = server.handle_agency_control_request(inspect_applied);
    assert_eq!(inspected.status, "ok", "{inspected:?}");
    let inspected_data = inspected.data.as_ref().unwrap();
    assert_eq!(
        inspected_data["agency"]["memory_corrections"][0]["status"],
        "applied"
    );
    assert_eq!(
        inspected_data["player_gameplay"]["primary_intent"]["agency_read_model"],
        inspected_data["agency"],
        "owner Inspect and snapshot project the same causal agency DTO"
    );
    assert_eq!(
        inspected_data["agency"]["causal_receipt"]["receipt_id"],
        applied_receipt_id
    );
    assert_eq!(
        inspected_data["agency"]["causal_receipt"]["authorization"]["spent_units"],
        spent_after_matching_commit
    );
    assert_eq!(
        inspected_data["agency"]["causal_receipt"]["authorization"]["cost_units"],
        0
    );
    let snapshot_after_applied = server.compat_snapshot(Some(PLAYER_ID));
    assert_eq!(
        serde_json::to_value(
            snapshot_after_applied
                .player_gameplay
                .as_ref()
                .and_then(|gameplay| gameplay.primary_intent.as_ref())
                .and_then(|intent| intent.agency_read_model.as_ref())
                .expect("owner snapshot agency projection")
        )
        .unwrap(),
        inspected_data["agency"]
    );

    let next_revision = applied_context["revision"]
        .as_u64()
        .expect("updated revision");
    let second_correction = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-memory-correction-ignored-r1",
        AgencyControlOperation::CorrectMemory {
            correction_id: "correction-ignored".to_string(),
            target_memory_id,
            expected_revision: next_revision,
            replacement_summary: "this follow-up context will not commit".to_string(),
        },
        1_005,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let accepted_ignored = server.handle_agency_control_request(second_correction);
    assert_eq!(accepted_ignored.status, "ok", "{accepted_ignored:?}");
    assert_eq!(
        accepted_ignored.data.as_ref().unwrap()["correction"]["status"],
        "accepted"
    );
    let failed = drive_provider_action(&mut server, true)
        .expect("nonretryable provider error terminalizes the correction");
    println!("nonretryable_provider_failure_actual={failed:?}");
    assert!(failed
        .as_deref()
        .is_some_and(|message| message.contains("unauthorized") || message.contains("provider")));
    let final_corrections = server
        .llm_sidecar
        .agent_memory_corrections(agent_id.as_str());
    assert_eq!(
        final_corrections
            .iter()
            .find(|row| row.correction_id == "correction-applied")
            .unwrap()
            .status,
        "applied"
    );
    assert_eq!(
        final_corrections
            .iter()
            .find(|row| row.correction_id == "correction-ignored")
            .unwrap()
            .status,
        "ignored"
    );
    assert_eq!(decision_count.load(Ordering::SeqCst), 4);

    let expected_receipt_ids = server
        .world
        .test_world()
        .agent_causal_receipts(agent_id.as_str())
        .expect("pre-restart receipts")
        .into_iter()
        .map(|receipt| receipt.receipt_id)
        .collect::<Vec<_>>();
    let final_spend = server
        .world
        .test_world()
        .agent_delegation_authorizations(agent_id.as_str())
        .expect("final grant usage")[0]
        .spent_units;
    assert_eq!(final_spend, spent_after_matching_commit);

    let restart_config = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
        .with_decision_mode(ViewerLiveDecisionMode::Llm)
        .with_test_cognition_runtime_binding(
            "agency-correction-branch",
            0,
            Some(finality_hash),
            "verified",
            0,
        );
    let mut restarted = ViewerRuntimeLiveServer::new(restart_config).expect("restart server");
    restarted
        .world
        .replace_test_world(server.world.test_world().clone());
    restarted
        .llm_sidecar
        .configure_provider_lineage_store(lineage_path.clone());
    restarted
        .llm_sidecar
        .restore_provider_lineage(restarted.world.test_world())
        .expect("restore memory corrections and provider lineage");
    register_runtime_session(
        &mut restarted,
        PLAYER_ID,
        Some(agent_id.as_str()),
        1_007,
        public_key.as_str(),
        private_key.as_str(),
    );
    let restart_replay = restarted.handle_agency_control_request(first_correction);
    assert_eq!(restart_replay.status, "ok", "{restart_replay:?}");
    assert_eq!(
        restart_replay.data.as_ref().unwrap()["idempotent_replay"],
        true
    );
    assert_eq!(
        restarted
            .world
            .test_world()
            .agent_delegation_authorizations(agent_id.as_str())
            .expect("reloaded grant usage")[0]
            .spent_units,
        final_spend,
        "replaying a durable correction does not repeat Runtime effect or debit"
    );
    assert_eq!(
        restarted
            .world
            .test_world()
            .agent_causal_receipts(agent_id.as_str())
            .expect("reloaded receipts")
            .into_iter()
            .map(|receipt| receipt.receipt_id)
            .collect::<Vec<_>>(),
        expected_receipt_ids
    );
    let inspect_reloaded = signed_agency_request(
        &restarted,
        agent_id.as_str(),
        "owner-memory-inspect-reloaded-r1",
        AgencyControlOperation::Inspect,
        1_008,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let reloaded = restarted.handle_agency_control_request(inspect_reloaded);
    assert_eq!(reloaded.status, "ok", "{reloaded:?}");
    let reloaded_data = reloaded.data.as_ref().unwrap();
    let reloaded_rows = reloaded_data["agency"]["memory_corrections"]
        .as_array()
        .expect("reloaded correction rows");
    assert_eq!(reloaded_rows[0]["status"], "applied");
    assert_eq!(reloaded_rows[1]["status"], "ignored");
    assert_eq!(
        reloaded_data["player_gameplay"]["primary_intent"]["agency_read_model"],
        reloaded_data["agency"]
    );
    let durable_snapshot = restarted.compat_snapshot(Some(PLAYER_ID));
    assert_eq!(
        serde_json::to_value(
            durable_snapshot
                .player_gameplay
                .as_ref()
                .and_then(|gameplay| gameplay.primary_intent.as_ref())
                .and_then(|intent| intent.agency_read_model.as_ref())
                .expect("reloaded owner snapshot agency projection")
        )
        .unwrap(),
        reloaded_data["agency"]
    );
    if let Some(output_path) = std::env::var_os("OASIS7_AGENCY_TEST_SNAPSHOT_OUT") {
        std::fs::write(
            output_path,
            serde_json::to_vec_pretty(&durable_snapshot).expect("serialize actual owner snapshot"),
        )
        .expect("write optional UI test snapshot");
    }
    assert!(
        feedback_statuses
            .lock()
            .expect("feedback statuses")
            .iter()
            .any(|status| status == "committed")
    );
    let _ = std::fs::remove_file(&lineage_path);
}

use super::*;
#[test]
fn real_tcp_five_operations_delegation_and_minimum_commit() {
    let fixture = Fixture::new();
    fixture.client.describe().unwrap();
    let original = fixture.delegation();
    fixture.client.submit(original.clone()).unwrap();
    let commit = fixture.committed(&original);
    let view = fixture
        .client
        .read_view(fixture.view(Some(commit.clone())))
        .unwrap();
    assert!(view.version().commit.satisfies_minimum(&commit).unwrap());
    let changes = fixture
        .client
        .read_changes(ReadWorldChangesRequest {
            contract_version: 1,
            cursor: view.continuation().clone(),
            max_items: 32,
            max_bytes: 65_536,
        })
        .unwrap();
    assert_eq!(changes.next_cursor.scope_id, "public");
    let replay = fixture.client.submit(original.clone()).unwrap();
    assert!(matches!(
        replay,
        SubmitObservation::Response(response)
            if matches!(response.outcome, IntentOutcome::Committed { .. })
    ));
    let mut future = commit;
    future.position = u64::MAX;
    assert!(
        fixture
            .client
            .read_view(fixture.view(Some(future)))
            .is_err()
    );
    let mut generation = view.version().commit.clone();
    generation.binding.permission_generation += 1;
    assert!(
        fixture
            .client
            .read_view(fixture.view(Some(generation)))
            .is_err()
    );
}
#[test]
fn real_tcp_rejects_forged_delegation_and_cursor() {
    let fixture = Fixture::new();
    let mut forged = fixture.delegation();
    if let WorldServicePayloadV1::Delegation(signed) = &mut forged.signed_payload {
        signed.signature_hex = "00".repeat(64);
    }
    assert!(fixture.client.submit(forged).is_err());
    let view = fixture.client.read_view(fixture.view(None)).unwrap();
    let mut cursor = view.continuation().clone();
    cursor.stream_id = "unrelated-stream".into();
    assert!(
        fixture
            .client
            .read_changes(ReadWorldChangesRequest {
                contract_version: 1,
                cursor,
                max_items: 32,
                max_bytes: 65_536
            })
            .is_err()
    );
}

#[test]
fn real_tcp_lost_response_signed_gameplay_and_driver_restart() {
    use oasis7_legacy_viewer_host::viewer::{
        CollectDataCommand, CollectDataRequest, sign_collect_data_auth_proof,
    };
    let fixture = Fixture::new();
    let public = sign_read_request("owner", (), &fixture.owner)
        .unwrap()
        .subject_public_key;
    let mut command = CollectDataCommand::Submit {
        request: CollectDataRequest {
            electricity_cost: 7,
            data_amount: 11,
            player_id: "owner-a".into(),
            public_key: Some(public.clone()),
            auth: None,
        },
    };
    let proof = sign_collect_data_auth_proof(&command, 9, &public, &fixture.owner).unwrap();
    let CollectDataCommand::Submit { request } = &mut command else {
        unreachable!()
    };
    request.auth = Some(proof);
    let original = fixture.request(WorldServicePayloadV1::GameplayJson(
        serde_json::to_vec(&command).unwrap(),
    ));
    fixture.lose_next_submit.store(true, Ordering::SeqCst);
    assert!(matches!(
        fixture.client.submit(original.clone()).unwrap(),
        SubmitObservation::OutcomeUnknown(_)
    ));
    let commit = fixture.committed(&original);
    fixture.node.lock().unwrap().stop().unwrap();
    let restarted = NodeRuntimeExecutionDriver::new(
        fixture.root.join("state.json"),
        fixture.root.join("world"),
        fixture.root.join("records"),
        fixture.root.join("store"),
    )
    .unwrap();
    assert_eq!(
        restarted
            .execution_world
            .state()
            .authenticated_collect_data_last_nonces["owner-a"][&public],
        9
    );
    let outcome = fixture
        .client
        .lookup(
            LookupIntentRequest {
                contract_version: 1,
                key: original.correlation.key.clone(),
            },
            original.signed_payload.clone(),
        )
        .unwrap();
    assert!(
        matches!(outcome.outcome,IntentOutcome::Committed { commit: recovered,.. } if *recovered==commit)
    );
    // The restarted driver and immutable persisted service read agree on the exact receipt.
    let key = correlation::key_digest(&original.correlation.key).unwrap();
    assert!(
        restarted
            .execution_world
            .capability_revocation_state()
            .world_service_results
            .contains_key(&key)
    );
}

#[test]
fn real_tcp_application_artifact_with_os_denied_node_directory() {
    run_isolated_application_provider_closure();
}

#[test]
fn real_tcp_application_genuine_wait_wake_no_node_directory() {
    run_isolated_application(true, false, false, false, false, false);
}

#[test]
#[ignore = "child application entrypoint; parent supplies explicit config and OS sandbox"]
fn application_process_probe() {
    application_process_dispatch::run();
}

// Explicit controlled canonical execution is a deterministic service fixture;
// it does not claim automatic consensus-worker scheduling coverage.
fn commit_request(
    driver: &mut NodeRuntimeExecutionDriver,
    _logical_fixture_step: u64,
    request: Option<SubmitIntentRequest<WorldServicePayloadV1>>,
) {
    let height = driver.state.last_applied_committed_height + 1;
    let actions = request
        .into_iter()
        .map(|request| {
            let digest = correlation::key_digest(&request.correlation.key).unwrap();
            let hash = blake3::hash(digest.as_bytes());
            let action_id = u64::from_be_bytes(hash.as_bytes()[..8].try_into().unwrap()).max(1);
            let bytes =
                oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap();
            NodeConsensusAction::from_payload(action_id, "node-a", bytes).unwrap()
        })
        .collect::<Vec<_>>();
    driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".into(),
            node_id: "node-a".into(),
            proposer_id: "node-a".into(),
            height,
            slot: height,
            epoch: 0,
            node_block_hash: format!("controlled-node-h{height}"),
            action_root: compute_consensus_action_root(&actions).unwrap(),
            committed_actions: actions,
            committed_at_unix_ms: height as i64 * 1000,
        })
        .unwrap();
}

fn cognition_request(fixture: &Fixture) -> SubmitIntentRequest<WorldServicePayloadV1> {
    use oasis7_runtime::{RuntimeCognitionCommitRequestV1, RuntimeCognitionResponseArtifactV1};
    let world = fixture.driver.lock().unwrap().execution_world.clone();
    let digest =
        |label: &str| oasis7_agent_api::h_v1("oasis7.test.qa-conformance.v1", &label).to_string();
    let request = RuntimeCognitionCommitRequestV1 {
        agent_id: "agent-a".into(),
        agent_session_id: "qa-session".into(),
        agent_turn_id: "qa-turn".into(),
        decision_request_id: "qa-cognition".into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: digest("request"),
        observation_digest: digest("observation"),
        context_digest: digest("context"),
        capability_snapshot_hash: oasis7_agent_api::h_v1(
            "oasis7.runtime.manifest.v1",
            &world.capability_authorization_root(),
        )
        .to_string(),
        authority_context_hash: oasis7_agent_api::h_v1(
            "oasis7.runtime.authority-context.v1",
            &world.capability_authorization_root(),
        )
        .to_string(),
        captured_base_binding: world.current_cognition_base_binding().unwrap(),
    };
    let mut response_artifact = RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
        context_version: RuntimeCognitionResponseArtifactV1::CONTEXT_VERSION,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        retry_seq: request.retry_seq,
        transport_attempt: request.transport_attempt,
        request_digest: request.request_digest.clone(),
        response_digest: digest("response"),
        artifact_digest: String::new(),
    };
    response_artifact.refresh_artifact_digest();
    let payload = WorldServicePayloadV1::Cognition(
        sign_read_request(
            "cognition",
            CognitionIntentV1 {
                request,
                action: Action::MoveAgent {
                    agent_id: "agent-a".into(),
                    to: oasis7_agent_api::world_action::GeoPos::new(1, 1, 0),
                },
                response_artifact,
                delegation_generation: 1,
                task_fence: None,
                causal_proposal: Some(CognitionCausalProposalV1 {
                    expected_consequence: serde_json::json!({"provenance":"agent_explanation_unverified", "prediction":"reach destination"}),
                    stakes: serde_json::json!({"provenance":"agent_explanation_unverified", "summary":"travel cost"}),
                    alternative: serde_json::json!({"provenance":"agent_explanation_unverified", "alternatives":["wait"]}),
                    reason: Some("move towards goal".into()),
                    evidence_refs: vec![digest("observation"), digest("memory")],
                    correction_refs: vec!["correction:qa-public".into()],
                    dissent: Some("waiting is safer".into()),
                }),
            },
            &hex::encode([8u8; 32]),
        )
        .unwrap(),
    );
    fixture.request(payload)
}

#[test]
fn real_tcp_conflicting_key_and_revoked_delegate_leave_canonical_result_unchanged() {
    let fixture = Fixture::with_controlled_commits(true);
    let registration = fixture.delegation();
    fixture.client.submit(registration.clone()).unwrap();
    commit_request(
        &mut fixture.driver.lock().unwrap(),
        2,
        Some(registration.clone()),
    );
    let original_commit = fixture.committed(&registration);
    let cognition = cognition_request(&fixture);
    let WorldServicePayloadV1::Delegation(signed) = &registration.signed_payload else {
        unreachable!()
    };
    let mut conflicting = signed.request.clone();
    conflicting.revoked = true;
    let conflicting = fixture.request(WorldServicePayloadV1::Delegation(
        sign_read_request("delegation", conflicting, &fixture.owner).unwrap(),
    ));
    assert_eq!(conflicting.correlation.key, registration.correlation.key);
    assert_ne!(
        conflicting.correlation.payload_digest,
        registration.correlation.payload_digest
    );
    assert!(fixture.client.submit(conflicting).is_err());
    assert_eq!(fixture.committed(&registration), original_commit);
    let mut revocation = signed.request.clone();
    revocation.revoked = true;
    revocation.generation = 2;
    revocation.nonce = 2;
    let revocation = fixture.request(WorldServicePayloadV1::Delegation(
        sign_read_request("delegation", revocation, &fixture.owner).unwrap(),
    ));
    fixture.client.submit(revocation.clone()).unwrap();
    commit_request(
        &mut fixture.driver.lock().unwrap(),
        3,
        Some(revocation.clone()),
    );
    fixture.committed(&revocation);
    assert!(
        fixture.client.submit(cognition).is_err(),
        "revoked provider cannot admit cognition"
    );
    let mut config = fixture.client.config().clone();
    config.scope_id = "agent:agent-a".into();
    config.read_private_key_hex = hex::encode([11u8; 32]);
    let client = RemoteWorldServiceClient::new(config).unwrap();
    let mut read = fixture.view(None);
    read.scope_id = "agent:agent-a".into();
    assert!(
        client.read_view(read).is_err(),
        "unrelated key cannot read protected Agent scope"
    );
}

#[test]
fn real_tcp_tampered_service_response_is_not_trusted() {
    let fixture = Fixture::new();
    fixture.client.describe().unwrap();
    fixture.tamper_next_describe.store(true, Ordering::SeqCst);
    assert!(
        matches!(
            fixture.client.describe(),
            Err(oasis7_world_service::client::WorldServiceClientError::Assurance(_))
        ),
        "tampered actual service response must fail configured trust"
    );
    fixture.client.describe().unwrap();
}

#[test]
fn real_tcp_live_writer_lock_excludes_second_writer() {
    let fixture = Fixture::new();
    let Some(error) =
        crate::world_writer_lock::acquire_live_world_writer_lock(&fixture.root.join("world")).err()
    else {
        panic!("second writer must be excluded");
    };
    assert!(
        error.contains("held") && error.contains("lock"),
        "unexpected lock failure: {error}"
    );
    fixture.client.describe().unwrap();
    let _held = &fixture.writer_lock;
}

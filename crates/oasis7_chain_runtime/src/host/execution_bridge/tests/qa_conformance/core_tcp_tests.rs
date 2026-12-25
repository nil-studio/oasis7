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
    assert_core_tcp_err(
        &fixture.client.read_view(fixture.view(Some(future))),
        "fixture .client .read_view(fixture.view(Some(future)))",
    );
    let mut generation = view.version().commit.clone();
    generation.binding.permission_generation += 1;
    assert_core_tcp_err(
        &fixture.client.read_view(fixture.view(Some(generation))),
        "fixture .client .read_view(fixture.view(Some(generation)))",
    );
}
#[test]
fn real_tcp_rejects_forged_delegation_and_cursor() {
    let fixture = Fixture::new();
    let mut forged = fixture.delegation();
    if let WorldServicePayloadV1::Delegation(signed) = &mut forged.signed_payload {
        signed.signature_hex = "00".repeat(64);
    }
    assert_core_tcp_err(
        &fixture.client.submit(forged),
        "fixture.client.submit(forged)",
    );
    let view = fixture.client.read_view(fixture.view(None)).unwrap();
    let mut cursor = view.continuation().clone();
    cursor.stream_id = "unrelated-stream".into();
    assert_core_tcp_err(
        &fixture.client.read_changes(ReadWorldChangesRequest {
            contract_version: 1,
            cursor,
            max_items: 32,
            max_bytes: 65_536,
        }),
        "fixture .client .read_changes(ReadWorldChangesRequest { contract_vers...",
    );
}

#[test]
fn real_tcp_lost_response_signed_gameplay_and_driver_restart() {
    use oasis7_client_api::{
        viewer_auth::sign_collect_data_auth_proof,
        viewer_protocol::{CollectDataCommand, CollectDataRequest},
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
    assert_core_tcp_err(
        &fixture.client.submit(conflicting),
        "fixture.client.submit(conflicting)",
    );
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
    assert_core_tcp_err(
        &fixture.client.submit(cognition),
        "revoked provider cannot admit cognition",
    );
    let mut config = fixture.client.config().clone();
    config.scope_id = "agent:agent-a".into();
    config.read_private_key_hex = hex::encode([11u8; 32]);
    let client = RemoteWorldServiceClient::new(config).unwrap();
    let mut read = fixture.view(None);
    read.scope_id = "agent:agent-a".into();
    assert_core_tcp_err(
        &client.read_view(read),
        "unrelated key cannot read protected Agent scope",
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

fn assert_core_tcp_err<T, E: std::fmt::Debug>(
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

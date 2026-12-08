use super::*;

#[test]
fn signed_http_full_sync_bounds_worst_case_json_and_restores_multi_chunk_object() {
    signed_http_full_sync_cold_restore_with_result(vec![255; 64 * 1024 + 17], true);
}

#[test]
fn signed_full_sync_keeps_an_exact_snapshot_available_while_same_epoch_head_advances() {
    let (world, trust, anchor, material, proof) = full_sync_fixture();
    let (mut server, endpoint, service_key, node_runtime, published, history) = start_live_service(
        world.clone(),
        trust,
        anchor.clone(),
        material.clone(),
        proof,
    );
    let node_key = test_key(92);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let grant = signed_grant(&node_key, now, 1);
    let original_cut = cut(&anchor);
    let (manifest_status, _) =
        post_manifest(&endpoint, &node_key, grant.clone(), original_cut.clone());
    assert_eq!(manifest_status, 200);

    let successor = same_epoch_successor_fixture(&world, &anchor, &material);
    published
        .publish(successor.world.clone(), successor.anchor.clone())
        .unwrap();
    history.push(successor);

    let snapshot_hash = material.roots[&ArtifactRole::Snapshot].clone();
    let (object_status, response) = post_object(
        &endpoint,
        &node_key,
        grant.clone(),
        original_cut.clone(),
        snapshot_hash.clone(),
    );
    assert_eq!(object_status, 200);
    let signed: SignedServiceResponse<FormalFullSyncObjectChunkV1> =
        serde_json::from_slice(&response).unwrap();
    let request = FormalFullSyncObjectRequestV1 {
        schema_version: 1,
        grant: grant.clone(),
        cut: original_cut.clone(),
        content_hash: snapshot_hash.clone(),
        offset: 0,
        max_bytes: oasis7_client_api::world_service_full_sync::MAX_FULL_SYNC_CHUNK_BYTES as u32,
        retained_history_root_digest: None,
        business_path: None,
    };
    let signed_request = authority::sign_read_request(
        oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH,
        request,
        &hex::encode(node_key.to_bytes()),
    )
    .unwrap();
    let request_digest = authority::request_digest(
        oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH,
        &signed_request,
    )
    .unwrap();
    authority::verify_service_response(
        oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH,
        &request_digest,
        &signed,
        &service_key,
    )
    .unwrap();
    let expected_bytes = material
        .objects
        .iter()
        .find(|object| object.content_hash == snapshot_hash)
        .unwrap();
    assert_eq!(signed.payload.cut, original_cut);
    assert_eq!(
        signed.payload.total_bytes,
        expected_bytes.bytes.len() as u64
    );
    assert_eq!(signed.payload.bytes, expected_bytes.bytes);

    server.stop().unwrap();
    node_runtime.lock().unwrap().stop().unwrap();
}

#[test]
fn full_sync_reports_a_proof_verified_lag_when_the_head_advances_during_transfer() {
    let (world, trust, anchor, material, proof) = full_sync_fixture();
    let (mut server, endpoint, service_key, node_runtime, published, history) = start_live_service(
        world.clone(),
        trust.clone(),
        anchor.clone(),
        material.clone(),
        proof,
    );
    let successor = same_epoch_successor_fixture(&world, &anchor, &material);
    history.advance_after_next_material(Arc::clone(&published), successor.clone());
    let node_key = test_key(92);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let config = FormalFullSyncConfigV1 {
        api_version: API_VERSION.into(),
        endpoint,
        trusted_service_public_key: service_key,
        alternate_endpoints: vec![],
        world_id: trust.initial_trust.world.world_id.clone(),
        chain_id: trust.initial_trust.world.chain_id.clone(),
        genesis_digest: trust.initial_trust.world.genesis_digest.clone(),
        formal_read_trust: trust,
        grant: Some(signed_grant(&node_key, now, 1)),
        expected_role: FormalNodeReadRoleV1::StateSync,
        poll_interval_ms: 100,
        request_timeout_ms: 2_000,
        max_total_sync_bytes: 64 * 1024 * 1024,
    };
    let state_dir = TestPrivateDir::new();
    let data = state_dir.0.join("data");
    super::super::super::local_io::private_dir(&data).unwrap();
    let state = data.join("state");
    super::super::super::local_io::private_dir(&state).unwrap();
    let sync_root = state.join("full-sync");
    let instance = LocalInstance {
        api_version: "oasis7.local-node-instance/v1".into(),
        action_id: "full-sync-lag-test-action".into(),
        generation: 1,
        incarnation: "full-sync-lag-test-incarnation".into(),
        config_digest: "b".repeat(64),
        supervisor_pid: std::process::id(),
        runtime_pid: None,
        started_unix_ms: 1,
        state: "running".into(),
        exit_code: None,
    };
    let mut session = FormalFullSyncSession::new(
        config,
        hex::encode(node_key.to_bytes()),
        &sync_root,
        &instance,
    )
    .unwrap();
    let restored = session.sync_latest().unwrap();
    assert_eq!(restored.cut, cut(&anchor));
    assert_eq!(session.status().loaded_cut, Some(cut(&anchor)));
    assert_eq!(
        session.status().last_verified_cut,
        Some(cut(&successor.anchor))
    );
    assert_eq!(session.status().lag_positions, Some(1));
    assert!(session.status().catch_up_pending);
    assert!(session.status().state_root_verified);
    assert!(!session.status().world_loaded);
    session.set_world_loaded(true);
    assert!(session.status().ready);
    assert!(!session.status().can_propose);
    let caught_up = session.sync_latest().unwrap();
    assert_eq!(caught_up.cut, cut(&successor.anchor));
    assert_eq!(session.status().loaded_cut, Some(cut(&successor.anchor)));
    assert_eq!(session.status().lag_positions, Some(0));
    assert!(!session.status().catch_up_pending);

    server.stop().unwrap();
    node_runtime.lock().unwrap().stop().unwrap();
}

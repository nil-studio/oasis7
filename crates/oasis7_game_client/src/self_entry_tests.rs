use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::SigningKey;
use oasis7_agent_api::{
    game::{
        GAME_PARTICIPANT_REGISTER_DOMAIN, GameExecutorBindingV1, GameGoalReferenceV1,
        GameIdentityNamespaceV1, GameParticipantAdmissionV1, GameParticipantReceiptV1,
        GameParticipantRegisterV1, GameTaskControlV1, GameTaskFenceV1, GameTaskStatusV1,
        GoalContentV1, TaskContextIdentityV1,
    },
    identity::{NativeIdentityChallengeV1, NativeIdentityPurposeV1},
    world_cognition::RuntimeCognitionBaseBindingV1,
};
use oasis7_client_api::{
    world_service::{
        self as ws, CommitRef, ExecutionBinding, IntentOutcome, IntentResponse, LOOKUP_PATH,
        ProjectionVersion, SUBMIT_PATH, WorldIdentity,
        entry_control::{EntryOwnerControlRequestV1, EntryOwnerOperationV1},
        entry_executor::{EntryExecutorControlRequestV1, EntryExecutorOperationV1},
        participant_discovery::{
            PARTICIPANT_OWNER_VIEW_PATH, ParticipantOwnerControlResponseV1,
            ParticipantOwnerControlViewV1, ParticipantOwnerViewRequestV1,
        },
        private_goal::{PreparedGoalReceiptV1, prepared_goal_commitment},
        private_goal_read::{CurrentGoalResponse, GOAL_CURRENT_PATH, GOAL_PREPARE_PATH},
    },
    world_service_correlation::derive_correlation,
    world_service_wire::{
        SchedulerIntentV1, SchedulerOperationV1, TaskSchedulerIntentV1, WorldServicePayloadV1,
    },
};
use oasis7_client_storage::{
    identity_store::{ExecutorControlStore, IdentityStore, OwnerControlStore},
    operation_store::{ClientStateKind, ClientStateV1},
};
use oasis7_proto::viewer::{CanonicalAgentChatAuthorityV1, CanonicalAgentOwnerFenceV1};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    sync::{Arc, Mutex},
    thread,
};

struct TempRoot(PathBuf);
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_state_dir(tag: &str) -> TempRoot {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).unwrap();
    TempRoot(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("o7-self-entry-{tag}-{}", hex::encode(nonce))),
    )
}

fn service_key_pair() -> (String, String) {
    let seed = [77u8; 32];
    let private_hex = hex::encode(seed);
    let public_hex = hex::encode(SigningKey::from_bytes(&seed).verifying_key().to_bytes());
    (private_hex, public_hex)
}

fn discovery_json(world_id: &str, genesis: &str, service_pk: &str, epoch: &str) -> Value {
    json!({
        "api_version": 2,
        "ok": true,
        "schema_revision": 1,
        "identity": {
            "service_id": "identity",
            "environment_id": "test",
            "instance_epoch": epoch
        },
        "world": {
            "world_id": world_id,
            "genesis_digest": genesis
        },
        "world_service_public_key": service_pk,
        "phase_capabilities": {
            "machine_registration": true,
            "participant_registration": true,
            "owner_control": true,
            "executor_control": true,
            "complete_cold_entry": true
        },
        "runtime_profiles": []
    })
}

fn read_http(stream: &mut TcpStream) -> (String, String) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_info = None;
    loop {
        let n = stream.read(&mut buf).unwrap();
        assert_ne!(n, 0, "unexpected EOF on test HTTP stream");
        data.extend_from_slice(&buf[..n]);
        if let Some(offset) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..offset]);
            let length = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            header_info = Some((offset + 4, length));
        }
        if let Some((offset, len)) = header_info
            && data.len() >= offset + len
        {
            let first_line = String::from_utf8_lossy(&data[..offset])
                .lines()
                .next()
                .unwrap()
                .to_owned();
            let path = first_line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_owned();
            let body = String::from_utf8(data[offset..offset + len].to_vec()).unwrap();
            return (path, body);
        }
    }
}

fn write_http(stream: &mut TcpStream, status: u16, value: &Value, cookie: Option<&str>) {
    let bytes = serde_json::to_vec(value).unwrap();
    let cookie_header = match cookie {
        Some(c) => format!("Set-Cookie: {c}; Secure; HttpOnly; Path=/\r\n"),
        None => String::new(),
    };
    let reason = if status == 200 { "OK" } else { "ERR" };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n{cookie_header}Connection: close\r\n\r\n",
        bytes.len()
    )
    .unwrap();
    stream.write_all(&bytes).unwrap();
}

struct SeededSelfDir {
    root: TempRoot,
    seal: machine_seal::MachineSeal,
    state: SelfOwnedState,
    service_private_hex: String,
    identity_pk: String,
    owner_pk: String,
    executor_pk: String,
    executor_seed: [u8; 32],
    control_v1: GameTaskControlV1,
    receipt: GameParticipantReceiptV1,
}

fn seed_self_owned_dir(tag: &str, endpoint: &str, with_login_cookie: bool) -> SeededSelfDir {
    let root = temp_state_dir(tag);
    let seal = machine_seal::load_or_create(&root.0).unwrap();
    let (service_private_hex, service_pk) = service_key_pair();
    let pin = TrustPinV1 {
        endpoint: endpoint.to_owned(),
        audience: "https://identity.example".into(),
        identity_service_id: "identity".into(),
        environment_id: "test".into(),
        identity_instance_epoch: DecimalU64(1),
        world: WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
        world_service_public_key: service_pk.clone(),
    };
    let root_dir = private_storage::open_root(&root.0).unwrap();
    private_storage::publish_immutable(
        &root_dir,
        TRUST_PIN_FILE,
        &serde_json::to_vec_pretty(&pin).unwrap(),
    )
    .unwrap();

    let orchestration_dir = root.0.join("orchestration");
    let identity_dir = root.0.join("identity");
    let owner_dir = root.0.join("owner");
    let executor_dir = root.0.join("executor");
    let operations_dir = root.0.join("operations");
    let exports_dir = root.0.join("exports");

    let orch = OwnerControlStore::create(&orchestration_dir, seal.as_bytes()).unwrap();
    let id_store = IdentityStore::create(&identity_dir, seal.as_bytes()).unwrap();
    let owner_store = OwnerControlStore::create(&owner_dir, seal.as_bytes()).unwrap();
    let exec_store = ExecutorControlStore::create(&executor_dir, seal.as_bytes()).unwrap();
    private_storage::open_root(&operations_dir).unwrap();
    private_storage::open_root(&exports_dir).unwrap();

    let identity_pk = hex::encode(
        SigningKey::from_bytes(id_store.login_seed())
            .verifying_key()
            .to_bytes(),
    );
    let owner_pk = hex::encode(
        SigningKey::from_bytes(owner_store.owner_seed())
            .verifying_key()
            .to_bytes(),
    );
    let executor_seed = *exec_store.executor_seed();
    let executor_pk = hex::encode(
        SigningKey::from_bytes(&executor_seed)
            .verifying_key()
            .to_bytes(),
    );

    let account_id = "acc-self-1".to_owned();
    let participant_op = cold_entry::random_operation().unwrap();
    let login_op = cold_entry::random_operation().unwrap();

    orch.put_original(
        cold_entry::SCOPE,
        cold_entry::PLAN,
        "registered-account",
        &account_id,
    )
    .unwrap();

    let id_scope = blake3::hash(
        serde_json::to_string(&(
            &pin.endpoint,
            &pin.identity_service_id,
            &pin.environment_id,
            &pin.audience,
        ))
        .unwrap()
        .as_bytes(),
    )
    .to_hex()
    .to_string();
    if with_login_cookie {
        id_store
            .put_original(
                &id_scope,
                &login_op,
                "login-session",
                &json!({
                    "account_id": account_id,
                    "cookie": format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([9u8; 32]))
                }),
            )
            .unwrap();
    }

    let participant_scope = ws::request_digest(
        "participant-client-trust",
        &(&id_scope, &pin.world, &pin.world_service_public_key),
    )
    .unwrap();
    let register_req = GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: participant_op.clone(),
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: pin.identity_service_id.clone(),
            environment_id: pin.environment_id.clone(),
            instance_epoch: pin.identity_instance_epoch,
        },
        account_id: account_id.clone(),
        world_id: pin.world.world_id.clone(),
        genesis_digest: pin.world.genesis_digest.clone(),
        owner_public_key: owner_pk.clone(),
        owner_key_version: DecimalU64(1),
    };
    let signed_register = ws::sign_read_request(
        GAME_PARTICIPANT_REGISTER_DOMAIN,
        register_req,
        &hex::encode(owner_store.owner_seed()),
    )
    .unwrap();
    owner_store
        .put_original(
            &participant_scope,
            &participant_op,
            "participant-business-original",
            &signed_register,
        )
        .unwrap();
    let receipt = GameParticipantReceiptV1 {
        api_rev: 1,
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: pin.identity_service_id.clone(),
            environment_id: pin.environment_id.clone(),
            instance_epoch: pin.identity_instance_epoch,
        },
        account_id: account_id.clone(),
        world_id: pin.world.world_id.clone(),
        genesis_digest: pin.world.genesis_digest.clone(),
        agent_id: "agent-self-1".into(),
        owner_public_key: owner_pk.clone(),
        owner_binding: "owner-binding-1".into(),
        owner_generation: DecimalU64(1),
        client_operation_id: participant_op.clone(),
        business_digest: format!("blake3:{}", "1".repeat(64)),
        registered_tick: DecimalU64(1),
        imported: false,
    };
    owner_store
        .put_original(
            &participant_scope,
            &participant_op,
            "participant-settlement",
            &receipt,
        )
        .unwrap();

    let control_v1 = GameTaskControlV1 {
        schema_revision: 1,
        task_id: "task-self-1".into(),
        world_id: pin.world.world_id.clone(),
        genesis_digest: pin.world.genesis_digest.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: receipt.agent_id.clone(),
        owner_binding: receipt.owner_binding.clone(),
        owner_generation: receipt.owner_generation,
        owner_public_key: owner_pk.clone(),
        task_revision: DecimalU64(3),
        task_status: GameTaskStatusV1::Active,
        latest_goal_revision: DecimalU64(1),
        active_goal_revision: DecimalU64(1),
        active_goal_reference: Some(GameGoalReferenceV1 {
            goal_revision: DecimalU64(1),
            goal_ref: "ab".repeat(32),
            prepare_operation_id: "initial-goal-prep".into(),
            publish_operation_id: "initial-goal-pub".into(),
            activation_committed_height: DecimalU64(2),
        }),
        executor_epoch: DecimalU64(1),
        executor_id: Some(DEFAULT_SELF_EXECUTOR_ID.into()),
        executor_binding: Some(GameExecutorBindingV1 {
            executor_id: DEFAULT_SELF_EXECUTOR_ID.into(),
            executor_public_key: executor_pk.clone(),
            delegation_generation: DecimalU64(1),
            executor_epoch: DecimalU64(1),
        }),
        created_operation_id: "initial-task-create".into(),
    };
    let active_fence = GameTaskFenceV1::from_control(&control_v1);
    let state = SelfOwnedState {
        schema_revision: SELF_STATE_SCHEMA_REVISION,
        endpoint: pin.endpoint.clone(),
        account_id,
        pin,
        participant_operation_id: participant_op,
        active_login_operation_id: login_op,
        active_fence,
        orchestration_directory: orchestration_dir,
        identity_directory: identity_dir,
        owner_directory: owner_dir,
        executor_vault_directory: executor_dir,
        executor_state_directory: operations_dir,
        executor_config_directory: exports_dir,
    };
    atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &state).unwrap();

    SeededSelfDir {
        root,
        seal,
        state,
        service_private_hex,
        identity_pk,
        owner_pk,
        executor_pk,
        executor_seed,
        control_v1,
        receipt,
    }
}

fn commit_ref(height: u64) -> CommitRef {
    CommitRef {
        world: WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
        position: height,
        execution_block_hash: format!("blake3:{}", "2".repeat(64)),
        state_root_ref: format!("blake3:{}", "3".repeat(64)),
        binding: ExecutionBinding {
            provider_world_id: "world".into(),
            branch_id: "main".into(),
            finality_ref: "fixture".into(),
            reorg_generation: 0,
            governing_manifest_ref: "manifest".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
    }
}

fn signed_owner_view(
    request: &ParticipantOwnerViewRequestV1,
    receipt: &GameParticipantReceiptV1,
    task: &GameTaskControlV1,
    service_private_hex: &str,
) -> Value {
    let view = ParticipantOwnerControlViewV1 {
        canonical_agent_owner: CanonicalAgentOwnerFenceV1 {
            agent_id: receipt.agent_id.clone(),
            world_id: receipt.world_id.clone(),
            player_id: receipt.owner_binding.clone(),
            public_key: receipt.owner_public_key.clone(),
            reorg_epoch: 0,
            canonical_authority: CanonicalAgentChatAuthorityV1 {
                agent_identity_generation: receipt.owner_generation.0,
                branch_id: "main".into(),
            },
            current_intent_id: None,
        },
        game_task_control: Some(task.clone()),
        native_delegation_source_id: None,
        native_delegation_authorizations: None,
        ordinary_starter: None,
    };
    let projection_revision = ws::request_digest("projection", &view).unwrap();
    let payload = ParticipantOwnerControlResponseV1 {
        schema_revision: 1,
        world: WorldIdentity {
            world_id: receipt.world_id.clone(),
            genesis_digest: receipt.genesis_digest.clone(),
        },
        version: ProjectionVersion {
            commit: commit_ref(10),
            projection_revision,
            visibility_scope: format!("agent:{}", receipt.agent_id),
        },
        logical_tick: 10,
        view,
    };
    let signed = ws::sign_service_response(
        PARTICIPANT_OWNER_VIEW_PATH,
        ws::request_digest(PARTICIPANT_OWNER_VIEW_PATH, request).unwrap(),
        payload,
        service_private_hex,
    )
    .unwrap();
    json!({
        "api_version": 2,
        "ok": true,
        "world_response": signed
    })
}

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
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version":2,"ok":true,"world_response":signed}),
                    None,
                );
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
        let done = false;
        while !done {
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
                        write_http(
                            &mut stream,
                            200,
                            &json!({"api_version":2,"ok":true,"world_response":signed}),
                            None,
                        );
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
                        write_http(
                            &mut stream,
                            200,
                            &json!({"api_version":2,"ok":true,"world_response":signed}),
                            None,
                        );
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
                        let intent_resp: IntentResponse<Value> = IntentResponse {
                            terminal_recovery_authority: None,
                            formal_profile: None,
                            execution_evidence_scope: None,
                            contract_version: 1,
                            correlation: submit.correlation.clone(),
                            outcome: IntentOutcome::Committed {
                                commit: Box::new(commit_ref(11)),
                                receipt: json!({"status": "committed"}),
                            },
                        };
                        let signed = ws::sign_service_response(
                            SUBMIT_PATH,
                            ws::request_digest(SUBMIT_PATH, &submit).unwrap(),
                            intent_resp,
                            &service_priv,
                        )
                        .unwrap();
                        write_http(
                            &mut stream,
                            200,
                            &json!({"api_version":2,"ok":true,"world_response":signed}),
                            None,
                        );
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
                        write_http(
                            &mut stream,
                            200,
                            &json!({"api_version":2,"ok":true,"world_response":signed}),
                            None,
                        );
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
                    write_http(
                        &mut stream,
                        200,
                        &json!({
                            "api_version": 2,
                            "ok": true,
                            "native_key": {
                                "identity_service_id": "identity",
                                "environment_id": "test",
                                "algorithm": "Ed25519",
                                "available": true
                            },
                            "csrf_token": "a".repeat(64)
                        }),
                        Some(&format!(
                            "__Host-oasis7_pre={}",
                            URL_SAFE_NO_PAD.encode([8u8; 32])
                        )),
                    );
                } else if path.ends_with("/native-key/options") {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64;
                    let key_bytes: [u8; 32] = hex::decode(&id_pk).unwrap().try_into().unwrap();
                    let nonce = [5u8; 32];
                    let op = cold_entry::random_operation().unwrap();
                    active_op = op.clone();
                    let signed = NativeIdentityChallengeV1 {
                        identity_service_id: "identity",
                        environment_id: "test",
                        audience: "https://identity.example",
                        purpose: NativeIdentityPurposeV1::Login,
                        account_context: "",
                        operation_id: &op,
                        public_key: &key_bytes,
                        nonce: &nonce,
                        issued_at: now,
                        expires_at: now + 120_000,
                    }
                    .signing_bytes()
                    .unwrap();
                    write_http(
                        &mut stream,
                        200,
                        &json!({
                            "api_version": 2,
                            "ok": true,
                            "operation_id": op,
                            "ceremony_id": op,
                            "expires_at": now + 120_000,
                            "options": {
                                "identity_service_id": "identity",
                                "environment_id": "test",
                                "audience": "https://identity.example",
                                "purpose": "login",
                                "account_context": "",
                                "operation_id": op,
                                "public_key": id_pk,
                                "nonce": URL_SAFE_NO_PAD.encode(nonce),
                                "issued_at": now,
                                "expires_at": now + 120_000,
                                "signed_bytes": URL_SAFE_NO_PAD.encode(signed)
                            }
                        }),
                        None,
                    );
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
                    write_http(
                        &mut stream,
                        200,
                        &json!({
                            "api_version": 2,
                            "ok": true,
                            "native_key": {
                                "identity_service_id": "identity",
                                "environment_id": "test",
                                "algorithm": "Ed25519",
                                "available": true
                            },
                            "csrf_token": "a".repeat(64)
                        }),
                        Some(&format!(
                            "__Host-oasis7_pre={}",
                            URL_SAFE_NO_PAD.encode([8u8; 32])
                        )),
                    );
                } else if path.ends_with("/native-key/options") {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64;
                    let key_bytes: [u8; 32] = hex::decode(&id_pk).unwrap().try_into().unwrap();
                    let nonce = [6u8; 32];
                    let op = cold_entry::random_operation().unwrap();
                    let signed = NativeIdentityChallengeV1 {
                        identity_service_id: "identity",
                        environment_id: "test",
                        audience: "https://identity.example",
                        purpose: NativeIdentityPurposeV1::Login,
                        account_context: "",
                        operation_id: &op,
                        public_key: &key_bytes,
                        nonce: &nonce,
                        issued_at: now,
                        expires_at: now + 120_000,
                    }
                    .signing_bytes()
                    .unwrap();
                    write_http(
                        &mut stream,
                        200,
                        &json!({
                            "api_version": 2,
                            "ok": true,
                            "operation_id": op,
                            "ceremony_id": op,
                            "expires_at": now + 120_000,
                            "options": {
                                "identity_service_id": "identity",
                                "environment_id": "test",
                                "audience": "https://identity.example",
                                "purpose": "login",
                                "account_context": "",
                                "operation_id": op,
                                "public_key": id_pk,
                                "nonce": URL_SAFE_NO_PAD.encode(nonce),
                                "issued_at": now,
                                "expires_at": now + 120_000,
                                "signed_bytes": URL_SAFE_NO_PAD.encode(signed)
                            }
                        }),
                        None,
                    );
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

    // Case C: world identity drift on discovery MUST fail closed immediately.
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let seeded = seed_self_owned_dir("world-drift", &endpoint, true);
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

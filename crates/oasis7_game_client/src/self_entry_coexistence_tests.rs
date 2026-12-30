use super::*;
use oasis7_client_api::world_service::{
    Capability, DESCRIBE_PATH, DescribeWorldRequest, DescribeWorldResponse, SignedReadRequest,
    WORLD_SERVICE_CONTRACT_VERSION, WorldAvailability,
};
use oasis7_client_storage::identity_store::ExecutorControlStore;
use std::sync::atomic::{AtomicBool, Ordering};

const DELEGATED_UNLOCK: &[u8] = b"human-delegated-task-b-unlock";

struct SeededDelegatedTask {
    root: TempRoot,
    config: ExecutorDeviceConfig,
    executor_pk: String,
    owner_pk: String,
}

fn clone_executor_config(cfg: &ExecutorDeviceConfig) -> ExecutorDeviceConfig {
    ExecutorDeviceConfig {
        authority_mode: cfg.authority_mode,
        identity: cfg.identity.clone(),
        login_operation: cfg.login_operation.clone(),
        executor_vault_directory: cfg.executor_vault_directory.clone(),
        service_public_key: cfg.service_public_key.clone(),
        fence: cfg.fence.clone(),
        state_directory: cfg.state_directory.clone(),
    }
}

fn seed_delegated_executor_b(endpoint: &str, service_pk: &str) -> SeededDelegatedTask {
    let root = temp_state_dir("delegated-b");
    std::fs::create_dir_all(&root.0).unwrap();
    let identity_dir = root.0.join("delegated-identity");
    let executor_vault_dir = root.0.join("delegated-executor-vault");
    let executor_state_dir = root.0.join("delegated-operations");

    let mut id_cfg = IdentityClientConfig::new(
        endpoint.to_owned(),
        "identity".into(),
        "test".into(),
        "https://identity.example".into(),
        identity_dir.clone(),
        None,
    );
    id_cfg.test_loopback = true;
    IdentityClient::initialize(&id_cfg, DELEGATED_UNLOCK).unwrap();

    let login_op = cold_entry::random_operation().unwrap();
    let id_scope = blake3::hash(
        serde_json::to_string(&(
            &id_cfg.endpoint,
            &id_cfg.identity_service_id,
            &id_cfg.environment_id,
            &id_cfg.audience,
        ))
        .unwrap()
        .as_bytes(),
    )
    .to_hex()
    .to_string();
    IdentityStore::open(&identity_dir, DELEGATED_UNLOCK)
        .unwrap()
        .put_original(
            &id_scope,
            &login_op,
            "login-session",
            &json!({
                "account_id": "acc-human-b",
                "cookie": format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([21u8; 32]))
            }),
        )
        .unwrap();

    let exec_store = ExecutorControlStore::create(&executor_vault_dir, DELEGATED_UNLOCK).unwrap();
    let executor_pk = hex::encode(
        SigningKey::from_bytes(exec_store.executor_seed())
            .verifying_key()
            .to_bytes(),
    );
    let owner_pk = hex::encode(
        SigningKey::from_bytes(&[91u8; 32])
            .verifying_key()
            .to_bytes(),
    );
    private_storage::open_root(&executor_state_dir).unwrap();

    let control = GameTaskControlV1 {
        schema_revision: 1,
        task_id: "task-delegated-b".into(),
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: "agent-delegated-b".into(),
        owner_binding: "owner-human-b".into(),
        owner_generation: DecimalU64(1),
        owner_public_key: owner_pk.clone(),
        task_revision: DecimalU64(3),
        task_status: GameTaskStatusV1::Active,
        latest_goal_revision: DecimalU64(1),
        active_goal_revision: DecimalU64(1),
        active_goal_reference: Some(GameGoalReferenceV1 {
            goal_revision: DecimalU64(1),
            goal_ref: "cd".repeat(32),
            prepare_operation_id: "b-goal-prep".into(),
            publish_operation_id: "b-goal-pub".into(),
            activation_committed_height: DecimalU64(4),
        }),
        executor_epoch: DecimalU64(1),
        executor_id: Some("delegated-runtime-worker".into()),
        executor_binding: Some(GameExecutorBindingV1 {
            executor_id: "delegated-runtime-worker".into(),
            executor_public_key: executor_pk.clone(),
            delegation_generation: DecimalU64(1),
            executor_epoch: DecimalU64(1),
        }),
        created_operation_id: "b-task-create".into(),
    };
    let fence = GameTaskFenceV1::from_control(&control);
    let config = ExecutorDeviceConfig {
        authority_mode: Some(TaskContextAuthorityModeV1::NativeExecutorV1),
        identity: id_cfg,
        login_operation: login_op,
        executor_vault_directory: executor_vault_dir,
        service_public_key: service_pk.to_owned(),
        fence,
        state_directory: executor_state_dir,
    };

    SeededDelegatedTask {
        root,
        config,
        executor_pk,
        owner_pk,
    }
}

#[test]
fn self_owned_and_delegated_resources_coexist_reject_cross_resource_tampering_and_isolate_single_side_revocation()
 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let self_a = seed_self_owned_dir("coexist-self-a", &endpoint, true);
    let service_pk = self_a.state.pin.world_service_public_key.clone();
    let service_priv = self_a.service_private_hex.clone();
    let delegated_b = seed_delegated_executor_b(&endpoint, &service_pk);

    assert!(delegated_b.root.0.exists());

    // Negative 1: Delegated Task B cannot point its OperationStore state_directory at self-owned --self-dir root OR --self-dir/operations.
    {
        let mut cross_root_cfg = clone_executor_config(&delegated_b.config);
        cross_root_cfg.state_directory = self_a.root.0.clone();
        let err = Client::from_authenticated_config(cross_root_cfg, DELEGATED_UNLOCK)
            .err()
            .expect("delegated state_directory overlapping --self-dir must fail closed");
        assert!(
            err.contains("separate absolute private directory"),
            "unexpected error: {err}"
        );

        let mut cross_ops_cfg = clone_executor_config(&delegated_b.config);
        cross_ops_cfg.state_directory = self_a.root.0.join("operations");
        let ops_err = Client::from_authenticated_config(cross_ops_cfg, DELEGATED_UNLOCK)
            .err()
            .expect("delegated state_directory overlapping --self-dir/operations must fail closed");
        assert!(
            ops_err.contains("overlaps another self-owned agent directory"),
            "unexpected error: {ops_err}"
        );
    }

    // Negative 2: self-entry cannot be pointed at an existing delegated executor vault OR initialized delegated OperationStore directory.
    {
        let _init_b_store = Client::from_authenticated_config(
            clone_executor_config(&delegated_b.config),
            DELEGATED_UNLOCK,
        )
        .unwrap();

        for target_dir in [
            &delegated_b.config.executor_vault_directory,
            &delegated_b.config.state_directory,
        ] {
            let err = self_entry_inner(
                SelfEntryRequest {
                    endpoint: endpoint.clone(),
                    state_dir: target_dir.clone(),
                    display_name: "illegal-overlap".into(),
                    goal: GoalContentV1 {
                        goal_text: "must fail before writing machine-seal.v1".into(),
                        soft_constraints: vec![],
                    },
                    claim_starter: false,
                    executor_id: None,
                    explicit_pin: None,
                    expected_service_public_key: None,
                    connect_proxy: None,
                },
                None,
                true,
            )
            .err()
            .expect("self-entry overlapping delegated directory must fail closed");
            assert!(
                err.contains("overlaps a standalone or delegated vault/config directory"),
                "unexpected error: {err}"
            );
            assert!(
                !target_dir.join(machine_seal::SEAL_FILE_NAME).exists(),
                "must never write machine-seal.v1 into delegated directory"
            );
        }
    }

    // Negative 3: Tampering self-owned self-state.v1.json to point at Task B's directory or owner/executor keys fails closed.
    {
        let root_dir = private_storage::open_root(&self_a.root.0).unwrap();
        let original_state: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE).unwrap();

        let mut swapped_dir = original_state.clone();
        swapped_dir.executor_state_directory = delegated_b.config.state_directory.clone();
        atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &swapped_dir).unwrap();
        let dir_err = open_self_owned_client_with_test_loopback(&self_a.root.0, true)
            .err()
            .expect("tampered executor_state_directory must fail closed");
        assert!(
            dir_err.contains("self-owned orchestration directory drift"),
            "unexpected error: {dir_err}"
        );

        let mut swapped_owner = original_state.clone();
        swapped_owner.active_fence.owner_public_key = delegated_b.owner_pk.clone();
        atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &swapped_owner).unwrap();
        let owner_err = open_self_owned_client_with_test_loopback(&self_a.root.0, true)
            .err()
            .expect("tampered active_fence.owner_public_key must fail closed");
        assert!(
            owner_err.contains("differs from sealed role vaults"),
            "unexpected error: {owner_err}"
        );

        let mut swapped_exec = original_state.clone();
        swapped_exec
            .active_fence
            .executor_binding
            .as_mut()
            .unwrap()
            .executor_public_key = delegated_b.executor_pk.clone();
        atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &swapped_exec).unwrap();
        let exec_err = open_self_owned_client_with_test_loopback(&self_a.root.0, true)
            .err()
            .expect("tampered active_fence.executor_public_key must fail closed");
        assert!(
            exec_err.contains("differs from sealed role vaults"),
            "unexpected error: {exec_err}"
        );

        atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &original_state).unwrap();
    }

    // Coexistence & single-side revocation loopback server:
    // Both self-owned Agent A (`acc-self-1` / `agent-self-1`) and delegated Task B (`acc-human-b` / `agent-delegated-b`)
    // execute against the same endpoint in the same process; then Task B is revoked while Agent A continues working.
    let revoked_b = Arc::new(AtomicBool::new(false));
    let server_revoked_b = Arc::clone(&revoked_b);
    let stop_server = Arc::new(AtomicBool::new(false));
    let server_stop = Arc::clone(&stop_server);
    let sid_a = format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([9u8; 32]));
    let sid_b = format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([21u8; 32]));
    let expected_pk_a = self_a.executor_pk.clone();
    let expected_pk_b = delegated_b.executor_pk.clone();

    let server = thread::spawn(move || {
        while !server_stop.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let (path, cookie_hdr, body) = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    return;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(off) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..off]);
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if raw.len() >= off + 4 + len {
                        let first = head.lines().next().unwrap_or_default();
                        let path = first
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or_default()
                            .to_owned();
                        let cookie = head
                            .lines()
                            .find_map(|l| {
                                if l.to_ascii_lowercase().starts_with("cookie:") {
                                    Some(l.split_once(':').unwrap().1.trim().to_owned())
                                } else {
                                    None
                                }
                            })
                            .unwrap_or_default();
                        let body = String::from_utf8(raw[off + 4..off + 4 + len].to_vec()).unwrap();
                        break (path, cookie, body);
                    }
                }
            };

            if path.ends_with("/session") {
                let account_id = if cookie_hdr.contains(&sid_a) {
                    "acc-self-1"
                } else if cookie_hdr.contains(&sid_b) {
                    "acc-human-b"
                } else {
                    panic!("unknown session cookie: {cookie_hdr}");
                };
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version": 2, "ok": true, "account": {"account_id": account_id}}),
                    None,
                );
            } else if path.ends_with("/capabilities") {
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version": 2, "ok": true, "csrf_token": "d".repeat(64)}),
                    None,
                );
            } else if path.ends_with("/entry-executor/control") {
                let req: EntryExecutorControlRequestV1 = serde_json::from_str(&body).unwrap();
                if req.access.fence.agent_id == "agent-delegated-b" {
                    assert!(cookie_hdr.contains(&sid_b));
                    if server_revoked_b.load(Ordering::SeqCst) {
                        write_http(
                            &mut stream,
                            403,
                            &json!({"api_version": 2, "ok": false, "error_code": "upstream_forbidden"}),
                            None,
                        );
                        continue;
                    }
                } else if req.access.fence.agent_id == "agent-self-1" {
                    assert!(cookie_hdr.contains(&sid_a));
                } else {
                    panic!("unexpected agent_id: {}", req.access.fence.agent_id);
                }

                let EntryExecutorOperationV1::Describe(signed_desc) = req.operation else {
                    panic!("unexpected operation in coexistence test");
                };
                let expected_signer = if req.access.fence.agent_id == "agent-self-1" {
                    &expected_pk_a
                } else {
                    &expected_pk_b
                };
                assert_eq!(&req.access.read.subject_public_key, expected_signer);
                assert_eq!(&signed_desc.subject_public_key, expected_signer);
                let signed_desc_req: SignedReadRequest<DescribeWorldRequest> = signed_desc;
                let world = WorldIdentity {
                    world_id: "world".into(),
                    genesis_digest: "genesis".into(),
                };
                let resp = DescribeWorldResponse {
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    world: world.clone(),
                    binding: commit_ref(15).binding,
                    capabilities: vec![Capability::StableLookup, Capability::CommittedView],
                    availability: WorldAvailability {
                        readable: true,
                        writable: true,
                        recovering: false,
                        reason: None,
                        retry_after_ms: None,
                    },
                    current_view: Some(ProjectionVersion {
                        commit: commit_ref(15),
                        projection_revision: format!("blake3:{}", "4".repeat(64)),
                        visibility_scope: "public".into(),
                    }),
                };
                let signed = ws::sign_service_response(
                    DESCRIBE_PATH,
                    ws::request_digest(DESCRIBE_PATH, &signed_desc_req).unwrap(),
                    resp,
                    &service_priv,
                )
                .unwrap();
                write_world_response(&mut stream, &signed);
            } else {
                panic!("unexpected HTTP path: {path}");
            }
        }
    });

    // 1. Open both self-owned Agent A (`--self-dir`) and delegated Task B (`ExecutorDeviceConfig`) in one process.
    let client_a = open_self_owned_client_with_test_loopback(&self_a.root.0, true).unwrap();
    let client_b = Client::from_authenticated_config(
        clone_executor_config(&delegated_b.config),
        DELEGATED_UNLOCK,
    )
    .unwrap();

    assert_ne!(client_a.public_key, client_b.public_key);
    assert_eq!(client_a.agent, "agent-self-1");
    assert_eq!(client_b.agent, "agent-delegated-b");

    // Both clients independently execute signed ExecutorGateway calls under their own credentials and fences.
    let desc_a1 = client_a.remote.describe().unwrap();
    let desc_b1 = client_b.remote.describe().unwrap();
    assert_eq!(desc_a1.world.world_id, "world");
    assert_eq!(desc_b1.world.world_id, "world");

    // 2. Revoke delegated Task B ONLY: Task B is immediately denied (403 upstream_forbidden),
    //    while self-owned Agent A continues executing and reopening `--self-dir` completely unaffected.
    revoked_b.store(true, Ordering::SeqCst);
    assert!(
        client_b.remote.describe().is_err(),
        "revoked delegated Task B must be rejected"
    );

    let desc_a2 = client_a.remote.describe().unwrap();
    assert_eq!(desc_a2.current_view.unwrap().commit.position, 15);
    let reopened_a = open_self_owned_client_with_test_loopback(&self_a.root.0, true).unwrap();
    assert_eq!(
        reopened_a.remote.describe().unwrap().world.world_id,
        "world"
    );

    stop_server.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(endpoint.trim_start_matches("http://"));
    server.join().unwrap();
}

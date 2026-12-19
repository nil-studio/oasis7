use super::*;

pub(super) const PASSWORD: &[u8] = b"synthetic executor gateway private unlock";
pub(super) fn historical_prefix(fence: GameTaskFenceV1, private: &str) -> WorldServicePayloadV1 {
    let generation = fence
        .executor_binding
        .as_ref()
        .unwrap()
        .delegation_generation
        .0;
    let request: TaskSchedulerIntentV1 = SchedulerIntentV1 {
        task_prefix_binding_revision: 0,
        agent_id: fence.agent_id.clone(),
        request_id: "old-a-prefix".into(),
        delegation_generation: generation,
        captured_base_binding: oasis7_agent_api::world_cognition::RuntimeCognitionBaseBindingV1 {
            world_id: fence.world_id.clone(),
            branch_id: fence.branch_id.clone(),
            finality_epoch: 1,
            finality_block_hash: None,
            finality_status: "provisional".into(),
            base_tick: 0,
            base_world_hash: format!("blake3:{}", "a".repeat(64)),
            reorg_epoch: fence.reorg_epoch.0,
            runtime_manifest_hash: format!("blake3:{}", "b".repeat(64)),
        },
        operation: SchedulerOperationV1::TaskProviderPrefix {
            context: oasis7_agent_api::game::TaskContextIdentityV1 {
                authority_mode: None,
                native_authorization_root: None,
                schema_revision: 1,
                fence,
                agent_session_id: "old-a-session".into(),
                agent_turn_id: "old-a-turn".into(),
                decision_request_id: "old-a-decision".into(),
                retry_seq: 1,
                transport_attempt: 1,
                request_commitment: format!("blake3:{}", "1".repeat(64)),
                context_commitment: format!("blake3:{}", "2".repeat(64)),
                provider_invocation_commitment: format!("blake3:{}", "3".repeat(64)),
                valid_until_tick: DecimalU64(16),
            },
        },
    };
    WorldServicePayloadV1::Scheduler(ws::sign_read_request("scheduler", request, private).unwrap())
}

pub(super) struct Directory(pub(super) PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub(super) fn fixture(
    endpoint: String,
) -> (Directory, IdentityClientConfig, PathBuf, GameTaskFenceV1) {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let root = Directory(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("executor-gateway-{}", hex::encode(random))),
    );
    std::fs::create_dir(&root.0).unwrap();
    let identity = IdentityClientConfig {
        endpoint,
        identity_service_id: "identity".into(),
        environment_id: "private".into(),
        audience: "https://identity.invalid".into(),
        state_directory: root.0.join("identity"),
        connect_proxy: None,
        test_loopback: true,
    };
    let store = IdentityStore::create(&identity.state_directory, PASSWORD).unwrap();
    let scope = blake3::hash(
        serde_json::to_string(&(
            &identity.endpoint,
            &identity.identity_service_id,
            &identity.environment_id,
            &identity.audience,
        ))
        .unwrap()
        .as_bytes(),
    )
    .to_hex()
    .to_string();
    store
        .put_original(
            &scope,
            "login",
            "login-session",
            &json!({"account_id":"account","cookie":"__Host-oasis7_sid=synthetic"}),
        )
        .unwrap();
    static EXECUTOR_TEMPLATE: std::sync::OnceLock<(Vec<u8>, Vec<u8>, String)> =
        std::sync::OnceLock::new();
    let (verifier, envelope, public) = EXECUTOR_TEMPLATE
        .get_or_init(|| {
            let mut seed_rnd = [0u8; 16];
            getrandom::fill(&mut seed_rnd).unwrap();
            let seed_dir = Directory(
                std::env::temp_dir()
                    .canonicalize()
                    .unwrap()
                    .join(format!("executor-gateway-seed-{}", hex::encode(seed_rnd))),
            );
            std::fs::create_dir(&seed_dir.0).unwrap();
            let seed_vault = seed_dir.0.join("executor");
            let executor = ExecutorControlStore::create(&seed_vault, PASSWORD).unwrap();
            let public = hex::encode(
                SigningKey::from_bytes(executor.executor_seed())
                    .verifying_key()
                    .to_bytes(),
            );
            let dir = oasis7_client_storage::private_storage::open_root(&seed_vault).unwrap();
            let verifier =
                oasis7_client_storage::private_storage::read_private(&dir, ".key-verifier-v1", 256)
                    .unwrap();
            let envelope = oasis7_client_storage::private_storage::read_private(
                &dir,
                "executor-control.encrypted-v1",
                4096,
            )
            .unwrap();
            (verifier, envelope, public)
        })
        .clone();
    let vault = root.0.join("executor");
    let vault_dir = oasis7_client_storage::private_storage::open_root(&vault).unwrap();
    assert!(
        oasis7_client_storage::private_storage::publish_immutable(
            &vault_dir,
            ".key-verifier-v1",
            &verifier,
        )
        .unwrap()
    );
    assert!(
        oasis7_client_storage::private_storage::publish_immutable(
            &vault_dir,
            "executor-control.encrypted-v1",
            &envelope,
        )
        .unwrap()
    );
    let fence = GameTaskFenceV1 {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: "a".into(),
        owner_binding: "owner".into(),
        owner_generation: DecimalU64(1),
        owner_public_key: service_key(),
        task_id: "task-a".into(),
        task_revision: DecimalU64(2),
        task_status: GameTaskStatusV1::Active,
        latest_goal_revision: DecimalU64(1),
        active_goal_revision: DecimalU64(1),
        active_goal_reference: Some(GameGoalReferenceV1 {
            goal_revision: DecimalU64(1),
            goal_ref: "a".repeat(64),
            prepare_operation_id: "prepare".into(),
            publish_operation_id: "publish".into(),
            activation_committed_height: DecimalU64(1),
        }),
        executor_epoch: DecimalU64(1),
        executor_binding: Some(GameExecutorBindingV1 {
            executor_id: "executor".into(),
            executor_public_key: public,
            delegation_generation: DecimalU64(1),
            executor_epoch: DecimalU64(1),
        }),
    };
    (root, identity, vault, fence)
}
pub(super) fn service_key() -> String {
    hex::encode(SigningKey::from_bytes(&[91; 32]).verifying_key().to_bytes())
}
pub(super) fn transport_config(context: &ExecutorGatewayContext) -> WorldServiceClientConfig {
    WorldServiceClientConfig {
        endpoint: context.identity_origin.clone(),
        trusted_service_public_key: service_key(),
        expected_world: context.world(),
        scope_id: "agent:a".into(),
        read_private_key_hex: String::new(),
        timeout: Duration::from_secs(3),
        max_response_bytes: 65536,
    }
}
pub(super) fn read_http(socket: &mut std::net::TcpStream) -> (String, Value) {
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut bytes = Vec::new();
    loop {
        let mut chunk = [0u8; 4096];
        let n = socket.read(&mut chunk).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&chunk[..n]);
        assert!(bytes.len() <= 65536);
        if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
            let length: usize = header
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map(|v| v.trim().parse().unwrap())
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                return (
                    header
                        .lines()
                        .next()
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .into(),
                    if length == 0 {
                        Value::Null
                    } else {
                        oasis7_agent_api::game::parse_request(&bytes[end + 4..end + 4 + length])
                            .unwrap()
                    },
                );
            }
        }
    }
}

#[track_caller]
pub(super) fn assert_err_contains<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &str,
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error containing {expected:?}, got {rendered}"
    );
}

#[track_caller]
pub(super) fn assert_err_any<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &[&str],
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}

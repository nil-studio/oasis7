use super::*;

#[path = "self_entry_coexistence_tests.rs"]
mod coexistence_tests;
#[path = "self_entry_goal_tests.rs"]
mod goal_tests;
#[path = "self_entry_reopen_tests.rs"]
mod reopen_tests;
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
    identity_store::{IdentityStore, OwnerControlStore},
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

pub(super) struct TempRoot(pub(super) PathBuf);
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn temp_state_dir(tag: &str) -> TempRoot {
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

pub(super) fn discovery_json(
    world_id: &str,
    genesis: &str,
    service_pk: &str,
    epoch: &str,
) -> Value {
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

pub(super) fn read_http(stream: &mut TcpStream) -> (String, String) {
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

pub(super) fn write_http(stream: &mut TcpStream, status: u16, value: &Value, cookie: Option<&str>) {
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

pub(super) fn write_world_response<T: Serialize>(stream: &mut TcpStream, signed: &T) {
    write_http(
        stream,
        200,
        &json!({"api_version": 2, "ok": true, "world_response": signed}),
        None,
    );
}

pub(super) struct SeededSelfDir {
    pub(super) root: TempRoot,
    pub(super) seal: machine_seal::MachineSeal,
    pub(super) state: SelfOwnedState,
    pub(super) service_private_hex: String,
    pub(super) identity_pk: String,
    pub(super) owner_pk: String,
    pub(super) executor_pk: String,
    pub(super) executor_seed: [u8; 32],
    pub(super) control_v1: GameTaskControlV1,
    pub(super) receipt: GameParticipantReceiptV1,
}

pub(super) fn seed_self_owned_dir(
    tag: &str,
    endpoint: &str,
    with_login_cookie: bool,
) -> SeededSelfDir {
    seed_self_owned_dir_with_proxy(tag, endpoint, with_login_cookie, None)
}

fn seed_self_owned_dir_with_proxy(
    tag: &str,
    endpoint: &str,
    with_login_cookie: bool,
    connect_proxy: Option<String>,
) -> SeededSelfDir {
    let root = temp_state_dir(tag);
    let template = super::guard_tests::cached_self_vault_template();
    let root_dir = private_storage::open_root(&root.0).unwrap();
    assert!(
        private_storage::publish_immutable(
            &root_dir,
            machine_seal::SEAL_FILE_NAME,
            &template.seal_bytes,
        )
        .unwrap()
    );
    let seal = machine_seal::load_existing(&root.0).unwrap();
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

    super::guard_tests::publish_cached_vault_files(
        &orchestration_dir,
        &template.orchestration_files,
    );
    super::guard_tests::publish_cached_vault_files(&identity_dir, &template.identity_files);
    super::guard_tests::publish_cached_vault_files(&executor_dir, &template.executor_files);
    let owner_store = OwnerControlStore::create(&owner_dir, seal.as_bytes()).unwrap();
    private_storage::open_root(&operations_dir).unwrap();
    private_storage::open_root(&exports_dir).unwrap();

    let identity_pk = template.identity_pk.clone();
    let owner_pk = hex::encode(
        SigningKey::from_bytes(owner_store.owner_seed())
            .verifying_key()
            .to_bytes(),
    );
    let executor_seed = template.executor_seed;
    let executor_pk = template.executor_pk.clone();

    let account_id = "acc-self-1".to_owned();
    let participant_op = cold_entry::random_operation().unwrap();
    let login_op = cold_entry::random_operation().unwrap();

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
        IdentityStore::open(&identity_dir, seal.as_bytes())
            .unwrap()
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
        connect_proxy: None,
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
    let orchestration =
        OwnerControlStore::open(&state.orchestration_directory, seal.as_bytes()).unwrap();
    let mut entry = state.participant_config(true);
    entry.identity.connect_proxy = connect_proxy;
    let plan = ColdEntryPlan {
        owner_approved: true,
        entry,
        orchestration_directory: state.orchestration_directory.clone(),
        executor_vault_directory: state.executor_vault_directory.clone(),
        executor_state_directory: state.executor_state_directory.clone(),
        executor_config_directory: state.executor_config_directory.clone(),
        display_name: "test agent".into(),
        starter: Starter::Skip,
        executor_id: DEFAULT_SELF_EXECUTOR_ID.into(),
        delegation_generation: DecimalU64(1),
        delegation_nonce: DecimalU64(1),
        goal: GoalContentV1 {
            goal_text: "test goal".into(),
            soft_constraints: vec![],
        },
    };
    let mut operations: Vec<String> = (0..10)
        .map(|_| cold_entry::random_operation().unwrap())
        .collect();
    operations[2] = state.participant_operation_id.clone();
    let immutable = cold_entry::ImmutablePlan { plan, operations };
    orchestration
        .put_original(cold_entry::SCOPE, cold_entry::PLAN, "plan", &immutable)
        .unwrap();
    orchestration
        .put_original(
            cold_entry::SCOPE,
            cold_entry::PLAN,
            "initialized-keys",
            &json!({
                "identity": identity_pk,
                "owner": owner_pk,
                "executor": executor_pk,
            }),
        )
        .unwrap();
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

pub(super) fn commit_ref(height: u64) -> CommitRef {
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

pub(super) fn write_login_capabilities(stream: &mut TcpStream) {
    write_http(
        stream,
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
}

pub(super) fn write_login_options(stream: &mut TcpStream, id_pk: &str, nonce: [u8; 32]) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let key_bytes: [u8; 32] = hex::decode(id_pk).unwrap().try_into().unwrap();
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
        stream,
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
    op
}

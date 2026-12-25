use super::tests::{
    commit_ref, discovery_json, read_http, seed_self_owned_dir, write_http,
    write_login_capabilities, write_login_options, write_world_response,
};
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::SigningKey;
use oasis7_agent_api::{
    game::{GoalContentV1, TaskContextIdentityV1},
    world_cognition::RuntimeCognitionBaseBindingV1,
};
use oasis7_client_api::{
    world_service::{
        self as ws, IntentOutcome, IntentResponse, LOOKUP_PATH, WorldIdentity,
        entry_executor::{EntryExecutorControlRequestV1, EntryExecutorOperationV1},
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
use serde_json::json;
use std::{
    net::TcpListener,
    sync::{OnceLock, mpsc},
    thread,
};

pub(super) struct CachedSelfVaultTemplate {
    pub(super) seal_bytes: Vec<u8>,
    pub(super) orchestration_files: Vec<(String, Vec<u8>)>,
    pub(super) identity_files: Vec<(String, Vec<u8>)>,
    pub(super) executor_files: Vec<(String, Vec<u8>)>,
    pub(super) identity_pk: String,
    pub(super) executor_seed: [u8; 32],
    pub(super) executor_pk: String,
}

fn read_cached_vault_files(dir_path: &Path) -> Vec<(String, Vec<u8>)> {
    let dir = private_storage::open_root(dir_path).unwrap();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir_path).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            let name = entry.file_name().into_string().unwrap();
            let bytes = private_storage::read_private(&dir, &name, 65536).unwrap();
            files.push((name, bytes));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

pub(super) fn publish_cached_vault_files(dir_path: &Path, files: &[(String, Vec<u8>)]) {
    let dir = private_storage::open_root(dir_path).unwrap();
    for (name, bytes) in files {
        assert!(private_storage::publish_immutable(&dir, name, bytes).unwrap());
    }
}

pub(super) fn cached_self_vault_template() -> &'static CachedSelfVaultTemplate {
    static TEMPLATE: OnceLock<CachedSelfVaultTemplate> = OnceLock::new();
    TEMPLATE.get_or_init(|| {
        let seed_root = super::tests::temp_state_dir("vault-template");
        let seal = machine_seal::load_or_create(&seed_root.0).unwrap();
        let root_dir = private_storage::open_root(&seed_root.0).unwrap();
        let seal_bytes =
            private_storage::read_private(&root_dir, machine_seal::SEAL_FILE_NAME, 128).unwrap();

        let orch_path = seed_root.0.join("orchestration");
        let id_path = seed_root.0.join("identity");
        let exec_path = seed_root.0.join("executor");

        let orch = OwnerControlStore::create(&orch_path, seal.as_bytes()).unwrap();
        orch.put_original(
            cold_entry::SCOPE,
            cold_entry::PLAN,
            "registered-account",
            &"acc-self-1".to_owned(),
        )
        .unwrap();
        drop(orch);

        let id_store = IdentityStore::create(&id_path, seal.as_bytes()).unwrap();
        let identity_pk = hex::encode(
            SigningKey::from_bytes(id_store.login_seed())
                .verifying_key()
                .to_bytes(),
        );
        drop(id_store);

        let exec_store = ExecutorControlStore::create(&exec_path, seal.as_bytes()).unwrap();
        let executor_seed = *exec_store.executor_seed();
        let executor_pk = hex::encode(
            SigningKey::from_bytes(&executor_seed)
                .verifying_key()
                .to_bytes(),
        );
        drop(exec_store);

        CachedSelfVaultTemplate {
            seal_bytes,
            orchestration_files: read_cached_vault_files(&orch_path),
            identity_files: read_cached_vault_files(&id_path),
            executor_files: read_cached_vault_files(&exec_path),
            identity_pk,
            executor_seed,
            executor_pk,
        }
    })
}

#[test]
fn self_goal_blocks_when_committed_prefix_context_ready_has_no_settled_action_or_outcome() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("goal-open-prefix", &endpoint, true);

    let client = Client::from_authenticated_config(
        seeded.state.executor_device_config(true),
        seeded.seal.as_bytes(),
    )
    .unwrap();
    let prefix_req: TaskSchedulerIntentV1 = SchedulerIntentV1 {
        task_prefix_binding_revision: 0,
        agent_id: seeded.state.active_fence.agent_id.clone(),
        request_id: "open-prefix-1".into(),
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
                agent_session_id: "session-open".into(),
                agent_turn_id: "turn-open".into(),
                decision_request_id: "decision-open".into(),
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
            "open-ctx-op",
            &ClientStateV1::PublicIntent(Box::new(submit)),
        )
        .unwrap();
    drop(client);

    let service_pk = seeded.state.pin.world_service_public_key.clone();
    let service_priv = seeded.service_private_hex.clone();

    let server = thread::spawn(move || {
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
                    panic!("expected lookup for TaskProviderPrefix");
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
                    outcome: IntentOutcome::Committed {
                        commit: Box::new(commit_ref(12)),
                        receipt: json!({"status": "context_ready"}),
                    },
                };
                let signed = ws::sign_service_response(
                    LOOKUP_PATH,
                    ws::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                    intent_resp,
                    &service_priv,
                )
                .unwrap();
                write_world_response(&mut stream, &signed);
            } else {
                panic!("unexpected path while open prefix must block: {path}");
            }
        }
    });

    let err = self_goal_with_test_loopback(
        &seeded.root.0,
        GoalContentV1 {
            goal_text: "Goal update must block while ContextReady turn is open".into(),
            soft_constraints: vec![],
        },
        true,
    )
    .unwrap_err();
    server.join().unwrap();
    assert!(
        err.contains("open committed TaskProviderPrefix (ContextReady)"),
        "unexpected error: {err}"
    );

    let root_dir = private_storage::open_root(&seeded.root.0).unwrap();
    let persisted: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE).unwrap();
    assert_eq!(persisted.active_fence, seeded.state.active_fence);
}

#[test]
fn locked_open_self_owned_client_reloads_latest_fence_after_workflow_lock_release() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("locked-reload", &endpoint, false);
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
                write_login_capabilities(&mut stream);
            } else if path.ends_with("/native-key/options") {
                active_op = write_login_options(&mut stream, &id_pk, [7u8; 32]);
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
                        URL_SAFE_NO_PAD.encode([12u8; 32])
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

    // Simulate a concurrent self_goal holding the orchestration workflow lock
    // while advancing active_fence on disk.
    let orch = OwnerControlStore::open(
        &seeded.state.orchestration_directory,
        seeded.seal.as_bytes(),
    )
    .unwrap();
    let lock = orch.lock_workflow().unwrap();

    let state_dir_worker = seeded.root.0.clone();
    let (started_tx, started_rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        started_tx.send(()).unwrap();
        open_self_owned_client_with_test_loopback(&state_dir_worker, true)
    });
    started_rx.recv().unwrap();
    // Give the worker a brief moment to block on lock_workflow() before we
    // advance SELF_STATE_FILE on disk.
    thread::sleep(Duration::from_millis(50));

    let mut advanced_state = seeded.state.clone();
    advanced_state.active_fence.task_revision = DecimalU64(4);
    advanced_state.active_fence.latest_goal_revision = DecimalU64(2);
    advanced_state.active_fence.active_goal_revision = DecimalU64(2);
    advanced_state
        .active_fence
        .active_goal_reference
        .as_mut()
        .unwrap()
        .goal_revision = DecimalU64(2);
    let root_dir = private_storage::open_root(&seeded.root.0).unwrap();
    atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &advanced_state).unwrap();

    // Release the lock; the worker must now observe the advanced fence and
    // preserve it when writing its refreshed active_login_operation_id.
    drop(lock);

    let client = worker.join().unwrap().unwrap();
    server.join().unwrap();
    assert_eq!(client.public_key, seeded.executor_pk);

    let persisted: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE).unwrap();
    assert_ne!(persisted.active_login_operation_id, old_login_op);
    assert_eq!(
        persisted.active_fence.active_goal_revision,
        DecimalU64(2),
        "auto-relogin must not roll back concurrent self_goal active_fence update"
    );
    assert_eq!(persisted.active_fence.task_revision, DecimalU64(4));
}

#[test]
fn cli_self_entry_self_goal_and_self_dir_parsing_and_non_escalation() {
    let valid_pk = hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[77u8; 32])
            .verifying_key()
            .to_bytes(),
    );
    let parsed = parse_self_entry_args(&[
        "self-entry".into(),
        "--endpoint".into(),
        "https://entry.example".into(),
        "--state-dir".into(),
        "/tmp/self-state".into(),
        "--display-name".into(),
        "Autonomous Bot".into(),
        "--starter".into(),
        "skip".into(),
        "--goal".into(),
        "Build smelter".into(),
        "--world-service-public-key".into(),
        valid_pk.clone(),
    ])
    .unwrap();
    assert_eq!(parsed.endpoint, "https://entry.example");
    assert_eq!(parsed.display_name, "Autonomous Bot");
    assert!(!parsed.claim_starter);
    assert_eq!(
        parsed.expected_service_public_key.as_deref(),
        Some(valid_pk.as_str())
    );

    // Both key aliases together must fail closed.
    assert_self_entry_guard_err(
        &parse_self_entry_args(&[
            "self-entry".into(),
            "--endpoint".into(),
            "https://entry.example".into(),
            "--state-dir".into(),
            "/tmp/self-state".into(),
            "--goal".into(),
            "Build smelter".into(),
            "--service-public-key".into(),
            valid_pk.clone(),
            "--world-service-public-key".into(),
            valid_pk,
        ]),
        "parse_self_entry_args(&[ \"self-entry\".into(), \"--endpoint\".into(), \"h...",
    );
    // Invalid starter value rejected.
    assert_self_entry_guard_err(
        &parse_self_entry_args(&[
            "self-entry".into(),
            "--endpoint".into(),
            "https://entry.example".into(),
            "--state-dir".into(),
            "/tmp/self-state".into(),
            "--starter".into(),
            "invalid".into(),
            "--goal".into(),
            "Build smelter".into(),
        ]),
        "parse_self_entry_args(&[ \"self-entry\".into(), \"--endpoint\".into(), \"h...",
    );

    let (dir, goal) = parse_self_goal_args(&[
        "self-goal".into(),
        "--state-dir".into(),
        "/tmp/self-state".into(),
        "--goal".into(),
        "Expand ore logistics".into(),
    ])
    .unwrap();
    assert_eq!(dir, PathBuf::from("/tmp/self-state"));
    assert_eq!(goal.goal_text, "Expand ore logistics");
    assert_self_entry_guard_err(
        &parse_self_goal_args(&["self-goal".into(), "--state-dir".into(), "/tmp/x".into()]),
        "parse_self_goal_args(&[\"self-goal\".into(), \"--state-dir\".into(), \"/tm...",
    );

    // --executor-config must still reject self-entry and self-goal commands.
    for cmd in ["self-entry", "self-goal"] {
        let err = crate::commands::run(vec![
            "--executor-config".into(),
            "/tmp/nonexistent-executor.json".into(),
            cmd.into(),
        ])
        .unwrap_err();
        assert!(
            err.contains("unknown client command"),
            "--executor-config must reject {cmd}, got: {err}"
        );
    }

    // --self-dir routes directly to open_self_owned without reading stdin.
    let missing_err = crate::commands::run(vec![
        "--self-dir".into(),
        "/tmp/oasis7-definitely-missing-self-dir-9439".into(),
        "describe".into(),
    ])
    .unwrap_err();
    assert!(
        missing_err.contains("machine seal state directory missing"),
        "expected machine-seal fail-closed without stdin prompt, got: {missing_err}"
    );
}

#[test]
fn self_entry_and_self_goal_bounded_poll_advance_pending_stages_and_respect_budget() {
    use super::poll::{SelfPollBudget, poll_pending_self_goal, poll_pending_stages};
    use crate::identity_client::EntryOwnerProgress;

    let budget = SelfPollBudget {
        max_polls_per_stage: 3,
        max_stage_wait: Duration::from_secs(2),
        max_total_wait: Duration::from_secs(5),
        initial_backoff: Duration::from_millis(1),
        max_backoff: Duration::from_millis(2),
    };

    // Multi-stage progression resets per-stage budget and converges in one shot.
    let mut seq = [
        json!({"stage": "participant", "state": "pending"}),
        json!({"stage": "participant", "state": "pending"}),
        json!({"stage": "starter", "state": "pending"}),
        json!({"stage": "complete", "state": "confirmed"}),
    ]
    .into_iter();
    let result = poll_pending_stages(budget, || Ok(seq.next().unwrap())).unwrap();
    assert_eq!(result["stage"].as_str(), Some("complete"));
    assert_eq!(result["state"].as_str(), Some("confirmed"));

    // A stage stuck in pending stops cleanly once max_polls_per_stage is reached.
    let mut calls = 0usize;
    let stuck = poll_pending_stages(budget, || {
        calls += 1;
        Ok(json!({"stage": "delegation", "state": "pending"}))
    })
    .unwrap();
    assert_eq!(calls, 3);
    assert_eq!(stuck["stage"].as_str(), Some("delegation"));
    assert_eq!(stuck["state"].as_str(), Some("pending"));

    // self-goal bounded polling retries pending -> confirmed.
    let mut goal_calls = 0usize;
    let progress = poll_pending_self_goal(budget, || {
        goal_calls += 1;
        Ok(EntryOwnerProgress {
            stage: "game_goal_publish/v1".into(),
            operation_id: "pub-op-1".into(),
            state: if goal_calls < 2 {
                "pending".into()
            } else {
                "confirmed".into()
            },
            next_action: if goal_calls < 2 {
                "query_original".into()
            } else {
                "complete".into()
            },
            resource_scope: "scope".into(),
            payload_digest: "blake3:00".into(),
            canonical_commit: None,
            receipt_ref: None,
        })
    })
    .unwrap();
    assert_eq!(goal_calls, 2);
    assert_eq!(progress.state, "confirmed");
}

#[test]
fn open_self_owned_client_skips_entry_discovery_when_session_is_valid() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("no-discovery-hot", &endpoint, true);

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (path, _) = read_http(&mut stream);
        assert!(
            !path.ends_with("/entry/discovery"),
            "valid-session open_self_owned_client must not hit /entry/discovery"
        );
        assert!(path.ends_with("/session"), "unexpected path: {path}");
        write_http(
            &mut stream,
            200,
            &json!({"api_version":2,"ok":true,"account":{"account_id":"acc-self-1"}}),
            None,
        );
    });

    let client = open_self_owned_client_with_test_loopback(&seeded.root.0, true).unwrap();
    server.join().unwrap();
    assert_eq!(client.public_key, seeded.executor_pk);
}

#[test]
fn pending_self_goal_persists_and_blocks_mismatched_goal_until_settled() {
    use super::poll::{
        PendingSelfGoalV1, clear_pending_self_goal, load_pending_self_goal, save_pending_self_goal,
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("pending-self-goal", &endpoint, true);
    let service_pk = seeded.state.pin.world_service_public_key.clone();

    let root_dir = private_storage::open_root(&seeded.root.0).unwrap();
    assert_eq!(load_pending_self_goal(&root_dir).unwrap(), None);

    let pending = PendingSelfGoalV1::new(
        "prep-op-orig".into(),
        "pub-op-orig".into(),
        GoalContentV1 {
            goal_text: "original pending self-goal".into(),
            soft_constraints: Vec::new(),
        },
    );
    save_pending_self_goal(&root_dir, &pending).unwrap();
    assert_eq!(load_pending_self_goal(&root_dir).unwrap(), Some(pending));

    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, _) = read_http(&mut stream);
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
            } else {
                panic!("unexpected path: {path}");
            }
        }
    });

    let err = self_goal_with_test_loopback(
        &seeded.root.0,
        GoalContentV1 {
            goal_text: "different competing goal".into(),
            soft_constraints: Vec::new(),
        },
        true,
    )
    .unwrap_err();
    server.join().unwrap();
    assert!(
        err.contains("pending self-goal exists with different content"),
        "expected mismatched pending self-goal rejection, got: {err}"
    );

    clear_pending_self_goal(&root_dir).unwrap();
    assert_eq!(load_pending_self_goal(&root_dir).unwrap(), None);
}

#[test]
fn verify_zero_unsettled_originals_allows_committed_prefix_settled_by_rejected_cognition() {
    use oasis7_agent_api::{
        world_action::{Action, GeoPos},
        world_cognition::{RuntimeCognitionCommitRequestV1, RuntimeCognitionResponseArtifactV1},
    };
    use oasis7_client_api::world_service::WorldServiceErrorKind;
    use oasis7_client_api::world_service_wire::CognitionIntentV1;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("goal-rejected-cognition", &endpoint, true);

    let client = Client::from_authenticated_config(
        seeded.state.executor_device_config(true),
        seeded.seal.as_bytes(),
    )
    .unwrap();
    let base_binding = RuntimeCognitionBaseBindingV1 {
        world_id: "world".into(),
        branch_id: "main".into(),
        finality_epoch: 0,
        finality_block_hash: None,
        finality_status: "pending".into(),
        base_tick: 1,
        base_world_hash: format!("blake3:{}", "a".repeat(64)),
        reorg_epoch: 0,
        runtime_manifest_hash: format!("blake3:{}", "b".repeat(64)),
    };
    let prefix_req: TaskSchedulerIntentV1 = SchedulerIntentV1 {
        task_prefix_binding_revision: 0,
        agent_id: seeded.state.active_fence.agent_id.clone(),
        request_id: "rejected-turn-prefix-1".into(),
        delegation_generation: 1,
        captured_base_binding: base_binding.clone(),
        operation: SchedulerOperationV1::TaskProviderPrefix {
            context: TaskContextIdentityV1 {
                authority_mode: None,
                native_authorization_root: None,
                schema_revision: 1,
                fence: seeded.state.active_fence.clone(),
                agent_session_id: "session-rej".into(),
                agent_turn_id: "turn-rej".into(),
                decision_request_id: "decision-rej".into(),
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
    let prefix_submit = ws::SubmitIntentRequest {
        contract_version: 1,
        correlation: derive_correlation(seeded.state.pin.world.clone(), &signed_prefix).unwrap(),
        signed_payload: signed_prefix,
        deadline_unix_ms: None,
    };
    client
        .state
        .put_client_state(
            ClientStateKind::Prefix,
            "rejected-turn-op",
            &ClientStateV1::PublicIntent(Box::new(prefix_submit)),
        )
        .unwrap();

    let cog_req = RuntimeCognitionCommitRequestV1 {
        agent_id: seeded.state.active_fence.agent_id.clone(),
        agent_session_id: "session-rej".into(),
        agent_turn_id: "turn-rej".into(),
        decision_request_id: "decision-rej".into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: format!("blake3:{}", "1".repeat(64)),
        observation_digest: format!("blake3:{}", "2".repeat(64)),
        context_digest: format!("blake3:{}", "2".repeat(64)),
        capability_snapshot_hash: format!("blake3:{}", "4".repeat(64)),
        authority_context_hash: format!("blake3:{}", "5".repeat(64)),
        captured_base_binding: base_binding,
    };
    let mut response_artifact = RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
        context_version: 1,
        agent_session_id: cog_req.agent_session_id.clone(),
        agent_turn_id: cog_req.agent_turn_id.clone(),
        decision_request_id: cog_req.decision_request_id.clone(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: cog_req.request_digest.clone(),
        response_digest: format!("blake3:{}", "8".repeat(64)),
        artifact_digest: String::new(),
    };
    response_artifact.refresh_artifact_digest();
    let signed_cognition = WorldServicePayloadV1::Cognition(
        ws::sign_read_request(
            "cognition",
            CognitionIntentV1 {
                request: cog_req,
                action: Action::MoveAgent {
                    agent_id: seeded.state.active_fence.agent_id.clone(),
                    to: GeoPos::new(100, 0, 0),
                },
                response_artifact,
                delegation_generation: 1,
                causal_proposal: None,
                task_fence: Some(seeded.state.active_fence.clone()),
            },
            &hex::encode(seeded.executor_seed),
        )
        .unwrap(),
    );
    let action_submit = ws::SubmitIntentRequest {
        contract_version: 1,
        correlation: derive_correlation(seeded.state.pin.world.clone(), &signed_cognition).unwrap(),
        signed_payload: signed_cognition,
        deadline_unix_ms: None,
    };
    client
        .state
        .put_client_state(
            ClientStateKind::Action,
            "rejected-turn-op",
            &ClientStateV1::PublicIntent(Box::new(action_submit)),
        )
        .unwrap();
    drop(client);

    let service_priv = seeded.service_private_hex.clone();
    let server = thread::spawn(move || {
        let mut lookups = 0usize;
        while lookups < 2 {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = read_http(&mut stream);
            if path.ends_with("/session") {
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
                lookups += 1;
                let outer: EntryExecutorControlRequestV1 = serde_json::from_str(&body).unwrap();
                let EntryExecutorOperationV1::Lookup(lookup) = outer.operation else {
                    panic!("expected lookup");
                };
                let outcome = match &lookup.original {
                    WorldServicePayloadV1::Scheduler(_) => IntentOutcome::Committed {
                        commit: Box::new(commit_ref(12)),
                        receipt: json!({"status": "context_ready"}),
                    },
                    WorldServicePayloadV1::Cognition(_) => IntentOutcome::Rejected {
                        reason: WorldServiceErrorKind::Conflict,
                        rejection_code: None,
                    },
                    other => panic!("unexpected payload: {other:?}"),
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
            } else {
                panic!("unexpected path: {path}");
            }
        }
    });

    verify_zero_unsettled_write_originals(&seeded.state, &seeded.seal, true)
        .expect("rejected Cognition action must settle its committed TaskProviderPrefix");
    server.join().unwrap();
}

fn assert_self_entry_guard_err<T, E: std::fmt::Debug>(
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

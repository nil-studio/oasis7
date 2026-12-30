use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
fn fixture(limit: u64) -> (Config, Scope) {
    let mut entropy = [0; 16];
    getrandom::fill(&mut entropy).unwrap();
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("dev-test-op-{}", hex::encode(entropy)));
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = Config {
        profile: crate::dev_test_service::PROFILE.into(),
        socket: root.join("socket"),
        usage_directory: root,
        grant_id: "stable".into(),
        max_request_bytes: 4096,
        timeout_ms: 100,
        max_calls: limit,
        credentials: vec![],
    };
    let scope = Scope {
        account_ref: "a".into(),
        environment: "e".into(),
        world: "w".into(),
        genesis_digest: "g".into(),
        agent: "agent".into(),
        resource: "r".into(),
        executor: "executor-key".into(),
        fence_digest: "fence".into(),
    };
    (config, scope)
}
fn context() -> Call {
    Call {
        request_id: "context-1".into(),
        arguments: Arguments::Context,
    }
}
fn ledger(config: &Config) -> std::path::PathBuf {
    config
        .usage_directory
        .join(format!("{}.json", usage_key(&config.grant_id, "caller")))
}
#[test]
fn migration_replay_conflict_and_lookup_share_exact_persistent_budget() {
    let (config, scope) = fixture(6);
    std::fs::write(ledger(&config), b"2").unwrap();
    std::fs::set_permissions(ledger(&config), std::fs::Permissions::from_mode(0o600)).unwrap();
    let (first, fresh) = admit(&config, "caller", &scope, &context()).unwrap();
    assert!(fresh);
    let mut restarted = config.clone();
    restarted.socket = config.usage_directory.join("new-socket");
    let (again, fresh) = admit(&restarted, "caller", &scope, &context()).unwrap();
    assert!(!fresh);
    assert_eq!(first.native_context, again.native_context);
    let changed = Call {
        request_id: "context-1".into(),
        arguments: Arguments::Move {
            context_request_id: "context-1".into(),
            to: [1, 0, 0],
        },
    };
    assert_eq!(
        admit(&config, "caller", &scope, &changed).unwrap_err(),
        "request_body_conflict"
    );
    let lookup = Call {
        request_id: "lookup-1".into(),
        arguments: Arguments::Lookup {
            original_request_id: "context-1".into(),
        },
    };
    assert_eq!(
        admit(&config, "caller", &scope, &lookup)
            .unwrap()
            .0
            .native_context,
        first.native_context
    );
    admit_read(&config, "caller").unwrap();
    assert_eq!(
        admit(&config, "caller", &scope, &context()).unwrap_err(),
        "call_limit_exhausted"
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert_eq!(stored["used"], 6);
    assert_eq!(stored["operations"].as_object().unwrap().len(), 2);
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn admission_is_durable_before_send_and_failure_cannot_publish_association() {
    let (config, scope) = fixture(8);
    admit_read(&config, "caller").unwrap();
    let before = std::fs::read(ledger(&config)).unwrap();
    let temp = config
        .usage_directory
        .join(format!("{}.pending", usage_key(&config.grant_id, "caller")));
    symlink(ledger(&config), &temp).unwrap();
    assert_eq!(
        admit(&config, "caller", &scope, &context()).unwrap_err(),
        "usage_write_failed"
    );
    assert_eq!(std::fs::read(ledger(&config)).unwrap(), before);
    std::fs::remove_file(temp).unwrap();
    let (original, fresh) = admit(&config, "caller", &scope, &context()).unwrap();
    assert!(fresh);
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert_eq!(stored["used"], 2);
    assert_eq!(
        stored["operations"]["context-1"]["native_context"],
        original.native_context
    );
    std::fs::remove_file(ledger(&config)).unwrap();
    assert_eq!(
        admit(&config, "caller", &scope, &context()).unwrap_err(),
        "usage_record_missing_unknown"
    );
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn duplicate_concurrency_and_foreign_context_never_allocate_a_second_action() {
    let (config, scope) = fixture(16);
    let a = config.clone();
    let b = scope.clone();
    let worker = std::thread::spawn(move || admit(&a, "caller", &b, &context()).unwrap().1);
    let fresh = admit(&config, "caller", &scope, &context()).unwrap().1;
    assert_ne!(fresh, worker.join().unwrap());
    let mut other = scope.clone();
    other.account_ref = "b".into();
    let lookup = Call {
        request_id: "bad-read".into(),
        arguments: Arguments::Lookup {
            original_request_id: "context-1".into(),
        },
    };
    assert_eq!(
        admit(&config, "caller", &other, &lookup).unwrap_err(),
        "original_scope_denied"
    );
    let movement = Call {
        request_id: "move-1".into(),
        arguments: Arguments::Move {
            context_request_id: "context-1".into(),
            to: [1, 0, 0],
        },
    };
    assert_eq!(
        admit(&config, "caller", &scope, &movement).unwrap_err(),
        "original_context_unverified"
    );
    // Journal fixture: production only observes identities verified by the SDK authority.
    let control: oasis7_agent_api::game::GameTaskControlV1 = serde_json::from_value(serde_json::json!({"schema_revision":1,"task_id":"task","world_id":"world","genesis_digest":"genesis","branch_id":"main","reorg_epoch":"0","agent_id":"a","owner_binding":"owner","owner_generation":"1","owner_public_key":"07".repeat(32),"task_revision":"3","task_status":"active","latest_goal_revision":"1","active_goal_revision":"1","active_goal_reference":{"goal_revision":"1","goal_ref":"cd".repeat(32),"prepare_operation_id":"goal","publish_operation_id":"publish","activation_committed_height":"2"},"executor_epoch":"1","executor_id":"executor","executor_binding":{"executor_id":"executor","executor_public_key":"07".repeat(32),"delegation_generation":"1","executor_epoch":"1"},"created_operation_id":"create"})).unwrap();
    let identity = serde_json::json!({"schema_revision":1,"fence":oasis7_agent_api::game::GameTaskFenceV1::from_control(&control),"agent_session_id":"session","agent_turn_id":"turn","decision_request_id":"request","retry_seq":1,"transport_attempt":1,"request_commitment":format!("blake3:{}","11".repeat(32)),"context_commitment":format!("blake3:{}","22".repeat(32)),"provider_invocation_commitment":format!("blake3:{}","33".repeat(32)),"valid_until_tick":"16"});
    observe(
        &config,
        "caller",
        &context(),
        serde_json::json!({"context":identity}),
    )
    .unwrap();
    let (action, _) = admit(&config, "caller", &scope, &movement).unwrap();
    let lookup_move = Call {
        request_id: "lookup-move".into(),
        arguments: Arguments::Lookup {
            original_request_id: "move-1".into(),
        },
    };
    let resolved = admit(&config, "caller", &scope, &lookup_move).unwrap().0;
    assert_eq!(resolved.native_action, Some([1, 0, 0]));
    assert_eq!(
        action.native_context,
        admit(&config, "caller", &scope, &context())
            .unwrap()
            .0
            .native_context
    );
    let competing = Call {
        request_id: "move-2".into(),
        arguments: movement.arguments,
    };
    assert_eq!(
        admit(&config, "caller", &scope, &competing).unwrap_err(),
        "context_action_already_reserved"
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert_eq!(stored["used"], 5);
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn authorized_context_preserves_full_verified_goal_and_source_binding() {
    use oasis7_agent_api::game::GameTaskFenceV1;
    use oasis7_client_api::world_service::task_context::GoalExecutionSnapshotV1;
    let snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    let fence = GameTaskFenceV1::from_control(&snapshot.control);
    let actual = verified_active_goal(&fence, &snapshot).unwrap();
    assert_eq!(
        actual["content"],
        serde_json::to_value(&snapshot.active_goal.owner_proof.request.content).unwrap()
    );
    assert!(actual["content"]["goal_text"].as_str().unwrap().len() > 1000);
    assert_eq!(
        actual["content"]["soft_constraints"],
        serde_json::json!(["actual full constraint"])
    );
    assert_eq!(
        actual["source"]["task_fence"],
        serde_json::to_value(&fence).unwrap()
    );
    assert_eq!(
        actual["source"]["active_goal_reference"],
        serde_json::to_value(&fence.active_goal_reference).unwrap()
    );
    assert_eq!(
        actual["source"]["activation_commit"],
        serde_json::to_value(&snapshot.activation_commit).unwrap()
    );
    let mut other = fence.clone();
    other.agent_id = "other-account-agent".into();
    assert_eq!(
        verified_active_goal(&other, &snapshot),
        Err(Failure::Conflict)
    );
    let mut corrupted = snapshot.clone();
    corrupted
        .active_goal
        .owner_proof
        .request
        .content
        .goal_text
        .push_str("tampered");
    assert_eq!(
        verified_active_goal(&fence, &corrupted),
        Err(Failure::Unavailable)
    );
    let mut missing = serde_json::to_value(snapshot).unwrap();
    missing["active_goal"]
        .as_object_mut()
        .unwrap()
        .remove("owner_proof");
    assert!(serde_json::from_value::<GoalExecutionSnapshotV1>(missing).is_err());
    let (config, scope) = fixture(4);
    admit(&config, "caller", &scope, &context()).unwrap();
    observe(
        &config,
        "caller",
        &context(),
        serde_json::json!({"active_goal":actual,"status":"verified_goal_reply"}),
    )
    .unwrap();
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert!(
        stored["operations"]["context-1"]["last_observation"]
            .get("active_goal")
            .is_none()
    );
    assert_eq!(
        stored["operations"]["context-1"]["last_observation"]["status"],
        "verified_goal_reply"
    );
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn restored_history_is_lookup_only_and_each_request_uses_new_grant_budget() {
    let (old, scope) = fixture(8);
    let original = admit(&old, "caller", &scope, &context()).unwrap().0;
    admit_read(&old, "caller").unwrap();
    let (mut current, _) = fixture(3);
    current.grant_id = "explicit-new-recovery-grant".into();
    let lookup = Call {
        request_id: "new-lookup".into(),
        arguments: Arguments::Lookup {
            original_request_id: "context-1".into(),
        },
    };
    let (recovered, fresh) = admit_resolving(&current, "caller", &scope, &lookup, |reference| {
        assert_eq!(reference, "context-1");
        Ok(Some(original.clone()))
    })
    .unwrap();
    assert!(fresh);
    assert_eq!(
        serde_json::to_value(&recovered).unwrap()["historical_lookup_only"],
        true
    );
    assert_eq!(recovered.native_context, original.native_context);
    assert!(matches!(recovered.arguments, Arguments::Lookup { .. }));
    let verified = serde_json::json!({"usable_context":true,"operation":{"outcome":{"status":"committed"}},"context":{"identity":"verified"},"active_goal":{"content":{"goal_text":"full read-only goal"}}});
    let reply = context_reply(&recovered, verified.clone());
    assert_eq!(reply["lookup_only"], true);
    assert_eq!(reply["usable_for_write"], false);
    assert_eq!(reply["usable_context"], false);
    assert_eq!(reply["operation"], verified["operation"]);
    assert_eq!(reply["context"], verified["context"]);
    assert_eq!(reply["active_goal"], verified["active_goal"]);
    let legacy: Original = serde_json::from_value({
        let mut v = serde_json::to_value(&recovered).unwrap();
        v.as_object_mut().unwrap().remove("historical_lookup_only");
        v
    })
    .unwrap();
    assert_eq!(context_reply(&legacy, verified)["lookup_only"], true);

    // Journal-only fixture: execution separately verifies the native identity.
    let template: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    let identity = serde_json::json!({
        "schema_revision":2,"authority_mode":"native_executor_v1",
        "native_authorization_root":template["native_authority"]["native_authorization_root"],
        "fence":template["native_authority"]["fence"],
        "agent_session_id":"session","agent_turn_id":"turn","decision_request_id":"request",
        "retry_seq":1,"transport_attempt":1,"request_commitment":format!("blake3:{}","11".repeat(32)),
        "context_commitment":format!("blake3:{}","22".repeat(32)),"provider_invocation_commitment":format!("blake3:{}","33".repeat(32)),"valid_until_tick":"16"
    });
    observe(
        &current,
        "caller",
        &lookup,
        serde_json::json!({"context":identity}),
    )
    .unwrap();
    let observed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&current)).unwrap()).unwrap();
    assert!(observed["operations"].get("context-1").is_none());
    assert_eq!(
        observed["operations"]["new-lookup"]["native_context_identity"],
        identity
    );
    let (_, fresh) = admit_resolving(&current, "caller", &scope, &lookup, |_| {
        panic!("local replay must not reread history")
    })
    .unwrap();
    assert!(!fresh);
    for reference in ["context-1", "new-lookup"] {
        let movement = Call {
            request_id: format!("move-{reference}"),
            arguments: Arguments::Move {
                context_request_id: reference.into(),
                to: [1, 0, 0],
            },
        };
        assert!(
            admit_resolving(&current, "caller", &scope, &movement, |_| panic!(
                "Move cannot resolve history"
            ))
            .is_err()
        );
    }
    let mut other = scope.clone();
    other.account_ref = "different-account".into();
    let mut foreign = lookup.clone();
    foreign.request_id = "foreign-lookup".into();
    assert_eq!(
        admit_resolving(&current, "caller", &other, &foreign, |_| Ok(Some(
            original.clone()
        )))
        .unwrap_err(),
        "original_scope_denied"
    );
    let mut final_lookup = lookup.clone();
    final_lookup.request_id = "last-lookup".into();
    admit_resolving(&current, "caller", &scope, &final_lookup, |_| {
        Ok(Some(original.clone()))
    })
    .unwrap();
    assert_eq!(
        admit_resolving(&current, "caller", &scope, &lookup, |_| panic!(
            "quota must reject before history"
        ))
        .unwrap_err(),
        "call_limit_exhausted"
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&current)).unwrap()).unwrap();
    assert_eq!(stored["used"], 3);
    assert!(stored["operations"].get("context-1").is_none());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(ledger(&old)).unwrap()).unwrap()
            ["used"],
        2
    );
    std::fs::remove_dir_all(old.usage_directory).unwrap();
    std::fs::remove_dir_all(current.usage_directory).unwrap();
}

mod poll_recovery_tests {
    use crate::device_client::Client;
    use crate::operation_store::ClientStateKind;
    use oasis7_agent_api::game::{GameTaskControlV1, GameTaskFenceV1, TaskContextIdentityV1};
    use oasis7_client_api::world_service as authority;
    use oasis7_client_api::world_service::task_context::{
        TASK_CONTEXT_PREPARE_PATH, TASK_CONTEXT_READ_PATH, TaskContextPrepareV1,
    };
    use oasis7_client_api::world_service::*;
    use oasis7_client_api::world_service_correlation::derive_correlation;
    use oasis7_client_api::world_service_wire::{
        AuthenticatedLookup, CognitionIntentV1, LOOKUP_PATH, SUBMIT_PATH, SchedulerIntentV1,
        SchedulerOperationV1, WorldServicePayloadV1,
    };
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    #[derive(Clone, Copy)]
    enum Fault {
        ImmediateCommitted,
        ContextExpired,
    }

    #[derive(Clone, Copy)]
    enum OriginalKind {
        Prefix,
        Action,
    }

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if self.0.exists() {
                std::fs::remove_dir_all(&self.0).unwrap();
            }
        }
    }

    struct Probe {
        context: TaskContextIdentityV1,
        client: Client,
        original: SubmitIntentRequest<WorldServicePayloadV1>,
        submits: Arc<AtomicUsize>,
        lookups: Arc<AtomicUsize>,
        context_reads: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        task: Option<thread::JoinHandle<()>>,
        _cleanup: Cleanup,
    }

    fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut b = [0; 4096];
        let end = loop {
            let n = stream.read(&mut b).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&b[..n]);
            if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let head = String::from_utf8_lossy(&bytes[..end]);
        let path = head.split_whitespace().nth(1).unwrap().to_owned();
        let length: usize = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().unwrap())
            })
            .unwrap();
        while bytes.len() < end + length {
            let n = stream.read(&mut b).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&b[..n]);
        }
        (path, bytes[end..end + length].to_vec())
    }

    fn committed(original: &SubmitIntentRequest<WorldServicePayloadV1>) -> IntentResponse<Value> {
        IntentResponse {
            gameplay_submit_tick: None,
            terminal_recovery_authority: None,
            contract_version: 1,
            formal_profile: None,
            execution_evidence_scope: None,
            correlation: original.correlation.clone(),
            outcome: IntentOutcome::Committed {
                commit: Box::new(CommitRef {
                    world: original.correlation.key.world.clone(),
                    binding: ExecutionBinding {
                        provider_world_id: "world".into(),
                        branch_id: "main".into(),
                        finality_ref: "finality".into(),
                        reorg_generation: 0,
                        governing_manifest_ref: "manifest".into(),
                        authority_generation: 1,
                        permission_generation: 1,
                    },
                    position: 7,
                    execution_block_hash: "block".into(),
                    state_root_ref: "root".into(),
                }),
                receipt: json!({"applied":true}),
            },
        }
    }

    fn action_payload(
        context: &TaskContextIdentityV1,
        base: oasis7_agent_api::world_cognition::RuntimeCognitionBaseBindingV1,
    ) -> WorldServicePayloadV1 {
        use oasis7_agent_api::world_action::{Action, GeoPos};
        use oasis7_agent_api::world_cognition::{
            RuntimeCognitionCommitRequestV1, RuntimeCognitionResponseArtifactV1,
        };
        let request = RuntimeCognitionCommitRequestV1 {
            agent_id: "a".into(),
            agent_session_id: context.agent_session_id.clone(),
            agent_turn_id: context.agent_turn_id.clone(),
            decision_request_id: context.decision_request_id.clone(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: context.request_commitment.clone(),
            observation_digest: format!("blake3:{}", "44".repeat(32)),
            context_digest: context.context_commitment.clone(),
            capability_snapshot_hash: format!("blake3:{}", "55".repeat(32)),
            authority_context_hash: format!("blake3:{}", "66".repeat(32)),
            captured_base_binding: base,
        };
        let mut artifact = RuntimeCognitionResponseArtifactV1 {
            schema_version: 1,
            context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
            context_version: 1,
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: request.request_digest.clone(),
            response_digest: format!("blake3:{}", "77".repeat(32)),
            artifact_digest: String::new(),
        };
        artifact.refresh_artifact_digest();
        let intent = CognitionIntentV1 {
            request,
            action: Action::MoveAgent {
                agent_id: "a".into(),
                to: GeoPos::new(0, 0, 0),
            },
            response_artifact: artifact,
            delegation_generation: 1,
            causal_proposal: None,
            task_fence: Some(context.fence.clone()),
        };
        WorldServicePayloadV1::Cognition(
            authority::sign_read_request("cognition", intent, &hex::encode([7; 32])).unwrap(),
        )
    }

    impl Probe {
        fn new(fault: Fault) -> Self {
            Self::new_kind(fault, OriginalKind::Prefix)
        }
        fn new_kind(fault: Fault, kind: OriginalKind) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            static NEXT_PROBE: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "oasis7-devtest-poll-{}-{}-{}",
                std::process::id(),
                NEXT_PROBE.fetch_add(1, Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let cleanup = Cleanup(root.clone());
            std::fs::create_dir(&root).unwrap();
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
            let state_dir = root.join("state");
            std::fs::create_dir(&state_dir).unwrap();
            std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            let signer_file = root.join("signer.key");
            std::fs::write(&signer_file, [7u8; 32]).unwrap();
            std::fs::set_permissions(&signer_file, std::fs::Permissions::from_mode(0o600)).unwrap();
            let service_public_key = authority::sign_read_request("key", (), &hex::encode([9; 32]))
                .unwrap()
                .subject_public_key;
            let cfg_file = root.join("device.json");
            std::fs::write(
                &cfg_file,
                serde_json::to_vec(&json!({
                    "endpoint": endpoint,
                    "world_id": "world",
                    "genesis_digest": "genesis",
                    "agent_id": "a",
                    "service_public_key": service_public_key,
                    "signer_file": signer_file,
                    "state_directory": state_dir,
                }))
                .unwrap(),
            )
            .unwrap();
            let client = Client::open(&cfg_file).unwrap();
            let public = client.public_key.clone();
            let owner_public = authority::sign_read_request("key", (), &hex::encode([8; 32]))
                .unwrap()
                .subject_public_key;
            let control: GameTaskControlV1 = serde_json::from_value(json!({"schema_revision":1,"task_id":"task","world_id":"world","genesis_digest":"genesis","branch_id":"main","reorg_epoch":"0","agent_id":"a","owner_binding":"owner","owner_generation":"1","owner_public_key":owner_public,"task_revision":"3","task_status":"active","latest_goal_revision":"1","active_goal_revision":"1","active_goal_reference":{"goal_revision":"1","goal_ref":"cd".repeat(32),"prepare_operation_id":"goal","publish_operation_id":"publish","activation_committed_height":"2"},"executor_epoch":"1","executor_id":"executor","executor_binding":{"executor_id":"executor","executor_public_key":public,"delegation_generation":"1","executor_epoch":"1"},"created_operation_id":"create"})).unwrap();
            let context: TaskContextIdentityV1 = serde_json::from_value(json!({
                "schema_revision":1,"fence":GameTaskFenceV1::from_control(&control),
                "agent_session_id":"session","agent_turn_id":"turn","decision_request_id":"request",
                "retry_seq":1,"transport_attempt":1,"request_commitment":format!("blake3:{}","11".repeat(32)),
                "context_commitment":format!("blake3:{}","22".repeat(32)),"provider_invocation_commitment":format!("blake3:{}","33".repeat(32)),
                "valid_until_tick":"16"}))
            .unwrap();
            let binding: oasis7_agent_api::world_cognition::RuntimeCognitionBaseBindingV1 =
                serde_json::from_value(json!({"world_id":"world","branch_id":"main",
                "finality_epoch":0,"finality_block_hash":null,"finality_status":"pending",
                "base_tick":0,"base_world_hash":format!("blake3:{}","1".repeat(64)),
                "reorg_epoch":0,"runtime_manifest_hash":format!("blake3:{}","2".repeat(64))}))
                .unwrap();
            let payload = match kind {
                OriginalKind::Prefix => WorldServicePayloadV1::Scheduler(
                    authority::sign_read_request(
                        "scheduler",
                        SchedulerIntentV1 {
                            task_prefix_binding_revision: 0,
                            agent_id: "a".into(),
                            request_id: "retained-original".into(),
                            delegation_generation: 1,
                            captured_base_binding: binding,
                            operation: SchedulerOperationV1::TaskProviderPrefix {
                                context: context.clone(),
                            },
                        },
                        &hex::encode([7; 32]),
                    )
                    .unwrap(),
                ),
                OriginalKind::Action => action_payload(&context, binding),
            };
            let original = SubmitIntentRequest {
                contract_version: 1,
                correlation: derive_correlation(client.world.clone(), &payload).unwrap(),
                deadline_unix_ms: None,
                signed_payload: payload,
            };
            let submits = Arc::new(AtomicUsize::new(0));
            let lookups = Arc::new(AtomicUsize::new(0));
            let context_reads = Arc::new(AtomicUsize::new(0));
            let reads = context_reads.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let (s, l, done, expected) = (
                submits.clone(),
                lookups.clone(),
                stop.clone(),
                original.clone(),
            );
            let task = thread::spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let (path, body) = read_request(&mut stream);
                            if matches!(fault, Fault::ContextExpired)
                                && path == TASK_CONTEXT_READ_PATH
                            {
                                reads.fetch_add(1, Ordering::SeqCst);
                                let bytes = br#"{"error":"context_expired"}"#;
                                write!(stream,"HTTP/1.1 409 Conflict\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
                                stream.write_all(bytes).unwrap();
                                continue;
                            }
                            let (digest, response) = if path == SUBMIT_PATH {
                                s.fetch_add(1, Ordering::SeqCst);
                                let submitted: SubmitIntentRequest<WorldServicePayloadV1> =
                                    serde_json::from_slice(&body).unwrap();
                                assert_eq!(submitted, expected);
                                (
                                    authority::request_digest(SUBMIT_PATH, &submitted).unwrap(),
                                    IntentResponse {
                                        gameplay_submit_tick: None,
                                        terminal_recovery_authority: None,
                                        contract_version: 1,
                                        formal_profile: None,
                                        execution_evidence_scope: None,
                                        correlation: expected.correlation.clone(),
                                        outcome: IntentOutcome::Received {
                                            durability: AdmissionDurability::Volatile,
                                        },
                                    },
                                )
                            } else {
                                assert_eq!(path, LOOKUP_PATH);
                                l.fetch_add(1, Ordering::SeqCst);
                                let lookup: AuthenticatedLookup =
                                    serde_json::from_slice(&body).unwrap();
                                assert_eq!(lookup.request.key, expected.correlation.key);
                                assert_eq!(lookup.original, expected.signed_payload);
                                (
                                    authority::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                                    committed(&expected),
                                )
                            };
                            let response = authority::sign_service_response(
                                &path,
                                digest,
                                response,
                                &hex::encode([9; 32]),
                            )
                            .unwrap();
                            let bytes = serde_json::to_vec(&response).unwrap();
                            write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                bytes.len()
                            )
                            .unwrap();
                            stream.write_all(&bytes).unwrap();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2))
                        }
                        Err(e) => panic!("poll fixture: {e}"),
                    }
                }
            });
            Self {
                context,
                client,
                original,
                submits,
                lookups,
                context_reads,
                stop,
                task: Some(task),
                _cleanup: cleanup,
            }
        }
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(task) = self.task.take() {
                task.join().unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn review_replayed_move_rejects_native_body_mismatch() {
        let probe = Probe::new_kind(Fault::ImmediateCommitted, OriginalKind::Action);
        probe
            .client
            .cache_intent(
                ClientStateKind::Action,
                "slot",
                probe.original.signed_payload.clone(),
            )
            .unwrap();
        let arguments = crate::dev_test_operations::Arguments::Move {
            context_request_id: "context-1".into(),
            to: [1, 0, 0],
        };
        let original = crate::dev_test_operations::Original {
            body_digest: blake3::hash(&serde_json::to_vec(&arguments).unwrap())
                .to_hex()
                .to_string(),
            scope: crate::dev_test_operations::Scope {
                account_ref: "a".into(),
                environment: "e".into(),
                world: probe.client.world.world_id.clone(),
                genesis_digest: probe.client.world.genesis_digest.clone(),
                agent: "a".into(),
                resource: "r".into(),
                executor: probe.client.public_key.clone(),
                fence_digest: "f".into(),
            },
            arguments,
            native_context: "slot".into(),
            native_kind: "action".into(),
            historical_lookup_only: false,
            native_action: Some([1, 0, 0]),
            native_context_identity: None,
            last_observation: None,
        };
        let response = crate::dev_test_operations::execute(
            &probe.client,
            &original,
            false,
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(probe.submits.load(Ordering::SeqCst), 0);
        assert_eq!(response, Err(crate::dev_test_operations::Failure::Conflict));
        let mut lookup = original.clone();
        lookup.arguments = crate::dev_test_operations::Arguments::Lookup {
            original_request_id: "move-1".into(),
        };
        assert_eq!(
            crate::dev_test_operations::execute(
                &probe.client,
                &lookup,
                false,
                Instant::now() + Duration::from_secs(1)
            ),
            Err(crate::dev_test_operations::Failure::Conflict)
        );
        let mut incomplete = original;
        incomplete.arguments = crate::dev_test_operations::Arguments::Move {
            context_request_id: "context-1".into(),
            to: [0, 0, 0],
        };
        incomplete.native_action = Some([0, 0, 0]);
        assert_eq!(
            crate::dev_test_operations::execute(
                &probe.client,
                &incomplete,
                false,
                Instant::now() + Duration::from_secs(1)
            ),
            Err(crate::dev_test_operations::Failure::Unavailable)
        );
        assert_eq!(probe.lookups.load(Ordering::SeqCst), 0);
    }

    #[cfg(unix)]
    #[test]
    fn trusted_fresh_journal_with_durable_action_is_query_only_even_after_crash() {
        use crate::dev_test_operations::{Arguments, Original, Scope};
        use crate::operation_store::ClientStateV1;
        let probe = Probe::new_kind(Fault::ImmediateCommitted, OriginalKind::Action);
        let context = &probe.context;
        let operation = "crash-after-original-persist";
        let prepare = probe
            .client
            .sign(
                TASK_CONTEXT_PREPARE_PATH,
                TaskContextPrepareV1 {
                    schema_revision: 1,
                    authority_mode: None,
                    fence: context.fence.clone(),
                    client_operation_id: operation.into(),
                    client_nonce: "ab".repeat(32),
                },
            )
            .unwrap();
        probe
            .client
            .state
            .put_client_state(
                ClientStateKind::Prepare,
                operation,
                &ClientStateV1::ContextPrepare(Box::new(prepare)),
            )
            .unwrap();
        let WorldServicePayloadV1::Cognition(cognition) = &probe.original.signed_payload else {
            unreachable!()
        };
        let prefix = probe
            .client
            .sign(
                "scheduler",
                SchedulerIntentV1 {
                    task_prefix_binding_revision: 0,
                    agent_id: "a".into(),
                    request_id: context.decision_request_id.clone(),
                    delegation_generation: 1,
                    captured_base_binding: cognition.request.request.captured_base_binding.clone(),
                    operation: SchedulerOperationV1::TaskProviderPrefix {
                        context: context.clone(),
                    },
                },
            )
            .unwrap();
        probe
            .client
            .cache_intent(
                ClientStateKind::Prefix,
                operation,
                WorldServicePayloadV1::Scheduler(prefix),
            )
            .unwrap();
        probe
            .client
            .state
            .put_client_state(
                ClientStateKind::Action,
                operation,
                &ClientStateV1::PublicIntent(Box::new(probe.original.clone())),
            )
            .unwrap();
        let original = Original {
            body_digest: "fixture-body".into(),
            scope: Scope {
                account_ref: "account".into(),
                environment: "environment".into(),
                world: probe.client.world.world_id.clone(),
                genesis_digest: probe.client.world.genesis_digest.clone(),
                agent: "a".into(),
                resource: "fixed-resource".into(),
                executor: probe.client.public_key.clone(),
                fence_digest: blake3::hash(&serde_json::to_vec(&context.fence).unwrap())
                    .to_hex()
                    .to_string(),
            },
            arguments: Arguments::Move {
                context_request_id: "context-request".into(),
                to: [0, 0, 0],
            },
            native_context: operation.into(),
            native_kind: "action".into(),
            historical_lookup_only: false,
            native_action: Some([0, 0, 0]),
            native_context_identity: Some(context.clone()),
            last_observation: None,
        };
        for fresh in [true, false] {
            let observation = crate::dev_test_operations::execute(
                &probe.client,
                &original,
                fresh,
                Instant::now() + Duration::from_secs(10),
            )
            .unwrap();
            assert_eq!(observation["outcome"]["status"], "committed");
        }
        let mut missing = original.clone();
        missing.native_context = "crash-before-native-original".into();
        let unknown = crate::dev_test_operations::execute(
            &probe.client,
            &missing,
            false,
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(unknown["status"], "unknown");
        assert_eq!(probe.submits.load(Ordering::SeqCst), 0);
        assert_eq!(probe.lookups.load(Ordering::SeqCst), 2);
        assert_eq!(
            probe
                .client
                .cached_intent(ClientStateKind::Action, operation)
                .unwrap(),
            Some(probe.original.clone())
        );
    }

    #[cfg(unix)]
    #[test]
    fn committed_original_prefix_survives_expired_private_context_read_without_new_write() {
        use crate::dev_test_operations::{Arguments, Original, Scope};
        use crate::operation_store::ClientStateV1;
        let probe = Probe::new(Fault::ContextExpired);
        let operation = "expired-original-prefix";
        let context = &probe.context;
        let prepare = probe
            .client
            .sign(
                TASK_CONTEXT_PREPARE_PATH,
                TaskContextPrepareV1 {
                    schema_revision: 1,
                    authority_mode: None,
                    fence: context.fence.clone(),
                    client_operation_id: operation.into(),
                    client_nonce: "ab".repeat(32),
                },
            )
            .unwrap();
        probe
            .client
            .state
            .put_client_state(
                ClientStateKind::Prepare,
                operation,
                &ClientStateV1::ContextPrepare(Box::new(prepare)),
            )
            .unwrap();
        probe
            .client
            .state
            .put_client_state(
                ClientStateKind::Prefix,
                operation,
                &ClientStateV1::PublicIntent(Box::new(probe.original.clone())),
            )
            .unwrap();
        let mut original = Original {
            body_digest: "lookup-body".into(),
            scope: Scope {
                account_ref: "account".into(),
                environment: "environment".into(),
                world: probe.client.world.world_id.clone(),
                genesis_digest: probe.client.world.genesis_digest.clone(),
                agent: "a".into(),
                resource: "fixed-resource".into(),
                executor: probe.client.public_key.clone(),
                fence_digest: blake3::hash(&serde_json::to_vec(&context.fence).unwrap())
                    .to_hex()
                    .to_string(),
            },
            arguments: Arguments::Lookup {
                original_request_id: "context-request".into(),
            },
            native_context: operation.into(),
            native_kind: "prefix".into(),
            historical_lookup_only: false,
            native_action: None,
            native_context_identity: Some(context.clone()),
            last_observation: None,
        };
        for pinned in [Some(context.clone()), None] {
            original.native_context_identity = pinned;
            let observation = crate::dev_test_operations::execute(
                &probe.client,
                &original,
                false,
                Instant::now() + Duration::from_secs(10),
            )
            .unwrap();
            assert_eq!(observation["operation"]["outcome"]["status"], "committed");
            assert_eq!(
                observation["operation"]["correlation"],
                serde_json::to_value(&probe.original.correlation).unwrap()
            );
            assert_eq!(observation["usable_context"], false);
            assert_eq!(observation["context_state"], "unavailable");
            assert!(observation.get("active_goal").is_none());
        }
        assert_eq!(probe.submits.load(Ordering::SeqCst), 0);
        assert_eq!(probe.lookups.load(Ordering::SeqCst), 2);
        assert_eq!(probe.context_reads.load(Ordering::SeqCst), 2);
    }
}

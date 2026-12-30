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
        // keep(raw_temp_dir): each probe owns a unique canonical path and a Cleanup guard.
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

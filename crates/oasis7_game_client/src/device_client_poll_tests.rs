use super::*;
use oasis7_agent_api::game::{GameTaskControlV1, GameTaskFenceV1, TaskContextIdentityV1};
use oasis7_client_api::world_service_wire::AuthenticatedLookup;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};
#[derive(Clone, Copy)]
enum Fault {
    #[cfg(unix)]
    ImmediateCommitted,
    DropFirst,
    #[cfg(unix)]
    DropSubmit,
    #[cfg(unix)]
    ContextExpired,
    UnavailableOnce,
    WrongSignature,
    CooldownOnce,
    Overloaded,
    Status(&'static str),
}
struct Probe {
    #[cfg(unix)]
    context: TaskContextIdentityV1,
    client: Client,
    original: SubmitIntentRequest<WorldServicePayloadV1>,
    root: PathBuf,
    submits: Arc<AtomicUsize>,
    lookups: Arc<AtomicUsize>,
    #[cfg(unix)]
    context_reads: Arc<AtomicUsize>,
    times: Arc<Mutex<Vec<Instant>>>,
    stop: Arc<AtomicBool>,
    task: Option<thread::JoinHandle<()>>,
    _cleanup: crate::test_directory::DirectoryCleanup,
}
fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    // Accepted sockets can inherit the nonblocking listener mode on macOS.
    // The fixture parses one complete bounded request before replying.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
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
impl Probe {
    fn new(fault: Fault) -> Self {
        Self::new_kind(fault, OriginalKind::Prefix)
    }
    fn new_kind(fault: Fault, kind: OriginalKind) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let config = crate::tests::config(format!("http://{}", listener.local_addr().unwrap()));
        static NEXT_PROBE: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "oasis7-device-poll-{}-{}-{}",
            std::process::id(),
            NEXT_PROBE.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        #[cfg(unix)]
        {
            std::fs::create_dir(&root).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let public = authority::sign_read_request("key", (), &hex::encode([7; 32]))
            .unwrap()
            .subject_public_key;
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
        let payload = WorldServicePayloadV1::Scheduler(
            authority::sign_read_request(
                "scheduler",
                SchedulerIntentV1 {
                    task_prefix_binding_revision: 0,
                    agent_id: "a".into(),
                    request_id: "retained-original".into(),
                    delegation_generation: 1,
                    captured_base_binding: binding.clone(),
                    operation: SchedulerOperationV1::TaskProviderPrefix {
                        context: context.clone(),
                    },
                },
                &hex::encode([7; 32]),
            )
            .unwrap(),
        );
        let payload = match kind {
            OriginalKind::Prefix => payload,
            OriginalKind::Outcome => WorldServicePayloadV1::Scheduler(
                authority::sign_read_request(
                    "scheduler",
                    public_outcome_intent(&context, binding, "executor_aborted").unwrap(),
                    &hex::encode([7; 32]),
                )
                .unwrap(),
            ),
            OriginalKind::Action => lifecycle::action_payload(&context, binding),
        };
        let original = SubmitIntentRequest {
            contract_version: 1,
            correlation: derive_correlation(config.expected_world.clone(), &payload).unwrap(),
            deadline_unix_ms: None,
            signed_payload: payload,
        };
        let client = Client {
            authority_mode: None,
            world: config.expected_world.clone(),
            agent: "a".into(),
            public_key: authority::sign_read_request("key", (), &hex::encode([7; 32]))
                .unwrap()
                .subject_public_key,
            key_hex: Zeroizing::new(hex::encode([7; 32])),
            #[cfg(unix)]
            gateway: None,
            remote: crate::WorldServiceTaskClient::new(config).unwrap(),
            state: crate::operation_store::OperationStore::open(&root, [7; 32]).unwrap(),
        };
        let submits = Arc::new(AtomicUsize::new(0));
        let lookups = Arc::new(AtomicUsize::new(0));
        #[cfg(unix)]
        let context_reads = Arc::new(AtomicUsize::new(0));
        #[cfg(unix)]
        let reads = context_reads.clone();
        let times = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, l, t, done, expected) = (
            submits.clone(),
            lookups.clone(),
            times.clone(),
            stop.clone(),
            original.clone(),
        );
        let task = thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let (path, body) = read_request(&mut stream);
                        #[cfg(unix)]
                        if matches!(fault, Fault::ContextExpired) && path == TASK_CONTEXT_READ_PATH
                        {
                            reads.fetch_add(1, Ordering::SeqCst);
                            let bytes = br#"{"error":"context_expired"}"#;
                            write!(stream,"HTTP/1.1 409 Conflict\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
                            stream.write_all(bytes).unwrap();
                            continue;
                        }
                        let (digest, response, key) = if path == SUBMIT_PATH {
                            s.fetch_add(1, Ordering::SeqCst);
                            let submitted: SubmitIntentRequest<WorldServicePayloadV1> =
                                serde_json::from_slice(&body).unwrap();
                            assert_eq!(submitted, expected);
                            #[cfg(unix)]
                            if matches!(fault, Fault::DropSubmit) {
                                continue;
                            }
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
                                [9; 32],
                            )
                        } else {
                            assert_eq!(path, LOOKUP_PATH);
                            let index = l.fetch_add(1, Ordering::SeqCst);
                            t.lock().unwrap().push(Instant::now());
                            let lookup: AuthenticatedLookup =
                                serde_json::from_slice(&body).unwrap();
                            assert_eq!(lookup.request.key, expected.correlation.key);
                            assert_eq!(lookup.original, expected.signed_payload);
                            if matches!(fault, Fault::DropFirst) && index == 0 {
                                continue;
                            }
                            if matches!(fault, Fault::UnavailableOnce) && index == 0 {
                                stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                                continue;
                            }
                            if matches!(fault, Fault::Overloaded)
                                || matches!(fault, Fault::CooldownOnce) && index == 0
                            {
                                stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 999999\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                                continue;
                            }
                            (
                                authority::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                                match fault {
                                    Fault::Status(status) => {
                                        lifecycle::status_response(&expected, status)
                                    }
                                    _ => committed(&expected),
                                },
                                if matches!(fault, Fault::WrongSignature) {
                                    [8; 32]
                                } else {
                                    [9; 32]
                                },
                            )
                        };
                        let response = authority::sign_service_response(
                            &path,
                            digest,
                            response,
                            &hex::encode(key),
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
        let cleanup = crate::test_directory::DirectoryCleanup(root.clone());
        Self {
            #[cfg(unix)]
            context,
            client,
            original,
            root,
            submits,
            lookups,
            #[cfg(unix)]
            context_reads,
            times,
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
#[test]
fn dropped_or_unavailable_original_lookup_recovers_without_resigning_or_resubmitting() {
    for fault in [Fault::DropFirst, Fault::UnavailableOnce] {
        let probe = Probe::new(fault);
        let result = probe.client.submit_and_poll(&probe.original).unwrap();
        assert_eq!(result.correlation, probe.original.correlation);
        assert!(matches!(result.outcome, IntentOutcome::Committed { .. }));
        assert_eq!(probe.submits.load(Ordering::SeqCst), 1);
        assert_eq!(probe.lookups.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn untrusted_original_lookup_fails_immediately_and_preserves_typed_assurance() {
    let probe = Probe::new(Fault::WrongSignature);
    let error = probe.client.submit_and_poll(&probe.original).unwrap_err();
    assert!(error.contains("response not verified"));
    assert!(!error.contains("signature_hex"));
    assert!(!error.contains("http://"));
    assert_eq!(probe.submits.load(Ordering::SeqCst), 1);
    assert_eq!(probe.lookups.load(Ordering::SeqCst), 1);
    assert!(matches!(
        probe.client.lookup_typed(&probe.original),
        Err(WorldServiceClientError::Assurance(_))
    ));
}
#[test]
fn shared_cooldown_is_respected_before_querying_the_exact_original_again() {
    let probe = Probe::new(Fault::CooldownOnce);
    let result = probe.client.submit_and_poll(&probe.original).unwrap();
    assert!(matches!(result.outcome, IntentOutcome::Committed { .. }));
    assert_eq!(probe.submits.load(Ordering::SeqCst), 1);
    assert_eq!(probe.lookups.load(Ordering::SeqCst), 2);
    let times = probe.times.lock().unwrap();
    assert!(times[1].duration_since(times[0]) >= Duration::from_millis(1900));
}
#[test]
fn repeated_cooldown_cannot_extend_the_existing_eight_second_query_window() {
    let probe = Probe::new(Fault::Overloaded);
    let start = Instant::now();
    let window = Duration::from_secs(2);
    let error = probe
        .client
        .submit_and_poll_until(&probe.original, start + window)
        .unwrap_err();
    assert!(error.contains("cooldown HTTP 503"));
    assert!(start.elapsed() >= window);
    assert!(start.elapsed() < window + Duration::from_secs(5));
    assert_eq!(probe.submits.load(Ordering::SeqCst), 1);
    assert!(probe.lookups.load(Ordering::SeqCst) <= 4);
}
#[test]
fn retry_policy_is_limited_to_transport_cooldown_and_http_503() {
    assert_eq!(
        retry_delay(&WorldServiceClientError::Transport("secret".into())),
        Some(POLL_INTERVAL)
    );
    assert_eq!(
        retry_delay(&WorldServiceClientError::Rejected {
            status: 503,
            message: "secret".into()
        }),
        Some(POLL_INTERVAL)
    );
    for error in [
        WorldServiceClientError::Configuration("secret".into()),
        WorldServiceClientError::Assurance("secret".into()),
        WorldServiceClientError::Rejected {
            status: 403,
            message: "secret".into(),
        },
        WorldServiceClientError::Rejected {
            status: 429,
            message: "secret".into(),
        },
    ] {
        assert!(retry_delay(&error).is_none());
        assert!(!query_error(&error).contains("secret"));
    }
}

#[test]
fn restarted_cached_original_retries_transient_queries_without_submit_or_new_identity() {
    for fault in [
        Fault::DropFirst,
        Fault::UnavailableOnce,
        Fault::CooldownOnce,
    ] {
        let probe = Probe::new(fault);
        let cached = probe
            .client
            .cache_intent(
                ClientStateKind::Prefix,
                "retained-original",
                probe.original.signed_payload.clone(),
            )
            .unwrap();
        assert_eq!(cached, probe.original);
        let restarted = Client {
            authority_mode: None,
            remote: crate::WorldServiceTaskClient::new(probe.client.remote.config().clone())
                .unwrap(),
            world: probe.client.world.clone(),
            agent: probe.client.agent.clone(),
            public_key: probe.client.public_key.clone(),
            key_hex: probe.client.key_hex.clone(),
            #[cfg(unix)]
            gateway: None,
            state: crate::operation_store::OperationStore::open(&probe.root, [7; 32]).unwrap(),
        };
        let original = restarted
            .cached_intent(ClientStateKind::Prefix, "retained-original")
            .unwrap()
            .unwrap();
        let result = restarted.poll_original(&original).unwrap();
        assert!(matches!(result.outcome, IntentOutcome::Committed { .. }));
        assert_eq!(result.correlation, cached.correlation);
        assert_eq!(probe.submits.load(Ordering::SeqCst), 0);
        assert_eq!(probe.lookups.load(Ordering::SeqCst), 2);
        assert_eq!(
            restarted
                .cached_intent(ClientStateKind::Prefix, "retained-original")
                .unwrap()
                .unwrap(),
            cached
        );
    }
}

#[test]
fn query_only_original_assurance_failure_stops_without_submission() {
    let probe = Probe::new(Fault::WrongSignature);
    let error = probe.client.poll_original(&probe.original).unwrap_err();
    assert!(error.contains("response not verified"));
    assert_eq!(probe.submits.load(Ordering::SeqCst), 0);
    assert_eq!(probe.lookups.load(Ordering::SeqCst), 1);
}

#[path = "device_client_lifecycle_tests.rs"]
mod lifecycle;

#[test]
fn tool_deadline_prevents_late_submit_and_prepare() {
    let probe = Probe::new(Fault::DropFirst);
    let expired = Instant::now() - Duration::from_millis(1);
    assert_device_client_poll_err(
        &probe.client.submit_and_poll_until(&probe.original, expired),
        "probe .client .submit_and_poll_until(&probe.original, expired)",
    );
    assert_device_client_poll_err(
        &probe.client.prefix_until("never-prepared", expired),
        "probe .client .prefix_until(\"never-prepared\", expired)",
    );
    let movement = oasis7_agent_api::world_action::Action::MoveAgent {
        agent_id: "a".into(),
        to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
    };
    assert_device_client_poll_err(
        &probe
            .client
            .submit_action_until("never-moved", movement, expired),
        "probe .client .submit_action_until(\"never-moved\", movement, expired)",
    );
    assert!(
        probe
            .client
            .cached_intent(ClientStateKind::Action, "never-moved")
            .unwrap()
            .is_none()
    );
    assert_eq!(probe.submits.load(Ordering::SeqCst), 0);
    assert_eq!(probe.lookups.load(Ordering::SeqCst), 0);
}
#[test]
fn tool_polling_never_starts_a_retry_after_deadline() {
    let probe = Probe::new(Fault::DropFirst);
    let started = Instant::now();
    assert_device_client_poll_err(
        &probe
            .client
            .submit_and_poll_until(&probe.original, started + Duration::from_millis(50)),
        "probe .client .submit_and_poll_until(&probe.original, started + Durat...",
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(probe.submits.load(Ordering::SeqCst) <= 1);
    assert!(probe.lookups.load(Ordering::SeqCst) <= 1);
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
fn trusted_new_send_is_single_attempt_then_original_queries_only() {
    let probe = Probe::new_kind(Fault::DropSubmit, OriginalKind::Action);
    probe
        .client
        .state
        .put_client_state(
            ClientStateKind::Action,
            "first-action",
            &crate::operation_store::ClientStateV1::PublicIntent(Box::new(probe.original.clone())),
        )
        .unwrap();
    let response = probe
        .client
        .submit_new_and_poll_until(&probe.original, Instant::now() + Duration::from_secs(3))
        .unwrap();
    assert!(matches!(response.outcome, IntentOutcome::Committed { .. }));
    assert_eq!(response.correlation, probe.original.correlation);
    assert_eq!(probe.submits.load(Ordering::SeqCst), 1);
    assert_eq!(probe.lookups.load(Ordering::SeqCst), 1);
    probe
        .client
        .lookup_until(&probe.original, Instant::now() + Duration::from_secs(1))
        .unwrap();
    assert_eq!(probe.submits.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn trusted_new_action_refuses_existing_cache_before_context_read_or_send() {
    let probe = Probe::new_kind(Fault::ImmediateCommitted, OriginalKind::Action);
    let original =
        crate::operation_store::ClientStateV1::PublicIntent(Box::new(probe.original.clone()));
    probe
        .client
        .state
        .put_client_state(ClientStateKind::Action, "already-reserved", &original)
        .unwrap();
    let action = oasis7_agent_api::world_action::Action::MoveAgent {
        agent_id: "a".into(),
        to: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    };
    let error = probe
        .client
        .submit_new_action_until(
            "already-reserved",
            action,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap_err();
    assert_eq!(error, "original action exists; query its result");
    assert_eq!(probe.submits.load(Ordering::SeqCst), 0);
    assert_eq!(probe.lookups.load(Ordering::SeqCst), 0);
    assert_eq!(
        probe
            .client
            .cached_intent(ClientStateKind::Action, "already-reserved")
            .unwrap(),
        Some(probe.original.clone())
    );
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
            Instant::now() + Duration::from_secs(2),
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
        Instant::now() + Duration::from_secs(1),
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
            Instant::now() + Duration::from_secs(2),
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

#[test]
fn default_poll_window_is_24s_and_caller_deadline_is_not_clamped_to_8s() {
    let now = Instant::now();
    assert_eq!(POLL_WINDOW, Duration::from_secs(24));
    assert_eq!(
        resolve_poll_deadline(now, None),
        now + Duration::from_secs(24)
    );
    let twelve_secs = now + Duration::from_secs(12);
    assert_eq!(resolve_poll_deadline(now, Some(twelve_secs)), twelve_secs);
    let thirty_secs = now + Duration::from_secs(30);
    assert_eq!(resolve_poll_deadline(now, Some(thirty_secs)), thirty_secs);
}

#[test]
fn progressive_poll_backoff_caps_at_1500ms_and_covers_poll_window() {
    assert_eq!(poll_backoff_delay(0), Duration::from_millis(250));
    assert_eq!(poll_backoff_delay(1), Duration::from_millis(500));
    assert_eq!(poll_backoff_delay(2), Duration::from_millis(1000));
    assert_eq!(poll_backoff_delay(3), Duration::from_millis(1500));
    assert_eq!(poll_backoff_delay(4), Duration::from_millis(1500));
    assert_eq!(
        poll_backoff_delay(POLL_ATTEMPTS),
        Duration::from_millis(1500)
    );
    let total_backoff: Duration = (0..POLL_ATTEMPTS).map(poll_backoff_delay).sum();
    assert!(
        total_backoff >= POLL_WINDOW,
        "POLL_ATTEMPTS ({POLL_ATTEMPTS}) backoff sum {total_backoff:?} must cover POLL_WINDOW {POLL_WINDOW:?}"
    );
}

#[test]
fn retryable_lookup_errors_use_progressive_backoff_and_preserve_longer_retry_after() {
    let transport = WorldServiceClientError::Transport("timeout".into());
    let unavailable = WorldServiceClientError::Rejected {
        status: 503,
        message: "upstream_unavailable".into(),
    };
    let short_cooldown = WorldServiceClientError::Cooldown {
        status: 429,
        retry_after: Duration::from_millis(400),
    };
    let long_cooldown = WorldServiceClientError::Cooldown {
        status: 503,
        retry_after: Duration::from_secs(5),
    };
    for error in [&transport, &unavailable] {
        assert_eq!(
            retry_delay_with_base(error, poll_backoff_delay(0)),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            retry_delay_with_base(error, poll_backoff_delay(1)),
            Some(Duration::from_millis(500))
        );
        assert_eq!(
            retry_delay_with_base(error, poll_backoff_delay(2)),
            Some(Duration::from_millis(1000))
        );
        assert_eq!(
            retry_delay_with_base(error, poll_backoff_delay(3)),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(
            retry_delay_with_base(error, poll_backoff_delay(10)),
            Some(Duration::from_millis(1500))
        );
    }
    assert_eq!(
        retry_delay_with_base(&short_cooldown, poll_backoff_delay(0)),
        Some(Duration::from_millis(400))
    );
    assert_eq!(
        retry_delay_with_base(&short_cooldown, poll_backoff_delay(2)),
        Some(Duration::from_millis(1000))
    );
    assert_eq!(
        retry_delay_with_base(&long_cooldown, poll_backoff_delay(3)),
        Some(Duration::from_secs(5))
    );
    assert_eq!(
        retry_delay_with_base(
            &WorldServiceClientError::Rejected {
                status: 403,
                message: "upstream_forbidden".into(),
            },
            poll_backoff_delay(0)
        ),
        None
    );
}

#[test]
fn submit_and_poll_until_honors_caller_deadline_beyond_8s() {
    use crate::request_deadline::test_clock::ManualClock;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = crate::tests::config(format!("http://{}", listener.local_addr().unwrap()));
    let probe = Probe::new(Fault::DropFirst);
    let original = probe.original.clone();
    let client = Client {
        authority_mode: None,
        world: config.expected_world.clone(),
        agent: "a".into(),
        public_key: probe.client.public_key.clone(),
        key_hex: probe.client.key_hex.clone(),
        #[cfg(unix)]
        gateway: None,
        remote: crate::WorldServiceTaskClient::new(config).unwrap(),
        state: crate::operation_store::OperationStore::open(&probe.root, [7; 32]).unwrap(),
    };
    let clock = ManualClock::new(Instant::now());
    let _clock_scope = clock.enter();
    let deadline = clock.now() + Duration::from_secs(12);
    let server_clock = clock.clone();
    let expected = original.clone();
    let server = thread::spawn(move || {
        let mut lookup_calls = 0usize;
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = read_request(&mut stream);
            let (digest, response) = if path == SUBMIT_PATH {
                let submitted: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_slice(&body).unwrap();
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
                lookup_calls += 1;
                let lookup: AuthenticatedLookup = serde_json::from_slice(&body).unwrap();
                let resp = if lookup_calls == 1 {
                    // Advance past the old 8s cap, still within the 12s caller deadline.
                    server_clock.advance(Duration::from_secs(10));
                    IntentResponse {
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        contract_version: 1,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        correlation: expected.correlation.clone(),
                        outcome: IntentOutcome::Pending,
                    }
                } else {
                    committed(&expected)
                };
                (
                    authority::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                    resp,
                )
            };
            let signed =
                authority::sign_service_response(&path, digest, response, &hex::encode([9; 32]))
                    .unwrap();
            let bytes = serde_json::to_vec(&signed).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(&bytes).unwrap();
        }
        assert_eq!(lookup_calls, 2);
    });
    let result = client.submit_and_poll_until(&original, deadline).unwrap();
    assert!(matches!(result.outcome, IntentOutcome::Committed { .. }));
    server.join().unwrap();
}

fn assert_device_client_poll_err<T, E: std::fmt::Debug>(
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

//! Self-contained loopback TCP WorldService fixture for oasis7_runtime_host Viewer conformance suites.
use super::loopback_world_service_ops::{
    ServiceSigner, WorldHistoryState, commit_request, handle_route, publish_world_commit,
};
use super::*;
use std::collections::BTreeMap;
use std::sync::Condvar;

static SCENARIO_AVAILABLE: Mutex<bool> = Mutex::new(true);
static SCENARIO_RELEASED: Condvar = Condvar::new();

pub(super) struct ScenarioResourcePermit;

impl ScenarioResourcePermit {
    fn acquire() -> Arc<Self> {
        let mut available = SCENARIO_AVAILABLE
            .lock()
            .expect("scenario resource state poisoned");
        while !*available {
            available = SCENARIO_RELEASED
                .wait(available)
                .expect("scenario resource state poisoned");
        }
        *available = false;
        drop(available);
        Arc::new(Self)
    }
}

impl Drop for ScenarioResourcePermit {
    fn drop(&mut self) {
        let mut available = SCENARIO_AVAILABLE
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *available = true;
        SCENARIO_RELEASED.notify_all();
    }
}

#[derive(Default)]
struct CoherenceGateState {
    expected: Option<EventCursor>,
    owner: Option<thread::ThreadId>,
    released: bool,
    returned: bool,
    joined: bool,
}

#[derive(Default)]
pub(super) struct WorldGate {
    pub(super) root: Mutex<Option<PathBuf>>,
    coherence: Mutex<CoherenceGateState>,
    periodic_view_claimed: AtomicBool,
    periodic_view_owner: Mutex<Option<thread::ThreadId>>,
}

impl WorldGate {
    fn concurrent_ready(&self) -> bool {
        self.root
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|root| root.join("world-concurrent-ready").exists())
    }

    pub(super) fn arm_coherence_changes(&self, cursor: EventCursor) {
        let mut state = self.coherence.lock().unwrap();
        assert!(state.expected.is_none());
        state.expected = Some(cursor);
    }

    pub(super) fn release_coherence_changes(&self) {
        self.coherence.lock().unwrap().released = true;
    }

    pub(super) fn coherence_join_proof(&self) -> bool {
        let state = self.coherence.lock().unwrap();
        state.returned && state.joined
    }

    fn pause_coherence_changes(&self, root: &Path, bytes: &[u8]) {
        let Ok(body) = extract_http_json_body(bytes) else {
            return;
        };
        let Ok(request) =
            serde_json::from_slice::<wire::SignedReadRequest<ReadWorldChangesRequest>>(body)
        else {
            return;
        };
        if oasis7_world_service::authority::verify_read_request(CHANGES_PATH, &request).is_err()
            || request.request.validate().is_err()
        {
            return;
        }
        {
            let mut state = self.coherence.lock().unwrap();
            if state.owner.is_some() || state.expected.as_ref() != Some(&request.request.cursor) {
                return;
            }
            state.owner = Some(thread::current().id());
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join("coherence-changes-original.json"))
            .unwrap();
        file.write_all(&serde_json::to_vec(&request).unwrap())
            .unwrap();
        file.sync_all().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.coherence.lock().unwrap().released && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        assert!(
            self.coherence.lock().unwrap().released,
            "bounded real Changes gate was not released"
        );
    }

    fn pause(&self, path: &str, bytes: &[u8]) {
        let Some(root) = self.root.lock().unwrap().clone() else {
            return;
        };
        if path == CHANGES_PATH {
            self.pause_coherence_changes(&root, bytes);
        }
        let mut started_record = b"parsed actual operation".to_vec();
        let kind = if path == SUBMIT_PATH {
            let Ok(body) = extract_http_json_body(bytes) else {
                return;
            };
            let Ok(request) =
                serde_json::from_slice::<SubmitIntentRequest<WorldServicePayloadV1>>(body)
            else {
                return;
            };
            match &request.signed_payload {
                WorldServicePayloadV1::Cognition(_) => "submit",
                WorldServicePayloadV1::Scheduler(signed)
                    if matches!(
                        &signed.request.operation,
                        SchedulerOperationV1::SettleLease { .. }
                    ) =>
                {
                    started_record = serde_json::to_vec(&request).unwrap();
                    "settle"
                }
                _ => return,
            }
        } else if path == LOOKUP_PATH {
            let Ok(body) = extract_http_json_body(bytes) else {
                return;
            };
            let Ok(request) = serde_json::from_slice::<wire::AuthenticatedLookup>(body) else {
                return;
            };
            if !matches!(request.original, WorldServicePayloadV1::Cognition(_)) {
                return;
            }
            "lookup"
        } else if path == VIEW_PATH {
            let Ok(body) = extract_http_json_body(bytes) else {
                return;
            };
            let Ok(request) =
                serde_json::from_slice::<wire::SignedReadRequest<ReadWorldViewRequest>>(body)
            else {
                return;
            };
            if oasis7_world_service::authority::verify_read_request(VIEW_PATH, &request).is_err()
                || request.request.validate().is_err()
            {
                return;
            }
            if root.join("world-periodic-view-arm").exists() {
                if request.request.min_commit.is_none()
                    || root.join("world-periodic-view-release").exists()
                    || self.periodic_view_claimed.swap(true, Ordering::SeqCst)
                {
                    return;
                }
                let min_commit = request.request.min_commit.as_ref().unwrap();
                let digest =
                    oasis7_world_service::authority::request_digest(VIEW_PATH, &request.request)
                        .unwrap();
                started_record = serde_json::to_vec(&serde_json::json!({
                    "signature_verified": true,
                    "min_commit": min_commit,
                    "min_commit_position": min_commit.position,
                    "request_digest": digest,
                }))
                .unwrap();
                *self.periodic_view_owner.lock().unwrap() = Some(thread::current().id());
                "periodic-view"
            } else {
                "view"
            }
        } else {
            return;
        };
        if !root.join(format!("world-{kind}-arm")).exists()
            || root.join(format!("world-{kind}-release")).exists()
        {
            return;
        }
        super::publish_marker(&root.join(format!("world-{kind}-started")), &started_record)
            .unwrap();
        let gate_budget = if kind == "periodic-view" {
            Duration::from_millis(1_500)
        } else {
            Duration::from_secs(2)
        };
        let deadline = Instant::now() + gate_budget;
        while !root.join(format!("world-{kind}-release")).exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        println!(
            "world_service_operation_fault_gate kind={kind} original_bytes_preserved=true deadline_ms={}",
            gate_budget.as_millis()
        );
        if kind == "periodic-view" {
            fs::write(root.join("world-periodic-view-gate-returned"), b"released").unwrap();
        }
    }

    fn connection_worker_finished(&self) {
        let current = thread::current().id();
        {
            let mut state = self.coherence.lock().unwrap();
            if state.owner == Some(current) {
                state.returned = true;
            }
        }
        let owns_periodic_view = {
            let mut owner = self.periodic_view_owner.lock().unwrap();
            if owner.as_ref() == Some(&current) {
                owner.take();
                true
            } else {
                false
            }
        };
        let root = self.root.lock().unwrap().clone();
        if let Some(root) = root
            && owns_periodic_view
            && root.join("world-periodic-view-release").exists()
        {
            fs::write(
                root.join("world-periodic-view-completed"),
                b"handler returned",
            )
            .unwrap();
        }
    }

    fn connection_worker_joined(&self, worker_id: thread::ThreadId) {
        let mut state = self.coherence.lock().unwrap();
        if state.owner == Some(worker_id) {
            state.joined = true;
        }
    }
}

fn publication_oracles() -> &'static Mutex<BTreeMap<usize, PathBuf>> {
    static ORACLES: std::sync::OnceLock<Mutex<BTreeMap<usize, PathBuf>>> =
        std::sync::OnceLock::new();
    ORACLES.get_or_init(Mutex::default)
}

pub(super) struct PublicationOracle(usize);

impl Drop for PublicationOracle {
    fn drop(&mut self) {
        publication_oracles().lock().unwrap().remove(&self.0);
    }
}

pub(super) fn observe_checkpoint_publication(
    trace: &Arc<Mutex<Vec<String>>>,
    path: PathBuf,
) -> PublicationOracle {
    let identity = Arc::as_ptr(trace) as usize;
    assert!(
        publication_oracles()
            .lock()
            .unwrap()
            .insert(identity, path)
            .is_none()
    );
    PublicationOracle(identity)
}

fn checkpoint_published_before_submit(
    request: &SubmitIntentRequest<WorldServicePayloadV1>,
    path: &Path,
) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok(checkpoint) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let correlation = serde_json::to_value(&request.correlation).unwrap();
    let payload = serde_json::to_value(&request.signed_payload).unwrap();
    ["provider_scheduler_pending", "provider_service_pending"]
        .into_iter()
        .any(|field| {
            checkpoint[field].as_object().is_some_and(|pending| {
                pending.values().any(|original| {
                    original["correlation"] == correlation && original["payload"] == payload
                })
            })
        })
}

fn record_lookup_digest(bytes: &[u8], observed: &Arc<Mutex<Vec<String>>>) {
    let body = extract_http_json_body(bytes).unwrap();
    let request: wire::AuthenticatedLookup = serde_json::from_slice(body).unwrap();
    let digest = correlation::key_digest(&request.request.key).unwrap();
    let mut observed = observed.lock().unwrap();
    assert!(
        observed.len() < 4096,
        "bounded conformance Lookup observation exhausted"
    );
    observed.push(digest);
}

fn record_submit_digest(bytes: &[u8], trace: &Arc<Mutex<Vec<String>>>) {
    let body = extract_http_json_body(bytes).unwrap();
    let Ok(request) = serde_json::from_slice::<SubmitIntentRequest<WorldServicePayloadV1>>(body)
    else {
        return;
    };
    let publication_path = publication_oracles()
        .lock()
        .unwrap()
        .get(&(Arc::as_ptr(trace) as usize))
        .cloned();
    let publication_valid = publication_path
        .as_deref()
        .map(|path| checkpoint_published_before_submit(&request, path));
    let original_valid = publication_path.as_ref().and_then(|path| {
        let expected_path = path.parent()?.join("checkpoint-expected-original.json");
        let expected: serde_json::Value =
            serde_json::from_slice(&fs::read(expected_path).ok()?).ok()?;
        Some(
            expected["correlation"] == serde_json::to_value(&request.correlation).unwrap()
                && expected["payload"] == serde_json::to_value(&request.signed_payload).unwrap(),
        )
    });
    let digest = correlation::key_digest(&request.correlation.key).unwrap();
    let mut observed = trace.lock().unwrap();
    assert!(
        observed.len() < 4096,
        "bounded conformance operation trace exhausted"
    );
    observed.push(format!("submit:{digest}"));
    if let Some(valid) = publication_valid {
        observed.push(
            if valid {
                "checkpoint_publication:1"
            } else {
                "checkpoint_publication:0"
            }
            .into(),
        );
    }
    if let Some(valid) = original_valid
        && !observed
            .iter()
            .any(|value| value.starts_with("checkpoint_original:"))
    {
        observed.push(
            if valid {
                "checkpoint_original:1"
            } else {
                "checkpoint_original:0"
            }
            .into(),
        );
    }
    if matches!(&request.signed_payload, WorldServicePayloadV1::Cognition(_)) {
        request
            .validate()
            .expect("captured Cognition Submit contract");
        observed.push(format!(
            "cognition_submit:{}",
            serde_json::to_string(&request).unwrap()
        ));
    }
}

pub(super) fn extract_http_json_body(bytes: &[u8]) -> Result<&[u8], String> {
    let offset = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "missing HTTP header boundary".to_string())?;
    Ok(&bytes[offset + 4..])
}

pub(super) fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let n = match stream.read(&mut buffer) {
            Ok(0) if bytes.is_empty() => return Vec::new(),
            Ok(n) => n,
            Err(error)
                if bytes.is_empty()
                    && matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
            {
                return Vec::new();
            }
            Err(error) => panic!("incomplete HTTP fixture request: {error}"),
        };
        assert!(n > 0, "truncated request");
        bytes.extend_from_slice(&buffer[..n]);
        assert!(bytes.len() <= 262_144 + 8192, "unbounded request");
        if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
            let header = std::str::from_utf8(&bytes[..end]).unwrap();
            let length = header
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or_else(|| {
                    let first = header.lines().next().unwrap_or("");
                    let method = first.split_whitespace().next().unwrap_or("");
                    assert!(
                        matches!(method, "GET" | "HEAD"),
                        "body-bearing fixture request lacks Content-Length"
                    );
                    0
                });
            if bytes.len() >= end + 4 + length {
                return bytes[..end + 4 + length].to_vec();
            }
        }
    }
}

fn configure_accepted_stream(stream: &TcpStream) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
}

fn serve_listener<F>(
    listener: TcpListener,
    halt: Arc<AtomicBool>,
    concurrent: Arc<AtomicBool>,
    gate: Arc<WorldGate>,
    handler: Arc<F>,
) where
    F: Fn(TcpStream) + Send + Sync + 'static,
{
    let mut workers: Vec<thread::JoinHandle<thread::ThreadId>> = Vec::new();
    let mut failed = false;
    while !halt.load(Ordering::SeqCst) {
        let mut index = 0;
        while index < workers.len() {
            if workers[index].is_finished() {
                match workers.swap_remove(index).join() {
                    Ok(worker_id) => gate.connection_worker_joined(worker_id),
                    Err(_) => failed = true,
                }
            } else {
                index += 1;
            }
        }
        if workers.len() == 4 {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        match listener.accept() {
            Ok((stream, _)) if concurrent.load(Ordering::SeqCst) && gate.concurrent_ready() => {
                let handler = handler.clone();
                let worker_gate = gate.clone();
                workers.push(thread::spawn(move || {
                    handler(stream);
                    worker_gate.connection_worker_finished();
                    thread::current().id()
                }));
            }
            Ok((stream, _)) => {
                handler(stream);
                gate.connection_worker_finished();
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => panic!("accept: {error}"),
        }
    }
    for worker in workers {
        match worker.join() {
            Ok(worker_id) => gate.connection_worker_joined(worker_id),
            Err(_) => failed = true,
        }
    }
    assert!(!failed, "actual fixture connection worker failed");
}

pub(super) struct Fixture {
    history: Arc<Mutex<WorldHistoryState>>,
    identity: WorldIdentity,
    pub(super) root: PathBuf,
    halt: Arc<AtomicBool>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
    pub(super) client: RemoteWorldServiceClient,
    pub(super) owner: String,
    pub(super) controlled_submit_commit: Arc<AtomicBool>,
    pub(super) world_gate: Arc<WorldGate>,
    pub(super) concurrent_dispatch: Arc<AtomicBool>,
    pub(super) lookup_digests: Arc<Mutex<Vec<String>>>,
    _scenario_permit: Arc<ScenarioResourcePermit>,
}

impl Fixture {
    pub(super) fn with_controlled_commits(controlled: bool) -> Self {
        Self::with_clock_options(controlled, false, false)
    }

    pub(super) fn with_clock_options(
        _controlled: bool,
        scheduler: bool,
        quiet_clock: bool,
    ) -> Self {
        let scenario_permit = ScenarioResourcePermit::acquire();
        let root = temp_dir("qa-world-service-tcp");
        fs::create_dir_all(root.join("world")).unwrap();
        let owner = hex::encode([7u8; 32]);
        let public = sign_read_request("owner", (), &owner)
            .unwrap()
            .subject_public_key;
        let identity = WorldIdentity {
            world_id: "w1".into(),
            genesis_digest: "fixture-genesis-v1".into(),
        };
        let mut state = WorldState::default();
        if quiet_clock {
            state.crises.insert(
                "fixture.clock.active".into(),
                oasis7_runtime::CrisisState {
                    crisis_id: "fixture.clock.active".into(),
                    kind: "supply_shock".into(),
                    severity: 1,
                    status: oasis7_runtime::CrisisStatus::Active,
                    opened_at: 0,
                    expires_at: u64::MAX,
                    resolver_agent_id: None,
                    strategy: None,
                    success: None,
                    impact: 0,
                    resolved_at: None,
                },
            );
        }
        let mut world = oasis7_runtime_world_host::world::new_with_state(state);
        if scheduler {
            use oasis7_runtime::SchedulerPolicyV1;
            world = world
                .try_with_cognition_scheduler(
                    SchedulerPolicyV1 {
                        schema_version: SchedulerPolicyV1::SCHEMA_VERSION.into(),
                        max_total_wakes_per_tick: 8,
                        max_wakes_per_agent_per_tick: 1,
                        aging_after_ticks: 2,
                        max_starvation_ticks: 4,
                        initial_priority: 0,
                        comparator: SchedulerPolicyV1::COMPARATOR.into(),
                        service_order: SchedulerPolicyV1::SERVICE_ORDER.into(),
                    },
                    1,
                )
                .unwrap();
        }
        world.submit_action(Action::RegisterAgent {
            agent_id: "agent-a".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        world.submit_action(Action::ClaimStarterOc {
            agent_id: "agent-a".into(),
            player_id: "owner-a".into(),
            public_key: Some(public),
        });
        world.step().unwrap();
        world
            .set_agent_resource_balance(
                "agent-a",
                oasis7_agent_api::world_action::ResourceKind::Electricity,
                100_000,
            )
            .unwrap();
        world
            .install_capability_agent_identity("agent-a", "owner-a", 1)
            .unwrap();
        world
            .bind_cognition_runtime(
                "w1",
                "main",
                0,
                Some(format!(
                    "blake3:{}",
                    blake3::hash(b"qa-signed-finalized-provider-fixture:w1:main:0")
                )),
                "pending",
                0,
            )
            .unwrap();
        world
            .install_test_provider_capability_fixture_without_cognition_balance("agent-a")
            .unwrap();
        assert!(
            world.promote_cognition_runtime_finality().unwrap(),
            "signed finalized fixture authority must promote exact runtime binding"
        );
        world
            .provision_cognition_for_agent(
                "agent-a",
                "qa-canonical-provision",
                "qa-runtime-authority",
                128,
            )
            .unwrap();
        fs::write(
            root.join("world/world-service-identity.json"),
            serde_json::to_vec(&identity).unwrap(),
        )
        .unwrap();

        let initial_height = 2;
        let initial_pinned = publish_world_commit(&mut world, &identity, initial_height, "genesis");
        let mut commits = BTreeMap::new();
        let prev_block_hash = initial_pinned.commit.execution_block_hash.clone();
        commits.insert(initial_height, initial_pinned);
        let mut history_state = WorldHistoryState {
            last_height: initial_height,
            prev_block_hash,
            commits,
            in_flight: BTreeMap::new(),
        };
        commit_request(&mut history_state, &identity, None);
        let history = Arc::new(Mutex::new(history_state));

        let key = hex::encode([9u8; 32]);
        let signer = Arc::new(ServiceSigner {
            public_key_hex: sign_read_request("service", (), &key)
                .unwrap()
                .subject_public_key,
            private_key_hex: key,
        });
        let trusted_service_public_key = signer.public_key_hex.clone();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let halt = Arc::new(AtomicBool::new(false));
        let controlled_submit_commit = Arc::new(AtomicBool::new(false));
        let world_gate = Arc::new(WorldGate::default());
        let concurrent_dispatch = Arc::new(AtomicBool::new(false));
        let lookup_digests = Arc::new(Mutex::new(Vec::new()));

        let worker_history = history.clone();
        let worker_identity = identity.clone();
        let worker_signer = signer;
        let worker_halt = halt.clone();
        let worker_controlled = controlled_submit_commit.clone();
        let worker_gate = world_gate.clone();
        let worker_concurrent = concurrent_dispatch.clone();
        let worker_lookups = lookup_digests.clone();

        let worker = thread::spawn(move || {
            let concurrency_gate = worker_gate.clone();
            let handler = Arc::new(move |mut stream: TcpStream| {
                configure_accepted_stream(&stream);
                let bytes = read_http_request(&mut stream);
                if bytes.is_empty() {
                    return;
                }
                let first = std::str::from_utf8(&bytes).unwrap().lines().next().unwrap();
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap();
                let path = parts.next().unwrap();
                worker_gate.pause(path, &bytes);
                if path == LOOKUP_PATH {
                    record_lookup_digest(&bytes, &worker_lookups);
                }
                if path == SUBMIT_PATH {
                    record_submit_digest(&bytes, &worker_lookups);
                }
                let body = extract_http_json_body(&bytes).unwrap_or(&[]);
                let gate_root = worker_gate.root.lock().unwrap().clone();
                let response_gate = checkpoint_service_cleanup::hold_response(gate_root, path);
                let (status, response_body, handled_ok) = handle_route(
                    &worker_history,
                    &worker_identity,
                    &worker_signer,
                    method,
                    path,
                    body,
                );
                let header = format!(
                    "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    if status == 200 { "OK" } else { "Error" },
                    response_body.len()
                );
                let mut full_response = Vec::with_capacity(header.len() + response_body.len());
                full_response.extend_from_slice(header.as_bytes());
                full_response.extend_from_slice(&response_body);
                let write_res = stream.write_all(&full_response);
                let expected_settle_disconnect = path == SUBMIT_PATH
                    && worker_controlled.load(Ordering::SeqCst)
                    && write_res.as_ref().err().is_some_and(|error| {
                        matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                        )
                    })
                    && worker_gate
                        .root
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|root| {
                            root.join("world-settle-crash-exit73-confirmed").exists()
                        });
                let read_cancelled = status == 200
                    && matches!(path, VIEW_PATH | CHANGES_PATH | LOOKUP_PATH | SUBMIT_PATH)
                    && write_res.as_ref().err().is_some_and(|error| {
                        matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                        )
                    });
                let dispatch_result: Result<bool, String> =
                    if write_res.is_ok() || expected_settle_disconnect || read_cancelled {
                        Ok(handled_ok)
                    } else {
                        Err(write_res.unwrap_err().to_string())
                    };
                checkpoint_service_cleanup::response_finished(response_gate, &dispatch_result);
                assert!(
                    dispatch_result.unwrap(),
                    "actual dispatcher did not handle requested route"
                );
                if path == SUBMIT_PATH && status == 200 && worker_controlled.load(Ordering::SeqCst)
                {
                    let request: SubmitIntentRequest<WorldServicePayloadV1> =
                        serde_json::from_slice(body).unwrap();
                    execute_post_response(&worker_history, &worker_identity, request).unwrap();
                }
            });
            serve_listener(
                listener,
                worker_halt,
                worker_concurrent,
                concurrency_gate,
                handler,
            );
        });

        let client = RemoteWorldServiceClient::new(WorldServiceClientConfig {
            formal_read_trust: None,
            endpoint,
            trusted_service_public_key,
            expected_world: identity.clone(),
            scope_id: "public".into(),
            read_private_key_hex: owner.clone(),
            timeout: Duration::from_secs(2),
            max_response_bytes: 1_048_576,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if client.describe().is_ok() {
                break;
            }
            assert!(
                !worker.is_finished(),
                "fixture listener worker ended before verified Describe"
            );
            assert!(
                Instant::now() < deadline,
                "fixture Describe readiness timeout"
            );
            thread::sleep(Duration::from_millis(10));
        }

        Self {
            history,
            identity,
            root,
            halt,
            worker: Mutex::new(Some(worker)),
            client,
            owner,
            controlled_submit_commit,
            world_gate,
            concurrent_dispatch,
            lookup_digests,
            _scenario_permit: scenario_permit,
        }
    }

    pub(super) fn latest_world(&self) -> oasis7_runtime::World {
        let guard = self.history.lock().unwrap();
        guard.commits[&guard.last_height].world.clone()
    }

    pub(super) fn commit_request(
        &self,
        request: Option<SubmitIntentRequest<WorldServicePayloadV1>>,
    ) {
        let mut guard = self.history.lock().unwrap();
        commit_request(&mut guard, &self.identity, request);
    }

    pub(super) fn request(
        &self,
        payload: WorldServicePayloadV1,
    ) -> SubmitIntentRequest<WorldServicePayloadV1> {
        SubmitIntentRequest {
            contract_version: 1,
            correlation: derive_correlation(self.identity.clone(), &payload).unwrap(),
            deadline_unix_ms: None,
            signed_payload: payload,
        }
    }

    pub(super) fn delegation(&self) -> SubmitIntentRequest<WorldServicePayloadV1> {
        self.request(WorldServicePayloadV1::Delegation(
            sign_read_request(
                "delegation",
                AgentSignerDelegationChangeV1 {
                    world_id: "w1".into(),
                    branch_id: "main".into(),
                    agent_id: "agent-a".into(),
                    owner_binding: "owner-a".into(),
                    agent_identity_generation: 1,
                    generation: 1,
                    delegate_public_key: sign_read_request("delegate", (), &hex::encode([8u8; 32]))
                        .unwrap()
                        .subject_public_key,
                    revoked: false,
                    nonce: 1,
                },
                &self.owner,
            )
            .unwrap(),
        ))
    }

    pub(super) fn committed(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> CommitRef {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let result = self
                .client
                .lookup(
                    LookupIntentRequest {
                        contract_version: 1,
                        key: request.correlation.key.clone(),
                    },
                    request.signed_payload.clone(),
                )
                .unwrap();
            match result.outcome {
                IntentOutcome::Committed { commit, .. } => return *commit,
                IntentOutcome::Unknown
                | IntentOutcome::Received { .. }
                | IntentOutcome::Pending => {}
                other => {
                    let world = self.latest_world();
                    let key = correlation::key_digest(&request.correlation.key).unwrap();
                    let reason = world
                        .capability_revocation_state()
                        .world_service_results
                        .get(&key)
                        .and_then(|value| value.get("rejected"))
                        .cloned();
                    panic!(
                        "expected canonical commit, got {other:?}; canonical_rejected_reason={reason:?}"
                    );
                }
            }
            assert!(Instant::now() < deadline, "canonical receipt not published");
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn view(&self, min_commit: Option<CommitRef>) -> ReadWorldViewRequest {
        ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: 1,
            world: self.identity.clone(),
            scope_id: "public".into(),
            min_commit,
            fixed_commit: None,
            deadline_unix_ms: None,
        }
    }

    pub(super) fn finish_http_workers(&self) -> Result<(), &'static str> {
        let cleanup = cleanup_deadline::CleanupDeadline::start("fixture_http_workers");
        self.halt.store(true, Ordering::SeqCst);
        let (worker, poisoned) = match self.worker.lock() {
            Ok(mut worker) => (worker.take(), false),
            Err(poisoned) => (poisoned.into_inner().take(), true),
        };
        let result = if let Some(worker) = worker {
            worker
                .join()
                .map_err(|_| "actual fixture listener or connection worker failed")
        } else {
            Ok(())
        };
        if result.is_err() {
            cleanup.fail("listener_join_failed");
        }
        cleanup.complete();
        if poisoned {
            return Err("actual fixture listener ownership lock poisoned");
        }
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let cleanup = cleanup_deadline::CleanupDeadline::start("fixture_drop");
        let _ = self.finish_http_workers();
        let _ = fs::remove_dir_all(&self.root);
        cleanup.complete();
    }
}

fn execute_post_response(
    history: &Arc<Mutex<WorldHistoryState>>,
    identity: &WorldIdentity,
    request: SubmitIntentRequest<WorldServicePayloadV1>,
) -> Result<(), String> {
    let key = correlation::key_digest(&request.correlation.key)?;
    {
        let mut guard = history.lock().unwrap();
        if let Some(original) = guard.in_flight.get(&key) {
            return if original == &request {
                Ok(())
            } else {
                Err("in-flight controlled request conflicts with original".into())
            };
        }
        guard.in_flight.insert(key.clone(), request.clone());
    }
    struct InFlightClaim<'a>(&'a Mutex<WorldHistoryState>, String);
    impl Drop for InFlightClaim<'_> {
        fn drop(&mut self) {
            self.0
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .in_flight
                .remove(&self.1);
        }
    }
    let _claim = InFlightClaim(history, key.clone());
    let mut guard = history.lock().unwrap();
    let latest_world = &guard.commits[&guard.last_height].world;
    if let Some(value) = latest_world
        .capability_revocation_state()
        .world_service_results
        .get(&key)
    {
        correlation::validate_result(&key, value)?;
        let result: wire::CanonicalIntentResultV1 =
            serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
        if result.request != request || result.committed_height > guard.last_height {
            return Err("controlled replay differs from original committed request".into());
        }
    } else {
        commit_request(&mut guard, identity, Some(request));
    }
    Ok(())
}

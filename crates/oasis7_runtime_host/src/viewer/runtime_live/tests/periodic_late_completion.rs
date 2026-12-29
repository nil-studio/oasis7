//! Internal SessionPoll late-completion fencing over real signed TCP WorldService endpoints.
use super::*;
use crate::world_service::{
    AuthenticatedLookup, LOOKUP_PATH, WorldServicePayloadV1, authority,
    client::{RemoteWorldServiceClient, WorldServiceClientConfig, WorldServicePort},
    projection::WorldServiceProjection,
    wire::AgentSignerDelegationChangeV1,
};
use oasis7_client_api::world_service::{
    CHANGES_PATH, CommitRef, EventCursor, ExecutionBinding, IntentOutcome, IntentResponse,
    ProjectionVersion, ReadWorldChangesRequest, ReadWorldChangesResponse, ReadWorldViewRequest,
    ReadWorldViewResponse, SignedReadRequest, WORLD_SERVICE_CONTRACT_VERSION, WorldIdentity,
};
use serde_json::Value;
use std::sync::{
    Condvar,
    atomic::{AtomicBool, AtomicU64},
};

struct PeriodicHttpGate {
    armed: AtomicBool,
    released: Mutex<bool>,
    started: Mutex<Option<Value>>,
    wake: Condvar,
}

impl PeriodicHttpGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            armed: AtomicBool::new(true),
            released: Mutex::new(false),
            started: Mutex::new(None),
            wake: Condvar::new(),
        })
    }

    fn release(&self) {
        *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.wake.notify_all();
    }
}

struct ConcurrentSignedHttpServer {
    stop: Arc<AtomicBool>,
    gate: Arc<PeriodicHttpGate>,
    accept_worker: Option<thread::JoinHandle<()>>,
}

impl Drop for ConcurrentSignedHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.gate.release();
        if let Some(worker) = self.accept_worker.take() {
            let _ = worker.join();
        }
    }
}

fn fixture_commit(world: &WorldIdentity, position: u64) -> CommitRef {
    CommitRef {
        world: world.clone(),
        binding: ExecutionBinding {
            provider_world_id: world.world_id.clone(),
            branch_id: "late-periodic-branch".into(),
            finality_ref: "late-periodic-finality".into(),
            reorg_generation: 0,
            governing_manifest_ref: "late-periodic-manifest".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position,
        execution_block_hash: format!("late-periodic-block-{position}"),
        state_root_ref: format!("late-periodic-state-{position}"),
    }
}

fn fixture_view_response(
    projection: WorldServiceProjection,
    commit: CommitRef,
    logical_tick: u64,
) -> ReadWorldViewResponse<WorldServiceProjection> {
    ReadWorldViewResponse {
        formal_profile: None,
        formal_proof: None,
        execution_evidence_scope: None,
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        version: ProjectionVersion {
            commit: commit.clone(),
            projection_revision: "late-periodic-projection".into(),
            visibility_scope: "public".into(),
        },
        logical_tick,
        continuation: EventCursor {
            stream_id: "late-periodic-stream".into(),
            scope_id: "public".into(),
            era: 0,
            sequence: 0,
            commit,
        },
        view: projection,
    }
}

fn handle_http_connection(
    mut stream: TcpStream,
    identity: WorldIdentity,
    projection: WorldServiceProjection,
    service_private_key: String,
    position: Arc<AtomicU64>,
    gate: Arc<PeriodicHttpGate>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut bytes = Vec::new();
    let (path, body) = loop {
        let mut chunk = [0u8; 4096];
        let Ok(count) = stream.read(&mut chunk) else {
            return;
        };
        if count == 0 {
            return;
        }
        bytes.extend_from_slice(&chunk[..count]);
        if let Some(offset) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&bytes[..offset]);
            let first = header.lines().next().unwrap_or_default();
            let path = first
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_owned();
            let length: usize = header
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if bytes.len() >= offset + 4 + length {
                break (path, bytes[offset + 4..offset + 4 + length].to_vec());
            }
        }
    };
    let response_body = match path.as_str() {
        LOOKUP_PATH => {
            let lookup: AuthenticatedLookup = serde_json::from_slice(&body).unwrap();
            let correlation =
                crate::world_service::derive_correlation(identity.clone(), &lookup.original)
                    .unwrap();
            assert_eq!(lookup.request.key, correlation.key);
            let pos = position.load(Ordering::Acquire);
            let response = IntentResponse::<Value> {
                gameplay_submit_tick: None,
                terminal_recovery_authority: None,
                formal_profile: None,
                execution_evidence_scope: None,
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                correlation,
                outcome: IntentOutcome::Committed {
                    commit: Box::new(fixture_commit(&identity, pos)),
                    receipt: serde_json::json!({"ok": true}),
                },
            };
            serde_json::to_string(
                &authority::sign_service_response(
                    LOOKUP_PATH,
                    authority::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                    response,
                    &service_private_key,
                )
                .unwrap(),
            )
            .unwrap()
        }
        crate::world_service::VIEW_PATH => {
            let signed: SignedReadRequest<ReadWorldViewRequest> =
                serde_json::from_slice(&body).unwrap();
            authority::verify_read_request(crate::world_service::VIEW_PATH, &signed).unwrap();
            let held_pos = position.load(Ordering::Acquire);
            if let Some(min_commit) = &signed.request.min_commit
                && gate.armed.swap(false, Ordering::AcqRel)
            {
                let min_pos = min_commit.position;
                *gate.started.lock().unwrap() = Some(serde_json::json!({
                    "signature_verified": true,
                    "min_commit_position": min_pos,
                }));
                gate.wake.notify_all();
                let deadline = Instant::now() + Duration::from_secs(4);
                let mut released = gate.released.lock().unwrap();
                while !*released {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    let (next, _) = gate.wake.wait_timeout(released, rem).unwrap();
                    released = next;
                }
            }
            let commit_pos = if signed.request.min_commit.is_some() {
                held_pos
            } else {
                position.load(Ordering::Acquire)
            };
            let view = fixture_view_response(
                projection.clone(),
                fixture_commit(&identity, commit_pos),
                projection.state.time,
            );
            serde_json::to_string(
                &authority::sign_service_response(
                    crate::world_service::VIEW_PATH,
                    authority::request_digest(crate::world_service::VIEW_PATH, &signed).unwrap(),
                    view,
                    &service_private_key,
                )
                .unwrap(),
            )
            .unwrap()
        }
        CHANGES_PATH => {
            let signed: SignedReadRequest<ReadWorldChangesRequest> =
                serde_json::from_slice(&body).unwrap();
            authority::verify_read_request(CHANGES_PATH, &signed).unwrap();
            let changes = ReadWorldChangesResponse::<Value> {
                formal_profile: None,
                execution_evidence_scope: None,
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                changes: Vec::new(),
                next_cursor: signed.request.cursor.clone(),
            };
            serde_json::to_string(
                &authority::sign_service_response(
                    CHANGES_PATH,
                    authority::request_digest(CHANGES_PATH, &signed).unwrap(),
                    changes,
                    &service_private_key,
                )
                .unwrap(),
            )
            .unwrap()
        }
        oasis7_client_api::world_service::participant_discovery::PARTICIPANT_POLICY_PATH => {
            let body = r#"{"error":"not_found"}"#;
            let header = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body.as_bytes());
            return;
        }
        other => panic!("unexpected periodic test HTTP path {other}"),
    };
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response_body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(response_body.as_bytes());
}

fn run_periodic_late_completion_case(change: &str, slow_case: Option<(Duration, Duration)>) {
    let mut server_cfg = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal);
    server_cfg.world_id = "w1".into();
    server_cfg.auto_play_on_connect = false;
    server_cfg.chain_poll_interval = Duration::from_secs(60);
    let mut server = ViewerRuntimeLiveServer::new(server_cfg).unwrap();
    let identity = WorldIdentity {
        world_id: "w1".into(),
        genesis_digest: "late-periodic-genesis".into(),
    };
    let mut projection =
        oasis7_world_service::projection::from_world(server.world.test_world(), None).unwrap();
    projection.runtime_binding = None;
    let (service_pub, service_priv) = test_signer(9);
    let (owner_pub, owner_priv) = test_signer(7);
    let (_, delegate_priv) = test_signer(8);
    let delegate_pub = test_signer(8).0;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let gate = PeriodicHttpGate::new();
    let position = Arc::new(AtomicU64::new(2));
    let accept_stop = stop.clone();
    let accept_gate = gate.clone();
    let accept_pos = position.clone();
    let accept_id = identity.clone();
    let accept_proj = projection.clone();
    let accept_priv = service_priv.clone();
    let accept_worker = thread::spawn(move || {
        let mut children = Vec::new();
        while !accept_stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let id = accept_id.clone();
                    let proj = accept_proj.clone();
                    let key = accept_priv.clone();
                    let pos = accept_pos.clone();
                    let g = accept_gate.clone();
                    children.push(thread::spawn(move || {
                        handle_http_connection(stream, id, proj, key, pos, g)
                    }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
        for child in children {
            let _ = child.join();
        }
    });
    let _http = ConcurrentSignedHttpServer {
        stop,
        gate: gate.clone(),
        accept_worker: Some(accept_worker),
    };
    let mut service_config = WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint,
        trusted_service_public_key: service_pub,
        expected_world: identity.clone(),
        scope_id: "public".into(),
        read_private_key_hex: owner_priv.clone(),
        timeout: slow_case.map_or(Duration::from_secs(2), |(t, _)| t),
        max_response_bytes: 1_048_576,
    };
    let client = RemoteWorldServiceClient::new(service_config.clone()).unwrap();
    let baseline = client
        .read_view(ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: identity.clone(),
            scope_id: "public".into(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        })
        .unwrap();
    server.config.world_service = Some(service_config.clone());
    let make_delegation = |nonce: u64| {
        let payload = WorldServicePayloadV1::Delegation(
            authority::sign_read_request(
                "delegation",
                AgentSignerDelegationChangeV1 {
                    world_id: identity.world_id.clone(),
                    branch_id: "main".into(),
                    agent_id: "starter-agent-0".into(),
                    owner_binding: owner_pub.clone(),
                    agent_identity_generation: 1,
                    generation: 1,
                    delegate_public_key: delegate_pub.clone(),
                    revoked: false,
                    nonce,
                },
                &delegate_priv,
            )
            .unwrap(),
        );
        let corr = crate::world_service::derive_correlation(identity.clone(), &payload).unwrap();
        (corr, payload)
    };
    let orig = make_delegation(1);
    let succ = make_delegation(2);
    let originals = vec![orig.clone()];
    let replacement = vec![(orig.0, succ.1.clone()), succ];
    service_config.timeout = Duration::from_secs(2);
    let fast_client = RemoteWorldServiceClient::new(service_config).unwrap();
    let shared = Arc::new(Mutex::new(server));
    let evidence = ViewerRuntimeLiveServer::test_drive_periodic_late_completion(
        &shared,
        baseline,
        originals,
        replacement,
        change,
        |stage| match stage {
            "held" => {
                let deadline = Instant::now() + Duration::from_secs(2);
                let mut started = gate.started.lock().unwrap();
                while started.is_none() {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    assert!(
                        !rem.is_zero(),
                        "signed periodic ReadView never reached gate"
                    );
                    let (next, _) = gate.wake.wait_timeout(started, rem).unwrap();
                    started = next;
                }
                let record = started.clone().unwrap();
                drop(started);
                assert_eq!(record["signature_verified"], true);
                assert!(record["min_commit_position"].as_u64().unwrap() > 0);
                if let Some((_, delay)) = slow_case {
                    thread::sleep(delay);
                    assert!(!*gate.released.lock().unwrap());
                }
                if change == "cursor" {
                    position.store(3, Ordering::Release);
                    Some(
                        fast_client
                            .read_view(ReadWorldViewRequest {
                                observation_nonce: None,
                                formal_anchor: None,
                                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                                world: identity.clone(),
                                scope_id: "public".into(),
                                min_commit: None,
                                fixed_commit: None,
                                deadline_unix_ms: None,
                            })
                            .unwrap(),
                    )
                } else {
                    None
                }
            }
            "release" => {
                gate.release();
                None
            }
            other => panic!("unexpected drive boundary {other}"),
        },
    );
    assert_eq!(evidence["actual_lookup_count"], 1);
    assert_eq!(evidence["actual_signed_view_changes_validated"], true);
}

#[test]
fn real_tcp_periodic_late_completion_fences_session_cursor_and_original_pending_payload() {
    for change in [
        "config",
        "cursor",
        "player",
        "subscription",
        "event_filter",
        "protocol",
        "pending",
        "matching",
    ] {
        run_periodic_late_completion_case(change, None);
    }
}

#[test]
fn real_tcp_slow_matching_periodic_read_exceeds_default_worker_budget() {
    run_periodic_late_completion_case(
        "matching",
        Some((Duration::from_secs(5), Duration::from_millis(2_200))),
    );
}

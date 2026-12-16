#![cfg(all(feature = "viewer_live_integration", feature = "test_tier_full"))]

use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use oasis7_client_api::world_service::*;
use oasis7_legacy_viewer_host::viewer::{
    PromptControlApplyRequest, PromptControlCommand, VIEWER_PROTOCOL_VERSION, ViewerRequest,
    ViewerResponse, ViewerRuntimeLiveServer, ViewerRuntimeLiveServerConfig, ViewerStream,
};
use oasis7_runtime::{Action, DomainEvent, World, WorldEventBody};
use oasis7_simulator::{GeoPos, WorldEventKind, WorldScenario};
use oasis7_world_service::client::WorldServiceClientConfig;

#[test]
fn live_server_accepts_client_and_emits_snapshot_and_event() {
    let port = find_free_port();
    let addr = format!("127.0.0.1:{port}");

    let mut config = ViewerRuntimeLiveServerConfig::new(WorldScenario::TwinRegionBootstrap)
        .with_bind_addr(addr.clone())
        .with_chain_poll_interval(Duration::from_millis(250));
    let (service, service_handle) = world_service_fixture(&config.world_id);
    config.world_service = Some(service);
    let mut server = ViewerRuntimeLiveServer::new(config).expect("server");

    let handle = thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || server.run_once().expect("run once"))
        .unwrap();

    let stream = connect_with_retry(&addr, Duration::from_secs(1));
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let reader_stream = stream.try_clone().expect("clone");
    let mut writer = BufWriter::new(stream);

    send_request(
        &mut writer,
        &ViewerRequest::Hello {
            client: "test".to_string(),
            version: VIEWER_PROTOCOL_VERSION,
        },
    );
    send_request(
        &mut writer,
        &ViewerRequest::Subscribe {
            streams: vec![
                ViewerStream::Snapshot,
                ViewerStream::Events,
                ViewerStream::Metrics,
            ],
            event_kinds: Vec::new(),
        },
    );
    send_request(&mut writer, &ViewerRequest::RequestSnapshot);
    send_request(
        &mut writer,
        &ViewerRequest::PromptControl {
            command: Box::new(PromptControlCommand::Apply {
                request: PromptControlApplyRequest {
                    agent_id: "agent-0".to_string(),
                    player_id: "integration-player".to_string(),
                    request_id: None,
                    session_epoch: None,
                    binding_epoch: None,
                    expected_authority_epoch: None,
                    public_key: None,
                    auth: None,
                    strong_auth_grant: None,
                    expected_version: Some(0),
                    updated_by: Some("integration-test".to_string()),
                    system_prompt_override: Some(Some("system".to_string())),
                    short_term_goal_override: None,
                    long_term_goal_override: None,
                },
            }),
        },
    );

    let mut reader = BufReader::new(reader_stream);
    let mut line = String::new();
    let mut saw_hello = false;
    let mut saw_snapshot = false;
    let mut saw_event = false;
    let mut saw_prompt_error = false;
    let start = Instant::now();

    while start.elapsed() < Duration::from_secs(2) {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(response) = serde_json::from_str::<ViewerResponse>(trimmed) {
                    match response {
                        ViewerResponse::HelloAck { .. } => saw_hello = true,
                        ViewerResponse::Snapshot { .. } => saw_snapshot = true,
                        ViewerResponse::Event { event } => {
                            saw_event |= matches!(event.kind,
                                WorldEventKind::AgentRegistered { agent_id, .. }
                                    if agent_id == "service-agent");
                        }
                        ViewerResponse::PromptControlError { .. } => saw_prompt_error = true,
                        _ => {}
                    }
                }
            }
            Err(_) => break,
        }

        if saw_hello && saw_snapshot && saw_event && saw_prompt_error {
            break;
        }
    }

    assert!(saw_hello);
    assert!(saw_snapshot);
    assert!(saw_event);
    assert!(saw_prompt_error);

    drop(reader);
    drop(writer);
    handle.join().expect("server exit");
    service_handle.join().expect("service exit");
}

// Runtime-live only accepts a streamed event after an authenticated View and
// Changes pair. The second view carries a real Runtime registration.
fn world_service_fixture(world_id: &str) -> (WorldServiceClientConfig, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("service listener");
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let identity = WorldIdentity {
        world_id: world_id.into(),
        genesis_digest: "tcp-fixture-genesis".into(),
    };
    let service = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let config = WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint,
        trusted_service_public_key: hex::encode(service.verifying_key().to_bytes()),
        expected_world: identity.clone(),
        scope_id: "public".into(),
        read_private_key_hex: hex::encode([7; 32]),
        timeout: Duration::from_secs(1),
        max_response_bytes: 1024 * 1024,
    };
    let handle = thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let mut world = World::new();
            let view = |world: &World, position, sequence| {
                let commit = CommitRef {
                    world: identity.clone(),
                    binding: ExecutionBinding {
                        provider_world_id: identity.world_id.clone(),
                        branch_id: "main".into(),
                        finality_ref: "tcp-fixture-finality".into(),
                        reorg_generation: 0,
                        governing_manifest_ref: "tcp-fixture-manifest".into(),
                        authority_generation: 1,
                        permission_generation: 1,
                    },
                    position,
                    execution_block_hash: format!("block-{position}"),
                    state_root_ref: format!("state-{position}"),
                };
                let mut projection =
                    oasis7_world_service::projection::from_world(world, None).unwrap();
                projection.runtime_binding = None;
                ReadWorldViewResponse {
                    formal_profile: None,
                    formal_proof: None,
                    execution_evidence_scope: None,
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    version: ProjectionVersion {
                        commit: commit.clone(),
                        projection_revision: "tcp-fixture".into(),
                        visibility_scope: "public".into(),
                    },
                    logical_tick: world.state().time,
                    continuation: EventCursor {
                        stream_id: "tcp-fixture".into(),
                        scope_id: "public".into(),
                        era: 0,
                        sequence,
                        commit,
                    },
                    view: projection,
                }
            };

            let before = view(&world, 1, 0);
            world.submit_action(Action::RegisterAgent {
                agent_id: "service-agent".into(),
                pos: GeoPos::new(0, 0, 0),
            });
            world.step().expect("register service agent");
            let event = world
                .journal()
                .events
                .iter()
                .find(|event| {
                    matches!(&event.body, WorldEventBody::Domain(DomainEvent::AgentRegistered {
                agent_id, ..
            }) if agent_id == "service-agent")
                })
                .expect("native registration event");
            let after = view(&world, 2, event.id);
            let changes = ReadWorldChangesResponse {
                formal_profile: None,
                execution_evidence_scope: None,
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                changes: vec![WorldChange {
                    cursor: after.continuation.clone(),
                    change: event.clone(),
                }],
                next_cursor: after.continuation.clone(),
            };
            let key = hex::encode(service.to_bytes());
            serve_signed_read::<ReadWorldViewRequest, _>(&listener, VIEW_PATH, before, &key);
            serve_signed_read::<ReadWorldViewRequest, _>(&listener, VIEW_PATH, after, &key);
            serve_signed_read::<ReadWorldChangesRequest, _>(&listener, CHANGES_PATH, changes, &key);
        })
        .unwrap();
    (config, handle)
}

fn serve_signed_read<Q, R>(listener: &TcpListener, path: &str, payload: R, service_key: &str)
where
    Q: serde::de::DeserializeOwned + serde::Serialize,
    R: serde::Serialize,
{
    let (mut stream, _) = listener.accept().expect("service connection");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("service request timeout");
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line.split_whitespace().nth(1), Some(path));
    let mut content_length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; content_length.expect("service Content-Length")];
    reader.read_exact(&mut body).unwrap();
    let request: SignedReadRequest<Q> = serde_json::from_slice(&body).unwrap();
    verify_read_request(path, &request).unwrap();
    let digest = request_digest(path, &request).unwrap();
    let response = sign_service_response(path, digest, payload, service_key).unwrap();
    let body = serde_json::to_vec(&response).unwrap();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len(),
    )
    .unwrap();
    stream.write_all(&body).unwrap();
}

fn find_free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .expect("free port")
}

fn connect_with_retry(addr: &str, timeout: Duration) -> TcpStream {
    let start = Instant::now();
    loop {
        if let Ok(stream) = TcpStream::connect(addr) {
            return stream;
        }
        if start.elapsed() > timeout {
            panic!("connect timeout");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn send_request(writer: &mut BufWriter<TcpStream>, request: &ViewerRequest) {
    serde_json::to_writer(&mut *writer, request).expect("write request");
    writer.write_all(b"\n").expect("newline");
    writer.flush().expect("flush");
}

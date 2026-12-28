//! Separate, real HTTP model-provider metadata contract for topology_no_mount namespace tests.
use super::*;
use std::io::Write;
use std::sync::atomic::AtomicUsize;

pub(super) struct MetadataServer {
    pub(super) endpoint: String,
    pub(super) decision_count: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl MetadataServer {
    pub(super) fn start(accounting_root: std::path::PathBuf) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let decision_count = Arc::new(AtomicUsize::new(0));
        let decisions = decision_count.clone();
        let worker = thread::spawn(move || {
            let mut preflight_reset = false;
            while !stopped.load(Ordering::SeqCst) {
                if !preflight_reset
                    && accounting_root
                        .join("fresh-provider-preflight-complete")
                        .exists()
                {
                    let observed = decisions.swap(0, Ordering::SeqCst);
                    assert_eq!(
                        observed, 1,
                        "one independently validated preflight decision"
                    );
                    fs::write(
                        accounting_root.join("fresh-provider-counter-reset"),
                        b"preflight=1; fresh=0",
                    )
                    .unwrap();
                    preflight_reset = true;
                }
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        socket
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        socket
                            .set_write_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let bytes = http_fixture::read_request(&mut socket);
                        if bytes.is_empty() {
                            continue;
                        }
                        let first = std::str::from_utf8(&bytes).unwrap().lines().next().unwrap();
                        let path = first.split_whitespace().nth(1).unwrap_or("");
                        assert!(
                            !path.starts_with("/oasis7/world-service/"),
                            "provider endpoint received WorldService route {path}"
                        );
                        let (status, static_body) = match first
                            .split_whitespace()
                            .take(2)
                            .collect::<Vec<_>>()
                            .as_slice()
                        {
                            ["GET", "/v1/provider/info"] => (
                                200,
                                r#"{"provider_id":"provider_local_bridge","name":"Provider Local Bridge","version":"0.1.0","protocol_version":"world-simulator-provider-loopback-http-v1","chain_resource_manifest_schema_version":"oasis7.world_resource_manifest.v1","chain_resource_delta_schema_version":"oasis7.world_resource_delta.v1","capabilities":["decision","feedback"],"supported_action_sets":["wait","wait_ticks","move_agent","speak_to_nearby","inspect_target","simple_interact"]}"#,
                            ),
                            ["GET", "/v1/provider/health"] => (
                                200,
                                r#"{"ok":true,"status":"ready","uptime_ms":42,"last_error":null,"queue_depth":0}"#,
                            ),
                            _ => (404, r#"{"error":"unsupported_metadata_route"}"#),
                        };
                        let (status, body) = if first
                            .starts_with("POST /v1/world-simulator/decision-context ")
                        {
                            let boundary = bytes
                                .windows(4)
                                .position(|window| {
                                    window
                                        == b"

"
                                })
                                .unwrap()
                                + 4;
                            let incoming: oasis7_agent_api::ContinuousAgentRequestContextV1 =
                                serde_json::from_slice(&bytes[boundary..]).unwrap();
                            incoming.validate_production_lane().unwrap();
                            let base = oasis7_agent_api::DecisionResponse::<
                                oasis7_simulator::Action,
                                oasis7_simulator::AgentQuery,
                            > {
                                decision: oasis7_agent_api::ProviderDecision::Act {
                                    action_ref: "move_agent".into(),
                                    action: oasis7_simulator::Action::MoveAgent {
                                        agent_id: incoming.agent_subject.clone(),
                                        to: "runtime:2:2:0".into(),
                                    },
                                },
                                module_command: None,
                                provider_error: None,
                                diagnostics: Default::default(),
                                trace_payload: Default::default(),
                                memory_write_intents: Vec::new(),
                            };
                            let response = oasis7_agent_api::ContinuousAgentResponseContextV1 {
                                response_digest: oasis7_agent_api::cognition_response_digest(&base),
                                base_decision_response: base,
                                context_discriminator: incoming.context_discriminator,
                                context_version: incoming.context_version,
                                agent_session_id: incoming.agent_session_id,
                                agent_turn_id: incoming.agent_turn_id,
                                decision_request_id: incoming.decision_request_id,
                                retry_seq: incoming.retry_seq,
                                transport_attempt: incoming.transport_attempt,
                                request_digest: incoming.request_digest,
                            };
                            decisions.fetch_add(1, Ordering::SeqCst);
                            (200, serde_json::to_string(&response).unwrap())
                        } else if first.starts_with("POST /v1/world-simulator/feedback-context ") {
                            let boundary = bytes
                                .windows(4)
                                .position(|w| {
                                    w == b"

"
                                })
                                .unwrap()
                                + 4;
                            let raw: serde_json::Value =
                                serde_json::from_slice(&bytes[boundary..]).unwrap();
                            let feedback: oasis7_agent_api::FeedbackEnvelopeV1 =
                                serde_json::from_value(raw).unwrap();
                            assert_eq!(feedback.provenance, "runtime_authoritative");
                            assert!(feedback.feedback_seq > 0);
                            assert!(!feedback.feedback_id.is_empty());
                            assert!(matches!(
                                feedback.status.as_str(),
                                "committed" | "rejected" | "failed" | "pending"
                            ));
                            (200, r#"{"ok":true}"#.to_string())
                        } else {
                            (status, static_body.to_string())
                        };
                        let response = format!(
                            "HTTP/1.1 {status} Response
Content-Type: application/json
Content-Length: {}
Connection: close

{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("metadata fixture accept: {e}"),
                }
            }
        });
        Self {
            endpoint,
            decision_count,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for MetadataServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

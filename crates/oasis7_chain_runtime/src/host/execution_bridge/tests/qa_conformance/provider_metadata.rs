//! Separate, real HTTP model-provider metadata contract for topology_no_mount namespace tests.
use super::*;
use std::io::Write;

pub(super) type DecisionObservation =
    Arc<dyn Fn(&oasis7_agent_api::ContinuousAgentRequestContextV1) + Send + Sync>;

pub(super) struct MetadataServer {
    pub(super) endpoint: String,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl MetadataServer {
    pub(super) fn start(
        gates: Option<std::path::PathBuf>,
        accounting_root: std::path::PathBuf,
        observation: Option<DecisionObservation>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = thread::spawn(move || {
            let mut preflight_reset = false;
            while !stopped.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        if !preflight_reset
                            && gates
                                .as_ref()
                                .is_some_and(|root| !root.join("provider-gates-deferred").exists())
                        {
                            preflight_reset = true;
                        }
                        if gates.as_ref().is_none() && !preflight_reset {
                            preflight_reset = true;
                            let _ = fs::write(
                                accounting_root.join("fresh-provider-counter-reset"),
                                b"preflight",
                            );
                        }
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
                        let mut parts = first.split_whitespace();
                        let method = parts.next().unwrap();
                        let path = parts.next().unwrap();
                        assert!(
                            !path.starts_with("/oasis7/world-service/"),
                            "provider endpoint received WorldService route {path}"
                        );
                        let (status, body) = match (method, path) {
                            ("GET", "/health") => (
                                200,
                                r#"{"ok":true,"backend":"qa-conformance-metadata"}"#.to_string(),
                            ),
                            ("GET", "/v1/oasis7/provider-metadata") => (
                                200,
                                r#"{"contract":"worldsim_provider_v1","profile":"oasis7_p0_low_freq_npc","execution_lane":"headless_agent","provider_backend":"qa-conformance-metadata","ok":true}"#.to_string(),
                            ),
                            ("POST", "/v1/oasis7/decide") => {
                                let boundary = bytes
                                    .windows(4)
                                    .position(|window| window == b"\r\n\r\n")
                                    .unwrap()
                                    + 4;
                                let incoming: oasis7_agent_api::ContinuousAgentRequestContextV1 =
                                    serde_json::from_slice(&bytes[boundary..]).unwrap();
                                incoming.validate_production_lane().unwrap();
                                if preflight_reset && let Some(observe) = &observation {
                                    observe(&incoming);
                                }
                                let response = oasis7_agent_api::ProviderDecisionEnvelope::<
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
                                    raw_output_ref: None,
                                };
                                (200, serde_json::to_string(&response).unwrap())
                            }
                            ("POST", "/v1/oasis7/feedback") => (200, r#"{"ok":true}"#.to_string()),
                            _ => (404, r#"{"error":"not_found"}"#.to_string()),
                        };
                        let response = format!(
                            "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            if status == 200 { "OK" } else { "Not Found" },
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
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for MetadataServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            if thread::panicking() {
                eprintln!("provider metadata fixture thread failed during outer failure");
            } else {
                panic!("provider metadata fixture thread failed");
            }
        }
    }
}

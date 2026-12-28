//! Bounded real TCP request reader; unused speculative connections carry no request.
use super::*;
use fixture_failure_diagnostics::{self as failure, Stage as FailureStage, Worker};
use std::fs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GateDisposition {
    Continue,
}

/// Fairness uses four real connections; all other fixtures retain serial dispatch.
pub(super) fn serve_listener<F>(
    listener: TcpListener,
    halt: Arc<AtomicBool>,
    concurrent: Arc<AtomicBool>,
    gate: Arc<WorldGate>,
    handler: Arc<F>,
    diagnostics: Arc<failure::Diagnostics>,
) where
    F: Fn(TcpStream) + Send + Sync + 'static,
{
    let _failure_scope = failure::Scope::listener(diagnostics);
    let mut workers: Vec<thread::JoinHandle<thread::ThreadId>> = Vec::new();
    let mut failed = false;
    while !halt.load(Ordering::SeqCst) {
        let mut index = 0;
        while index < workers.len() {
            if workers[index].is_finished() {
                failure::at(FailureStage::ListenerJoin);
                let result = workers.swap_remove(index).join();
                eprintln!("fixture_connection_worker_ok={}", result.is_ok());
                match result {
                    Ok(worker_id) => {
                        failure::at(FailureStage::JoinedCallback);
                        gate.connection_worker_joined(worker_id);
                    }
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
        failure::at(FailureStage::Accept);
        match listener.accept() {
            Ok((stream, _)) if concurrent.load(Ordering::SeqCst) && gate.concurrent_ready() => {
                let handler = handler.clone();
                let worker_gate = gate.clone();
                failure::at(FailureStage::Spawn);
                let context = failure::child(Worker::Connection);
                workers.push(thread::spawn(move || {
                    let _failure_scope = failure::Scope::enter(context);
                    handler(stream);
                    failure::at(FailureStage::ConnectionFinished);
                    worker_gate.connection_worker_finished();
                    thread::current().id()
                }));
            }
            Ok((stream, _)) => {
                failure::at(FailureStage::SerialDispatch);
                let _failure_scope =
                    failure::Scope::enter(failure::child(Worker::SerialConnection));
                handler(stream);
                failure::at(FailureStage::ConnectionFinished);
                gate.connection_worker_finished();
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => {
                failure::io_error(&error);
                panic!("accept: {error}");
            }
        }
    }
    for worker in workers {
        failure::at(FailureStage::ListenerJoin);
        let result = worker.join();
        eprintln!("fixture_connection_worker_ok={}", result.is_ok());
        match result {
            Ok(worker_id) => {
                failure::at(FailureStage::JoinedCallback);
                gate.connection_worker_joined(worker_id);
            }
            Err(_) => failed = true,
        }
    }
    failure::at(FailureStage::ListenerFailed);
    assert!(!failed, "actual fixture connection worker failed");
}

#[derive(Default)]
pub(super) struct Outage {
    pub(super) active: AtomicBool,
    pub(super) observed: AtomicBool,
}
impl Outage {
    pub(super) fn reject(&self, stream: &TcpStream) -> bool {
        if !self.active.load(Ordering::SeqCst) {
            return false;
        }
        self.observed.store(true, Ordering::SeqCst);
        failure::observe_io(stream.shutdown(std::net::Shutdown::Both)).unwrap();
        true
    }
}

pub(super) fn record_lookup_digest(bytes: &[u8], observed: &Arc<Mutex<Vec<String>>>) {
    let body = crate::feedback_submit_api::extract_http_json_body(bytes).unwrap();
    let request: oasis7_world_service::wire::AuthenticatedLookup =
        serde_json::from_slice(body).unwrap();
    let digest = correlation::key_digest(&request.request.key).unwrap();
    let mut observed = observed.lock().unwrap();
    assert!(
        observed.len() < 4096,
        "bounded conformance Lookup observation exhausted"
    );
    observed.push(digest);
}

pub(super) fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        failure::at(FailureStage::ReadRequest);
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
            Err(error) => {
                failure::io_error(&error);
                panic!("incomplete HTTP fixture request: {error}");
            }
        };
        assert!(n > 0, "truncated request");
        bytes.extend_from_slice(&buffer[..n]);
        failure::request_bytes(bytes.len());
        assert!(bytes.len() <= 262_144 + 8192, "unbounded request");
        if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
            failure::at(FailureStage::ParseRequest);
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
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    eprintln!("fixture_no_content_length method={method} path={path}");
                    assert!(
                        matches!(method, "GET" | "HEAD"),
                        "body-bearing fixture request lacks Content-Length"
                    );
                    0
                });
            if bytes.len() >= end + 4 + length {
                return bytes;
            }
        }
    }
}

/// Only a verified Describe response establishes readiness; no write is retried.
pub(super) fn wait_ready(client: &RemoteWorldServiceClient, worker: &thread::JoinHandle<()>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match client.describe() {
            Ok(_) => return,
            Err(error) => {
                eprintln!(
                    "fixture_describe_not_ready error={error:?} worker_finished={}",
                    worker.is_finished()
                );
                let http = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(1))
                    .build()
                    .unwrap();
                let result = http
                    .post(format!("{}{}", client.config().endpoint, DESCRIBE_PATH))
                    .json(&DescribeWorldRequest {
                        contract_version: 1,
                        expected_world: client.config().expected_world.clone(),
                        trust_config_ref: client.config().trusted_service_public_key.clone(),
                    })
                    .send();
                match result {
                    Ok(response) => eprintln!(
                        "fixture_describe_transport_probe status={}",
                        response.status()
                    ),
                    Err(error) => {
                        use std::error::Error;
                        let mut chain = vec![error.to_string()];
                        let mut source = error.source();
                        while let Some(error) = source {
                            chain.push(error.to_string());
                            source = error.source();
                        }
                        eprintln!("fixture_describe_transport_chain={chain:?}");
                    }
                }
                assert!(
                    !worker.is_finished(),
                    "fixture listener worker ended before verified Describe"
                );
                assert!(
                    Instant::now() < deadline,
                    "fixture Describe readiness timeout: {error:?}"
                );
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn configure_accepted_stream(stream: &TcpStream) {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn fcntl(fd: i32, command: i32) -> i32;
        }
        let flags = unsafe { fcntl(stream.as_raw_fd(), 3) };
        assert!(flags >= 0, "read accepted descriptor flags failed");
        eprintln!(
            "fixture_accepted_socket_flags={flags} inherited_nonblocking={}",
            flags & 4 != 0
        );
    }
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
}

pub(super) fn record_submit_digest(bytes: &[u8], trace: &Arc<Mutex<Vec<String>>>) {
    let body = crate::feedback_submit_api::extract_http_json_body(bytes).unwrap();
    let Ok(request) = serde_json::from_slice::<SubmitIntentRequest<WorldServicePayloadV1>>(body)
    else {
        return;
    };
    let digest = correlation::key_digest(&request.correlation.key).unwrap();
    let mut observed = trace.lock().unwrap();
    assert!(
        observed.len() < 4096,
        "bounded conformance operation trace exhausted"
    );
    observed.push(format!("submit:{digest}"));
    if matches!(&request.signed_payload, WorldServicePayloadV1::Cognition(_)) {
        request
            .validate()
            .expect("captured Cognition Submit contract");
        assert!(
            observed.len() < 4096,
            "bounded typed Submit trace exhausted"
        );
        observed.push(format!(
            "cognition_submit:{}",
            serde_json::to_string(&request).unwrap()
        ));
    }
}

#[derive(Default)]
pub(super) struct WorldGate {
    pub(super) root: Mutex<Option<std::path::PathBuf>>,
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

    pub(super) fn pause(&self, path: &str, bytes: &[u8]) -> GateDisposition {
        let Some(root) = self.root.lock().unwrap().clone() else {
            return GateDisposition::Continue;
        };
        if path != VIEW_PATH {
            return GateDisposition::Continue;
        }
        let body = crate::feedback_submit_api::extract_http_json_body(bytes).unwrap();
        let Ok(request) =
            serde_json::from_slice::<wire::SignedReadRequest<ReadWorldViewRequest>>(body)
        else {
            return GateDisposition::Continue;
        };
        if oasis7_world_service::authority::verify_read_request(VIEW_PATH, &request).is_err()
            || request.request.validate().is_err()
        {
            return GateDisposition::Continue;
        }
        if !root.join("world-periodic-view-arm").exists()
            || request.request.min_commit.is_none()
            || root.join("world-periodic-view-release").exists()
            || self.periodic_view_claimed.swap(true, Ordering::SeqCst)
        {
            return GateDisposition::Continue;
        }
        let min_commit = request.request.min_commit.as_ref().unwrap();
        let request_digest =
            oasis7_world_service::authority::request_digest(VIEW_PATH, &request.request).unwrap();
        let started_record = serde_json::to_vec(&serde_json::json!({
            "signature_verified": true,
            "min_commit": min_commit,
            "min_commit_position": min_commit.position,
            "request_digest": request_digest,
        }))
        .unwrap();
        *self.periodic_view_owner.lock().unwrap() = Some(thread::current().id());
        fs::write(root.join("world-periodic-view-started"), &started_record).unwrap();
        let gate_budget = if root.join("world-periodic-slow-view").exists() {
            Duration::from_secs(4)
        } else {
            Duration::from_millis(1_500)
        };
        let deadline = Instant::now() + gate_budget;
        while !root.join("world-periodic-view-release").exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        fs::write(root.join("world-periodic-view-gate-returned"), b"released").unwrap();
        GateDisposition::Continue
    }

    fn connection_worker_finished(&self) {
        let current = thread::current().id();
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

    fn connection_worker_joined(&self, _worker_id: thread::ThreadId) {}
}

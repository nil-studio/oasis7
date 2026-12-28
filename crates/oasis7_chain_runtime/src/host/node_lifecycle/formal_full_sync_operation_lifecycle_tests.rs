//! Consumer acceptance: original signed HTTP bytes, native ownership, real
//! World retention, interrupted installation, and bounded periodic rollover.
#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::super::super::super::{local_io, model, process};
use super::super::super::{operation_snapshot, operation_status, operation_worker};
use super::*;
use std::{
    fs, io,
    net::Shutdown,
    sync::{
        atomic::{AtomicBool, AtomicU64},
        mpsc,
    },
};

#[derive(Clone)]
struct ExchangeObservation {
    path: String,
    tx: usize,
    rx: usize,
    status: u16,
}

struct PausedRequest {
    entered: mpsc::Receiver<()>,
    release: Option<mpsc::Sender<()>>,
}
impl PausedRequest {
    fn wait(&self) {
        self.entered.recv_timeout(Duration::from_secs(10)).unwrap();
    }
}
impl Drop for PausedRequest {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }
}

type Pause = (mpsc::Sender<()>, mpsc::Receiver<()>);
struct ObservedProxy {
    endpoint: String,
    observations: Arc<Mutex<Vec<ExchangeObservation>>>,
    reject: Arc<Mutex<Option<String>>>,
    signed_reject: Arc<Mutex<Option<String>>>,
    pause: Arc<Mutex<Option<Pause>>>,
    delay_ms: Arc<AtomicU64>,
    stopped: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl ObservedProxy {
    fn new(upstream: &str) -> Self {
        let upstream = upstream.strip_prefix("http://").unwrap().to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let observations = Arc::new(Mutex::new(Vec::new()));
        let reject = Arc::new(Mutex::new(None::<String>));
        let signed_reject = Arc::new(Mutex::new(None::<String>));
        let pause = Arc::new(Mutex::new(None::<Pause>));
        let delay_ms = Arc::new(AtomicU64::new(0));
        let stopped = Arc::new(AtomicBool::new(false));
        let (seen, denied, signed_denied, paused, delay, stop) = (
            Arc::clone(&observations),
            Arc::clone(&reject),
            Arc::clone(&signed_reject),
            Arc::clone(&pause),
            Arc::clone(&delay_ms),
            Arc::clone(&stopped),
        );
        let worker = std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(stream) => stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = (|| -> Result<(), String> {
                    stream
                        .set_nonblocking(false)
                        .map_err(|error| error.to_string())?;
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .map_err(|e| e.to_string())?;
                    stream
                        .set_write_timeout(Some(Duration::from_secs(5)))
                        .map_err(|e| e.to_string())?;
                    let (header, body) = read_http_message(&mut stream, 256 * 1024)?;
                    let path = String::from_utf8_lossy(&header)
                        .split_whitespace()
                        .nth(1)
                        .ok_or("missing HTTP path")?
                        .to_owned();
                    if let Some((entered, release)) = paused.lock().unwrap().take() {
                        entered.send(()).map_err(|e| e.to_string())?;
                        release
                            .recv_timeout(Duration::from_secs(10))
                            .map_err(|e| e.to_string())?;
                    }
                    thread::sleep(Duration::from_millis(delay.load(Ordering::SeqCst)));
                    let rejected = {
                        let mut route = denied.lock().unwrap();
                        if route.as_deref() == Some(&path) {
                            route.take();
                            true
                        } else {
                            false
                        }
                    };
                    let signed_rejected = {
                        let mut route = signed_denied.lock().unwrap();
                        if route.as_deref() == Some(&path) {
                            route.take();
                            true
                        } else {
                            false
                        }
                    };
                    let (response_header, response_body) = if signed_rejected {
                        let body = signed_diagnostic_error(&path, &body)?;
                        (format!("HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes(), body)
                    } else if rejected {
                        let body = b"{\"error\":\"fixture temporary provider failure\",\"details\":\"count the entire error body\"}".to_vec();
                        (format!("HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes(), body)
                    } else {
                        let mut remote =
                            TcpStream::connect(&upstream).map_err(|e| e.to_string())?;
                        remote
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .map_err(|e| e.to_string())?;
                        remote.write_all(&header).map_err(|e| e.to_string())?;
                        remote.write_all(&body).map_err(|e| e.to_string())?;
                        read_http_message(&mut remote, 16 * 1024 * 1024)?
                    };
                    let status = String::from_utf8_lossy(&response_header)
                        .split_whitespace()
                        .nth(1)
                        .ok_or("missing status")?
                        .parse()
                        .map_err(|_| "invalid status")?;
                    // The independent observation is the actual signed octets
                    // forwarded, including envelope and any error body.
                    seen.lock().unwrap().push(ExchangeObservation {
                        path,
                        tx: body.len(),
                        rx: response_body.len(),
                        status,
                    });
                    stream
                        .write_all(&response_header)
                        .map_err(|e| e.to_string())?;
                    stream
                        .write_all(&response_body)
                        .map_err(|e| e.to_string())?;
                    let _ = stream.shutdown(Shutdown::Both);
                    Ok(())
                })();
            }
        });
        Self {
            endpoint,
            observations,
            reject,
            signed_reject,
            pause,
            delay_ms,
            stopped,
            worker: Some(worker),
        }
    }
    fn pause_next(&self) -> PausedRequest {
        let (entered, wait) = mpsc::channel();
        let (release, released) = mpsc::channel();
        assert!(
            self.pause
                .lock()
                .unwrap()
                .replace((entered, released))
                .is_none()
        );
        PausedRequest {
            entered: wait,
            release: Some(release),
        }
    }
    fn observed(&self) -> Vec<ExchangeObservation> {
        self.observations.lock().unwrap().clone()
    }
}
impl Drop for ObservedProxy {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

const REMOTE_DIAGNOSTIC: &str =
    "attempt_expired operation_budget_exhausted installation_repair_attempt_failed:";

fn signed_diagnostic_error(path: &str, body: &[u8]) -> Result<Vec<u8>, String> {
    use oasis7_client_api::world_service::{SignedReadRequest, VIEW_PATH};
    fn digest<Q: serde::de::DeserializeOwned + serde::Serialize>(
        path: &str,
        body: &[u8],
    ) -> Result<String, String> {
        let request: SignedReadRequest<Q> =
            serde_json::from_slice(body).map_err(|e| e.to_string())?;
        authority::verify_read_request(path, &request)?;
        authority::request_digest(path, &request)
    }
    let request_digest = match path {
        VIEW_PATH => digest::<ReadWorldViewRequest>(path, body)?,
        FORMAL_FULL_SYNC_MANIFEST_PATH => digest::<FormalFullSyncManifestRequestV1>(path, body)?,
        oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH => {
            digest::<FormalFullSyncObjectRequestV1>(path, body)?
        }
        _ => return Err("unexpected signed rejection route".into()),
    };
    let payload = super::super::super::FormalFullSyncServiceErrorV1 {
        api_version: "oasis7.formal-live-error/v1".into(),
        code: "full_sync_rejected".into(),
        message: REMOTE_DIAGNOSTIC.into(),
    };
    let response = authority::sign_service_response(
        path,
        request_digest.clone(),
        payload,
        &hex::encode(test_key(91).to_bytes()),
    )?;
    let encoded = serde_json::to_vec(&response).map_err(|e| e.to_string())?;
    // Verify the emitted original, including the generic view error's decoder,
    // against the independently configured service key and exact signed request.
    let decoded: SignedServiceResponse<Value> =
        serde_json::from_slice(&encoded).map_err(|e| e.to_string())?;
    authority::verify_service_response(
        path,
        &request_digest,
        &decoded,
        &hex::encode(test_key(91).verifying_key().to_bytes()),
    )?;
    Ok(encoded)
}

fn read_http_message(stream: &mut TcpStream, limit: usize) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
        header.push(byte[0]);
        if header.len() > 8192 {
            return Err("fixture HTTP header exceeds bound".into());
        }
    }
    let length: usize = String::from_utf8_lossy(&header)
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>())
        })
        .ok_or("fixture HTTP message has no Content-Length")?
        .map_err(|e| e.to_string())?;
    if length > limit {
        return Err("fixture HTTP body exceeds bound".into());
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok((header, body))
}

struct BudgetFixture {
    node: model::NodeConfig,
    instance: LocalInstance,
    expected: FormalFullSyncCutV1,
    expected_world: Vec<u8>,
    service: super::super::LiveServiceFixture,
    primary: ObservedProxy,
    alternate: Option<ObservedProxy>,
    cli: Option<CliNode>,
    _root: TestPrivateDir,
}
impl BudgetFixture {
    fn new(failover: bool, configure: impl FnOnce(&mut Value), binary: Option<PathBuf>) -> Self {
        Self::new_at(failover, false, configure, binary)
    }
    fn new_at(
        failover: bool,
        advance_from_c0: bool,
        configure: impl FnOnce(&mut Value),
        binary: Option<PathBuf>,
    ) -> Self {
        let (world, trust, anchor, material, proof) = full_sync_fixture();
        let successor =
            advance_from_c0.then(|| same_epoch_successor_fixture(&world, &anchor, &material));
        let expected_world = oasis7_world_state::codec::snapshot_cbor(
            &successor
                .as_ref()
                .map_or(&world, |next| &next.world)
                .snapshot(),
        )
        .unwrap();
        let expected = cut(successor.as_ref().map_or(&anchor, |next| &next.anchor));
        let service = start_live_service(world, trust.clone(), anchor, material, proof);
        if let Some(next) = successor {
            service.5.push(next.clone());
            service.4.publish(next.world, next.anchor).unwrap();
        }
        let primary = ObservedProxy::new(&service.1);
        let alternate = failover.then(|| ObservedProxy::new(&service.1));
        let mut seed = super::super::failover_tests::config(
            primary.endpoint.clone(),
            service.2.clone(),
            alternate
                .as_ref()
                .map(|proxy| FormalFullSyncEndpointV1 {
                    endpoint: proxy.endpoint.clone(),
                    trusted_service_public_key: service.2.clone(),
                })
                .into_iter()
                .collect(),
            trust,
            &test_key(92),
        );
        seed.grant = None;
        let (req_timeout_ms, policy_timeout_ms) = if cfg!(feature = "test_tier_full") {
            (15_000_u64, 60_000_u64)
        } else {
            (2_000_u64, 10_000_u64)
        };
        seed.poll_interval_ms = 100;
        seed.request_timeout_ms = req_timeout_ms;
        let mut wire = serde_json::to_value(&seed).unwrap();
        wire["api_version"] = "oasis7.formal-full-state-sync/v2".into();
        wire["transfer_policy"] = serde_json::json!({
            "api_version": "oasis7.formal-full-sync-transfer-policy/v1",
            "attempt_timeout_ms": policy_timeout_ms, "max_attempts": 4,
            "max_encoded_io_bytes": 67108864, "max_exchanges": 256,
            "max_proof_pages": 64, "max_proof_bytes": 16777216,
            "max_inflight_requests": 1, "reopen_timeout_ms": policy_timeout_ms
        });
        configure(&mut wire);
        let root = TestPrivateDir::new();
        let data = root.0.join("original-budgeted-node");
        let chain_path = root.0.join("chain.json");
        let chain = serde_json::json!({"api_version":"oasis7.chain-config/v4", "runtime_profile":PROFILE, "formal_full_sync":wire});
        local_io::write(&chain_path, &chain).unwrap();
        let ephemeral_rpc_bind = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .to_string();
        let mut cli = binary.map(|binary| CliNode {
            binary,
            data: data.clone(),
            started: false,
        });
        let node = if let Some(cli) = &cli {
            let initialized = cli
                .command(&[
                    "init",
                    "--chain",
                    path(&chain_path).unwrap(),
                    "--data-dir",
                    path(&data).unwrap(),
                    "--rpc-bind",
                    &ephemeral_rpc_bind,
                ])
                .unwrap();
            assert_eq!(initialized["world_created"], false);
            assert_eq!(initialized["authority_created"], false);
            model::NodeConfig::load(&data.join(model::CONFIG_FILE)).unwrap()
        } else {
            let chain = model::ChainConfig::load(&chain_path).unwrap();
            model::initialize(chain, &data, None, &ephemeral_rpc_bind).unwrap()
        };
        let grant_path = root.0.join("issuer-grant.json");
        local_io::write(
            &grant_path,
            &grant(
                &node.identity.root_public_key,
                &expected.world,
                &expected.chain_id,
                expected.authority_epoch,
            ),
        )
        .unwrap();
        if let Some(cli) = &mut cli {
            cli.command(&[
                "full-sync-grant",
                "--data-dir",
                path(&data).unwrap(),
                "--grant",
                path(&grant_path).unwrap(),
            ])
            .unwrap();
        } else {
            super::super::super::install_grant(&data, &grant_path).unwrap();
        }
        let node = model::NodeConfig::load(&data.join(model::CONFIG_FILE)).unwrap();
        let instance = LocalInstance {
            incarnation: local_io::random_id().unwrap(),
            config_digest: local_io::digest(&node).unwrap(),
            ..super::super::failover_tests::local_instance("operation-consumer")
        };
        Self {
            node,
            instance,
            expected,
            expected_world,
            service,
            primary,
            alternate,
            cli,
            _root: root,
        }
    }
    fn ledger_path(&self) -> PathBuf {
        self.node
            .identity
            .data_dir
            .join("state/full-sync/operation.json")
    }
    fn snapshot(&self) -> operation_snapshot::Snapshot {
        operation_snapshot::read_snapshot(&self.ledger_path()).unwrap()
    }
    fn driver(&self, generation: u64) -> operation_worker::BudgetedDriver {
        let instance = LocalInstance {
            generation,
            incarnation: local_io::random_id().unwrap(),
            ..self.instance.clone()
        };
        operation_worker::BudgetedDriver::new(
            self.node.clone(),
            instance,
            Arc::new(process::lock(&self.node.identity.data_dir).unwrap()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
    }
    fn require_world(&self, driver: &operation_worker::BudgetedDriver) -> Value {
        let status =
            operation_status::running(&self.node, &driver.observation.lock().unwrap()).unwrap();
        assert_eq!(status["ready"], true, "{status}");
        assert_eq!(status["world_loaded"], true);
        assert_eq!(
            status["loaded_cut"],
            serde_json::to_value(&self.expected).unwrap()
        );
        assert_eq!(
            oasis7_world_state::codec::snapshot_cbor(&driver.retained_world().unwrap().snapshot())
                .unwrap(),
            self.expected_world
        );
        status
    }
    fn observations(&self) -> Vec<ExchangeObservation> {
        let mut entries = self.primary.observed();
        if let Some(alternate) = &self.alternate {
            entries.extend(alternate.observed());
        }
        entries
    }
    fn require_wire_accounting(&self, snapshot: &operation_snapshot::Snapshot) {
        let observed = self.observations();
        assert_eq!(
            snapshot.encoded_tx_actual,
            observed.iter().map(|e| e.tx as u64).sum::<u64>()
        );
        assert_eq!(
            snapshot.encoded_rx_actual,
            observed.iter().map(|e| e.rx as u64).sum::<u64>()
        );
        assert_eq!(snapshot.exchanges_started, observed.len() as u64);
        for route in [
            oasis7_client_api::world_service::VIEW_PATH,
            FORMAL_FULL_SYNC_MANIFEST_PATH,
            oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH,
        ] {
            assert!(
                observed.iter().any(|e| e.path == route),
                "missing real route {route}"
            );
        }
    }
    fn interrupted_installation(&self, phase: &'static str) -> operation_snapshot::Snapshot {
        let owner = Arc::new(process::lock(&self.node.identity.data_dir).unwrap());
        let mut worker = operation_worker::InitialBudgetedSession::prepare(
            &self.node,
            &self.instance,
            Arc::clone(&owner),
        )
        .unwrap();
        worker.interrupt_publication_at(phase);
        let thread = Arc::clone(&owner)
            .spawn_bound_worker(move || worker.run_once())
            .unwrap();
        assert_full_sync_op_lifecycle_err(&thread.join(), "thread.join()");
        assert_full_sync_op_lifecycle_err(
            &process::lock(&self.node.identity.data_dir),
            "process::lock(&self.node.identity.data_dir)",
        );
        drop(owner);
        let snapshot = self.snapshot();
        assert!(snapshot.publication.is_some());
        assert!(!snapshot.installation.as_ref().unwrap().completed);
        snapshot
    }
}
impl Drop for BudgetFixture {
    fn drop(&mut self) {
        if let Some(cli) = &mut self.cli
            && cli.started
        {
            let _ = cli.stop();
        }
        let _ = self.service.0.stop();
        let _ = self.service.3.lock().unwrap().stop();
    }
}

fn signed_renewal(fixture: &BudgetFixture) -> FormalNodeReadGrantV1 {
    let original = fixture
        .node
        .identity
        .chain
        .budgeted_formal_full_sync()
        .unwrap()
        .grant
        .as_ref()
        .unwrap();
    FormalNodeReadGrantV1::sign(
        oasis7_client_api::world_service_full_sync::FormalNodeReadGrantBodyV1 {
            grant_epoch: original.body.grant_epoch + 1,
            ..original.body.clone()
        },
        &hex::encode(test_key(9).to_bytes()),
    )
    .unwrap()
}

#[path = "formal_full_sync_operation_budgeted_unit_tests.rs"]
mod budgeted_unit_tests;

#[path = "formal_full_sync_operation_shipping_renewal_tests.rs"]
mod shipping_renewal;

pub(super) fn budgeted_shipping_cli_renewal_preserves_original_and_advances() {
    shipping_renewal::run();
}

/// Executed by the already registered shipping lifecycle CLI case, with the
/// exact same candidate runtime binary supplied by the formal artifact runner.
pub(super) fn budgeted_shipping_cli_completes_seventeen_cycles_and_local_cold_readback() {
    eprintln!("formal_budgeted_cli case=seventeen_cycles_and_cold_readback phase=started");
    let binary =
        PathBuf::from(std::env::var_os("OASIS7_FORMAL_NODE_TEST_BIN").expect("shipping binary"));
    let mut fixture = BudgetFixture::new(
        false,
        |wire| {
            wire["poll_interval_ms"] = 100.into();
        },
        Some(binary.clone()),
    );
    fixture.cli.as_mut().unwrap().start().unwrap();
    fixture
        .cli
        .as_ref()
        .unwrap()
        .wait_ready(&fixture.expected)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = fixture.cli.as_ref().unwrap().status().unwrap();
        if status["formal_full_state_sync"]["operation"]["terminal"]["completed_operations"]
            .as_u64()
            .unwrap_or(0)
            >= 17
        {
            break;
        }
        assert!(Instant::now() < deadline, "{status}");
        thread::sleep(Duration::from_millis(250));
    }
    fixture.cli.as_mut().unwrap().stop().unwrap();
    let snapshot = fixture.snapshot();
    assert_eq!(
        snapshot.terminal_index.as_ref().unwrap().summaries.len(),
        16
    );

    // A separate long poll interval leaves a deterministic window to stop a
    // completed operation. The periodic capacity check above does not depend
    // on winning a race with the admission of operation eighteen.
    let mut cold = BudgetFixture::new(
        false,
        |wire| {
            wire["poll_interval_ms"] = 20000.into();
        },
        Some(binary),
    );
    cold.cli.as_mut().unwrap().start().unwrap();
    cold.cli
        .as_ref()
        .unwrap()
        .wait_ready(&cold.expected)
        .unwrap();
    cold.cli.as_mut().unwrap().stop().unwrap();
    let original = cold.snapshot();
    assert!(original.installation.as_ref().unwrap().completed);
    cold.service.0.stop().unwrap();
    cold.cli.as_mut().unwrap().start().unwrap();
    let ready = cold
        .cli
        .as_ref()
        .unwrap()
        .wait_ready(&cold.expected)
        .unwrap();
    assert_eq!(
        ready["formal_full_state_sync"]["operation"]["operation_id"],
        original.identity.operation_id
    );
    assert!(ready["formal_full_state_sync"]["checkpoint_age"]["elapsed_ms"].is_null());
    assert_eq!(cold.snapshot(), original);
    cold.cli.as_mut().unwrap().stop().unwrap();
    eprintln!(
        "formal_budgeted_cli case=seventeen_cycles_and_cold_readback phase=passed completed_operations={} retained_summaries=16 cold_original_unchanged=true",
        snapshot
            .terminal_index
            .as_ref()
            .unwrap()
            .completed_operations
    );
}

#[cfg(target_os = "linux")]
pub(super) fn budgeted_shipping_cli_native_takeover_keeps_original_unknown_charge() {
    eprintln!("formal_budgeted_cli case=native_takeover_original_unknown_charge phase=started");
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let binary =
        PathBuf::from(std::env::var_os("OASIS7_FORMAL_NODE_TEST_BIN").expect("shipping binary"));
    let mut fixture = BudgetFixture::new(
        false,
        |wire| {
            wire["poll_interval_ms"] = 20000.into();
        },
        Some(binary),
    );
    let pause = fixture.primary.pause_next();
    fixture.cli.as_mut().unwrap().start().unwrap();
    pause.wait();
    let live = fixture.cli.as_ref().unwrap().status().unwrap();
    let original = fixture.snapshot();
    assert_eq!(original.attempts_used, 1);
    assert!(original.unresolved_reserved().unwrap() > 0);
    assert_eq!(
        live["formal_full_state_sync"]["operation"]["attempt_state"],
        "active"
    );
    let expected_attempt_timeout_ms = if cfg!(feature = "test_tier_full") {
        60_000
    } else {
        10_000
    };
    assert!(
        live["formal_full_state_sync"]["operation"]["remaining_ms"]
            .as_u64()
            .unwrap()
            <= expected_attempt_timeout_ms
    );
    assert_full_sync_op_lifecycle_err(
        &process::lock(&fixture.node.identity.data_dir),
        "process::lock(&fixture.node.identity.data_dir)",
    );
    let pid = live["instance"]["supervisor_pid"].as_u64().unwrap() as i32;
    // Pin the exact child process first, then re-query its authenticated private
    // control socket. A later PID reuse cannot become our signal target.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    assert!(fd >= 0, "{}", io::Error::last_os_error());
    let process_fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    assert_eq!(
        fixture.cli.as_ref().unwrap().status().unwrap()["instance"],
        live["instance"]
    );
    let killed = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            process_fd.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    assert_eq!(killed, 0, "{}", io::Error::last_os_error());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(owner) = process::lock(&fixture.node.identity.data_dir) {
            drop(owner);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "old worker still owns the directory"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fixture.snapshot(), original);
    drop(pause);
    fixture.cli.as_mut().unwrap().start().unwrap();
    let ready = fixture
        .cli
        .as_ref()
        .unwrap()
        .wait_ready(&fixture.expected)
        .unwrap();
    let completed = fixture.snapshot();
    assert_eq!(completed.identity, original.identity);
    assert_eq!(
        completed.original_request_json,
        original.original_request_json
    );
    assert_eq!(completed.attempts_used, 2);
    assert_eq!(ready["instance"]["generation"], 2);
    assert_eq!(completed.attempt_owner.as_ref().unwrap().generation, 2);
    assert_eq!(
        completed.unknown_final_charged,
        original.unresolved_reserved().unwrap()
    );
    assert_eq!(completed.unresolved_reserved().unwrap(), 0);
    assert!(completed.encoded_tx_actual >= original.encoded_tx_actual);
    assert!(completed.encoded_rx_actual >= original.encoded_rx_actual);
    assert_eq!(
        ready["formal_full_state_sync"]["operation"]["encoded_io"]["unknown_final_charged"],
        completed.unknown_final_charged
    );
    fixture.cli.as_mut().unwrap().stop().unwrap();
    eprintln!(
        "formal_budgeted_cli case=native_takeover_original_unknown_charge phase=passed generation=2 attempts=2 unknown_final_charged={}",
        completed.unknown_final_charged
    );
}

fn assert_full_sync_op_lifecycle_err<T, E: std::fmt::Debug>(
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

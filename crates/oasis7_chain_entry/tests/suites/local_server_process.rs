//! Actual local service process, persisted world and authenticated client seam.
#![cfg(all(unix, feature = "node-libp2p"))]
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_game_client_formal::{
    read_projection::WorldReadProjectionV1,
    remote_world_service::{RemoteWorldServiceReader, WorldServiceClientConfig},
};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};
// Process loading precedes Rust/main and can take several seconds on macOS.
// Use the same bound for startup/rejection as for readiness, then bound shutdown
// separately after the service has already reported ready.
const PROCESS_START_TIMEOUT: Duration = Duration::from_secs(30);

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn local_command(root: &Path, key: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oasis7_local_server"));
    command
        .args(["--profile=node", "--world-dir"])
        .arg(root)
        .args([
            "--world-id",
            "local-process",
            "--node-id",
            "local-process",
            "--node-config",
        ])
        .arg(key);
    command
}
fn spawn(root: &Path, key: &Path) -> (Running, Value) {
    let mut process = Running(
        local_command(root, key)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let output = process.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let mut reader = BufReader::new(output);
        let result = reader.read_line(&mut line).map(|_| line);
        let _ = tx.send(result);
        let _ = std::io::copy(&mut reader, &mut std::io::sink());
    });
    let line = rx
        .recv_timeout(PROCESS_START_TIMEOUT)
        .expect("bounded ready frame")
        .unwrap();
    let frame = serde_json::from_str(&line).expect("first stdout line must be JSON ready frame");
    (process, frame)
}
#[track_caller]
fn wait_exit(process: &mut Child, timeout: Duration) -> std::process::ExitStatus {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(status) = process.try_wait().unwrap() {
            return status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "bounded child exit for process {}",
            process.id()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn orderly_stop(mut process: Running) {
    drop(process.0.stdin.take());
    assert!(wait_exit(&mut process.0, Duration::from_secs(5)).success());
}
#[test]
fn local_world_is_exclusive_readable_and_resumes_after_parent_exit() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!(
        "oasis7-local-process-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = std::fs::canonicalize(root).unwrap();
    let keys = root.join("keys");
    std::fs::create_dir(&keys).unwrap();
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o700)).unwrap();
    oasis7_chain_runtime::run_cli_with_reads(
        vec![
            "provision-identity".into(),
            "--config-dir".into(),
            keys.display().to_string(),
            "--node-id".into(),
            "local-process".into(),
        ],
        oasis7_client_gateway::task_read::DECODERS,
    )
    .unwrap();
    let world = root.join("preview");
    oasis7_chain_runtime::run_cli_with_reads(
        vec![
            "initialize-preview-world".into(),
            "--root".into(),
            world.display().to_string(),
            "--key-dir".into(),
            keys.display().to_string(),
            "--world-id".into(),
            "local-process".into(),
            "--node-id".into(),
            "local-process".into(),
            "--genesis-nonce".into(),
            "ab".repeat(32),
            "--status-bind".into(),
            "127.0.0.1:7319".into(),
        ],
        oasis7_client_gateway::task_read::DECODERS,
    )
    .unwrap();
    #[derive(serde::Deserialize)]
    struct PublicPins {
        world: WorldIdentity,
        service_public_key: String,
    }
    // The initialized preview pins the authority; Ready supplies only the listener address.
    let pins: PublicPins =
        serde_json::from_slice(&std::fs::read(world.join("viewer.public.json")).unwrap()).unwrap();
    assert_eq!(pins.world.world_id, "local-process");
    let reader_for_ready = |frame: &Value| {
        assert_eq!(frame["type"], "LocalServerReadyFrame");
        assert_eq!(frame["world_id"], pins.world.world_id.as_str());
        assert_eq!(
            serde_json::from_value::<WorldIdentity>(frame["world"].clone()).unwrap(),
            pins.world,
        );
        assert_eq!(
            frame["service_public_key"],
            pins.service_public_key.as_str(),
        );
        let endpoint = frame["endpoint"].as_str().unwrap();
        assert!(
            endpoint
                .strip_prefix("http://127.0.0.1:")
                .and_then(|port| port.parse::<u16>().ok())
                .is_some_and(|port| port != 0),
            "expected a numeric loopback Ready endpoint"
        );
        RemoteWorldServiceReader::<WorldReadProjectionV1>::new(WorldServiceClientConfig {
            formal_read_trust: None,
            endpoint: endpoint.into(),
            trusted_service_public_key: pins.service_public_key.clone(),
            expected_world: pins.world.clone(),
            scope_id: "public".into(),
            read_private_key_hex: "03".repeat(32),
            timeout: Duration::from_secs(3),
            max_response_bytes: 1024 * 1024,
        })
        .unwrap()
    };
    let key = keys.join("node-keypair.toml");
    let (process, ready) = spawn(&world, &key);
    let client = reader_for_ready(&ready);
    client.describe().expect("actual signed world service read");
    let mut duplicate = Running(
        local_command(&world, &key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    assert_eq!(
        wait_exit(&mut duplicate.0, PROCESS_START_TIMEOUT).code(),
        Some(75)
    );
    client
        .describe()
        .expect("second writer did not disturb original world");
    #[cfg(feature = "test_tier_required")]
    {
        let sidecar_config = oasis7_simulator::WorldConfig::default();
        let sidecar_init = oasis7_simulator::WorldInitConfig::from_scenario(
            oasis7_simulator::WorldScenario::Minimal,
            &sidecar_config,
        );
        let (sidecar_kernel, _) =
            oasis7_runtime_world_host::simulator_archive::kernel_host::initialize_kernel(
                sidecar_config,
                sidecar_init,
            )
            .unwrap();
        sidecar_kernel
            .save_to_dir(world.join("generated-scenario-world"))
            .unwrap();
        // Same native archive fixture marker as runtime_host's canonical loader test.
        std::fs::write(world.join("world-generation-provenance.json"), "{}").unwrap();
        // A second reader and supervised session worker must authenticate
        // through the live World Service without opening the writer's directory.
        reader_for_ready(&ready)
            .describe()
            .expect("concurrent signed observer read");
        let endpoint = ready["endpoint"].as_str().unwrap();
        if let Some(viewer_bin) = shipped_session_worker_binary() {
            let (gateway, address) = start_connected_gateway(
                &viewer_bin,
                endpoint,
                &pins.service_public_key,
                &pins.world.world_id,
                &pins.world.genesis_digest,
            );
            assert_eq!(gateway_hello(&address, &gateway), "local-process");
            client
                .describe()
                .expect("connected gateway leaves the live local world readable");
            orderly_stop(gateway);
        } else {
            let observer =
                RemoteWorldServiceReader::<WorldReadProjectionV1>::new(WorldServiceClientConfig {
                    formal_read_trust: None,
                    endpoint: endpoint.into(),
                    trusted_service_public_key: pins.service_public_key.clone(),
                    expected_world: pins.world.clone(),
                    scope_id: "public".into(),
                    read_private_key_hex: "04".repeat(32),
                    timeout: Duration::from_secs(3),
                    max_response_bytes: 1024 * 1024,
                })
                .unwrap();
            let view = observer
                .read_view(oasis7_client_api::world_service::ReadWorldViewRequest {
                    contract_version: 1,
                    world: pins.world.clone(),
                    scope_id: "public".into(),
                    observation_nonce: None,
                    formal_anchor: None,
                    min_commit: None,
                    fixed_commit: None,
                    deadline_unix_ms: None,
                })
                .expect("second authenticated observer reads live WorldService view");
            assert_eq!(view.version().commit.world, pins.world);
            client
                .describe()
                .expect("second observer read leaves the live local world readable");
        }
    }
    orderly_stop(process);
    #[cfg(feature = "test_tier_required")]
    {
        let (ungraceful, ungraceful_ready) = spawn(&world, &key);
        reader_for_ready(&ungraceful_ready)
            .describe()
            .expect("reopened local world serves signed reads");
        let mut rejected = Running(
            local_command(&world, &key)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        );
        assert_eq!(
            wait_exit(&mut rejected.0, PROCESS_START_TIMEOUT).code(),
            Some(75)
        );
        reader_for_ready(&ungraceful_ready)
            .describe()
            .expect("rejected duplicate writer leaves active local world readable");
        drop(ungraceful); // Kill/wait exercises recovery of the real process-owned guard.
    }
    let (resumed, after) = spawn(&world, &key);
    reader_for_ready(&after)
        .describe()
        .expect("reopened process serves an actual signed read for the original world");
    orderly_stop(resumed);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "test_tier_required")]
fn shipped_session_worker_binary() -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(std::env::var_os("PRE2_VIEWER_BINARY")?);
    (path.file_stem() == Some(std::ffi::OsStr::new("oasis7_session_worker")) && path.is_file())
        .then_some(path)
}

#[cfg(feature = "test_tier_required")]
fn start_connected_gateway(
    viewer_bin: &Path,
    endpoint: &str,
    service_public_key: &str,
    world_id: &str,
    genesis_digest: &str,
) -> (Running, String) {
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reservation.local_addr().unwrap().to_string();
    drop(reservation);
    let mut command = Command::new(viewer_bin);
    command.args(gateway_args(&address));
    for (name, _) in std::env::vars_os() {
        if name
            .as_encoded_bytes()
            .starts_with(b"OASIS7_WORLD_SERVICE_")
        {
            command.env_remove(name);
        }
    }
    command
        .env("OASIS7_WORLD_SERVICE_ENDPOINT", endpoint)
        .env("OASIS7_WORLD_SERVICE_PUBLIC_KEY", service_public_key)
        .env("OASIS7_WORLD_SERVICE_WORLD_ID", world_id)
        .env("OASIS7_WORLD_SERVICE_GENESIS_DIGEST", genesis_digest)
        .env("OASIS7_WORLD_SERVICE_SCOPE", "public")
        .env("OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY", "03".repeat(32));
    use std::io::Write;
    let mut process = Running(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    process
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"OASIS7_SESSION_V1\n")
        .unwrap();
    (process, address)
}
#[cfg(feature = "test_tier_required")]
fn gateway_hello(address: &str, _holder: &Running) -> Value {
    use std::io::Write;
    let deadline = std::time::Instant::now() + PROCESS_START_TIMEOUT;
    let mut stream = loop {
        if let Ok(stream) = std::net::TcpStream::connect(address) {
            break stream;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "bounded connected gateway listener readiness"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let request = oasis7_client_api::viewer_protocol::ViewerRequest::HelloV2 {
        client: "connected-gateway-process-test".into(),
        version: oasis7_client_api::viewer_protocol::VIEWER_PROTOCOL_VERSION,
        capabilities: Vec::new(),
    };
    writeln!(stream, "{}", serde_json::to_string(&request).unwrap()).unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["type"], "hello_ack");
    assert_eq!(reply["control_profile"], "live");
    reply["world_id"].clone()
}

#[cfg(feature = "test_tier_required")]
fn gateway_args(address: &str) -> Vec<String> {
    [
        "--supervised",
        "--bind",
        address,
        "--no-web-bind",
        "--no-llm",
        "--no-auto-play",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[test]
fn local_server_refuses_removed_viewer_profile() {
    let status = Command::new(env!("CARGO_BIN_EXE_oasis7_local_server"))
        .args(["--profile=viewer", "--help"])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(64));
}

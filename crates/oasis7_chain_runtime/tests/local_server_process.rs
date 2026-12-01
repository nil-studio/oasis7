//! Actual local service process, persisted world and authenticated client seam.
#![cfg(all(unix, feature = "node-libp2p"))]
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn spawn(root: &Path, key: &Path) -> (Running, Value) {
    let mut process = Running(
        Command::new(env!("CARGO_BIN_EXE_oasis7_local_server"))
            .args(["--profile=local", "--world-dir"])
            .arg(root)
            .args([
                "--world-id",
                "local-process",
                "--node-id",
                "local-process",
                "--node-config",
            ])
            .arg(key)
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
        .recv_timeout(Duration::from_secs(30))
        .expect("bounded ready frame")
        .unwrap();
    let frame = serde_json::from_str(&line).expect("first stdout line must be JSON ready frame");
    (process, frame)
}
fn wait_exit(process: &mut Child, timeout: Duration) -> std::process::ExitStatus {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(status) = process.try_wait().unwrap() {
            return status;
        }
        assert!(std::time::Instant::now() < deadline, "bounded child exit");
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
    oasis7_chain_runtime::run_cli(vec![
        "provision-identity".into(),
        "--config-dir".into(),
        keys.display().to_string(),
        "--node-id".into(),
        "local-process".into(),
    ])
    .unwrap();
    let world = root.join("preview");
    oasis7_chain_runtime::run_cli(vec![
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
    ])
    .unwrap();
    let key = keys.join("node-keypair.toml");
    let (process, ready) = spawn(&world, &key);
    assert_eq!(ready["type"], "LocalServerReadyFrame");
    let endpoint = ready["endpoint"].as_str().unwrap();
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    let config = oasis7_game_client::remote_world_service::WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: endpoint.into(),
        trusted_service_public_key: ready["service_public_key"].as_str().unwrap().into(),
        expected_world: serde_json::from_value(ready["world"].clone()).unwrap(),
        scope_id: "public".into(),
        read_private_key_hex: "03".repeat(32),
        timeout: Duration::from_secs(3),
        max_response_bytes: 1024 * 1024,
    };
    let client = oasis7_game_client::remote_world_service::RemoteWorldServiceReader::<
        oasis7_game_client::read_projection::WorldReadProjectionV1,
    >::new(config)
    .unwrap();
    client.describe().expect("actual signed world service read");
    let mut duplicate = Running(
        Command::new(env!("CARGO_BIN_EXE_oasis7_local_server"))
            .arg("--world-dir")
            .arg(&world)
            .args([
                "--world-id",
                "local-process",
                "--node-id",
                "local-process",
                "--node-config",
            ])
            .arg(&key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    assert_eq!(
        wait_exit(&mut duplicate.0, Duration::from_secs(5)).code(),
        Some(75)
    );
    client
        .describe()
        .expect("second writer did not disturb original world");
    orderly_stop(process);
    let (resumed, after) = spawn(&world, &key);
    assert_eq!(after["world"], ready["world"]);
    orderly_stop(resumed);
    std::fs::remove_dir_all(root).unwrap();
}

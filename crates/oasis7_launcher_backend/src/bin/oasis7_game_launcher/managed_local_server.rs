//! Launcher ownership of an isolated local writer and its verified origin.
use oasis7_client_api::world_service::WorldIdentity;
use serde::Deserialize;
use std::{
    fmt,
    io::{BufRead, BufReader, Read},
    net::SocketAddr,
    path::Path,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const READY_FRAME_LIMIT: usize = 4096;
const FAILED_START_GRACE: Duration = Duration::from_millis(100);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);
const WRITER_CONFLICT: i32 = 75;
const VIEWER_CREDENTIALS: &[&str] = &[
    "OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY",
    "OASIS7_WORLD_SERVICE_AGENT_PRIVATE_KEY",
    "OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY",
    "OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY",
    "OASIS7_HOSTED_STRONG_AUTH_PRIVATE_KEY",
    "OASIS7_HOSTED_IDENTITY_SESSION_KEY",
    "OASIS7_HOSTED_IDENTITY_EMAIL_KEY",
    "OASIS7_HOSTED_LOGIN_SMTP_PASSWORD",
    "OASIS7_HOSTED_ACCOUNT_TABLESTORE_AK_SECRET",
    "OASIS7_HOSTED_ACCOUNT_TABLESTORE_STS_TOKEN",
    "OASIS7_CUSTODY_NATIVE_ADAPTER_SECRET",
    "OASIS7_CUSTODY_REVOCATION_ACK_SECRET",
    "OASIS7_CUSTODY_REVOCATION_POLL_SECRET",
];

pub(super) struct ManagedLocalOrigin {
    pub endpoint: String,
    pub world: WorldIdentity,
    pub service_public_key: [u8; 32],
}

/// Independently verified launcher configuration, never derived from child stdout.
/// The caller obtains these values before spawning, for example from a
/// verified local preview provisioning receipt.
// dark: #8603
pub(super) struct ManagedLocalPin {
    world: WorldIdentity,
    service_public_key: ed25519_dalek::VerifyingKey,
}

impl ManagedLocalPin {
    pub(super) fn new(
        world: WorldIdentity,
        service_public_key: ed25519_dalek::VerifyingKey,
    ) -> Result<Self, String> {
        world.validate().map_err(|e| e.to_string())?;
        if service_public_key.is_weak() {
            return Err("local service verification key invalid".into());
        }
        Ok(Self {
            world,
            service_public_key,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ManagedLocalError {
    WriterBusy,
    Startup(String),
}

impl fmt::Display for ManagedLocalError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WriterBusy => output.write_str("local world is open in another writer"),
            Self::Startup(message) => output.write_str(message),
        }
    }
}

pub(super) struct ManagedLocalServer {
    child: Child,
    parent_pipe: Option<ChildStdin>,
    pub origin: ManagedLocalOrigin,
}

impl ManagedLocalServer {
    pub(super) fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    pub(super) fn spawn(
        binary: &Path,
        world_dir: &Path,
        pin: &ManagedLocalPin,
        node_id: &str,
        node_config: &Path,
        timeout: Duration,
    ) -> Result<Self, ManagedLocalError> {
        Self::spawn_with_grace(
            binary,
            world_dir,
            pin,
            node_id,
            node_config,
            timeout,
            FAILED_START_GRACE,
        )
    }

    fn spawn_with_grace(
        binary: &Path,
        world_dir: &Path,
        pin: &ManagedLocalPin,
        node_id: &str,
        node_config: &Path,
        timeout: Duration,
        failed_start_grace: Duration,
    ) -> Result<Self, ManagedLocalError> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| ManagedLocalError::Startup("local ready timeout out of range".into()))?;
        let mut child = writer_command(binary, world_dir, pin, node_id, node_config)
            .spawn()
            .map_err(|e| ManagedLocalError::Startup(format!("start local service: {e}")))?;
        let parent_pipe = child.stdin.take();
        let ready = (|| {
            if parent_pipe.is_none() {
                return Err("local service stdin unavailable".into());
            }
            let output = child
                .stdout
                .take()
                .ok_or("local service stdout unavailable")?;
            let (tx, rx) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .spawn(move || {
                    let mut reader = BufReader::new(output);
                    let _ = tx.send(read_ready(&mut reader));
                    let _ = std::io::copy(&mut reader, &mut std::io::sink());
                })
                .map_err(|e| format!("start local ready receiver: {e}"))?;
            let frame = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|e| format!("local ready handshake: {e}"))??;
            let origin = validate_ready(frame, pin)?;
            if Instant::now() >= deadline {
                return Err("local ready handshake deadline elapsed".into());
            }
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!("local service exited during startup: {status}"));
            }
            Ok(origin)
        })();
        match ready {
            Ok(origin) => Ok(Self {
                child,
                parent_pipe,
                origin,
            }),
            Err(error) => {
                drop(parent_pipe);
                match reap(&mut child, failed_start_grace).and_then(|status| status.code()) {
                    Some(WRITER_CONFLICT) => Err(ManagedLocalError::WriterBusy),
                    _ => Err(ManagedLocalError::Startup(error)),
                }
            }
        }
    }
}

fn writer_command(
    binary: &Path,
    world_dir: &Path,
    pin: &ManagedLocalPin,
    node_id: &str,
    node_config: &Path,
) -> Command {
    let mut command = Command::new(binary);
    command
        .arg("--world-dir")
        .arg(world_dir)
        .arg("--world-id")
        .arg(&pin.world.world_id)
        .arg("--node-id")
        .arg(node_id)
        .arg("--node-config")
        .arg(node_config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    for name in VIEWER_CREDENTIALS {
        command.env_remove(name);
    }
    command
}

#[derive(Deserialize)]
enum LocalReadyKind {
    LocalServerReadyFrame,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalReadyFrame {
    #[serde(rename = "type")]
    _kind: LocalReadyKind,
    endpoint: String,
    world_id: String,
    world: WorldIdentity,
    service_public_key: String,
}

fn read_ready(reader: &mut impl BufRead) -> Result<LocalReadyFrame, String> {
    let mut line = Vec::new();
    reader
        .take((READY_FRAME_LIMIT + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(|e| e.to_string())?;
    if line.len() > READY_FRAME_LIMIT || !line.ends_with(b"\n") {
        return Err("invalid local ready frame length".into());
    }
    serde_json::from_slice(&line).map_err(|_| "invalid local ready frame".into())
}

fn validate_ready(
    frame: LocalReadyFrame,
    pin: &ManagedLocalPin,
) -> Result<ManagedLocalOrigin, String> {
    if frame.world_id != pin.world.world_id || frame.world != pin.world {
        return Err("local ready world identity mismatch".into());
    }
    frame.world.validate().map_err(|e| e.to_string())?;
    let address: SocketAddr = frame
        .endpoint
        .strip_prefix("http://")
        .ok_or("local endpoint scheme invalid")?
        .parse()
        .map_err(|_| "local endpoint address invalid")?;
    if address.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) || address.port() == 0 {
        return Err("local endpoint must bind 127.0.0.1 on a nonzero port".into());
    }
    if frame.endpoint != format!("http://{address}") {
        return Err("local endpoint must use its canonical loopback origin".into());
    }
    let encoded_key = frame.service_public_key.as_bytes();
    let mut service_public_key = [0; 32];
    if encoded_key.len() != 64
        || !encoded_key
            .iter()
            .all(|&byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || hex::decode_to_slice(encoded_key, &mut service_public_key).is_err()
    {
        return Err("local service key encoding invalid".into());
    }
    let key = ed25519_dalek::VerifyingKey::from_bytes(&service_public_key)
        .map_err(|_| "local service verification key invalid")?;
    if key.is_weak() {
        return Err("local service verification key invalid".into());
    }
    if key != pin.service_public_key {
        return Err("local ready service key mismatch".into());
    }
    Ok(ManagedLocalOrigin {
        endpoint: frame.endpoint,
        world: frame.world,
        service_public_key,
    })
}

fn reap(child: &mut Child, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(10)),
            ),
            _ => break,
        }
    }
    let _ = child.kill();
    child.wait().ok()
}

impl Drop for ManagedLocalServer {
    fn drop(&mut self) {
        drop(self.parent_pipe.take());
        let _ = reap(&mut self.child, SHUTDOWN_GRACE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn service_key() -> [u8; 32] {
        ed25519_dalek::SigningKey::from_bytes(&[7; 32])
            .verifying_key()
            .to_bytes()
    }

    pub(super) fn pin(world: &str) -> ManagedLocalPin {
        ManagedLocalPin::new(
            WorldIdentity {
                world_id: world.into(),
                genesis_digest: "genesis-digest".into(),
            },
            ed25519_dalek::VerifyingKey::from_bytes(&service_key()).unwrap(),
        )
        .unwrap()
    }

    pub(super) fn frame(endpoint: &str, world: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "LocalServerReadyFrame",
            "endpoint": endpoint,
            "world_id": world,
            "world": { "world_id": world, "genesis_digest": "genesis-digest" },
            "service_public_key": hex::encode(service_key()),
        })
    }

    fn validate(frame: serde_json::Value) -> Result<ManagedLocalOrigin, String> {
        let line = format!("{frame}\n");
        validate_ready(read_ready(&mut line.as_bytes())?, &pin("world"))
    }

    #[test]
    fn handshake_rejects_remote_endpoints_and_wrong_world() {
        let valid = frame("http://127.0.0.1:1234", "world");
        let origin = validate(valid.clone()).unwrap();
        assert_eq!(origin.endpoint, "http://127.0.0.1:1234");
        assert_eq!(origin.world.world_id, "world");
        assert_eq!(origin.world.genesis_digest, "genesis-digest");
        assert_eq!(origin.service_public_key, service_key());
        for endpoint in [
            "http://0.0.0.0:1234",
            "http://127.0.0.2:1234",
            "http://127.0.0.1:0",
            "http://127.0.0.1:01234",
            "http://127.0.0.1:1234/",
            "https://127.0.0.1:1234",
        ] {
            assert!(validate(frame(endpoint, "world")).is_err());
        }
        assert!(validate(frame("http://127.0.0.1:1234", "other")).is_err());
        for (field, value) in [
            (
                "world",
                serde_json::json!({ "world_id": "other", "genesis_digest": "genesis" }),
            ),
            (
                "world",
                serde_json::json!({ "world_id": "world", "genesis_digest": "" }),
            ),
            (
                "world",
                serde_json::json!({ "world_id": "world", "genesis_digest": "other-genesis" }),
            ),
            ("service_public_key", serde_json::json!("a1".repeat(31))),
            ("service_public_key", serde_json::json!("A1".repeat(32))),
            ("service_public_key", serde_json::json!("00".repeat(32))),
            (
                "service_public_key",
                serde_json::json!(hex::encode(
                    ed25519_dalek::SigningKey::from_bytes(&[8; 32])
                        .verifying_key()
                        .to_bytes()
                )),
            ),
        ] {
            let mut bad = valid.clone();
            bad[field] = value;
            assert!(validate(bad).is_err());
        }
    }

    #[test]
    fn ready_frame_is_closed_and_requires_bounded_complete_line() {
        let valid = frame("http://127.0.0.1:1234", "world");
        let mut extra = valid.clone();
        extra["extra"] = serde_json::json!(true);
        assert!(validate(extra).is_err());
        let duplicate = format!("{{\"world_id\":\"world\",{}\n", &valid.to_string()[1..]);
        assert!(read_ready(&mut duplicate.as_bytes()).is_err());

        let mut line = valid.to_string().into_bytes();
        assert!(read_ready(&mut line.as_slice()).is_err());
        line.resize(READY_FRAME_LIMIT - 1, b' ');
        line.push(b'\n');
        assert!(read_ready(&mut line.as_slice()).is_ok());
        line.insert(READY_FRAME_LIMIT - 1, b' ');
        assert!(read_ready(&mut line.as_slice()).is_err());
    }

    #[test]
    fn writer_command_removes_viewer_credentials_without_overriding_node_configuration() {
        let command = writer_command(
            Path::new("local-server"),
            Path::new("world-dir"),
            &pin("world"),
            "node",
            Path::new("private-node.toml"),
        );
        let stripped: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        for key in [
            "OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY",
            "OASIS7_WORLD_SERVICE_AGENT_PRIVATE_KEY",
            "OASIS7_HOSTED_IDENTITY_SESSION_KEY",
            "OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY",
            "OASIS7_CUSTODY_NATIVE_ADAPTER_SECRET",
        ] {
            assert_eq!(stripped.get(std::ffi::OsStr::new(key)), Some(&None));
        }
        assert_eq!(stripped.len(), VIEWER_CREDENTIALS.len());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--world-dir",
                "world-dir",
                "--world-id",
                "world",
                "--node-id",
                "node",
                "--node-config",
                "private-node.toml",
            ]
            .map(std::ffi::OsStr::new)
        );
    }

    #[test]
    fn unrepresentable_startup_timeout_is_rejected_before_spawning() {
        assert!(matches!(
            ManagedLocalServer::spawn(
                Path::new("must-not-spawn"),
                Path::new("world-dir"),
                &pin("world"),
                "node",
                Path::new("private-node.toml"),
                Duration::MAX,
            ),
            Err(ManagedLocalError::Startup(message)) if message == "local ready timeout out of range"
        ));
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn managed_child_exits_on_parent_pipe_close_and_timeout_is_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "oasis7-local-manager-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let binary = root.join("child");
        let expected = super::tests::pin("w");
        let ready = super::tests::frame("http://127.0.0.1:9000", "w");
        // Open the marker before announcing readiness. Only EOF writes its contents.
        std::fs::write(
            &binary,
            format!(
                r#"#!/bin/sh
exec 3> "$2/closed" || exit 1
printf '%s\n' '{ready}'
while IFS= read -r line; do :; done
printf closed >&3
"#,
            ),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut child = ManagedLocalServer::spawn(
            &binary,
            &root,
            &expected,
            "node",
            &root.join("node.toml"),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(child.origin.endpoint, "http://127.0.0.1:9000");
        assert_eq!(child.origin.world.world_id, "w");
        assert_eq!(child.origin.service_public_key, super::tests::service_key());
        assert!(child.child_mut().try_wait().unwrap().is_none());
        drop(child);
        assert_eq!(std::fs::read(root.join("closed")).unwrap(), b"closed");
        let same_name_other_genesis = ManagedLocalPin::new(
            WorldIdentity {
                world_id: "w".into(),
                genesis_digest: "another-genesis".into(),
            },
            ed25519_dalek::VerifyingKey::from_bytes(&super::tests::service_key()).unwrap(),
        )
        .unwrap();
        let same_world_other_key = ManagedLocalPin::new(
            expected.world.clone(),
            ed25519_dalek::SigningKey::from_bytes(&[8; 32]).verifying_key(),
        )
        .unwrap();
        // The same child sends the same valid frame. Only the independent pin
        // changes, and a refused child must still see EOF and be reaped.
        for (pin, reason) in [
            (
                &same_name_other_genesis,
                "local ready world identity mismatch",
            ),
            (&same_world_other_key, "local ready service key mismatch"),
        ] {
            std::fs::remove_file(root.join("closed")).unwrap();
            assert!(matches!(
                // Give the shell time to observe EOF under load. The separate
                // timeout case below still exercises the production grace.
                ManagedLocalServer::spawn_with_grace(
                    &binary,
                    &root,
                    pin,
                    "node",
                    &root.join("node.toml"),
                    Duration::from_secs(2),
                    SHUTDOWN_GRACE,
                ),
                Err(ManagedLocalError::Startup(message)) if message == reason
            ));
            assert_eq!(std::fs::read(root.join("closed")).unwrap(), b"closed");
        }
        // A writer that neither announces readiness nor responds to EOF must
        // still be killed and reaped after the startup deadline.
        std::fs::write(&binary, "#!/bin/sh\nwhile :; do :; done\n").unwrap();
        let start = std::time::Instant::now();
        assert!(
            ManagedLocalServer::spawn(
                &binary,
                &root,
                &expected,
                "node",
                &root.join("node.toml"),
                Duration::from_millis(50)
            )
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        std::fs::write(&binary, "#!/bin/sh\nexit 75\n").unwrap();
        assert!(matches!(
            ManagedLocalServer::spawn(
                &binary,
                &root,
                &expected,
                "node",
                &root.join("node.toml"),
                Duration::from_secs(2)
            ),
            Err(ManagedLocalError::WriterBusy),
        ));
        std::fs::remove_dir_all(root).unwrap();
    }
}

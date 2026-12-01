//! Managed local service adapter. The existing launcher path remains the default.
use std::{
    io::{BufRead, BufReader, Read},
    net::SocketAddr,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

pub(super) struct ManagedLocalServer {
    child: Child,
    parent_pipe: Option<ChildStdin>,
    pub endpoint: String,
}

impl ManagedLocalServer {
    pub(super) fn spawn(
        binary: &Path,
        world_dir: &Path,
        world_id: &str,
        node_id: &str,
        node_config: &Path,
        timeout: Duration,
    ) -> Result<Self, String> {
        let mut child = Command::new(binary)
            .arg("--world-dir")
            .arg(world_dir)
            .arg("--world-id")
            .arg(world_id)
            .arg("--node-id")
            .arg(node_id)
            .arg("--node-config")
            .arg(node_config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("start local service: {e}"))?;
        let parent_pipe = child.stdin.take();
        let output = child
            .stdout
            .take()
            .ok_or("local service stdout unavailable")?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let mut reader = BufReader::new(output);
            let result = reader
                .by_ref()
                .take(4097)
                .read_line(&mut line)
                .map_err(|e| e.to_string())
                .and_then(|_| {
                    if line.len() > 4096 || !line.ends_with('\n') {
                        return Err("invalid local ready frame length".into());
                    }
                    serde_json::from_str::<serde_json::Value>(&line).map_err(|e| e.to_string())
                });
            let _ = tx.send(result);
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        });
        let ready = rx
            .recv_timeout(timeout)
            .map_err(|e| format!("local ready handshake: {e}"))
            .and_then(|r| r)
            .and_then(|frame| validate_ready(&frame, world_id));
        match ready {
            Ok(endpoint) => Ok(Self {
                child,
                parent_pipe,
                endpoint,
            }),
            Err(error) => {
                drop(parent_pipe);
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }
}

fn validate_ready(frame: &serde_json::Value, world_id: &str) -> Result<String, String> {
    if frame["type"] != "LocalServerReadyFrame" || frame["world_id"] != world_id {
        return Err("local ready identity mismatch".into());
    }
    let endpoint = frame["endpoint"].as_str().ok_or("local endpoint missing")?;
    let address: SocketAddr = endpoint
        .strip_prefix("http://")
        .ok_or("local endpoint scheme invalid")?
        .parse()
        .map_err(|_| "local endpoint address invalid")?;
    if address.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) || address.port() == 0 {
        return Err("local endpoint must bind 127.0.0.1 on a nonzero port".into());
    }
    Ok(endpoint.to_owned())
}

impl Drop for ManagedLocalServer {
    fn drop(&mut self) {
        drop(self.parent_pipe.take());
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                _ if std::time::Instant::now() >= deadline => break,
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handshake_rejects_remote_endpoints_and_wrong_world() {
        let frame = |endpoint, id| serde_json::json!({"type":"LocalServerReadyFrame", "endpoint":endpoint, "world_id":id});
        assert!(validate_ready(&frame("http://127.0.0.1:1234", "world"), "world").is_ok());
        for endpoint in [
            "http://0.0.0.0:1234",
            "http://127.0.0.2:1234",
            "http://127.0.0.1:0",
            "https://127.0.0.1:1234",
        ] {
            assert!(validate_ready(&frame(endpoint, "world"), "world").is_err());
        }
        assert!(validate_ready(&frame("http://127.0.0.1:1234", "other"), "world").is_err());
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
        std::fs::write(&binary, "#!/bin/sh\nprintf '%s\\n' '{\"type\":\"LocalServerReadyFrame\",\"endpoint\":\"http://127.0.0.1:9000\",\"world_id\":\"w\"}'\nwhile IFS= read -r line; do :; done\nprintf closed > \"$2/closed\"\n").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let child = ManagedLocalServer::spawn(
            &binary,
            &root,
            "w",
            "node",
            &root.join("node.toml"),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(child.endpoint, "http://127.0.0.1:9000");
        drop(child);
        assert_eq!(std::fs::read(root.join("closed")).unwrap(), b"closed");
        std::fs::write(&binary, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n").unwrap();
        let start = std::time::Instant::now();
        assert!(
            ManagedLocalServer::spawn(
                &binary,
                &root,
                "w",
                "node",
                &root.join("node.toml"),
                Duration::from_millis(50)
            )
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        std::fs::remove_dir_all(root).unwrap();
    }
}

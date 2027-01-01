use super::*;

#[cfg(unix)]
pub(super) struct EndpointChild(pub(super) std::process::Child);
#[cfg(unix)]
impl std::ops::Deref for EndpointChild {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
#[cfg(unix)]
impl std::ops::DerefMut for EndpointChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
#[cfg(unix)]
impl Drop for EndpointChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(unix)]
const ENDPOINT_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(unix)]
fn terminate_child(
    child: &mut EndpointChild,
) -> (
    std::io::Result<()>,
    std::io::Result<std::process::ExitStatus>,
) {
    (child.kill(), child.wait())
}

#[cfg(unix)]
pub(super) fn read_endpoint_ready_address(
    child: &mut EndpointChild,
) -> Result<std::net::SocketAddr, String> {
    use std::io::BufRead;
    use std::sync::mpsc::{self, RecvTimeoutError};

    let Some(stdout) = child.stdout.take() else {
        let (kill, status) = terminate_child(child);
        return Err(format!(
            "endpoint child stdout was not piped; kill={kill:?}; exit={status:?}"
        ));
    };
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let reader = match std::thread::Builder::new()
        .name("formal-endpoint-ready-reader".into())
        .spawn(move || {
            let mut line = String::new();
            let result = match std::io::BufReader::new(stdout).read_line(&mut line) {
                Ok(bytes) => Ok((bytes, line)),
                Err(error) => Err(format!("{error}; partial stdout={line:?}")),
            };
            let _ = ready_tx.send(result);
        }) {
        Ok(reader) => reader,
        Err(error) => {
            let (kill, status) = terminate_child(child);
            return Err(format!(
                "could not start endpoint readiness reader: {error}; kill={kill:?}; exit={status:?}"
            ));
        }
    };

    let (bytes, line) = match ready_rx.recv_timeout(ENDPOINT_READY_TIMEOUT) {
        Ok(Ok((bytes, line))) if bytes > 0 => (bytes, line),
        Ok(Ok((_, line))) => {
            let (kill, status) = terminate_child(child);
            let _ = reader.join();
            return Err(format!(
                "endpoint child closed stdout before readiness; output={line:?}; kill={kill:?}; exit={status:?}"
            ));
        }
        Ok(Err(error)) => {
            let (kill, status) = terminate_child(child);
            let _ = reader.join();
            return Err(format!(
                "could not read endpoint readiness line: {error}; kill={kill:?}; exit={status:?}"
            ));
        }
        Err(RecvTimeoutError::Timeout) => {
            let (kill, status) = terminate_child(child);
            let partial = ready_rx.recv_timeout(std::time::Duration::from_secs(1));
            let (diagnostic, reader_finished) = match partial {
                Ok(Ok((_, line))) => (format!("stdout={line:?}"), true),
                Ok(Err(error)) => (format!("stdout read error={error}"), true),
                Err(RecvTimeoutError::Timeout) => (
                    "stdout reader did not finish after child termination".into(),
                    false,
                ),
                Err(RecvTimeoutError::Disconnected) => (
                    "stdout reader disconnected after child termination".into(),
                    true,
                ),
            };
            if reader_finished {
                let _ = reader.join();
            }
            return Err(format!(
                "endpoint readiness timed out after {:?}; kill={kill:?}; exit={status:?}; {diagnostic}",
                ENDPOINT_READY_TIMEOUT
            ));
        }
        Err(RecvTimeoutError::Disconnected) => {
            let (kill, status) = terminate_child(child);
            let reader_failed = reader.join().err().is_some();
            return Err(format!(
                "endpoint readiness reader disconnected (panicked={reader_failed}); kill={kill:?}; exit={status:?}"
            ));
        }
    };
    if reader.join().err().is_some() {
        let (kill, status) = terminate_child(child);
        return Err(format!(
            "endpoint readiness reader panicked; output={line:?}; kill={kill:?}; exit={status:?}"
        ));
    }
    if !line.ends_with('\n') {
        let (kill, status) = terminate_child(child);
        return Err(format!(
            "endpoint readiness output was not newline terminated (bytes={bytes}); output={line:?}; kill={kill:?}; exit={status:?}"
        ));
    }
    let address: Result<std::net::SocketAddr, String> = line
        .trim()
        .strip_prefix("formal_endpoint_listening=")
        .ok_or_else(|| format!("unexpected endpoint readiness output: {line:?}"))
        .and_then(|address| {
            address
                .parse()
                .map_err(|error| format!("invalid endpoint readiness address in {line:?}: {error}"))
        });
    match address {
        Ok(address) => Ok(address),
        Err(error) => {
            let (kill, status) = terminate_child(child);
            Err(format!("{error}; kill={kill:?}; exit={status:?}"))
        }
    }
}

#[test]
#[ignore = "requires real endpoint binary path in OASIS7_FORMAL_ENDPOINT_TEST_BIN; simulated oracle only"]
#[cfg(unix)]
fn formal_endpoint_child_process_dual_qualification_sigkill_reopen_original() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::process::{Command, Stdio};
    let binary = std::env::var_os("OASIS7_FORMAL_ENDPOINT_TEST_BIN")
        .expect("explicit built endpoint executable");
    let (fixture, _) =
        crate::controlled_authority::formal::endpoint::tests::business_tests::fixture();
    let primary_oracle = Oracle::start(&fixture, EndpointRole::Primary);
    let replica_oracle = Oracle::start(&fixture, EndpointRole::Replica);
    let credential = fixture.path.join("oracle-auth");
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&credential)
        .unwrap();
    file.write_all(hex::encode([17u8; 32]).as_bytes()).unwrap();
    drop(file);
    let body = fixture.authority.initial_body().cloned().unwrap();
    let certificate = SignedInitialActivationV1 {
        signature_hex: signed(initial_activation_signing_bytes(&body).unwrap(), 9),
        body,
    };
    let trust = InitialActivationTrustV1 {
        issuer_public_key: public(9),
        world: fixture.authority.definition().world.clone(),
        initial_state_root: certificate.body.initial_state_root.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: fixture.authority.policy().digest().unwrap(),
    };
    let mut configs = Vec::new();
    for (role, dir, oracle) in [
        (EndpointRole::Primary, &fixture.pdir, &primary_oracle),
        (EndpointRole::Replica, &fixture.rdir, &replica_oracle),
    ] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        let config = fixture.path.join(format!("{role:?}.json"));
        fs::write(&config,serde_json::to_vec(&serde_json::json!({"schema_version":2,"initial_trust":trust,"initial_certificate":certificate,"initial_qualified":null,"role":role,"data_dir":dir,"oracle_authentication_key_file":credential,"oracle_address":oracle.address,"listen":"127.0.0.1:0","timeout_ms":3000})).unwrap()).unwrap();
        configs.push(config);
    }
    let start = |config: &Path| {
        let child = Command::new(&binary)
            .arg("--config")
            .arg(config)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut child = EndpointChild(child);
        let address = read_endpoint_ready_address(&mut child)
            .unwrap_or_else(|error| panic!("strict endpoint readiness failed: {error}"));
        (child, address)
    };
    let (mut pchild, paddr) = start(&configs[0]);
    let (mut rchild, raddr) = start(&configs[1]);
    let remote = |address, role| {
        crate::controlled_authority::formal::transport::RemoteFormalEndpoint::new(
            address,
            Duration::from_secs(15),
            fixture.authority.clone(),
            role,
            key(4),
            fixture.authority.definition().world.genesis_head().unwrap(),
        )
        .unwrap()
    };
    let mut coordinator = FormalCoordinator::new(
        remote(paddr, EndpointRole::Primary),
        remote(raddr, EndpointRole::Replica),
        fixture.authority.clone(),
        fixture.authority.clone(),
        None,
        None,
    )
    .unwrap();
    let original = coordinator.submit(fixture.initial.clone()).unwrap();
    drop(coordinator);
    pchild.kill().unwrap();
    pchild.wait().unwrap();
    rchild.kill().unwrap();
    rchild.wait().unwrap();
    let (mut pchild, paddr) = start(&configs[0]);
    let (mut rchild, raddr) = start(&configs[1]);
    let parent = verify_formal_qualified(&original, &fixture.authority, None, None).unwrap();
    let mut coordinator = FormalCoordinator::new(
        remote(paddr, EndpointRole::Primary),
        remote(raddr, EndpointRole::Replica),
        fixture.authority.clone(),
        fixture.authority.clone(),
        None,
        Some(parent),
    )
    .unwrap();
    assert_eq!(
        coordinator.submit(fixture.initial.clone()).unwrap(),
        original
    );
    drop(coordinator);
    pchild.kill().unwrap();
    pchild.wait().unwrap();
    rchild.kill().unwrap();
    rchild.wait().unwrap();
    drop(primary_oracle);
    drop(replica_oracle);
    let failed_fixture = Fixture::new();
    let weak_oracle = Oracle::start_with_custody(&failed_fixture, EndpointRole::Primary, false);
    fs::set_permissions(&failed_fixture.pdir, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config: serde_json::Value =
        serde_json::from_slice(&fs::read(&configs[0]).unwrap()).unwrap();
    let weak_body = failed_fixture.authority.initial_body().cloned().unwrap();
    let weak_certificate = SignedInitialActivationV1 {
        signature_hex: signed(initial_activation_signing_bytes(&weak_body).unwrap(), 9),
        body: weak_body,
    };
    let weak_trust = InitialActivationTrustV1 {
        issuer_public_key: public(9),
        world: failed_fixture.authority.definition().world.clone(),
        initial_state_root: weak_certificate.body.initial_state_root.clone(),
        governing_manifest_digest: weak_certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: failed_fixture.authority.policy().digest().unwrap(),
    };
    config["initial_certificate"] = serde_json::to_value(weak_certificate).unwrap();
    config["initial_trust"] = serde_json::to_value(weak_trust).unwrap();
    config["data_dir"] = serde_json::to_value(&failed_fixture.pdir).unwrap();
    config["oracle_address"] = serde_json::to_value(weak_oracle.address).unwrap();
    let failed_config = failed_fixture.path.join("weak.json");
    fs::write(&failed_config, serde_json::to_vec(&config).unwrap()).unwrap();
    let failed = Command::new(&binary)
        .arg("--config")
        .arg(failed_config)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(!String::from_utf8_lossy(&failed.stdout).contains("formal_endpoint_listening="));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("FENCING_UNPROVEN"));
    assert!(
        !failed_fixture
            .pdir
            .join("formal-checkpoint-v1.cbor")
            .exists()
    );
    drop(weak_oracle);
}

use super::*;
use std::sync::Arc;

#[test]
fn actual_tls_rejects_untrusted_certificates_and_plaintext_before_delivery() {
    // The wrong-name certificate is also untrusted: this does not independently
    // qualify hostname validation with a trusted private CA.
    for name in [Some("127.0.0.1"), Some("wrong.invalid"), None] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fixture = Fixture::new(format!("https://{}", listener.local_addr().unwrap()));
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            let mut first = [0];
            assert_eq!(socket.peek(&mut first).unwrap(), 1);
            assert_eq!(first[0], 22, "client must send a real TLS handshake");
            let Some(name) = name else {
                let mut header = [0; 5];
                socket.read_exact(&mut header).unwrap();
                let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
                assert!((1..=16384).contains(&length));
                socket.read_exact(&mut vec![0; length]).unwrap();
                socket.write_all(b"HTTP/1.1 200 Not TLS\r\n\r\n").unwrap();
                return;
            };
            let generated = rcgen::generate_simple_self_signed(vec![name.into()]).unwrap();
            let key =
                rustls::pki_types::PrivatePkcs8KeyDer::from(generated.key_pair.serialize_der());
            let config = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![generated.cert.der().clone()], key.into())
            .unwrap();
            let mut connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            while connection.is_handshaking() {
                if let Err(error) = connection.complete_io(&mut socket) {
                    assert!(
                        !matches!(
                            error.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        ),
                        "certificate rejection cannot be inferred from a stalled peer: {error}"
                    );
                    return;
                }
            }
            // If certificate verification is accidentally disabled, complete
            // the real happy path rather than manufacturing an unrelated EOF.
            respond(
                &mut rustls::Stream::new(&mut connection, &mut socket),
                "ok",
                DATA,
            )
            .unwrap();
        });
        assert!(
            download_blob(
                &fixture.config,
                fixture.request.clone(),
                &fixture.certificate,
                &fixture.session,
                |_| panic!("TLS failure cannot deliver provisional bytes"),
            )
            .is_err()
        );
        server.join().unwrap();
    }
}

#[cfg(target_os = "linux")]
mod trusted_ca {
    use super::*;
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};
    use std::{
        fs::{self, DirBuilder},
        net::{Ipv4Addr, SocketAddr},
        os::unix::fs::DirBuilderExt,
        path::{Path, PathBuf},
        process::{Child, Command, ExitStatus},
    };

    const CHILD_ENDPOINT: &str = "OASIS7_TEST_NATIVE_DOWNLOAD_TLS_ENDPOINT";
    const CHILD_MATCHES: &str = "OASIS7_TEST_NATIVE_DOWNLOAD_TLS_MATCHES";
    const TEST: &str = concat!(
        module_path!(),
        "::actual_tls_validates_hostnames_under_the_same_trusted_ca"
    );

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let mut nonce = [0; 16];
            getrandom::fill(&mut nonce).unwrap();
            let path = std::env::temp_dir().join(format!("o7-native-tls-{}", hex::encode(nonce)));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct ScopedChild(Child);

    impl ScopedChild {
        fn wait(&mut self) -> ExitStatus {
            let deadline = Instant::now() + Duration::from_secs(12);
            loop {
                if let Some(status) = self.0.try_wait().unwrap() {
                    return status;
                }
                assert!(
                    Instant::now() < deadline,
                    "HTTPS child exceeded its deadline"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for ScopedChild {
        fn drop(&mut self) {
            if !matches!(self.0.try_wait(), Ok(Some(_))) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    fn connect_in_child(endpoint: String) {
        let endpoint: SocketAddr = endpoint.parse().unwrap();
        assert_eq!(endpoint.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(endpoint.port(), 0);
        let f = Fixture::new(format!("https://{endpoint}"));
        let mut data = Vec::new();
        let result = download_blob(
            &f.config,
            f.request.clone(),
            &f.certificate,
            &f.session,
            |part| {
                data.extend_from_slice(part);
                Ok(())
            },
        );
        match std::env::var(CHILD_MATCHES).unwrap().as_str() {
            "yes" => {
                let verified = result.unwrap();
                assert_eq!(data, DATA);
                assert_eq!(verified.metadata().cid, *blake3::hash(&data).as_bytes());
            }
            "no" => {
                assert!(result.is_err(), "wrong SAN under the trusted CA must fail");
                assert!(
                    data.is_empty(),
                    "TLS failure must not deliver provisional data"
                );
            }
            _ => panic!("invalid test child mode"),
        }
    }

    fn exercise(trust: &Path, ca: &rcgen::Certificate, ca_key: &KeyPair, matches: bool) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let san = if matches { "127.0.0.1" } else { "127.0.0.2" };
        let leaf_key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec![san.into()])
            .unwrap()
            .signed_by(&leaf_key, ca, ca_key)
            .unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der());
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone()], key.into())
        .unwrap();

        // The client uses its ordinary Linux trust lookup. Neither this test
        // process nor the machine trusts the ephemeral CA.
        let mut child = ScopedChild(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST.split_once("::").unwrap().1, "--nocapture"])
                .env(CHILD_ENDPOINT, endpoint)
                .env(CHILD_MATCHES, if matches { "yes" } else { "no" })
                .env("SSL_CERT_FILE", trust)
                .env_remove("SSL_CERT_DIR")
                .spawn()
                .unwrap(),
        );

        let mut socket = accept(&listener);
        let mut connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        let handshake = connection.complete_io(&mut socket);
        if matches {
            handshake.unwrap();
            assert!(!connection.is_handshaking());
            let mut stream = rustls::Stream::new(&mut connection, &mut socket);
            // Verifies signed H1 GET and replies with request-bound signed
            // metadata and a nonempty chunked body through the real TLS socket.
            respond(&mut stream, "ok", DATA).unwrap();
            stream.flush().unwrap();
        } else {
            let error = handshake.expect_err("same trusted CA must not admit a wrong SAN");
            assert!(
                matches!(
                    error
                        .get_ref()
                        .and_then(|e| e.downcast_ref::<rustls::Error>()),
                    Some(rustls::Error::AlertReceived(
                        rustls::AlertDescription::BadCertificate
                    ))
                ),
                "expected certificate rejection, not stalled or closed transport: {error}"
            );
            assert!(connection.is_handshaking());
        }
        drop(socket);
        assert!(child.wait().success());
    }

    #[test]
    fn actual_tls_validates_hostnames_under_the_same_trusted_ca() {
        if let Ok(endpoint) = std::env::var(CHILD_ENDPOINT) {
            connect_in_child(endpoint);
            return;
        }
        let root = TempDir::new();
        let ca_key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let ca = params.self_signed(&ca_key).unwrap();
        let trust = root.0.join("ca.pem");
        fs::write(&trust, ca.pem()).unwrap();

        exercise(&trust, &ca, &ca_key, true);
        exercise(&trust, &ca, &ca_key, false);
    }
}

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

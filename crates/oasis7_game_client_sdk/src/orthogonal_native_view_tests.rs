//! The native view SDK exchanges its exact signed original over loopback HTTP.
use super::*;
use oasis7_client_api::{
    orthogonal_control::{SessionView, SessionViewRequest, decode_control},
    world_service::{
        VIEW_PATH, private_goal::verify_owner_signature_strict, request_digest,
        resource_basis::ResourceDecimalI64V1, sign_service_response,
    },
};
use std::{
    collections::BTreeMap,
    io::{ErrorKind, Write},
    net::{TcpListener, TcpStream},
    thread,
};

const SESSION: [u8; 32] = [81; 32];
const SERVICE: [u8; 32] = [82; 32];

fn view_fixture() -> (TcpListener, NativeViewRequest, SessionDelegationCert) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let world = WorldIdentity {
        world_id: "view-world".into(),
        genesis_digest: "view-genesis".into(),
    };
    let master = SigningKey::from_bytes(&[80; 32]);
    let session = SigningKey::from_bytes(&SESSION);
    let service = SigningKey::from_bytes(&SERVICE);
    let mut certificate = SessionDelegationCert {
        world_id: world_wire_id(&world.world_id, &world.genesis_digest),
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 3,
        issued_at_tick: 1,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_PROJECTION_READ,
        max_quota_spend: 0,
        master_signature: [0; 64],
    };
    certificate.sign(&master).unwrap();
    let config = NativeViewRequest {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        world,
        service_public_key: hex::encode(service.verifying_key().to_bytes()),
        certificate_hex: hex::encode(certificate.encode()),
        agent_id: "agent-with-view".into(),
        timeout_ms: Some(3000),
    };
    (listener, config, certificate)
}

fn view_request(stream: &mut TcpStream, certificate: &SessionDelegationCert) -> Vec<u8> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        assert!(header.len() < 16 * 1024);
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        header.push(byte[0]);
    }
    let mut lines = std::str::from_utf8(&header).unwrap().lines();
    let line = lines.next().unwrap();
    assert_eq!(line, format!("GET {VIEW_PATH} HTTP/1.1"));
    let mut headers = BTreeMap::new();
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').unwrap();
        assert!(
            headers
                .insert(name.to_ascii_lowercase(), value.trim())
                .is_none()
        );
    }
    assert!(!headers.contains_key("transfer-encoding"));
    assert!(
        headers
            .get("content-length")
            .is_none_or(|length| *length == "0")
    );
    assert_eq!(headers[CERTIFICATE], hex::encode(certificate.encode()));
    let raw = hex::decode(headers[SIGNED]).unwrap();
    assert_eq!(headers[SIGNED], hex::encode(&raw));
    raw
}

#[derive(Clone, Copy, Debug)]
enum ViewReply {
    Signed,
    AtLimit,
    Tampered,
    OtherOriginal,
    Expired,
    WrongCertificate,
    OverQuota,
    Inactive,
    Rejected,
    Oversized,
}

fn serve_view(
    listener: TcpListener,
    config: &NativeViewRequest,
    certificate: SessionDelegationCert,
    reply: ViewReply,
) -> thread::JoinHandle<SessionView> {
    let world = config.world.clone();
    let agent = config.agent_id.clone();
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "client sent no View request");
                    thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("View accept: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let original = view_request(&mut stream, &certificate);
        let signed = decode_control::<SessionViewRequest>(&original).unwrap();
        assert_eq!(
            signed.subject_public_key,
            hex::encode(certificate.session_pubkey)
        );
        verify_owner_signature_strict(
            VIEW_PATH,
            &signed.request,
            &signed.subject_public_key,
            &signed.signature_hex,
        )
        .unwrap();
        assert_eq!(signed.request.world_wire_id, certificate.world_id);
        assert_eq!(signed.request.actor_pubkey, certificate.actor_id);
        assert_eq!(signed.request.session_epoch, certificate.session_epoch);
        assert_eq!(signed.request.agent_id, agent);
        assert!(signed.request.nonce.get() > 0);
        let payload = SessionView {
            request: signed.request,
            world,
            commit_tick: if matches!(reply, ViewReply::Expired) {
                (certificate.expires_at_tick + 1).into()
            } else {
                41.into()
            },
            simulation_tick: 27.into(),
            root_digest: [5; 32],
            authority: oasis7_client_api::orthogonal_response::SessionAuthority {
                active: !matches!(reply, ViewReply::Inactive),
                active_session_epoch: certificate.session_epoch,
                session_pubkey: certificate.session_pubkey,
                certificate_digest: if matches!(reply, ViewReply::WrongCertificate) {
                    [3; 32]
                } else {
                    *blake3::hash(&certificate.encode()).as_bytes()
                },
                allowed_scope_mask: certificate.allowed_scope_mask.into(),
                cumulative_quota_spend: u64::from(matches!(reply, ViewReply::OverQuota)).into(),
                max_quota_spend: certificate.max_quota_spend.into(),
            },
            last_committed_seq: None,
            electricity: ResourceDecimalI64V1(-3),
            data: ResourceDecimalI64V1(i64::MAX),
        };
        let mut bound = original;
        if matches!(reply, ViewReply::OtherOriginal) {
            bound.push(b' ');
        }
        let mut response = sign_service_response(
            VIEW_PATH,
            request_digest(VIEW_PATH, &bound.as_slice()).unwrap(),
            payload.clone(),
            &hex::encode(SERVICE),
        )
        .unwrap();
        if matches!(reply, ViewReply::Tampered) {
            response.payload.root_digest[0] ^= 1;
        }
        let mut body = serde_json::to_vec(&response).unwrap();
        match reply {
            ViewReply::AtLimit => body.resize(MAX_RESPONSE_BYTES, b' '),
            ViewReply::Oversized => body.resize(MAX_RESPONSE_BYTES + 1, b' '),
            _ => {}
        }
        let status = if matches!(reply, ViewReply::Rejected) {
            "403 Forbidden"
        } else {
            "200 OK"
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        let sent = stream.write_all(&body);
        if !matches!(reply, ViewReply::Oversized) {
            sent.unwrap();
        }
        payload
    })
}

#[test]
fn native_view_accepts_only_the_exact_trusted_session_reply() {
    let session = SigningKey::from_bytes(&SESSION);
    for reply in [
        ViewReply::Signed,
        ViewReply::AtLimit,
        ViewReply::Tampered,
        ViewReply::OtherOriginal,
        ViewReply::Expired,
        ViewReply::WrongCertificate,
        ViewReply::OverQuota,
        ViewReply::Inactive,
        ViewReply::Rejected,
        ViewReply::Oversized,
    ] {
        let (listener, config, cert) = view_fixture();
        let server = serve_view(listener, &config, cert, reply);
        let actual = read_native_session_view(&config, &session);
        let expected = server.join().unwrap();
        if matches!(reply, ViewReply::Signed | ViewReply::AtLimit) {
            assert_eq!(actual.unwrap(), expected);
        } else {
            assert!(actual.is_err(), "accepted {reply:?}: {actual:?}");
        }
    }
}

#[test]
fn native_view_refuses_a_wrong_session_before_sending_and_a_wrong_service_after_receiving() {
    let (listener, mut config, cert) = view_fixture();
    config.timeout_ms = Some(500);
    let wrong = SigningKey::from_bytes(&[83; 32]);
    assert!(read_native_session_view(&config, &wrong).is_err());
    assert!(matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock));

    config.timeout_ms = Some(3000);
    config.service_public_key = hex::encode(wrong.verifying_key().to_bytes());
    let server = serve_view(listener, &config, cert, ViewReply::Signed);
    assert!(read_native_session_view(&config, &SigningKey::from_bytes(&SESSION)).is_err());
    server.join().unwrap();
}

#[test]
fn view_cli_uses_only_the_session_and_rejects_writes_before_transport() {
    use oasis7_client_storage::private_storage::{open_root, publish_immutable};
    let (listener, config, certificate) = view_fixture();
    let mut suffix = [0; 16];
    getrandom::fill(&mut suffix).unwrap();
    let root = std::env::temp_dir().join(format!("view-{}", hex::encode(suffix)));
    let _cleanup = crate::test_directory::DirectoryCleanup(root.clone());
    let keys = open_root(&root).unwrap();
    assert!(publish_immutable(&keys, "session.key", &SESSION).unwrap());
    let mut request = json!({
        "request": {
            "endpoint": config.endpoint,
            "world": config.world,
            "service_public_key": config.service_public_key,
            "certificate_hex": config.certificate_hex,
            "agent_id": config.agent_id,
            "timeout_ms": config.timeout_ms,
        },
        "session_key_file": root.join("session.key"),
    });
    let path = root.join("view.json");
    let run = |value: &Value| {
        std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        crate::orthogonal_native_cli::run_view(&[
            "orthogonal-view".into(),
            "--request".into(),
            path.to_str().unwrap().into(),
        ])
    };
    for field in ["state_directory", "action", "create_new", "max_tick_expiry"] {
        let mut bad = request.clone();
        bad["request"][field] = Value::Null;
        assert_eq!(run(&bad).unwrap_err(), "native request fields invalid");
    }
    request["master_key_file"] = json!(root.join("master.key"));
    assert_eq!(run(&request).unwrap_err(), "native request fields invalid");
    request.as_object_mut().unwrap().remove("master_key_file");
    assert!(matches!(listener.accept(), Err(e) if e.kind() == ErrorKind::WouldBlock));
    let server = serve_view(listener, &config, certificate, ViewReply::Signed);
    run(&request).unwrap();
    server.join().unwrap();
}

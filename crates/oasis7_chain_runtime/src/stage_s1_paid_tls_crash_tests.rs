//! The client survives the writer. Only the test harness sees the withheld ACK.
use super::*;
use oasis7_client_api::{
    orthogonal_control::ResumeRequest,
    orthogonal_response::{ControlKind, ControlResult, ExpectedResponse, verify_response},
    world_service::{WorldIdentity, sign_read_request},
};
use oasis7_world_service::{
    orthogonal_auth::WorldAuthority, orthogonal_blob_data_http::NativeTlsProfile,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    crypto::ring::{default_provider, kx_group::SECP256R1},
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use std::net::{SocketAddr, TcpListener, TcpStream};

pub(super) fn serve<C: FnMut() -> bool>(
    dir: &Path,
    host: &mut PaidGameplayHost<'_>,
    first: bool,
    work: &mut AnchorRecoveryWork,
    limits: StageS1OriginalLimits,
    ctx: &mut ControlPageContext<'_, C>,
) {
    let height = host.owner.writer.last_tick();
    let identity = WorldAuthority::at_host_tick(host.world.as_deref().unwrap(), height)
        .unwrap()
        .identity()
        .clone();
    let proof = Recovery {
        checkpoint: RetentionCheckpoint {
            commit_tick: height,
            root_digest: ctx.root_digest(&host.roots).unwrap(),
        },
        references: std::iter::empty::<BlobDescriptor>(),
    };
    let owner =
        resume_http::ResumeOwner::recover(host, LocalCasStore::new(dir.join("cas")), proof, ctx)
            .unwrap();
    let service = SigningKey::from_bytes(&[68; 32]);
    let evidence = dir.to_owned();
    let stop = move |ack: &[u8]| {
        fs::write(evidence.join("withheld"), ack).unwrap();
        wait_for_kill(&evidence);
    };
    let mut http = resume_http::ResumeHttp::new(&owner, &service, Duration::from_secs(12)).unwrap();
    if first {
        http.before_ack = Some(&stop);
    }
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let profile = NativeTlsProfile::new(
        vec![leaf.der().clone()],
        PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        vec![b"http/1.1".to_vec()],
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = http
        .listen_with_gameplay_and_cas(listener, &profile, "localhost")
        .unwrap();
    let ready = serde_json::to_vec(&(addr, leaf.der().to_vec(), identity)).unwrap();
    fs::write(dir.join("binding.tmp"), ready).unwrap();
    fs::rename(
        dir.join("binding.tmp"),
        dir.join(if first { "first" } else { "replacement" }),
    )
    .unwrap();
    let baseline = ctx.memory_budget().used();
    for _ in 0..if first { 1 } else { 3 } {
        endpoint.serve_next(work, limits, ctx).unwrap();
        assert_eq!(ctx.memory_budget().used(), baseline);
    }
}

fn wait_for(child: &mut Child, path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while !path.exists() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "writer exited before {path:?}"
        );
        assert!(Instant::now() < deadline, "timeout before {path:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

struct Client {
    address: SocketAddr,
    config: Arc<ClientConfig>,
    world: WorldIdentity,
}
impl Client {
    fn ready(child: &mut Child, path: &Path) -> Self {
        wait_for(child, path);
        let (address, leaf, world): (SocketAddr, Vec<u8>, WorldIdentity) =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert!(address.ip().is_loopback());
        let mut roots = RootCertStore::empty();
        roots.add(leaf.into()).unwrap();
        let mut crypto = default_provider();
        crypto.kx_groups = vec![SECP256R1];
        let mut config = ClientConfig::builder_with_provider(Arc::new(crypto))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Self {
            address,
            config: Arc::new(config),
            world,
        }
    }
    fn send(&self, request: &[u8]) -> StreamOwned<ClientConnection, TcpStream> {
        let conn = ClientConnection::new(
            self.config.clone(),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let socket = TcpStream::connect_timeout(&self.address, Duration::from_secs(5)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let mut stream = StreamOwned::new(conn, socket);
        stream.write_all(request).unwrap();
        stream.flush().unwrap();
        assert_eq!(stream.conn.alpn_protocol(), Some(b"http/1.1".as_slice()));
        stream
    }
    fn response(&self, request: &[u8]) -> Vec<u8> {
        let mut received = Vec::new();
        self.send(request)
            .take(65536 + 1024)
            .read_to_end(&mut received)
            .unwrap();
        let (headers, body) = std::str::from_utf8(&received)
            .unwrap()
            .split_once("\r\n\r\n")
            .unwrap();
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
        assert!(
            headers
                .lines()
                .any(|line| line == format!("Content-Length: {}", body.len()))
        );
        body.as_bytes().to_vec()
    }
}

pub(super) fn exercise(dir: &Path, spawn: impl Fn(&str) -> KillOnDrop) {
    let mut first = spawn("tls-commit");
    let client = Client::ready(&mut first.0, &dir.join("first"));
    let (cert, intent) = group_tail::sign_original(
        world_wire_id(&client.world.world_id, &client.world.genesis_digest),
        true,
    );
    let certificate = hex::encode(cert.encode());
    let wire = intent.encode().unwrap();
    let mut post=format!("POST /v1/intents HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Oasis7-Session-Certificate: {certificate}\r\n\r\n",wire.len()).into_bytes();
    post.extend_from_slice(&wire);
    let mut pending = client.send(&post);
    wait_for(&mut first.0, &dir.join("durable"));
    assert_eq!(
        fs::read(dir.join("durable")).unwrap(),
        first.0.id().to_le_bytes()
    );
    let wal = dir.join(WRITER_DIRECTORY).join("wal");
    let durable = wal_bytes(&wal);
    let withheld = fs::read(dir.join("withheld")).unwrap();
    first.0.kill().unwrap();
    assert_eq!(first.0.wait().unwrap().signal(), Some(9));
    let mut bytes = Vec::new();
    let lost = pending.read_to_end(&mut bytes).unwrap_err();
    assert!(
        matches!(
            lost.kind(),
            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
        ),
        "{lost}"
    );
    assert!(bytes.is_empty());
    drop(pending);
    let mut restarted = spawn("tls-recover");
    assert_ne!(restarted.0.id(), first.0.id());
    let replacement = Client::ready(&mut restarted.0, &dir.join("replacement"));
    assert_eq!(client.world, replacement.world);
    let expected = |kind, original: &[u8]| {
        ExpectedResponse::new(
            kind,
            client.world.clone(),
            hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
            original,
        )
        .unwrap()
    };
    let query = ResumeRequest {
        world_wire_id: cert.world_id,
        actor_pubkey: cert.actor_id,
        session_epoch: cert.session_epoch,
        requested_session_epoch: cert.session_epoch,
        nonce: 1u64.into(),
    };
    let raw = serde_json::to_vec(
        &sign_read_request(ControlKind::Resume.path(), query, &hex::encode([90; 32])).unwrap(),
    )
    .unwrap();
    let get = format!(
        "GET /v1/sessions/resume HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Session-Certificate: {certificate}\r\nX-Oasis7-Signed-Request: {}\r\n\r\n",
        hex::encode(&raw)
    );
    let proof = verify_response(
        &expected(ControlKind::Resume, &raw),
        &replacement.response(get.as_bytes()),
    )
    .unwrap()
    .into_resume(cert.actor_id, cert.session_epoch)
    .unwrap();
    let record = proof.proves(1, &wire).unwrap();
    assert_eq!(record.commit_tick.get(), COMMIT);
    assert_eq!(record.outcome_code, 0);
    for _ in 0..2 {
        let body = replacement.response(&post);
        let ack = verify_response(&expected(ControlKind::Intent, &wire), &body).unwrap();
        assert_eq!(ack.payload().current_tick.get(), COMMIT);
        assert_eq!(ack.payload().result, ControlResult::Intent(record.clone()));
        assert_eq!(body, withheld);
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while restarted.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(restarted.0.wait().unwrap().success());
    assert_eq!(wal_bytes(&wal), durable);
    eprintln!(
        "TLS pre-ACK SIGKILL: empty client response, resume and two identical signed retries verified"
    );
}

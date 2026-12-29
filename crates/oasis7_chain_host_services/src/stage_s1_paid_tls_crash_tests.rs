//! The client survives the writer. Only the test harness sees the withheld ACK.
use super::*;
use oasis7_client_api::{
    orthogonal_control::{AuthorityRequest, ResumeRequest},
    orthogonal_response::{
        AuthorityOperation, ControlKind, ControlResult, ExpectedResponse, VerifiedResume,
        verify_response,
    },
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
    window: bool,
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
    let stop_at = if window { 42 } else { 1 };
    let requests = if first {
        stop_at
    } else if window {
        7
    } else {
        3
    };
    serve_recovered(
        dir,
        &owner,
        identity,
        Traffic {
            first,
            stop_at,
            requests,
            stable: requests,
        },
        work,
        limits,
        ctx,
    );
}

pub(super) fn serve_paged<'host, C: FnMut() -> bool>(
    dir: &Path,
    host: &'host mut crate::stage_s1_intent_classification::factory_runtime::FactoryHost<'_>,
    profile: &'host dyn Fn() -> oasis7_runtime::stage_s1_batch::FactoryProfile<'host>,
    first: bool,
    work: &mut AnchorRecoveryWork,
    limits: StageS1OriginalLimits,
    ctx: &mut ControlPageContext<'_, C>,
) {
    let identity = WorldAuthority::from_session_reader(host.runtime.stage_s1_session_reader())
        .unwrap()
        .identity()
        .clone();
    let proof = Recovery {
        checkpoint: RetentionCheckpoint {
            commit_tick: host.runtime.roots().height,
            root_digest: ctx.root_digest(host.runtime.roots()).unwrap(),
        },
        references: std::iter::empty::<BlobDescriptor>(),
    };
    let store = LocalCasStore::new(dir.join("cas"));
    let owner = resume_http::ResumeOwner::recover_paged(host, profile, store, proof, ctx).unwrap();
    serve_recovered(
        dir,
        &owner,
        identity,
        Traffic {
            first,
            stop_at: 1,
            requests: if first { 1 } else { 29 },
            stable: 8,
        },
        work,
        limits,
        ctx,
    );
}

struct Traffic {
    first: bool,
    stop_at: usize,
    requests: usize,
    stable: usize,
}

fn serve_recovered<C: FnMut() -> bool>(
    dir: &Path,
    owner: &resume_http::ResumeOwner<'_, '_>,
    identity: WorldIdentity,
    Traffic {
        first,
        stop_at,
        requests,
        stable,
    }: Traffic,
    work: &mut AnchorRecoveryWork,
    limits: StageS1OriginalLimits,
    ctx: &mut ControlPageContext<'_, C>,
) {
    let service = SigningKey::from_bytes(&[68; 32]);
    let evidence = dir.to_owned();
    let signed = std::cell::Cell::new(0);
    let stop = move |ack: &[u8]| {
        signed.set(signed.get() + 1);
        if signed.get() != stop_at {
            return;
        }
        fs::write(evidence.join("withheld"), ack).unwrap();
        wait_for_kill(&evidence);
    };
    let mut http = resume_http::ResumeHttp::new(owner, &service, Duration::from_secs(12)).unwrap();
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
        .listen_with_gameplay_and_cas(listener, &profile, "localhost", &[])
        .unwrap();
    let ready = serde_json::to_vec(&(addr, leaf.der().to_vec(), identity)).unwrap();
    fs::write(dir.join("binding.tmp"), ready).unwrap();
    fs::rename(
        dir.join("binding.tmp"),
        dir.join(if first { "first" } else { "replacement" }),
    )
    .unwrap();
    let baseline = ctx.memory_budget().used();
    let mut live = Vec::new();
    for index in 0..requests {
        endpoint.serve_next(work, limits, ctx).unwrap();
        // Only historical reads must release all per-request reservations.
        if index < stable {
            assert_eq!(ctx.memory_budget().used(), baseline);
        }
        if !first && let Some(cut) = owner.paged_writer_cut(ctx) {
            live.push(cut);
        }
    }
    if !live.is_empty() {
        assert_eq!(live.len(), requests);
        fs::write(
            dir.join("live-requests"),
            serde_cbor::to_vec(&live).unwrap(),
        )
        .unwrap();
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
        Self::new(address, leaf, world)
    }

    fn new(address: SocketAddr, leaf: Vec<u8>, world: WorldIdentity) -> Self {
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
        self.response_with_status(request, "HTTP/1.1 200 OK\r\n")
    }

    fn response_with_status(&self, request: &[u8], status: &str) -> Vec<u8> {
        let mut received = Vec::new();
        self.send(request)
            .take(65536 + 1024)
            .read_to_end(&mut received)
            .unwrap();
        let (headers, body) = std::str::from_utf8(&received)
            .unwrap()
            .split_once("\r\n\r\n")
            .unwrap();
        assert!(headers.starts_with(status), "{headers}");
        assert!(
            headers
                .lines()
                .any(|line| line == format!("Content-Length: {}", body.len()))
        );
        body.as_bytes().to_vec()
    }
}

fn signed_window(mut request: IntentEnvelope, window: bool) -> Vec<Vec<u8>> {
    use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
    if !window {
        return vec![request.encode().unwrap()];
    }
    let session = SigningKey::from_bytes(&[90; 32]);
    let mut originals = Vec::new();
    for seq in 1..=42 {
        request.client_seq = seq;
        request.max_tick_expiry = match seq {
            40 | 42 => seq + 1,
            _ => seq,
        };
        request.blob_refs = BlobRefList::default();
        if seq == 41 {
            // No object is published. An expired original still takes its sequence.
            request
                .blob_refs
                .push(BlobRef {
                    cid: [7; 32],
                    byte_len: 20,
                    kind: BlobKind::Blueprint,
                })
                .unwrap();
        }
        if seq == 42 {
            request.action.action_id = ACTION_BUILD_ASSEMBLER_MK1.into();
        }
        request.sign(&session).unwrap();
        originals.push(request.encode().unwrap());
    }
    originals
}

pub(super) fn exercise(dir: &Path, spawn: impl Fn(&str) -> KillOnDrop, window: bool) {
    let mut first = spawn(if window { "tls-window" } else { "tls-commit" });
    let client = Client::ready(&mut first.0, &dir.join("first"));
    let (cert, intent) = group_tail::sign_original(
        world_wire_id(&client.world.world_id, &client.world.genesis_digest),
        true,
    );
    let certificate = hex::encode(cert.encode());
    let expected = |kind, original: &[u8]| {
        ExpectedResponse::new(
            kind,
            client.world.clone(),
            hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
            original,
        )
        .unwrap()
    };
    let originals = signed_window(intent, window);
    let posts = posts(&originals, &certificate);
    let last = posts.len() - 1;
    let height = last as u64 + 2;
    let mut receipts = Vec::new();
    for (index, post) in posts[..last].iter().enumerate() {
        let ack = verify_response(
            &expected(ControlKind::Intent, &originals[index]),
            &client.response(post),
        )
        .unwrap();
        let seq = index as u64 + 1;
        assert_eq!(ack.payload().current_tick.get(), seq + 1);
        let ControlResult::Intent(record) = &ack.payload().result else {
            panic!("intent ACK")
        };
        assert_eq!(record.client_seq.get(), seq);
        assert_eq!(record.commit_tick.get(), seq + 1);
        assert_eq!(record.outcome_code, u16::from(seq != 40));
        assert_eq!(
            record.original_intent_digest,
            *blake3::hash(&originals[index]).as_bytes()
        );
        receipts.push(record.clone());
    }
    let mut pending = client.send(&posts[last]);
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
    let mut restarted = spawn(if window {
        "tls-window-recover"
    } else {
        "tls-recover"
    });
    assert_ne!(restarted.0.id(), first.0.id());
    let replacement = Client::ready(&mut restarted.0, &dir.join("replacement"));
    assert_eq!(client.world, replacement.world);
    verify_recovery(
        &replacement,
        &cert,
        &originals,
        &posts,
        &receipts,
        height,
        Some(&withheld),
    );
    finish(&mut restarted.0);
    assert_eq!(wal_bytes(&wal), durable);
    eprintln!(
        "TLS pre-ACK SIGKILL at height {height}: empty response, full resume and two retry passes verified"
    );
}

// The group entered the physical WAL as one paid Runtime batch. The active
// TLS endpoint may recover and return one signed original at a time.
pub(super) fn exercise_paged(dir: &Path, spawn: impl Fn(&str) -> KillOnDrop) {
    let mut first = spawn("commit");
    let client = Client::ready(&mut first.0, &dir.join("first"));
    let (cert, _) = group_tail::sign_original(
        world_wire_id(&client.world.world_id, &client.world.genesis_digest),
        true,
    );
    let originals: Vec<Vec<u8>> =
        serde_cbor::from_slice(&fs::read(dir.join("originals")).unwrap()).unwrap();
    let receipts: Vec<IntentReceipt> =
        serde_cbor::from_slice(&fs::read(dir.join("receipts")).unwrap()).unwrap();
    let requests = posts(&originals, &hex::encode(cert.encode()));
    let mut pending = client.send(requests.last().unwrap());
    wait_for(&mut first.0, &dir.join("durable"));
    assert_eq!(
        fs::read(dir.join("durable")).unwrap(),
        first.0.id().to_le_bytes()
    );
    let withheld = fs::read(dir.join("withheld")).unwrap();
    let wal = dir.join(WRITER_DIRECTORY).join("wal");
    let before = wal_bytes(&wal);
    first.0.kill().unwrap();
    assert_eq!(first.0.wait().unwrap().signal(), Some(9));
    let mut bytes = Vec::new();
    let error = pending.read_to_end(&mut bytes).unwrap_err();
    assert!(
        matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
        ),
        "{error}"
    );
    assert!(bytes.is_empty());
    drop(pending);

    let mut restarted = spawn("recover");
    assert_ne!(restarted.0.id(), first.0.id());
    let replacement = Client::ready(&mut restarted.0, &dir.join("replacement"));
    assert_eq!(client.world, replacement.world);
    verify_recovery(
        &replacement,
        &cert,
        &originals,
        &requests,
        &receipts,
        2,
        Some(&withheld),
    );
    let (original_view, request_view) = resource_get(&cert, BUILDER, [90; 32]);
    let recovered = oasis7_client_api::orthogonal_control::verify_session_view(
        &original_view,
        &cert,
        &replacement.response(&request_view),
        &replacement.world,
        &hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
    )
    .unwrap();
    assert_eq!(recovered.commit_tick.get(), 2);
    assert_eq!(recovered.last_committed_seq.unwrap().get(), 4);
    assert_eq!(
        wal_bytes(&wal),
        before,
        "historical TLS retries performed no durable write"
    );

    let mut next = IntentEnvelope::decode(originals.last().unwrap()).unwrap();
    next.client_seq = 5;
    next.max_tick_expiry = 2;
    next.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
    let original = next.encode().unwrap();
    fs::write(dir.join("expired-original"), &original).unwrap();
    let request = posts(std::slice::from_ref(&original), &hex::encode(cert.encode()));
    let expected = ExpectedResponse::new(
        ControlKind::Intent,
        replacement.world.clone(),
        hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
        &original,
    )
    .unwrap();
    let delivered = replacement.response(&request[0]);
    let ack = verify_response(&expected, &delivered).unwrap();
    assert_eq!(ack.payload().current_tick.get(), 3);
    let ControlResult::Intent(receipt) = &ack.payload().result else {
        panic!("intent ACK");
    };
    assert_eq!(receipt.client_seq.get(), 5);
    assert_eq!(receipt.commit_tick.get(), 3);
    assert_eq!(receipt.outcome_code, 1);
    assert_eq!(
        receipt.original_intent_digest,
        *blake3::hash(&original).as_bytes()
    );
    let advanced = wal_bytes(&wal);
    assert_ne!(advanced, before, "sequence five appended a durable frame");
    assert_eq!(replacement.response(&request[0]), delivered);
    assert_eq!(
        wal_bytes(&wal),
        advanced,
        "retrying the new tombstone appended a frame"
    );

    // The signature is valid, but this master has no binding in the World.
    let outsider = SigningKey::from_bytes(&[119; 32]);
    let mut unbound = cert.clone();
    unbound.actor_id = outsider.verifying_key().to_bytes();
    unbound.sign(&outsider).unwrap();
    replacement.response_with_status(
        &authority_post(ControlKind::Register, &unbound.encode()),
        "HTTP/1.1 403 ",
    );
    assert_eq!(wal_bytes(&wal), advanced);

    assert!(assert_paged_authority(&replacement, &cert, 3, false) > 0);
    let invalid = signed_authority_query(&cert, 3, false);
    replacement.response_with_status(&authority_get(&invalid, ""), "HTTP/1.1 403 ");
    let forbidden_certificate = format!(
        "X-Oasis7-Session-Certificate: {}\r\n",
        hex::encode(cert.encode())
    );
    replacement.response_with_status(
        &authority_get(
            &signed_authority_query(&cert, 3, true),
            &forbidden_certificate,
        ),
        "HTTP/1.1 400 ",
    );
    assert_eq!(wal_bytes(&wal), advanced, "Authority reads changed the WAL");

    let (successor, revocation) = successor_session(&cert);
    let register = successor.encode();
    let revoke = revocation.encode();
    let mut prior = advanced;
    let (query, get_view) = resource_get(&successor, BUILDER, [91; 32]);
    let mut observed_view = None;
    let receipts = [
        (ControlKind::Register, register.as_slice(), 4, 1),
        (ControlKind::Revoke, revoke.as_slice(), 5, 2),
    ]
    .map(|(kind, original, tick, epoch)| {
        let request = authority_post(kind, original);
        let delivered = replacement.response(&request);
        let expected = ExpectedResponse::new(
            kind,
            replacement.world.clone(),
            hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
            original,
        )
        .unwrap();
        let ack = verify_response(&expected, &delivered).unwrap();
        assert_eq!(ack.payload().current_tick.get(), tick);
        let receipt = match (&ack.payload().result, kind) {
            (ControlResult::Register(receipt), ControlKind::Register)
            | (ControlResult::Revoke(receipt), ControlKind::Revoke) => receipt,
            _ => panic!("authority ACK"),
        };
        assert_eq!(receipt.actor_pubkey, cert.actor_id);
        assert_eq!(receipt.session_epoch, epoch);
        assert_eq!(receipt.commit_tick.get(), tick);
        assert!(!receipt.repeated);
        let current = wal_bytes(&wal);
        assert_ne!(prior, current);
        assert_eq!(replacement.response(&request), delivered);
        assert_eq!(wal_bytes(&wal), current, "exact replay appended a frame");
        if kind == ControlKind::Register {
            let delivered = replacement.response(&get_view);
            let key = hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes());
            let view = oasis7_client_api::orthogonal_control::verify_session_view(
                &query,
                &successor,
                &delivered,
                &replacement.world,
                &key,
            )
            .unwrap();
            assert_eq!(view.commit_tick.get(), 4);
            assert_eq!(view.request.actor_pubkey, cert.actor_id);
            assert_eq!(view.request.agent_id, BUILDER);
            assert_eq!(view.authority.session_pubkey, successor.session_pubkey);
            assert_eq!(view.authority.active_session_epoch, successor.session_epoch);
            assert_eq!(
                view.authority.certificate_digest,
                *blake3::hash(&successor.encode()).as_bytes()
            );
            assert_eq!(
                view.last_committed_seq, None,
                "new session inherited progress"
            );
            let (other, wrong_agent) = resource_get(&successor, "not-the-builder", [91; 32]);
            assert!(
                oasis7_client_api::orthogonal_control::verify_session_view(
                    &other,
                    &successor,
                    &delivered,
                    &replacement.world,
                    &key
                )
                .is_err()
            );
            check_native_view(&replacement, &successor, &view);
            observed_view = Some(view);
            for refused in [
                wrong_agent,
                resource_get(&successor, BUILDER, [90; 32]).1,
                resource_get(&cert, BUILDER, [90; 32]).1,
            ] {
                replacement.response_with_status(&refused, "HTTP/1.1 403 ");
            }
            let resume = verified_resume(&replacement, &successor, [91; 32]);
            assert_eq!(resume.payload().current_tick.get(), tick);
            let ControlResult::Resume(result) = &resume.payload().result else {
                panic!("new session resume")
            };
            assert!(result.records.is_empty());
            assert_eq!(
                assert_paged_authority(&replacement, &successor, 4, false),
                0
            );
            assert_eq!(
                wal_bytes(&wal),
                current,
                "new session resume appended a frame"
            );
        }
        prior = current;
        receipt.clone()
    });

    let historical = replacement.response(&authority_post(ControlKind::Register, &register));
    let expected = ExpectedResponse::new(
        ControlKind::Register,
        replacement.world.clone(),
        hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
        &register,
    )
    .unwrap();
    let ack = verify_response(&expected, &historical).unwrap();
    assert_eq!(ack.payload().current_tick.get(), 5);
    assert_eq!(
        ack.payload().result,
        ControlResult::Register(receipts[0].clone())
    );
    assert_eq!(
        wal_bytes(&wal),
        prior,
        "historical registration changed the WAL"
    );

    next.session_epoch = successor.session_epoch;
    next.client_seq = 1;
    next.max_tick_expiry = successor.expires_at_tick;
    next.sign(&SigningKey::from_bytes(&[91; 32])).unwrap();
    let denied = posts(&[next.encode().unwrap()], &hex::encode(&register));
    replacement.response_with_status(&denied[0], "HTTP/1.1 403 ");
    assert_eq!(assert_paged_authority(&replacement, &successor, 5, true), 0);
    replacement.response_with_status(&get_view, "HTTP/1.1 403 ");
    finish(&mut restarted.0);
    assert_eq!(wal_bytes(&wal), prior, "revoked session appended a frame");
    let view = observed_view.unwrap();
    let (root, clock, power, data): ([u8; 32], u64, i64, i64) =
        serde_cbor::from_slice(&fs::read(dir.join("view-wal")).unwrap()).unwrap();
    assert_eq!(view.root_digest, root);
    assert_eq!(view.simulation_tick.get(), clock);
    assert_eq!(view.electricity.0, power);
    assert_eq!(view.data.0, data);
    let observed: [AuthorityOperation; 2] =
        serde_cbor::from_slice(&fs::read(dir.join("authority-wal")).unwrap()).unwrap();
    assert_eq!(observed, receipts);
}

fn signed_authority_query(cert: &SessionDelegationCert, nonce: u64, valid: bool) -> Vec<u8> {
    let mut signed = sign_read_request(
        ControlKind::Authority.path(),
        AuthorityRequest {
            world_wire_id: cert.world_id,
            actor_pubkey: cert.actor_id,
            nonce: nonce.into(),
        },
        &hex::encode([72; 32]),
    )
    .unwrap();
    if !valid {
        signed.signature_hex = "00".repeat(64);
    }
    serde_json::to_vec(&signed).unwrap()
}

fn authority_get(original: &[u8], extra_header: &str) -> Vec<u8> {
    format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\n{extra_header}\r\n",
        ControlKind::Authority.path(),
        hex::encode(original),
    )
    .into_bytes()
}

fn assert_paged_authority(
    client: &Client,
    cert: &SessionDelegationCert,
    tick: u64,
    revoked: bool,
) -> u64 {
    let original = signed_authority_query(cert, tick, true);
    let expected = ExpectedResponse::new(
        ControlKind::Authority,
        client.world.clone(),
        hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
        &original,
    )
    .unwrap();
    let delivered = client.response(&authority_get(&original, ""));
    let verified = verify_response(&expected, &delivered)
        .unwrap()
        .into_authority(cert.actor_id)
        .unwrap();
    assert_eq!(verified.payload().current_tick.get(), tick);
    let ControlResult::Authority {
        next_registration_epoch,
        next_revocation_nonce,
        authority: Some(authority),
        ..
    } = &verified.payload().result
    else {
        panic!("retained Authority view")
    };
    assert_eq!(authority.active, !revoked);
    assert_eq!(
        authority.active_session_epoch,
        cert.session_epoch + u32::from(revoked)
    );
    assert_eq!(*next_registration_epoch, Some(cert.session_epoch + 1));
    assert_eq!(
        next_revocation_nonce.unwrap().get(),
        if revoked { 2 } else { 1 }
    );
    assert_eq!(authority.session_pubkey, cert.session_pubkey);
    assert_eq!(
        authority.certificate_digest,
        *blake3::hash(&cert.encode()).as_bytes()
    );
    assert_eq!(authority.allowed_scope_mask.get(), cert.allowed_scope_mask);
    assert_eq!(authority.max_quota_spend.get(), cert.max_quota_spend);
    authority.cumulative_quota_spend.get()
}

pub(super) fn successor_session(
    cert: &SessionDelegationCert,
) -> (SessionDelegationCert, SessionRevocation) {
    let master = SigningKey::from_bytes(&[72; 32]);
    let mut successor = cert.clone();
    successor.session_epoch = 1;
    successor.session_pubkey = SigningKey::from_bytes(&[91; 32]).verifying_key().to_bytes();
    successor.issued_at_tick = 4;
    successor.sign(&master).unwrap();
    let mut revoke = SessionRevocation {
        world_id: successor.world_id,
        actor_id: successor.actor_id,
        revoked_epoch: successor.session_epoch,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revoke.sign(&master).unwrap();
    (successor, revoke)
}

fn authority_post(kind: ControlKind, original: &[u8]) -> Vec<u8> {
    let mut request = format!(
        "POST {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
        kind.path(),
        original.len()
    )
    .into_bytes();
    request.extend_from_slice(original);
    request
}

fn finish(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(child.wait().unwrap().success());
}
fn posts(originals: &[Vec<u8>], certificate: &str) -> Vec<Vec<u8>> {
    originals.iter().map(|wire| {
        let mut post = format!(
            "POST /v1/intents HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Oasis7-Session-Certificate: {certificate}\r\n\r\n",
            wire.len()
        ).into_bytes();
        post.extend_from_slice(wire);
        post
    }).collect()
}

// Each receipt came from the same physical commit. Sequence two expired
// with an unavailable blob; historical retry must not acquire that object.
pub(super) fn retry_group(dir: &Path, child: &mut Child, wire: &[u8], expected: &[u8]) {
    let replacement = Client::ready(child, &dir.join("replacement"));
    let (cert, _) = group_tail::sign_original(
        world_wire_id(
            &replacement.world.world_id,
            &replacement.world.genesis_digest,
        ),
        true,
    );
    let originals: [Vec<u8>; 3] = serde_cbor::from_slice(wire).unwrap();
    let receipts: [IntentReceipt; 3] = serde_cbor::from_slice(expected).unwrap();
    for (i, receipt) in receipts.iter().enumerate() {
        assert_eq!(receipt.commit_tick.get(), COMMIT);
        assert_eq!(receipt.client_seq.get(), i as u64 + 1);
        assert_eq!(receipt.outcome_code, u16::from(i == 1));
        assert_eq!(
            receipt.original_intent_digest,
            *blake3::hash(&originals[i]).as_bytes()
        );
    }
    let posts = posts(&originals, &hex::encode(cert.encode()));
    verify_recovery(
        &replacement,
        &cert,
        &originals,
        &posts,
        &receipts,
        COMMIT,
        None,
    );
    finish(child);
}

fn verify_recovery(
    replacement: &Client,
    cert: &SessionDelegationCert,
    originals: &[Vec<u8>],
    posts: &[Vec<u8>],
    receipts: &[IntentReceipt],
    height: u64,
    withheld: Option<&[u8]>,
) {
    let last = originals.len() - 1;
    let expected = |kind, original: &[u8]| {
        ExpectedResponse::new(
            kind,
            replacement.world.clone(),
            hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
            original,
        )
        .unwrap()
    };
    let proof = verified_resume(replacement, cert, [90; 32]);
    assert_eq!(proof.payload().current_tick.get(), height);
    let ControlResult::Resume(resume) = &proof.payload().result else {
        panic!("resume proof")
    };
    assert_eq!(resume.records.len(), originals.len());
    assert_eq!(resume.last_committed_seq.unwrap().get(), last as u64 + 1);
    for (index, receipt) in receipts.iter().enumerate() {
        assert_eq!(
            proof.proves(index as u64 + 1, &originals[index]),
            Some(receipt)
        );
    }
    let record = proof.proves(last as u64 + 1, &originals[last]).unwrap();
    assert_eq!(record.commit_tick.get(), height);
    assert_eq!(record.outcome_code, 0);
    for _ in 0..2 {
        for index in last.saturating_sub(2)..=last {
            let body = replacement.response(&posts[index]);
            let ack =
                verify_response(&expected(ControlKind::Intent, &originals[index]), &body).unwrap();
            assert_eq!(ack.payload().current_tick.get(), height);
            let prior = proof.proves(index as u64 + 1, &originals[index]).unwrap();
            assert_eq!(ack.payload().result, ControlResult::Intent(prior.clone()));
            if index == last
                && let Some(bytes) = withheld
            {
                assert_eq!(body, bytes);
            }
        }
    }
}

fn verified_resume(
    replacement: &Client,
    cert: &SessionDelegationCert,
    key: [u8; 32],
) -> VerifiedResume {
    let certificate = hex::encode(cert.encode());
    let query = ResumeRequest {
        world_wire_id: cert.world_id,
        actor_pubkey: cert.actor_id,
        session_epoch: cert.session_epoch,
        requested_session_epoch: cert.session_epoch,
        nonce: 1u64.into(),
    };
    let raw = serde_json::to_vec(
        &sign_read_request(ControlKind::Resume.path(), query, &hex::encode(key)).unwrap(),
    )
    .unwrap();
    let get = format!(
        "GET /v1/sessions/resume HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Session-Certificate: {certificate}\r\nX-Oasis7-Signed-Request: {}\r\n\r\n",
        hex::encode(&raw)
    );
    let expected = ExpectedResponse::new(
        ControlKind::Resume,
        replacement.world.clone(),
        hex::encode(SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes()),
        &raw,
    )
    .unwrap();
    verify_response(&expected, &replacement.response(get.as_bytes()))
        .unwrap()
        .into_resume(cert.actor_id, cert.session_epoch)
        .unwrap()
}

fn resource_get(cert: &SessionDelegationCert, agent: &str, key: [u8; 32]) -> (Vec<u8>, Vec<u8>) {
    use oasis7_client_api::{orthogonal_control::SessionViewRequest, world_service::VIEW_PATH};
    let signed = sign_read_request(
        VIEW_PATH,
        SessionViewRequest {
            world_wire_id: cert.world_id,
            actor_pubkey: cert.actor_id,
            session_epoch: cert.session_epoch,
            nonce: 17u64.into(),
            agent_id: agent.into(),
        },
        &hex::encode(key),
    )
    .unwrap();
    let raw = serde_json::to_vec(&signed).unwrap();
    let request=format!("GET {VIEW_PATH} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Session-Certificate: {}\r\nX-Oasis7-Signed-Request: {}\r\n\r\n",hex::encode(cert.encode()),hex::encode(&raw)).into_bytes();
    (raw, request)
}

/// Keep the process fixture's pinned certificate and TLS carrier. The SDK
/// prepares a separate nonce and checks the service response independently.
fn check_native_view(
    client: &Client,
    cert: &SessionDelegationCert,
    expected: &oasis7_client_api::orthogonal_control::SessionView,
) {
    use oasis7_client_api::world_service::VIEW_PATH;
    use oasis7_game_client_sdk::orthogonal_native_client::{NativeViewQuery, NativeViewRequest};
    let config = NativeViewRequest {
        endpoint: "https://localhost".into(),
        world: client.world.clone(),
        service_public_key: hex::encode(
            SigningKey::from_bytes(&[68; 32]).verifying_key().to_bytes(),
        ),
        certificate_hex: hex::encode(cert.encode()),
        agent_id: BUILDER.into(),
        timeout_ms: Some(15000),
    };
    let query = NativeViewQuery::prepare(&config, &SigningKey::from_bytes(&[91; 32])).unwrap();
    let mut get = format!("GET {VIEW_PATH} HTTP/1.1\r\nHost: localhost\r\n");
    for (name, value) in query.headers() {
        get.push_str(&format!("{name}: {value}\r\n"));
    }
    get.push_str("\r\n");
    let view = query.verify(&client.response(get.as_bytes())).unwrap();
    let mut independent = expected.clone();
    independent.request.nonce = view.request.nonce;
    assert_eq!(view, independent);
}

#[path = "stage_s1_local_gateway_tests.rs"]
pub(super) mod gateway;

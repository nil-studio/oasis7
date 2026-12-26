use super::*;

pub(super) fn factory_group_wires(request: &mut IntentEnvelope) -> [Vec<u8>; 3] {
    use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
    let first = request.encode().unwrap();
    let session = SigningKey::from_bytes(&[90; 32]);
    let mut expired = request.clone();
    expired.client_seq = 2;
    expired.max_tick_expiry = 1;
    expired
        .blob_refs
        .push(BlobRef {
            cid: [7; 32],
            byte_len: 20,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
    expired.sign(&session).unwrap();
    request.client_seq = 3;
    request.action.action_id = ACTION_BUILD_ASSEMBLER_MK1.into();
    request.sign(&session).unwrap();
    [first, expired.encode().unwrap(), request.encode().unwrap()]
}

// Operate only on the disposable child's WAL after the kernel has reaped it.
// Each failed restart must leave every WAL byte available for inspection.
pub(super) fn exercise_damage(
    wal: &Path,
    durable: &BTreeMap<PathBuf, Vec<u8>>,
    mut restart: impl FnMut() -> KillOnDrop,
) {
    let segments: Vec<_> = durable
        .iter()
        .filter(|(key, _)| key.extension().is_some_and(|ext| ext == "seg"))
        .collect();
    let [(name, bytes)] = segments.as_slice() else {
        panic!("expected one paid WAL segment");
    };
    let path = wal.join(name);
    assert_eq!(&fs::read(&path).unwrap(), *bytes);
    for truncate in [false, true] {
        let mut damaged = bytes.to_vec();
        if truncate {
            damaged.pop().unwrap();
        } else {
            *damaged.last_mut().unwrap() ^= 1;
        }
        write_segment(&path, &damaged);
        let before = wal_bytes(wal);
        let mut rejected = restart();
        drop(rejected.0.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            if let Some(status) = rejected.0.try_wait().unwrap() {
                assert!(status.success(), "recovery rejection probe {status}");
                break;
            }
            assert!(Instant::now() < deadline, "corruption probe timed out");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(wal_bytes(wal), before);
    }
    // A genuine partial next header lies strictly above the guarded group.
    // The parent compares the whole repaired WAL to the original after retry.
    let mut torn = bytes.to_vec();
    torn.extend_from_slice(b"O7W1");
    write_segment(&path, &torn);
    assert_eq!(fs::metadata(path).unwrap().len(), bytes.len() as u64 + 4);
}

fn write_segment(path: &Path, bytes: &[u8]) {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

pub(super) fn sign_original(
    world_id: [u8; 16],
    resume: bool,
) -> (SessionDelegationCert, IntentEnvelope) {
    let master = SigningKey::from_bytes(&[72; 32]);
    let session = SigningKey::from_bytes(&[90; 32]);
    let mut certificate = SessionDelegationCert {
        world_id,
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY
            | if resume {
                oasis7_proto::orthogonal_intent::SCOPE_PROJECTION_READ
            } else {
                0
            },
        max_quota_spend: 100,
        master_signature: [0; 64],
    };
    certificate.sign(&master).unwrap();
    let mut request = IntentEnvelope {
        world_id,
        actor_id: certificate.actor_id,
        session_epoch: 0,
        client_seq: 1,
        max_tick_expiry: COMMIT,
        action: GameplayActionRequest {
            action_id: ACTION_BUILD_SMELTER_MK1.into(),
            target_agent_id: BUILDER.into(),
            actor_agent_id: None,
            player_id: PLAYER.into(),
            public_key: None,
            auth: None,
        },
        blob_refs: BlobRefList::default(),
        signature: [0; 64],
    };
    request.sign(&session).unwrap();
    (certificate, request)
}

// Query before reading stdin. A retry cannot populate the proof under test.
pub(super) fn check_resume_before_retry<C: FnMut() -> bool>(
    dir: &Path,
    host: &mut PaidGameplayHost<'_>,
    cert: &SessionDelegationCert,
    work: &mut AnchorRecoveryWork,
    limits: StageS1OriginalLimits,
    ctx: &mut ControlPageContext<'_, C>,
) {
    let wal = dir.join(WRITER_DIRECTORY).join("wal");
    let before = wal_bytes(&wal);
    let active = host
        .qualified_authority(cert.world_id, cert.actor_id, ctx)
        .unwrap()
        .1
        .unwrap();
    assert!(active.active);
    assert_eq!(active.session_pubkey, cert.session_pubkey);
    let query = oasis7_client_api::orthogonal_control::ResumeRequest {
        world_wire_id: cert.world_id,
        actor_pubkey: cert.actor_id,
        session_epoch: cert.session_epoch,
        nonce: 1u64.into(),
        requested_session_epoch: cert.session_epoch,
    };
    use oasis7_client_api::{
        orthogonal_response::{
            ControlKind, ControlResult, ExpectedResponse, MAX_RESPONSE_BYTES, verify_response,
        },
        world_service::sign_read_request,
    };
    use oasis7_world_service::orthogonal_auth::WorldAuthority;
    let authority = WorldAuthority::at_host_tick(
        host.world.as_deref().unwrap(),
        host.owner.writer.last_tick(),
    )
    .unwrap();
    let sign = |seed: u8| {
        serde_json::to_vec(
            &sign_read_request(ControlKind::Resume.path(), &query, &hex::encode([seed; 32]))
                .unwrap(),
        )
        .unwrap()
    };
    let raw = sign(90);
    let certificate = cert.encode();
    assert_paid_group_tail_err(
        &authority.authorize_resume_original(&sign(91), &certificate),
        "authority .authorize_resume_original(&sign(91), &certificate)",
    );
    let authorized = authority.authorize_resume_original(&raw, &certificate);
    if cert.allowed_scope_mask == SCOPE_GAMEPLAY {
        assert_paid_group_tail_err(&authorized, "authorized");
        assert!(matches!(
            host.resume_records(&query, &active, work, limits, ctx),
            Err(HostAdmissionError::Unauthorized("paid resume session"))
        ));
        assert_eq!(wal_bytes(&wal), before);
        return;
    }
    let authorized = authorized.unwrap();
    assert_eq!(authorized.original(), raw.as_slice());
    assert_eq!(authorized.session(), &active);
    let identity = authority.identity().clone();
    let service = SigningKey::from_bytes(&[68; 32]);
    let expected = |original: &[u8]| {
        ExpectedResponse::new(
            ControlKind::Resume,
            identity.clone(),
            hex::encode(service.verifying_key().to_bytes()),
            original,
        )
        .unwrap()
    };
    use oasis7_proto::memory_budget::MemoryClass;
    let public = hex::encode(service.verifying_key().to_bytes());
    let secret = hex::encode(service.to_bytes());
    let memory = ctx.memory_budget().clone();
    let baseline = memory.used();
    let limit = memory
        .reserve(usize::MAX, MemoryClass::Ordinary)
        .err()
        .unwrap()
        .admission_limit;
    let pressure = memory
        .reserve(
            limit - baseline - MAX_RESPONSE_BYTES + 1,
            MemoryClass::Ordinary,
        )
        .unwrap();
    let frames = work.frames;
    assert_paid_group_tail_err(
        &host.signed_resume_response(&authorized, &public, &secret, work, limits, ctx),
        "host.signed_resume_response(&authorized, &public, &secret, work, limi...",
    );
    assert_eq!(work.frames, frames);
    drop(pressure);
    let small_io = || ValueIoBudget {
        nodes_remaining: 1000,
        read_bytes_remaining: 16 << 20,
        write_bytes_remaining: 16 << 20,
    };
    let short_work = || CanonicalCborWorkV1 {
        visits_remaining: 262_144 - 1,
        bytes_remaining: 64 << 20,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 512,
    };
    {
        let mut io = small_io();
        let mut short =
            ControlPageContext::new(&memory, &mut io, short_work(), 1000, no_stop).unwrap();
        let Err(err) =
            host.signed_resume_response(&authorized, &public, &secret, work, limits, &mut short)
        else {
            panic!("short signing budget accepted")
        };
        assert!(
            format!("{err:?}").contains("control consumer visits"),
            "{err:?}"
        );
        assert!(short.is_poisoned());
        assert_eq!(work.frames, frames);
    }
    assert_eq!(memory.used(), baseline);
    let response = {
        let response = host
            .signed_resume_response(&authorized, &public, &secret, work, limits, ctx)
            .unwrap();
        assert!(response.uses_budget(&memory));
        assert_eq!(response.reserved_bytes(), MAX_RESPONSE_BYTES);
        assert_eq!(memory.used(), baseline + MAX_RESPONSE_BYTES);
        response
    };
    #[cfg(target_os = "linux")]
    {
        use oasis7_world_service::orthogonal_blob::CurrentWorld;
        use resume_http::{ResumeHttp, ResumeOwner};
        let proof = Recovery {
            checkpoint: RetentionCheckpoint {
                commit_tick: host.owner.writer.last_tick(),
                root_digest: ctx.root_digest(&host.roots).unwrap(),
            },
            references: std::iter::empty::<BlobDescriptor>(),
        };
        let owner =
            ResumeOwner::recover(host, LocalCasStore::new(dir.join("cas")), proof, ctx).unwrap();
        let http = ResumeHttp::new(&owner, &service, Duration::from_secs(10)).unwrap();
        let admitted = memory.used();
        let wire = format!(
            "GET {} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",
            ControlKind::Resume.path(),
            hex::encode(&raw),
            hex::encode(&certificate)
        );
        // Leave room for the native carrier and reply, but not the Host's
        // 64-record signing scratch. This must not consume a WAL scan or
        // turn a retryable admission refusal into a storage outage.
        let remaining = 1 << 20;
        let pressure = memory
            .reserve(limit - admitted - remaining, MemoryClass::Ordinary)
            .unwrap();
        let before_refusal = (work.frames, work.bytes, work.metadata_ops);
        let rejected = tls_sequence(&http, &[wire.as_bytes().to_vec()], work, limits, ctx);
        let rejected = std::str::from_utf8(&rejected[0]).unwrap();
        assert!(
            rejected.starts_with("HTTP/1.1 429 Rejected\r\n"),
            "{rejected}"
        );
        assert!(rejected.contains("\r\nRetry-After: 1\r\n"));
        assert!(rejected.ends_with("\r\n\r\n"));
        assert_eq!((work.frames, work.bytes, work.metadata_ops), before_refusal);
        drop(pressure);
        assert_eq!(memory.used(), admitted);
        // A poisoned control context cannot be retried on this writer cut.
        let mut io = small_io();
        let mut short =
            ControlPageContext::new(&memory, &mut io, short_work(), 1000, no_stop).unwrap();
        // The control context owns its reservation until it is dropped,
        // even when its work budget has been poisoned.
        let with_short_context = memory.used();
        let unavailable =
            tls_sequence(&http, &[wire.as_bytes().to_vec()], work, limits, &mut short);
        let unavailable = std::str::from_utf8(&unavailable[0]).unwrap();
        assert!(
            unavailable.starts_with("HTTP/1.1 503 Rejected\r\n"),
            "{unavailable}"
        );
        assert!(!unavailable.contains("Retry-After:"));
        assert!(unavailable.ends_with("\r\n\r\n"));
        assert!(short.is_poisoned());
        assert_eq!((work.frames, work.bytes, work.metadata_ops), before_refusal);
        assert_eq!(memory.used(), with_short_context);
        drop(short);
        assert_eq!(memory.used(), admitted);
        let mut input = wire.as_bytes();
        let reply = http.prepare(&mut input, work, limits, ctx).unwrap();
        assert!(input.is_empty());
        assert_eq!(memory.used(), admitted + MAX_RESPONSE_BYTES);
        // The producer has released its writer before any response bytes.
        owner
            .with_current(|now| {
                assert_eq!(now.identity(), &identity);
                Ok(())
            })
            .unwrap();
        let mut received = Vec::new();
        reply.write_to(&mut received).unwrap();
        assert_eq!(memory.used(), admitted);
        let before_tls = work.metadata_ops;
        let originals: [Vec<u8>; 3] = if active.current_tick == COMMIT {
            serde_cbor::from_slice(&fs::read(dir.join("signed-intent")).unwrap()).unwrap()
        } else {
            ["signed-40", "signed-41", "signed-intent"]
                .map(|name| fs::read(dir.join(name)).unwrap())
        };
        let mut requests = vec![wire.into_bytes()];
        for original in &originals {
            let mut post = format!(
                "POST {} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",
                ControlKind::Intent.path(), original.len(), hex::encode(&certificate)
            ).into_bytes();
            post.extend_from_slice(original);
            requests.push(post);
        }
        let replies = tls_sequence(&http, &requests, work, limits, ctx);
        let tls_reply = &replies[0];
        let segments = before
            .keys()
            .filter(|p| p.extension().is_some_and(|ext| ext == "seg"))
            .count() as u64;
        assert_eq!(
            before_tls - work.metadata_ops,
            4 * tls_scan_metadata(segments)
        );
        assert_eq!(memory.used(), admitted);
        assert_eq!(tls_reply, &received);
        let (headers, body) = std::str::from_utf8(&received)
            .unwrap()
            .split_once("\r\n\r\n")
            .unwrap();
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(
            headers
                .lines()
                .any(|line| line == format!("Content-Length: {}", body.len()))
        );
        assert_eq!(body.as_bytes(), response.as_slice());
        let proof = verify_response(&expected(&raw), body.as_bytes())
            .unwrap()
            .into_resume(cert.actor_id, cert.session_epoch)
            .unwrap();
        assert_eq!(replies.len(), 4);
        for (original, reply) in originals.iter().zip(&replies[1..]) {
            let (head, json) = std::str::from_utf8(reply)
                .unwrap()
                .split_once("\r\n\r\n")
                .unwrap();
            assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
            let binding = ExpectedResponse::new(
                ControlKind::Intent,
                identity.clone(),
                public.clone(),
                original,
            )
            .unwrap();
            let ack = verify_response(&binding, json.as_bytes()).unwrap();
            assert_eq!(ack.payload().current_tick.get(), active.current_tick);
            let ControlResult::Intent(receipt) = &ack.payload().result else {
                panic!("expected intent ACK")
            };
            let seq = IntentEnvelope::decode(original).unwrap().client_seq;
            assert_eq!(proof.proves(seq, original), Some(receipt));
        }
        owner
            .with_current(|now| {
                assert_eq!(now.tick(), active.current_tick);
                let after = now.authorize_resume_original(&raw, &certificate).unwrap();
                assert_eq!(after.session(), &active);
                Ok(())
            })
            .unwrap();
    };
    let mut different = raw.clone();
    different.push(b' ');
    assert_paid_group_tail_err(
        &verify_response(&expected(&different), &response),
        "verify_response(&expected(&different), &response)",
    );
    let verified = verify_response(&expected(&raw), &response)
        .unwrap()
        .into_resume(cert.actor_id, cert.session_epoch)
        .unwrap();
    drop(response);
    assert_eq!(memory.used(), baseline);
    let height = verified.payload().current_tick.get();
    let ControlResult::Resume(resume) = &verified.payload().result else {
        panic!("expected resume response")
    };
    let slot = &host.owner.watermarks.slots()[0];
    assert_eq!(height, host.owner.writer.last_tick());
    assert_eq!(height, host.owner.watermarks.binding.tick);
    assert_eq!(resume.actor_pubkey, cert.actor_id);
    assert_eq!(resume.session_epoch, cert.session_epoch);
    assert_eq!(resume.last_committed_seq.unwrap().get(), slot.last_seq);
    assert_eq!(resume.records.len() as u64, slot.last_seq);
    assert_eq!(
        resume.records.last().unwrap().receipt_hash,
        slot.receipt_hash
    );
    for (index, receipt) in resume.records.iter().enumerate() {
        let seq = index as u64 + 1;
        assert_eq!(receipt.actor_pubkey, cert.actor_id);
        assert_eq!(receipt.session_epoch, cert.session_epoch);
        assert_eq!(receipt.client_seq.get(), seq);
        assert_eq!(
            receipt.commit_tick.get(),
            if height == COMMIT { COMMIT } else { seq + 1 }
        );
    }
    if height == COMMIT {
        let originals: [Vec<u8>; 3] =
            serde_cbor::from_slice(&fs::read(dir.join("signed-intent")).unwrap()).unwrap();
        assert_eq!(resume.records.len(), 3);
        for (receipt, wire) in resume.records.iter().zip(originals) {
            assert_eq!(
                verified.proves(receipt.client_seq.get(), &wire),
                Some(receipt)
            );
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(&wire).as_bytes()
            );
        }
        assert_eq!(
            ctx.canonical_bytes(&resume.records, 8192)
                .unwrap()
                .as_slice(),
            fs::read(dir.join("original-receipt")).unwrap()
        );
    } else {
        assert_eq!(height, 43);
        for (index, original, expected) in [
            (39, "signed-40", "receipt-40"),
            (40, "signed-41", "expired-receipt"),
            (41, "signed-intent", "original-receipt"),
        ] {
            let receipt = &resume.records[index];
            let wire = fs::read(dir.join(original)).unwrap();
            assert_eq!(
                verified.proves(receipt.client_seq.get(), &wire),
                Some(receipt)
            );
            assert_eq!(receipt.outcome_code, u16::from(index == 40));
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(&wire).as_bytes()
            );
            assert_eq!(
                ctx.canonical_bytes(receipt, 2048).unwrap().as_slice(),
                fs::read(dir.join(expected)).unwrap()
            );
        }
    }
    assert_eq!(wal_bytes(&wal), before);
}

#[cfg(target_os = "linux")]
fn tls_sequence<C: FnMut() -> bool>(
    http: &resume_http::ResumeHttp<'_, '_, '_>,
    requests: &[Vec<u8>],
    work: &mut AnchorRecoveryWork,
    limits: StageS1OriginalLimits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Vec<Vec<u8>> {
    use oasis7_world_service::orthogonal_blob_data_http::NativeTlsProfile;
    use rustls::{
        ClientConfig, ClientConnection, RootCertStore, StreamOwned,
        crypto::ring::{default_provider, kx_group::SECP256R1},
        pki_types::{PrivatePkcs8KeyDer, ServerName},
    };
    use std::net::{TcpListener, TcpStream};
    // Fresh test-only leaf. The client trusts only this certificate and checks localhost.
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let profile = NativeTlsProfile::new(
        vec![leaf.der().clone()],
        PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        vec![b"h2".to_vec(), b"http/1.1".to_vec()],
    )
    .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(leaf.der().clone()).unwrap();
    let mut crypto = default_provider();
    crypto.kx_groups = vec![SECP256R1];
    let mut config = ClientConfig::builder_with_provider(Arc::new(crypto))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = http
        .listen_with_gameplay_and_cas(listener, &profile, "localhost", &[])
        .unwrap();
    requests
        .iter()
        .map(|request| {
            let client =
                ClientConnection::new(config.clone(), ServerName::try_from("localhost").unwrap())
                    .unwrap();
            let socket = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(12)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(12)))
                .unwrap();
            thread::scope(|scope| {
                let recv = scope.spawn(move || {
                    let mut stream = StreamOwned::new(client, socket);
                    stream.write_all(request).unwrap();
                    stream.flush().unwrap();
                    assert_eq!(stream.conn.alpn_protocol(), Some(b"http/1.1".as_slice()));
                    let mut received = Vec::new();
                    stream
                        .take(65536 + 1024)
                        .read_to_end(&mut received)
                        .unwrap();
                    received
                });
                endpoint.serve_next(work, limits, ctx).unwrap();
                recv.join().unwrap()
            })
        })
        .collect()
}

pub(super) fn assert_each_build_paid_once(
    world: &World,
    initial_material: &BTreeMap<&str, i64>,
    initial_electricity: i64,
    request: &IntentEnvelope,
) {
    let starts: Vec<_> = world
        .journal()
        .events
        .iter()
        .filter_map(|event| match &event.body {
            WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { site_id, spec, .. }) => {
                Some((site_id.as_str(), spec))
            }
            _ => None,
        })
        .collect();
    let expected: &[&str] = if matches!(request.client_seq, 3 | 42) {
        &["site-smelter", "site-assembler"]
    } else {
        assert_eq!(world.state().pending_factory_builds.len(), 1);
        &["site-smelter"]
    };
    assert_eq!(
        starts.iter().map(|(site, _)| *site).collect::<Vec<_>>(),
        expected
    );
    let electricity = 10 * starts.len() as i64;
    assert_eq!(
        world
            .agent_resource_balance(BUILDER, ResourceKind::Electricity)
            .unwrap(),
        initial_electricity - electricity
    );
    let ledger = MaterialLedgerId::agent(BUILDER);
    let mut spend = u64::try_from(electricity).unwrap();
    let mut remaining = initial_material.clone();
    for (_, spec) in starts {
        for stack in &spec.build_cost {
            *remaining.get_mut(stack.kind.as_str()).unwrap() -= stack.amount;
            spend += u64::try_from(stack.amount).unwrap();
        }
    }
    for (kind, amount) in remaining {
        assert_eq!(world.ledger_material_balance(&ledger, kind), amount);
    }
    let authority = world
        .stage_s1_session_authority(request.world_id, request.actor_id, request.max_tick_expiry)
        .unwrap()
        .unwrap();
    assert_eq!(authority.cumulative_quota_spend, spend);
}

fn assert_paid_group_tail_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

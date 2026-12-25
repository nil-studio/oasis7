use super::*;
use oasis7_client_api::world_service::{
    SignedReadRequest, private_goal::verify_owner_signature_strict,
};
use serde_json::{Value, json};
use std::{
    io::{Cursor, Write},
    net::{TcpListener, TcpStream},
    thread,
};
fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}
fn world() -> WorldIdentity {
    WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    }
}
fn ticket() -> UploadTicket {
    UploadTicket {
        generation: [4; 32],
        token: [5; 32],
        lifetime_ms: 10000,
    }
}
fn leaf(index: u64, bytes: &[u8]) -> [u8; 32] {
    let mut h = blake3::Hasher::new_derive_key("oasis7.cas.chunk.v1");
    h.update(&index.to_le_bytes());
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
    *h.finalize().as_bytes()
}
struct Source {
    bytes: Cursor<Vec<u8>>,
    proofs: Vec<Vec<[u8; 32]>>,
}
impl Read for Source {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        assert!(
            !self.proofs.is_empty(),
            "AlreadyPresent must not read source"
        );
        self.bytes.read(out)
    }
}
impl UploadSource for Source {
    fn proof(&mut self, index: u32) -> io::Result<Vec<[u8; 32]>> {
        Ok(self.proofs[index as usize].clone())
    }
}
fn fixture(two: bool) -> (PresignRequest, Vec<u8>, Source) {
    let data = vec![42; if two { CHUNK_BYTES + 1 } else { 7 }];
    let left = leaf(0, &data[..data.len().min(CHUNK_BYTES)]);
    let (root, proofs) = if two {
        let right = leaf(1, &data[CHUNK_BYTES..]);
        let mut h = blake3::Hasher::new_derive_key("oasis7.cas.parent.v1");
        h.update(&left);
        h.update(&right);
        (*h.finalize().as_bytes(), vec![vec![right], vec![left]])
    } else {
        (left, vec![vec![]])
    };
    let request = PresignRequest {
        world_wire_id: world_wire_id("world", "genesis"),
        actor_pubkey: key(7).verifying_key().to_bytes(),
        session_epoch: 0,
        nonce: u64::MAX.into(),
        cid: *blake3::hash(&data).as_bytes(),
        byte_len: data.len() as u32,
        kind: 1,
        proof_root: root,
    };
    let mut cert = SessionDelegationCert {
        world_id: request.world_wire_id,
        actor_id: request.actor_pubkey,
        session_pubkey: key(8).verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 10000,
        allowed_scope_mask: SCOPE_BLOB_UPLOAD,
        max_quota_spend: 10,
        master_signature: [0; 64],
    };
    cert.sign(&key(7)).unwrap();
    (
        request,
        cert.encode().to_vec(),
        Source {
            bytes: Cursor::new(data),
            proofs,
        },
    )
}
fn expected(raw: &[u8], r: &PresignRequest, t: Option<UploadTicket>) -> ExpectedStorageReply {
    ExpectedStorageReply::new(
        world(),
        hex::encode(key(9).verifying_key().to_bytes()),
        raw,
        r.clone(),
        t,
    )
    .unwrap()
}
type RequestFrame = (String, Vec<(String, String)>, Vec<u8>);
fn read_request(stream: &mut TcpStream) -> io::Result<RequestFrame> {
    let mut h = Vec::new();
    while !h.ends_with(b"\r\n\r\n") {
        assert!(h.len() < 16384);
        let mut b = [0];
        stream.read_exact(&mut b)?;
        h.push(b[0]);
    }
    let text = String::from_utf8(h).unwrap();
    let mut lines = text.split("\r\n");
    let path = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned();
    let headers: Vec<_> = lines
        .filter_map(|x| {
            x.split_once(':')
                .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .unwrap()
        .1
        .parse()
        .unwrap();
    let mut body = vec![0; len];
    stream.read_exact(&mut body)?;
    Ok((path, headers, body))
}
fn send(stream: &mut TcpStream, body: &[u8]) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    for part in body.chunks(37) {
        stream.write_all(part)?;
    }
    Ok(())
}
struct Server {
    finished: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn join(mut self, case: u8) {
        self.finished.store(true, Ordering::Release);
        self.thread
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|error| panic!("upload fixture case {case}: {error:?}"));
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
// Test service signs fixture storage assertions; it is not a Host or real CAS installation.
fn serve(listener: TcpListener, request: PresignRequest, case: u8) -> Server {
    let finished = Arc::new(AtomicBool::new(false));
    let stopped = finished.clone();
    let thread = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let accept = || {
            loop {
                match listener.accept() {
                    Ok((s, _)) => {
                        s.set_nonblocking(false).unwrap();
                        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                        s.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
                        return Some(s);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        if case == 5 && stopped.load(Ordering::Acquire) {
                            return None;
                        }
                        assert!(Instant::now() < deadline, "upload fixture case {case}");
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        };
        let Some(mut socket) = accept() else { return };
        let (path, headers, raw) = match read_request(&mut socket) {
            Ok(request) => request,
            Err(error) if case == 5 => {
                assert!(matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                ));
                return;
            }
            Err(error) => panic!("upload fixture case {case}: {error}"),
        };
        assert_eq!(path, PRESIGN_PATH);
        assert_eq!(
            headers
                .iter()
                .find(|(k, _)| k == "x-oasis7-session-certificate")
                .unwrap()
                .1,
            hex::encode(fixture(false).1)
        );
        let original: SignedReadRequest<PresignRequest> = serde_json::from_slice(&raw).unwrap();
        assert_eq!(original.request, request);
        verify_owner_signature_strict(
            PRESIGN_PATH,
            &original.request,
            &original.subject_public_key,
            &original.signature_hex,
        )
        .unwrap();
        if case == 5 {
            thread::sleep(Duration::from_millis(150));
            let signed = expected(&raw, &request, None)
                .sign(
                    100,
                    StorageResult::AlreadyPresent,
                    &hex::encode(key(9).to_bytes()),
                )
                .unwrap();
            // A client ignoring the deadline receives valid success, not a disconnect.
            let _ = send(&mut socket, &serde_json::to_vec(&signed).unwrap());
            return;
        }
        if case == 11 {
            let mut expired = ticket();
            expired.lifetime_ms = 1;
            let signed = expected(&raw, &request, None)
                .sign(
                    100,
                    StorageResult::Upload(expired),
                    &hex::encode(key(9).to_bytes()),
                )
                .unwrap();
            thread::sleep(Duration::from_millis(10));
            send(&mut socket, &serde_json::to_vec(&signed).unwrap()).unwrap();
            return;
        }
        if case >= 6 {
            let good = expected(&raw, &request, None)
                .sign(
                    100,
                    StorageResult::AlreadyPresent,
                    &hex::encode(key(9).to_bytes()),
                )
                .unwrap();
            let mut body = serde_json::to_vec(&good).unwrap();
            let headers = match case {
                6 => format!(
                    "Content-Type: application/json\r\nContent-Length: {}\r\nContent-Length: {}\r\n",
                    body.len(),
                    body.len()
                ),
                7 => {
                    let mut value = serde_json::to_value(&good).unwrap();
                    value["payload"]["extra"] = json!(1);
                    body = serde_json::to_vec(&value).unwrap();
                    format!(
                        "Content-Type: application/json\r\nContent-Length: {}\r\n",
                        body.len()
                    )
                }
                8 => {
                    body.resize(MAX_DATA_REPLY + 1, b' ');
                    format!(
                        "Content-Type: application/json\r\nContent-Length: {}\r\n",
                        body.len()
                    )
                }
                9 => format!(
                    "Content-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n",
                    body.len()
                ),
                _ => String::from("Content-Type: application/json\r\n"),
            };
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\n{headers}Connection: close\r\n\r\n"
            );
            let _ = socket.write_all(&body);
            return;
        }
        let result = if case == 1 || case == 3 {
            StorageResult::AlreadyPresent
        } else {
            StorageResult::Upload(ticket())
        };
        let mut signed = expected(&raw, &request, None)
            .sign(100, result, &hex::encode(key(9).to_bytes()))
            .unwrap();
        if case == 3 {
            signed.payload.request.cid = [3; 32];
        }
        send(&mut socket, &serde_json::to_vec(&signed).unwrap()).unwrap();
        drop(socket);
        if case == 1 || case == 3 {
            return;
        }
        let mut socket = accept().expect("upload phase requires a real request");
        let (path, headers, body) = read_request(&mut socket).unwrap();
        assert_eq!(path, UPLOAD_PATH);
        assert_eq!(
            headers
                .iter()
                .find(|(k, _)| k == "x-oasis7-signed-request")
                .unwrap()
                .1,
            hex::encode(&raw)
        );
        assert_eq!(
            headers
                .iter()
                .find(|(k, _)| k == "x-oasis7-upload-token")
                .unwrap()
                .1,
            format!("{}.{}", hex::encode([4; 32]), hex::encode([5; 32]))
        );
        let mut at = 0;
        let mut hash = blake3::Hasher::new();
        let depth = request
            .byte_len
            .div_ceil(CHUNK_BYTES as u32)
            .next_power_of_two()
            .trailing_zeros() as usize;
        for index in 0..request.byte_len.div_ceil(CHUNK_BYTES as u32) {
            assert_eq!(
                u32::from_le_bytes(body[at..at + 4].try_into().unwrap()),
                index
            );
            let len = u32::from_le_bytes(body[at + 4..at + 8].try_into().unwrap()) as usize;
            at += 8 + depth * 32;
            hash.update(&body[at..at + len]);
            at += len;
        }
        assert_eq!(at, body.len());
        assert_eq!(hash.finalize().as_bytes(), &request.cid);
        if case == 4 {
            return;
        }
        let mut signed = expected(&raw, &request, Some(ticket()))
            .sign(
                110,
                StorageResult::Stored(ticket()),
                &hex::encode(key(9).to_bytes()),
            )
            .unwrap();
        if case == 2 {
            signed.signature_hex = "00".repeat(64);
        }
        send(&mut socket, &serde_json::to_vec(&signed).unwrap()).unwrap();
    });
    Server {
        finished,
        thread: Some(thread),
    }
}
fn network(case: u8, two: bool) -> bool {
    network_with_timeout(
        case,
        two,
        Duration::from_millis(if case == 5 { 50 } else { 5000 }),
    )
}
fn network_with_timeout(case: u8, two: bool, timeout: Duration) -> bool {
    let (r, cert, mut source) = fixture(two);
    if case == 1 {
        source.proofs.clear();
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = UploadConfig {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        world: world(),
        service_public_key: hex::encode(key(9).verifying_key().to_bytes()),
        timeout,
    };
    let server = serve(listener, r.clone(), case);
    let result = upload_blob(&config, r, &cert, &key(8), source);
    server.join(case);
    if case == 5 && timeout == Duration::from_nanos(1) {
        assert_eq!(
            result.as_ref().err().map(String::as_str),
            Some("upload deadline")
        );
    }
    if case == 11 {
        assert_eq!(
            result.as_ref().err().map(String::as_str),
            Some("upload deadline")
        );
    }
    if let Ok(reply) = &result {
        assert!(matches!(
            reply.reply().result,
            StorageResult::Stored(_) | StorageResult::AlreadyPresent
        ));
    }
    result.is_ok()
}
#[test]
fn native_upload_real_two_chunk_frames_and_stored() {
    assert!(network(0, true));
}
#[test]
fn native_upload_already_present_never_reads_source() {
    assert!(network(1, false));
}
#[test]
fn native_upload_bad_presign_and_bad_stored_never_succeed() {
    assert!(!network(3, false));
    assert!(!network(2, true));
}
#[test]
fn native_upload_disconnect_and_absolute_deadline_remain_unknown() {
    assert!(!network(4, true));
    assert!(!network(5, false));
}
#[test]
fn native_upload_deadline_before_connect_does_not_require_a_server_request() {
    assert!(!network_with_timeout(5, false, Duration::from_nanos(1)));
}
#[test]
fn native_upload_valid_late_tcp_response_cannot_complete_after_absolute_deadline() {
    let (request, cert, _) = fixture(false);
    let raw = serde_json::to_vec(
        &sign_read_request(PRESIGN_PATH, &request, &hex::encode(key(8).to_bytes())).unwrap(),
    )
    .unwrap();
    let expected = expected(&raw, &request, None);
    let client = crate::formal_read_http_client(Duration::from_secs(5)).unwrap();
    for expired in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}{PRESIGN_PATH}", listener.local_addr().unwrap());
        let server = serve(listener, request.clone(), 5);
        let deadline = Instant::now() + Duration::from_millis(if expired { 50 } else { 5000 });
        let late = client
            .post(url)
            .header("x-oasis7-session-certificate", hex::encode(&cert))
            .body(raw.clone())
            .send()
            .unwrap();
        let result = response(late, &expected, deadline);
        if expired {
            assert_eq!(result.err().as_deref(), Some("upload deadline"));
        } else {
            assert!(matches!(
                result.unwrap().payload().result,
                StorageResult::AlreadyPresent
            ));
        }
        server.join(5);
    }
}
#[test]
fn native_upload_deadline_fixture_reaps_partial_header_and_body_cancellation() {
    for partial in [
        b"POST /v1/blobs/presign HTTP/1.1\r\nContent-Len".as_slice(),
        b"POST /v1/blobs/presign HTTP/1.1\r\nContent-Length: 20\r\n\r\n{",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = serve(listener, fixture(false).0, 5);
        socket.write_all(partial).unwrap();
        socket.shutdown(std::net::Shutdown::Write).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        server.join(5);
    }
}
#[test]
fn native_upload_source_proof_cid_length_and_tail_are_checked() {
    for mode in 0..4 {
        let (mut r, _, mut source) = fixture(false);
        match mode {
            0 => r.cid = [1; 32],
            1 => r.proof_root = [1; 32],
            2 => source.bytes.get_mut().push(1),
            _ => {
                source.bytes.get_mut().pop();
            }
        }
        let complete = Arc::new(AtomicBool::new(false));
        let mut reader = Frames::new(
            source,
            &r,
            Instant::now() + Duration::from_secs(1),
            complete.clone(),
        );
        let copy_err = io::copy(&mut reader, &mut io::sink()).unwrap_err();
        assert!(
            matches!(
                copy_err.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ),
            "{copy_err}"
        );
        assert!(!complete.load(Ordering::Acquire));
    }
}
#[test]
fn native_upload_reply_full_binding_closed_shapes_and_strict_keys() {
    let (r, _, _) = fixture(false);
    let raw = b"original JSON bytes";
    let e = expected(raw, &r, None);
    let good = e
        .sign(
            u64::MAX,
            StorageResult::Upload(ticket()),
            &hex::encode(key(9).to_bytes()),
        )
        .unwrap();
    let bytes = serde_json::to_vec(&good).unwrap();
    assert_eq!(
        e.verify(&bytes).unwrap().payload().current_tick.get(),
        u64::MAX
    );
    for mode in 0..11 {
        let mut p = good.payload.clone();
        match mode {
            0 => p.world.genesis_digest = "other".into(),
            1 => p.world_wire_id = [3; 16],
            2 => p.service_public_key = hex::encode(key(3).verifying_key().to_bytes()),
            3 => p.request.actor_pubkey = [3; 32],
            4 => p.request.nonce = 1.into(),
            5 => p.request.proof_root = [3; 32],
            6 => p.request.byte_len += 1,
            7 => p.request.cid = [3; 32],
            8 => p.request.session_epoch += 1,
            9 => p.request.kind = if p.request.kind == 1 { 2 } else { 1 },
            _ => p.schema_revision = 2,
        }
        let signed = oasis7_client_api::world_service::sign_service_response(
            PRESIGN_PATH,
            good.request_digest.clone(),
            p,
            &hex::encode(key(9).to_bytes()),
        )
        .unwrap();
        assert_eq!(
            e.verify(&serde_json::to_vec(&signed).unwrap())
                .err()
                .unwrap(),
            "storage reply binding",
            "resigned mode {mode}"
        );
    }
    let wrong_route = oasis7_client_api::world_service::sign_service_response(
        UPLOAD_PATH,
        good.request_digest.clone(),
        good.payload.clone(),
        &hex::encode(key(9).to_bytes()),
    )
    .unwrap();
    assert_eq!(
        e.verify(&serde_json::to_vec(&wrong_route).unwrap())
            .err()
            .unwrap(),
        "invalid private goal owner signature"
    );
    for field in [
        "schema_revision",
        "world",
        "world_wire_id",
        "service_public_key",
        "request",
        "result",
    ] {
        let mut value = serde_json::to_value(&good).unwrap();
        value["payload"][field] = Value::Null;
        assert_eq!(
            e.verify(&serde_json::to_vec(&value).unwrap())
                .err()
                .unwrap(),
            "storage reply JSON",
            "{field}"
        );
    }
    let mut value = serde_json::to_value(&good).unwrap();
    value["extra"] = json!(1);
    let extra_err = e
        .verify(&serde_json::to_vec(&value).unwrap())
        .err()
        .unwrap();
    assert!(
        extra_err == "unknown storage field" || extra_err == "storage reply JSON",
        "{extra_err}"
    );
    assert_eq!(
        e.verify(
            format!(
                "{{\"request_digest\":\"x\",{}",
                std::str::from_utf8(&bytes).unwrap().trim_start_matches('{')
            )
            .as_bytes()
        )
        .err()
        .unwrap(),
        "storage reply JSON"
    );
    assert_eq!(
        expected(b"different", &r, None)
            .verify(&bytes)
            .err()
            .unwrap(),
        "storage request digest"
    );
    assert_eq!(
        expected(raw, &r, Some(ticket()))
            .verify(&bytes)
            .err()
            .unwrap(),
        "storage request digest"
    );
    let mut other = ticket();
    other.token = [6; 32];
    let stored = expected(raw, &r, Some(ticket()))
        .sign(
            1,
            StorageResult::Stored(ticket()),
            &hex::encode(key(9).to_bytes()),
        )
        .unwrap();
    assert_eq!(
        expected(raw, &r, Some(other))
            .verify(&serde_json::to_vec(&stored).unwrap())
            .err()
            .unwrap(),
        "storage reply phase/token"
    );
    let weak_svc_err =
        ExpectedStorageReply::new(world(), hex::encode([0; 32]), raw, r.clone(), None)
            .err()
            .unwrap();
    assert_eq!(weak_svc_err, "service key");
    assert_eq!(
        e.verify(&vec![b' '; MAX_DATA_REPLY + 1]).err().unwrap(),
        "storage reply JSON"
    );
}

#[test]
fn native_upload_borrowed_trust_and_certificate_bounds_precede_network() {
    let (r, cert, _) = fixture(false);
    let base_world = world();
    let base_service_pk = hex::encode(key(9).verifying_key().to_bytes());
    for mode in 0..6 {
        let mut config = UploadConfig {
            endpoint: "http://127.0.0.1:1".into(),
            world: base_world.clone(),
            service_public_key: base_service_pk.clone(),
            timeout: Duration::from_secs(1),
        };
        let mut certificate = cert.clone();
        match mode {
            0 => config.world.world_id = "w".repeat(513),
            1 => config.world.genesis_digest = "g".repeat(513),
            2 => config.service_public_key = "a".repeat(65),
            3 => certificate.push(0),
            4 => config.endpoint = "http://localhost:1".into(),
            _ => config.endpoint = "http://192.0.2.1:1".into(),
        }
        let source = fixture(false).2;
        let error = upload_blob(&config, r.clone(), &certificate, &key(8), source)
            .err()
            .unwrap();
        assert!(!error.contains("connect"), "{error}");
    }
}

#[test]
fn native_upload_real_tcp_duplicate_unknown_oversize_encoding_and_missing_length_rejected() {
    for case in 6..=10 {
        assert!(!network(case, false), "carrier {case}");
    }
}

#[test]
fn native_upload_strict_verification_cannot_return_after_deadline() {
    let (r, _, _) = fixture(false);
    let e = expected(b"raw", &r, None);
    let signed = e
        .sign(
            100,
            StorageResult::AlreadyPresent,
            &hex::encode(key(9).to_bytes()),
        )
        .unwrap();
    let bytes = serde_json::to_vec(&signed).unwrap();
    let deadline = Instant::now() + Duration::from_millis(10);
    let result = before_deadline(deadline, || {
        let verified = e.verify(&bytes)?;
        thread::sleep(Duration::from_millis(20));
        Ok(verified)
    });
    assert_eq!(result.err().unwrap(), "upload deadline");
    assert_eq!(
        before_deadline(Instant::now(), || e.verify(&bytes))
            .err()
            .unwrap(),
        "upload deadline"
    );
}

#[test]
fn native_upload_transport_ticket_timeout_is_independent_of_operation_timeout() {
    assert!(!network(11, false));
    let (r, _, _) = fixture(false);
    let e = expected(b"raw", &r, None);
    let good = e
        .sign(
            100,
            StorageResult::Upload(ticket()),
            &hex::encode(key(9).to_bytes()),
        )
        .unwrap();
    let base_ticket = ticket();
    for mode in 0..4 {
        let mut t = base_ticket.clone();
        match mode {
            0 => t.token = [0; 32],
            1 => t.generation = [0; 32],
            2 => t.lifetime_ms = 0,
            _ => t.lifetime_ms = 120001,
        }
        let mut p = good.payload.clone();
        p.result = StorageResult::Upload(t);
        let signed = oasis7_client_api::world_service::sign_service_response(
            PRESIGN_PATH,
            good.request_digest.clone(),
            p,
            &hex::encode(key(9).to_bytes()),
        )
        .unwrap();
        assert_eq!(
            e.verify(&serde_json::to_vec(&signed).unwrap())
                .err()
                .unwrap(),
            "invalid transport ticket",
            "ticket {mode}"
        );
    }
}

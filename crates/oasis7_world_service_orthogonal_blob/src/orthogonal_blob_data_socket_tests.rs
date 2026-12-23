use super::*;
use crate::orthogonal_blob_data_http::NativeDataListener;
use crate::orthogonal_blob_data_http::data_socket::NativeDataSockets;
use std::io::Read;

fn handshake(address: std::net::SocketAddr, protocol: &[u8]) -> (ClientConnection, TcpStream) {
    let (_, client) = verified_ring_pair_for(protocol);
    let socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(6)))
        .unwrap();
    (client, socket)
}

fn send(mut client: ClientConnection, mut socket: TcpStream, request: &[u8]) -> Vec<u8> {
    client.writer().write_all(request).unwrap();
    while client.wants_write() {
        assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
    }
    // Drain each flight before a large signed control reply fills the
    // client's bounded TLS plaintext queue.
    let mut reply = Vec::new();
    loop {
        assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
        let state = client.process_new_packets().unwrap();
        let start = reply.len();
        reply.resize(start + state.plaintext_bytes_to_read(), 0);
        client.reader().read_exact(&mut reply[start..]).unwrap();
        if state.peer_has_closed() {
            return reply;
        }
    }
}

#[test]
fn mixed_alpn_shares_ticket_history_and_rejects_ninth_before_tls() {
    mixed_upload(UploadCase::Small);
}

#[test]
fn admitted_h2_two_chunk_upload_returns_credit_and_reconciles_over_h1() {
    mixed_upload(UploadCase::TwoChunks);
}

#[test]
fn h2_disconnect_after_verified_first_chunk_removes_staging_and_refunds_admission() {
    mixed_upload(UploadCase::Disconnect);
}

#[test]
fn h2_invalid_final_chunk_discards_verified_prefix_without_ack() {
    mixed_upload(UploadCase::InvalidTail);
}

#[test]
fn stalled_h2_upload_expires_without_capacity_denial_or_staging_leak() {
    mixed_upload(UploadCase::Stall);
}

#[test]
fn h2_window_errors_after_verified_upload_prefix_return_only_the_control_frame() {
    for stream in [0, 1] {
        for (increment, reason) in [(0, 1), (0x7fff_ffff, 3)] {
            mixed_upload(UploadCase::Window {
                stream,
                increment,
                reason,
            });
        }
    }
}

enum TailAction {
    Window { stream: u8, increment: u32 },
    Disconnect,
    Invalid(u8),
    Stall,
}

enum UploadCase {
    Window {
        stream: u8,
        increment: u32,
        reason: u8,
    },
    Stall,
    Small,
    TwoChunks,
    Disconnect,
    InvalidTail,
}

fn staged_uploads(f: &Storage) -> Vec<u64> {
    std::fs::read_dir(&f.path)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("orthogonal-upload-")
        })
        .map(|entry| entry.metadata().unwrap().len())
        .collect()
}

fn mixed_upload(case: UploadCase) {
    let two_chunks = !matches!(case, UploadCase::Small);
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let stall = matches!(case, UploadCase::Stall);
    let timeout = Duration::from_secs(if stall { 5 } else { 20 });
    let http = service(&f, &signer, timeout);
    let (profile, _) =
        verified_ring_pair_with_server(b"h2", vec![b"h2".to_vec(), b"http/1.1".to_vec()]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    assert_orthogonal_socket_err(
        &NativeDataSockets::prepare(&http, &profile, "bad:port"),
        "NativeDataSockets::prepare(&http, &profile, \"bad:port\")",
    );
    let address = listener.local_addr().unwrap();
    let sockets = NativeDataListener::new(listener, &http, &profile, "localhost").unwrap();
    let idle = http.returned_header_peaks();
    let baseline = f.budget.used();
    std::thread::scope(|scope| {
        let mut held = Vec::new();
        let owner = &sockets;
        for i in 0..8 {
            let protocol = if i % 2 == 0 {
                b"http/1.1".as_slice()
            } else {
                b"h2".as_slice()
            };
            let (mut client, mut socket) = handshake(address, protocol);
            let admitted = owner.accept().unwrap().unwrap();
            let task = scope.spawn(move || admitted.serve());
            client.complete_io(&mut socket).unwrap();
            assert_eq!(client.alpn_protocol(), Some(protocol));
            held.push((client, socket, task));
        }
        assert_eq!(http.active_headers(), 8);
        let mut ninth = TcpStream::connect(address).unwrap();
        ninth
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert!(owner.accept().unwrap().is_none());
        assert_eq!(ninth.read(&mut [0; 1]).unwrap(), 0);
        assert_eq!(http.active_headers(), 8);
        static TWO_CHUNK_DATA: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let data = if two_chunks {
            TWO_CHUNK_DATA
                .get_or_init(|| (0..=262144).map(|index| (index % 251) as u8).collect())
                .clone()
        } else {
            b"abc".to_vec()
        };
        let (mut req, _, cert) = request(&f, &data, 1);
        let mut body = Vec::new();
        if two_chunks {
            let (first, last) = data.split_at(262144);
            let left = leaf_hash(0, first);
            let right = leaf_hash(1, last);
            let mut parent = blake3::Hasher::new_derive_key("oasis7.cas.parent.v1");
            parent.update(&left);
            parent.update(&right);
            req.proof_root = *parent.finalize().as_bytes();
            for (index, bytes, sibling) in [(0u32, first, right), (1, last, left)] {
                body.extend(index.to_le_bytes());
                body.extend((bytes.len() as u32).to_le_bytes());
                body.extend(sibling);
                body.extend_from_slice(bytes);
            }
        } else {
            body.extend(0u32.to_le_bytes());
            body.extend(3u32.to_le_bytes());
            body.extend_from_slice(&data);
        }
        let raw = raw(PRESIGN_PATH, &req, 8);
        let (client, socket, task) = held.remove(0);
        let mut padded = presign(&raw, &cert);
        let pos = padded.windows(9).position(|v| v == b"localhost").unwrap();
        padded.splice(pos..pos + 9, b"   LocalHost   ".iter().copied());
        let bytes = send(client, socket, &padded);
        task.join().unwrap().unwrap();
        let StorageResult::Upload(ticket) = verify(&f, &signer, &raw, req.clone(), None, &bytes)
        else {
            panic!("expected H1 ticket")
        };
        let mut block = vec![0x83, 0x87];
        field(&mut block, ":authority", "localhost");
        field(&mut block, ":path", "/v1/blobs/upload");
        field(&mut block, "origin", "https://viewer.example");
        field(&mut block, "content-type", "application/octet-stream");
        if !two_chunks {
            field(&mut block, "content-length", &body.len().to_string());
        }
        field(&mut block, "x-oasis7-signed-request", &hex::encode(&raw));
        field(
            &mut block,
            "x-oasis7-session-certificate",
            &hex::encode(&cert),
        );
        field(
            &mut block,
            "x-oasis7-upload-token",
            &format!(
                "{}.{}",
                hex::encode(ticket.generation),
                hex::encode(ticket.token)
            ),
        );
        let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        let [hi, lo] = u16::try_from(block.len()).unwrap().to_be_bytes();
        wire.extend_from_slice(&[0, hi, lo, 1, 4, 0, 0, 0, 1]);
        wire.extend_from_slice(&block);
        let (client, socket, task) = held.remove(0);
        if matches!(
            case,
            UploadCase::Disconnect
                | UploadCase::InvalidTail
                | UploadCase::Stall
                | UploadCase::Window { .. }
        ) {
            if stall {
                // The other sockets have the same timeout. Release them now
                // so their deadlines cannot race the admission count below.
                for (client, socket, task) in held.drain(..) {
                    drop((client, socket));
                    assert_orthogonal_socket_err(&task.join().unwrap(), "task.join().unwrap()");
                }
            }
            assert!(staged_uploads(&f).is_empty());
            let (&last, prefix) = body.split_last().unwrap();
            let invalid = matches!(case, UploadCase::InvalidTail);
            let tail = if let UploadCase::Window {
                stream, increment, ..
            } = case
            {
                TailAction::Window { stream, increment }
            } else if stall {
                TailAction::Stall
            } else if invalid {
                TailAction::Invalid(last ^ 1)
            } else {
                TailAction::Disconnect
            };
            let reply = send_upload(client, socket, wire, prefix, Some((&f, tail)));
            let outcome = task.join().unwrap();
            if let UploadCase::Window { stream, reason, .. } = case {
                assert_eq!(outcome, Err(400));
                // A connection error ends admission with GOAWAY. A stream
                // error resets stream 1. Neither permits a storage receipt.
                if stream == 0 {
                    assert_eq!(
                        reply,
                        [0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, reason]
                    );
                } else {
                    assert_eq!(reply, [0, 0, 4, 3, 0, 0, 0, 0, 1, 0, 0, 0, reason]);
                }
            } else {
                assert!(reply.is_empty());
                if stall {
                    assert_eq!(outcome, Err(408));
                } else if invalid {
                    // ChunkRejected maps to an internal transport error.
                    assert_eq!(outcome, Err(503));
                } else {
                    assert!(matches!(outcome, Err(400 | 503)));
                }
            }
            assert!(staged_uploads(&f).is_empty());
            assert!(!f.store.has(&hex::encode(req.cid)).unwrap());
            assert_eq!(http.active_headers(), held.len());
            for (client, socket, task) in held {
                drop((client, socket));
                assert_orthogonal_socket_err(&task.join().unwrap(), "task.join().unwrap()");
            }
            return;
        }
        let reply = send_upload(client, socket, wire, &body, None);
        task.join().unwrap().unwrap();
        let expected = ExpectedStorageReply::new(
            f.provider.identity().clone(),
            hex::encode(signer.verifying_key().to_bytes()),
            &raw,
            req.clone(),
            Some(ticket.clone()),
        )
        .unwrap();
        assert_eq!(
            expected
                .verify(signed_response(&reply))
                .unwrap()
                .payload()
                .result,
            StorageResult::Stored(ticket)
        );
        assert_eq!(f.store.get(&hex::encode(req.cid)).unwrap(), data);
        let (client, socket, task) = held.remove(0);
        let mut wrong = presign(&raw, &cert);
        let at = wrong
            .windows(9)
            .position(|bytes| bytes == b"localhost")
            .unwrap();
        wrong[at] = b'X';
        assert!(send(client, socket, &wrong).starts_with(b"HTTP/1.1 421 "));
        task.join().unwrap().unwrap();
        for (client, socket, task) in held {
            drop((client, socket));
            assert_orthogonal_socket_err(&task.join().unwrap(), "task.join().unwrap()");
        }
        assert_eq!(http.active_headers(), 0);
        let (mut client, mut socket) = handshake(address, b"http/1.1");
        let admitted = owner.accept().unwrap().unwrap();
        let task = scope.spawn(move || admitted.serve());
        client.complete_io(&mut socket).unwrap();
        let reply = send(client, socket, &presign(&raw, &cert));
        task.join().unwrap().unwrap();
        assert_eq!(
            verify(&f, &signer, &raw, req, None, &reply),
            StorageResult::AlreadyPresent
        );
    });
    assert_eq!(http.active_headers(), 0);
    {
        let peaks = http.returned_header_peaks();
        for (index, peak) in peaks.iter().copied().enumerate() {
            assert!(peak > idle[index], "slot {index} never held TLS backing");
            assert!(
                peak <= 24 * 1024,
                "header slot {index} reached {peak} bytes"
            );
        }
        eprintln!("mixed TLS header peak admitted bytes {peaks:?}");
    }
    assert_eq!(f.budget.used(), baseline);
}

#[test]
fn listener_bounds_queued_handoffs_and_keeps_the_accept_deadline() {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_millis(50));
    let (profile, _) = verified_ring_flight_pair();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = NativeDataListener::new(listener, &http, &profile, "localhost").unwrap();
    let baseline = f.budget.used();
    let connect = || {
        let socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
    };
    let mut queued = Vec::new();
    for _ in 0..8 {
        let client = connect();
        queued.push((client, endpoint.accept().unwrap().unwrap()));
    }
    assert_eq!(http.active_headers(), 8);
    let mut ninth = connect();
    assert!(endpoint.accept().unwrap().is_none());
    assert_eq!(ninth.read(&mut [0]).unwrap(), 0);
    let (mut client, abandoned) = queued.pop().unwrap();
    drop(abandoned);
    assert_eq!(client.read(&mut [0]).unwrap(), 0);
    assert_eq!(http.active_headers(), 7);
    let client = connect();
    let delayed = endpoint.accept().unwrap().unwrap();
    assert_eq!(http.active_headers(), 8);
    // EOF would be an invalid handshake if dispatch started a new deadline.
    client.shutdown(std::net::Shutdown::Write).unwrap();
    std::thread::sleep(Duration::from_millis(65));
    assert_eq!(delayed.serve(), Err(408));
    drop(queued);
    assert_eq!(http.active_headers(), 0);
    assert_eq!(f.budget.used(), baseline);
}

// Wait for both returned credits before sending the next DATA frame. The
// final frame closes the stream, so only its connection credit is returned.
fn send_upload(
    mut client: ClientConnection,
    mut socket: TcpStream,
    mut wire: Vec<u8>,
    body: &[u8],
    after_prefix: Option<(&Storage, TailAction)>,
) -> Vec<u8> {
    let mut parts = body.chunks(16 * 1024).peekable();
    let mut prefix = 24;
    while let Some(part) = parts.next() {
        let end = parts.peek().is_none() && after_prefix.is_none();
        let [hi, lo] = (part.len() as u16).to_be_bytes();
        wire.extend_from_slice(&[0, hi, lo, 0, u8::from(end), 0, 0, 0, 1]);
        wire.extend_from_slice(part);
        let credit = [0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, hi, lo];
        if end {
            let reply = send(client, socket, &wire);
            assert_eq!(&reply[prefix..prefix + 13], &credit);
            return reply[prefix + 13..].to_vec();
        }
        client.writer().write_all(&wire).unwrap();
        wire.clear();
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
        }
        let mut reply = Vec::new();
        while reply.len() < prefix + 26 {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            let state = client.process_new_packets().unwrap();
            let start = reply.len();
            reply.resize(start + state.plaintext_bytes_to_read(), 0);
            client.reader().read_exact(&mut reply[start..]).unwrap();
        }
        assert_eq!(&reply[prefix..prefix + 13], &credit);
        let mut stream = credit;
        stream[8] = 1;
        assert_eq!(&reply[prefix + 13..], &stream);
        prefix = 0;
    }
    // Both WINDOW_UPDATE frames have arrived for the final partial DATA.
    // Confirm the first proof passed and its bytes reached disk before finishing the stream.
    let (storage, tail) = after_prefix.expect("missing upload body");
    assert_eq!(staged_uploads(storage), [262144]);
    match tail {
        TailAction::Window { stream, increment } => {
            let mut update = [0, 0, 4, 8, 0, 0, 0, 0, stream, 0, 0, 0, 0];
            update[9..].copy_from_slice(&increment.to_be_bytes());
            return send(client, socket, &update);
        }
        TailAction::Invalid(byte) => {
            // Send a complete one-byte DATA frame with END_STREAM. Keep the
            // connection open so the server has to reject the body on its own.
            client
                .writer()
                .write_all(&[0, 0, 1, 0, 1, 0, 0, 0, 1, byte])
                .unwrap();
            while client.wants_write() {
                assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
            }
        }
        TailAction::Disconnect => socket.shutdown(std::net::Shutdown::Write).unwrap(),
        TailAction::Stall => socket
            .set_read_timeout(Some(Duration::from_secs(12)))
            .unwrap(),
    }
    // Keep the read half open. After both credits, report any application
    // bytes the server sends before TLS close_notify or transport EOF.
    let mut trailing = Vec::new();
    while client.read_tls(&mut socket).unwrap() != 0 {
        let state = client.process_new_packets().unwrap();
        let start = trailing.len();
        trailing.resize(start + state.plaintext_bytes_to_read(), 0);
        client.reader().read_exact(&mut trailing[start..]).unwrap();
        if state.peer_has_closed() {
            break;
        }
    }
    trailing
}

#[path = "orthogonal_blob_chromium_tests.rs"]
mod chromium;

#[test]
fn native_resume_reuses_the_eighth_tls_slot_and_rejects_before_signing() {
    use oasis7_client_api::{orthogonal_control::ResumeRequest, orthogonal_response::ControlKind};
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(10));
    let (profile, _) = verified_ring_pair_for(b"http/1.1");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = NativeDataListener::new(listener, &http, &profile, "localhost").unwrap();
    let baseline = f.budget.used();
    let (req, _, certificate) = request(&f, b"abc", 1);
    let path = ControlKind::Resume.path();
    let sign = |seed| {
        raw(
            path,
            ResumeRequest {
                actor_pubkey: req.actor_pubkey,
                world_wire_id: req.world_wire_id,
                session_epoch: req.session_epoch,
                requested_session_epoch: req.session_epoch,
                nonce: 1u64.into(),
            },
            seed,
        )
    };
    let mut original = sign(8);
    original.resize(4096, b' ');
    let wire = |bytes: &[u8], extra: &str| {
        format!(
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n{extra}\r\n",
            hex::encode(bytes),
            hex::encode(&certificate)
        )
    };
    let held: Vec<_> = (0..7)
        .map(|_| {
            let peer = TcpStream::connect(address).unwrap();
            (peer, endpoint.accept().unwrap().unwrap())
        })
        .collect();
    for (input, enabled, expected) in [
        (wire(&original, ""), false, 404),
        (wire(&sign(7), ""), true, 403),
        (wire(&original, "Content-Length: 1\r\n"), true, 400),
        (wire(&[b' '; 4097], ""), true, 413),
        (wire(&original, ""), true, 200),
    ] {
        let (mut client, mut socket) = handshake(address, b"http/1.1");
        let admitted = endpoint.accept().unwrap().unwrap();
        assert_eq!(http.active_headers(), 8);
        let reply = std::thread::scope(|scope| {
            let task = scope.spawn(move || {
                client.complete_io(&mut socket).unwrap();
                send(client, socket, input.as_bytes())
            });
            if enabled {
                admitted
                    .serve_with_resume(|verified, body| {
                        assert_eq!(expected, 200);
                        assert_eq!(http.active_headers(), 8);
                        assert_eq!(verified.original(), original.as_slice());
                        body[..2049].fill(b' ');
                        body[..2].copy_from_slice(b"{}");
                        Ok(2049)
                    })
                    .unwrap();
            } else {
                admitted.serve().unwrap();
            }
            task.join().unwrap()
        });
        assert!(reply.starts_with(format!("HTTP/1.1 {expected} ").as_bytes()));
        if expected == 200 {
            let (head, body) = std::str::from_utf8(&reply)
                .unwrap()
                .split_once("\r\n\r\n")
                .unwrap();
            assert!(head.contains("Content-Length: 2049"));
            assert_eq!(body.len(), 2049);
            assert_eq!(body.trim(), "{}");
        }
        assert_eq!(http.active_headers(), 7);
        assert_eq!(f.budget.used(), baseline);
    }
    drop(held);
    assert_eq!(http.active_headers(), 0);
}

#[test]
fn tls_intent_preserves_expired_original_and_prefunds_before_dispatch() {
    use crate::orthogonal_blob_data_http::NativeControl;
    use oasis7_proto::{
        orthogonal_intent::{IntentEnvelope, SCOPE_GAMEPLAY},
        viewer::GameplayActionRequest,
    };
    let f = Storage::with_extra(
        Fixture::with_scope(SCOPE_GAMEPLAY),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(10));
    let (profile, _) = verified_ring_pair_for(b"http/1.1");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = NativeDataListener::new(listener, &http, &profile, "localhost").unwrap();
    let cert = f.current.fixture.lock().unwrap().cert.clone();
    let mut envelope = IntentEnvelope {
        world_id: cert.world_id,
        actor_id: cert.actor_id,
        session_epoch: cert.session_epoch,
        client_seq: 1,
        max_tick_expiry: 1,
        action: GameplayActionRequest {
            action_id: "build_smelter_mk1".into(),
            target_agent_id: "owner".into(),
            actor_agent_id: None,
            player_id: "player".into(),
            public_key: None,
            auth: None,
        },
        blob_refs: Default::default(),
        signature: [0; 64],
    };
    envelope.sign(&SigningKey::from_bytes(&[8; 32])).unwrap();
    let original = envelope.encode().unwrap();
    let mut bad = original.clone();
    *bad.last_mut().unwrap() ^= 1;
    let baseline = f.budget.used();
    let wire = |bytes: &[u8], length: usize, extra: &str| {
        let mut data=format!("POST /v1/intents HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\nX-Oasis7-Session-Certificate: {}\r\n{extra}\r\n",hex::encode(cert.encode())).into_bytes();
        data.extend_from_slice(bytes);
        data
    };
    let valid = || wire(&original, original.len(), "");
    for (data, status) in [
        (valid(), 404),
        (wire(&[], 4097, ""), 413),
        (wire(&bad, bad.len(), ""), 403),
        (wire(&original, original.len() - 1, ""), 400),
        (
            wire(&original, original.len(), "Content-Length: 1\r\n"),
            400,
        ),
        (valid(), 429),
        (valid(), 422),
        (valid(), 200),
    ] {
        let (mut client, mut socket) = handshake(addr, b"http/1.1");
        let admitted = endpoint.accept().unwrap().unwrap();
        let pressure =
            (status == 429).then(|| f.budget.reserve_ordinary((8 << 20) - (32 << 10)).unwrap());
        let reply = std::thread::scope(|scope| {
            let task = scope.spawn(move || {
                client.complete_io(&mut socket).unwrap();
                send(client, socket, &data)
            });
            if status == 404 {
                admitted
                    .serve_with_resume(|_, _| panic!("intent on resume-only path"))
                    .unwrap();
            } else {
                admitted
                    .serve_with_controls(|request, body| {
                        assert!(matches!(status, 422 | 200));
                        let NativeControl::Intent(intent) = request else {
                            panic!("expected intent")
                        };
                        assert_eq!(intent.original(), original);
                        assert_eq!(intent.session().session_pubkey, cert.session_pubkey);
                        assert!(std::ptr::eq(intent.scope(), f.provider.intent_scope()));
                        assert!(f.budget.used() >= baseline + body.len());
                        if status == 422 {
                            return Err(422);
                        }
                        body[..2].copy_from_slice(b"{}");
                        Ok(2)
                    })
                    .unwrap();
            }
            task.join().unwrap()
        });
        drop(pressure);
        assert!(
            reply.starts_with(format!("HTTP/1.1 {status} ").as_bytes()),
            "{:?}",
            String::from_utf8_lossy(&reply)
        );
        if status == 429 {
            assert!(String::from_utf8_lossy(&reply).contains("Retry-After: 1"));
        }
        assert_eq!(http.active_headers(), 0);
        assert_eq!(f.budget.used(), baseline);
    }
}

#[test]
fn tls_session_writes_lend_only_exact_originals_without_extra_credentials() {
    use crate::orthogonal_blob_data_http::NativeControl;
    use oasis7_client_api::orthogonal_response::ControlKind;
    use oasis7_proto::orthogonal_intent::SessionRevocation;

    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(10));
    let (profile, _) = verified_ring_pair_for(b"http/1.1");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = NativeDataListener::new(listener, &http, &profile, "localhost").unwrap();
    let cert = f.current.fixture.lock().unwrap().cert.clone();
    let delegation = cert.encode();
    let revoke = SessionRevocation {
        world_id: cert.world_id,
        actor_id: cert.actor_id,
        revoked_epoch: cert.session_epoch,
        revocation_nonce: 1,
        // Shape belongs to this adapter. The Host verifies the signature.
        signature: [0; 64],
    }
    .encode();
    let baseline = f.budget.used();

    for (kind, original) in [
        (ControlKind::Register, delegation.as_slice()),
        (ControlKind::Revoke, revoke.as_slice()),
    ] {
        let length = format!("Content-Length: {}\r\n", original.len());
        let mut extra_byte = original.to_vec();
        extra_byte.push(0);
        let mut malformed = original.to_vec();
        malformed[0] ^= 1;
        for (declared, extras, bytes, status) in [
            (length.as_str(), "", original, 200),
            ("", "", original, 411),
            ("Content-Length: 4097\r\n", "", &[][..], 413),
            (length.as_str(), "Content-Length: 1\r\n", original, 400),
            (
                length.as_str(),
                "Transfer-Encoding: chunked\r\n",
                original,
                400,
            ),
            (
                length.as_str(),
                "X-Oasis7-Session-Certificate: 00\r\n",
                original,
                400,
            ),
            (
                length.as_str(),
                "X-Oasis7-Signed-Request: 00\r\n",
                original,
                400,
            ),
            (
                length.as_str(),
                "X-Oasis7-Upload-Token: 00\r\n",
                original,
                400,
            ),
            (length.as_str(), "", extra_byte.as_slice(), 400),
            (length.as_str(), "", malformed.as_slice(), 400),
        ] {
            let path = kind.path();
            let mut request = format!("POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\n{declared}{extras}\r\n").into_bytes();
            request.extend_from_slice(bytes);
            let (mut client, mut socket) = handshake(addr, b"http/1.1");
            let admitted = endpoint.accept().unwrap().unwrap();
            let mut calls = 0;
            let reply = std::thread::scope(|scope| {
                let task = scope.spawn(move || {
                    client.complete_io(&mut socket).unwrap();
                    send(client, socket, &request)
                });
                admitted
                    .serve_with_controls(|request, body| {
                        calls += 1;
                        let (actual_kind, raw, scope) = match request {
                            NativeControl::Register(raw, scope) => {
                                (ControlKind::Register, raw, scope)
                            }
                            NativeControl::Revoke(raw, scope) => (ControlKind::Revoke, raw, scope),
                            _ => panic!("expected a session write"),
                        };
                        assert_eq!(status, 200);
                        assert_eq!(actual_kind, kind);
                        assert_eq!(raw, original);
                        assert!(std::ptr::eq(scope, f.provider.intent_scope()));
                        body[..2].copy_from_slice(b"{}");
                        Ok(2)
                    })
                    .unwrap();
                task.join().unwrap()
            });
            assert!(
                reply.starts_with(format!("HTTP/1.1 {status} ").as_bytes()),
                "{path}: {}",
                String::from_utf8_lossy(&reply)
            );
            assert_eq!(calls, usize::from(status == 200));
            assert_eq!(http.active_headers(), 0);
            assert_eq!(f.budget.used(), baseline);
        }
    }
}

#[path = "orthogonal_blob_h2_control_tests.rs"]
mod control;

fn assert_orthogonal_socket_err<T, E: std::fmt::Debug>(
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

use super::*;
use crate::orthogonal_blob_data_http::{BlobDataHttp, HTTP_DATA_ADMISSION_BYTES};
use oasis7_client_api::orthogonal_blob_upload::{
    ExpectedStorageReply, StorageResult, UPLOAD_PATH, UploadTicket,
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};
fn service<'a>(
    f: &'a Storage,
    signer: &'a SigningKey,
    timeout: Duration,
) -> BlobDataHttp<'a, Current> {
    BlobDataHttp::new(
        &f.provider,
        &f.current,
        signer,
        hex::encode(signer.verifying_key().to_bytes()),
        vec!["https://viewer.example".into()],
        timeout,
    )
    .unwrap()
}
fn request(f: &Storage, data: &[u8], nonce: u64) -> (PresignRequest, Vec<u8>, Vec<u8>) {
    let fixture = f.current.fixture.lock().unwrap();
    let mut request = fixture.request();
    request.cid = *blake3::hash(data).as_bytes();
    request.byte_len = data.len() as u32;
    request.proof_root = leaf_hash(0, data);
    request.nonce = nonce.into();
    let original = raw(PRESIGN_PATH, &request, 8);
    (request, original, fixture.cert.encode().to_vec())
}
fn exchange<C: CurrentWorld + Sync>(server: &BlobDataHttp<'_, C>, request: &[u8]) -> Vec<u8> {
    std::thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let worker = scope.spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            server.serve_connection(&mut peer)
        });
        socket.write_all(request).unwrap();
        let mut bytes = Vec::new();
        socket.read_to_end(&mut bytes).unwrap();
        let _ = worker.join().unwrap();
        bytes
    })
}
fn presign(raw: &[u8], cert: &[u8]) -> Vec<u8> {
    let mut bytes = format!("POST {PRESIGN_PATH} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n", raw.len(), hex::encode(cert)).into_bytes();
    bytes.extend(raw);
    bytes
}
fn upload(raw: &[u8], cert: &[u8], ticket: &UploadTicket, data: &[u8]) -> Vec<u8> {
    let mut bytes = format!("POST {UPLOAD_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\nX-Oasis7-Upload-Token: {}.{}\r\n\r\n", data.len()+8, hex::encode(raw),hex::encode(cert),hex::encode(ticket.generation),hex::encode(ticket.token)).into_bytes();
    bytes.extend(0_u32.to_le_bytes());
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    bytes
}
fn verify(
    f: &Storage,
    signer: &SigningKey,
    raw: &[u8],
    request: PresignRequest,
    ticket: Option<UploadTicket>,
    bytes: &[u8],
) -> StorageResult {
    assert!(
        bytes.starts_with(b"HTTP/1.1 200 "),
        "{}",
        String::from_utf8_lossy(bytes)
    );
    let n = bytes.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
    let expected = ExpectedStorageReply::new(
        f.provider.identity().clone(),
        hex::encode(signer.verifying_key().to_bytes()),
        raw,
        request,
        ticket,
    )
    .unwrap();
    expected
        .verify(&bytes[n..])
        .unwrap()
        .payload()
        .result
        .clone()
}
#[test]
fn data_http_signed_ticket_upload_stored_and_existing_share_actual_storage() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(2));
    let baseline = f.budget.used();
    let data = vec![7; 65536];
    let (req, raw, cert) = request(&f, &data, 1);
    let first = exchange(&http, &presign(&raw, &cert));
    let StorageResult::Upload(ticket) = verify(&f, &signer, &raw, req.clone(), None, &first) else {
        panic!()
    };
    let repeated = exchange(&http, &presign(&raw, &cert));
    assert_eq!(
        verify(&f, &signer, &raw, req.clone(), None, &repeated),
        StorageResult::Upload(ticket.clone())
    );
    let stored = exchange(&http, &upload(&raw, &cert, &ticket, &data));
    assert_eq!(
        verify(
            &f,
            &signer,
            &raw,
            req.clone(),
            Some(ticket.clone()),
            &stored
        ),
        StorageResult::Stored(ticket.clone())
    );
    assert_eq!(f.budget.used(), baseline);
    let existing = exchange(&http, &presign(&raw, &cert));
    assert_eq!(
        verify(&f, &signer, &raw, req.clone(), None, &existing),
        StorageResult::AlreadyPresent
    );
    assert!(exchange(&http, &upload(&raw, &cert, &ticket, &data)).starts_with(b"HTTP/1.1 409 "));
    let mut output = Vec::new();
    f.provider
        .read(&f.current, &f.read_token(&data), |bytes| {
            output.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(output, data);
    assert_eq!(f.budget.used(), baseline);
}

#[cfg(target_os = "linux")]
#[test]
fn native_stored_ack_uses_the_original_phase_through_the_socket_write() {
    const UPLOAD_PHASE: usize = 512 * 1024;
    struct Observed<'a> {
        storage: &'a Storage,
        reads: Mutex<Vec<usize>>,
        close_before_reply: Mutex<Option<TcpStream>>,
    }
    impl CurrentWorld for Observed<'_> {
        fn with_current<T>(
            &self,
            read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
        ) -> crate::orthogonal_blob::Result<T> {
            let result = self.storage.current.with_current(read);
            let mut reads = self.reads.lock().unwrap();
            reads.push(self.storage.budget.used());
            // The final real authority check is after the terminal lease and
            // reply credit, but before any status line or body can be written.
            if reads.len() == 8
                && let Some(peer) = self.close_before_reply.lock().unwrap().take()
            {
                peer.shutdown(std::net::Shutdown::Write).unwrap();
            }
            result
        }
    }
    for close_before_reply in [false, true] {
        let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
        let current = Observed {
            storage: &f,
            reads: Mutex::new(Vec::new()),
            close_before_reply: Mutex::new(None),
        };
        let signer = SigningKey::from_bytes(&[31; 32]);
        let service_key = hex::encode(signer.verifying_key().to_bytes());
        let http = BlobDataHttp::new(
            &f.provider,
            &current,
            &signer,
            service_key.clone(),
            vec!["https://viewer.example".into()],
            Duration::from_secs(3),
        )
        .unwrap();
        let data = b"funded storage acknowledgement over native TCP";
        let (req, raw, cert) = request(&f, data, 1);
        // Presign uses the existing route/configuration; only the upload
        // exchange below starts and observes the 512 KiB publication phase.
        let presign = presign(&raw, &cert);
        let StorageResult::Upload(ticket) = verify(
            &f,
            &signer,
            &raw,
            req.clone(),
            None,
            &exchange(&http, &presign),
        ) else {
            panic!("new upload ticket");
        };
        current.reads.lock().unwrap().clear();
        let idle = f.budget.used();
        let limit = f
            .budget
            .reserve_ordinary(usize::MAX)
            .unwrap_err()
            .admission_limit;
        let pressure = f
            .budget
            .reserve_ordinary(limit - idle - UPLOAD_PHASE)
            .unwrap();
        let response = std::thread::scope(|scope| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let (mut peer, _) = listener.accept().unwrap();
            if close_before_reply {
                *current.close_before_reply.lock().unwrap() = Some(peer.try_clone().unwrap());
            }
            let http = &http;
            let worker = scope.spawn(move || http.serve_connection(&mut peer));
            client
                .write_all(&upload(&raw, &cert, &ticket, data))
                .unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).unwrap();
            worker.join().unwrap().unwrap();
            response
        });
        assert_eq!(
            current.reads.lock().unwrap().as_slice(),
            [
                limit - UPLOAD_PHASE,
                limit - UPLOAD_PHASE,
                limit,
                limit,
                limit,
                limit,
                limit,
                limit
            ]
        );
        assert!(current.close_before_reply.lock().unwrap().is_none());
        assert_eq!(f.budget.used(), limit - UPLOAD_PHASE);
        drop(pressure);
        assert_eq!(f.budget.used(), idle);
        assert_eq!(f.store.get(&hex::encode(req.cid)).unwrap(), data);

        if close_before_reply {
            assert!(response.is_empty());
        } else {
            assert_eq!(
                verify(
                    &f,
                    &signer,
                    &raw,
                    req.clone(),
                    Some(ticket.clone()),
                    &response
                ),
                StorageResult::Stored(ticket.clone())
            );
            let expected = ExpectedStorageReply::new(
                f.provider.identity().clone(),
                service_key,
                &raw,
                req.clone(),
                Some(ticket.clone()),
            )
            .unwrap();
            let secret = zeroize::Zeroizing::new(hex::encode(signer.to_bytes()));
            let signed = expected
                .sign(2, StorageResult::Stored(ticket), &secret)
                .unwrap();
            let body = response.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
            assert_eq!(&response[body..], serde_json::to_vec(&signed).unwrap());
        }
        assert_eq!(
            verify(&f, &signer, &raw, req, None, &exchange(&http, &presign)),
            StorageResult::AlreadyPresent
        );
        assert_eq!(f.budget.used(), idle);
    }
}

#[test]
fn data_http_nonce_history_expiry_does_not_extend_original_ticket_or_replay_collected_ack() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(3));
    let data = vec![8; 1024];
    let (req, raw, cert) = request(&f, &data, 1);
    let StorageResult::Upload(old) = verify(
        &f,
        &signer,
        &raw,
        req.clone(),
        None,
        &exchange(&http, &presign(&raw, &cert)),
    ) else {
        panic!()
    };
    let (_, other, _) = request(&f, &vec![9; 1024], 1);
    assert!(exchange(&http, &presign(&other, &cert)).starts_with(b"HTTP/1.1 409 "));
    std::thread::sleep(Duration::from_millis(3200));
    let StorageResult::Upload(new) = verify(
        &f,
        &signer,
        &raw,
        req.clone(),
        None,
        &exchange(&http, &presign(&raw, &cert)),
    ) else {
        panic!()
    };
    assert_ne!(old.token, new.token);
    assert!(exchange(&http, &upload(&raw, &cert, &old, &data)).starts_with(b"HTTP/1.1 403 "));
    assert_eq!(
        verify(
            &f,
            &signer,
            &raw,
            req.clone(),
            Some(new.clone()),
            &exchange(&http, &upload(&raw, &cert, &new, &data))
        ),
        StorageResult::Stored(new)
    );
    assert_eq!(f.provider.expire(1000).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    let StorageResult::Upload(_) = verify(
        &f,
        &signer,
        &raw,
        req,
        None,
        &exchange(&http, &presign(&raw, &cert)),
    ) else {
        panic!("collected asset must require a new transfer")
    };
}

#[test]
fn data_http_headers_cors_proofs_and_disconnect_never_publish_success() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(1));
    let data = vec![21; 1024];
    let (req, raw, cert) = request(&f, &data, 1);
    let proper = presign(&raw, &cert);
    for (name,wire,status) in [
        ("duplicate",String::from_utf8(proper.clone()).unwrap().replace("Content-Type: application/json", "Content-Type: application/json\r\nContent-Length: 1").into_bytes(),400),
        ("transfer",String::from_utf8(proper.clone()).unwrap().replace("Content-Type: application/json", "Content-Type: application/json\r\nTransfer-Encoding: chunked").into_bytes(),400),
        ("origin",String::from_utf8(proper.clone()).unwrap().replace("https://viewer.example", "https://evil.example").into_bytes(),403),
        ("large", format!("POST {PRESIGN_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4097\r\nContent-Type: application/json\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",hex::encode(&cert)).into_bytes(),413),
    ] {
        let response=exchange(&http,&wire);
        assert!(response.starts_with(format!("HTTP/1.1 {status} ").as_bytes()),"{name}: {}",String::from_utf8_lossy(&response));
    }
    let options = format!(
        "OPTIONS {UPLOAD_PATH} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nAccess-Control-Request-Method: POST\r\nAccess-Control-Request-Headers: content-type,x-oasis7-signed-request,x-oasis7-session-certificate,x-oasis7-upload-token\r\n\r\n"
    );
    let response = exchange(&http, options.as_bytes());
    assert!(response.starts_with(b"HTTP/1.1 204 "));
    assert!(
        String::from_utf8(response)
            .unwrap()
            .contains("Access-Control-Allow-Origin: https://viewer.example")
    );
    let StorageResult::Upload(ticket) =
        verify(&f, &signer, &raw, req, None, &exchange(&http, &proper))
    else {
        panic!()
    };
    let mut damaged = upload(&raw, &cert, &ticket, &data);
    *damaged.last_mut().unwrap() ^= 1;
    assert!(exchange(&http, &damaged).starts_with(b"HTTP/1.1 503 "));
    assert!(
        f.provider
            .read(&f.current, &f.read_token(&data), |_| panic!())
            .is_err()
    );
    let (_, next, cert) = request(&f, &data, 2);
    let StorageResult::Upload(ticket) = verify(
        &f,
        &signer,
        &next,
        request(&f, &data, 2).0,
        None,
        &exchange(&http, &presign(&next, &cert)),
    ) else {
        panic!()
    };
    let frame = upload(&next, &cert, &ticket, &data);
    std::thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let borrowed = &http;
        let server = scope.spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            borrowed.serve_connection(&mut socket)
        });
        peer.write_all(&frame[..frame.len() - 3]).unwrap();
        peer.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reply = Vec::new();
        peer.read_to_end(&mut reply).unwrap();
        assert!(!reply.starts_with(b"HTTP/1.1 200 "));
        let _ = server.join().unwrap();
    });
}
#[test]
fn data_http_pending_and_active_uploads_share_get_slots_and_abort_workspaces() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(5));
    let data = vec![31; 1024];
    f.upload(&data);
    let baseline = f.budget.used();
    let mut staged = Vec::new();
    for nonce in 1..=16 {
        let bytes = vec![nonce as u8; 1024];
        let (req, raw, cert) = request(&f, &bytes, nonce);
        let StorageResult::Upload(ticket) = verify(
            &f,
            &signer,
            &raw,
            req,
            None,
            &exchange(&http, &presign(&raw, &cert)),
        ) else {
            panic!()
        };
        let wire = upload(&raw, &cert, &ticket, &bytes);
        let head = wire.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
        staged.push(wire[..head].to_vec());
    }
    // Even AlreadyPresent is a real transfer and cannot bypass the shared slot cap.
    let (_, raw, cert) = request(&f, &data, 30);
    assert!(exchange(&http, &presign(&raw, &cert)).starts_with(b"HTTP/1.1 429 "));
    let fixture = f.current.fixture.lock().unwrap();
    let read_request = BlobReadRequest {
        world_wire_id: fixture.cert.world_id,
        actor_pubkey: fixture.cert.actor_id,
        session_epoch: 0,
        nonce: 1.into(),
        cid: *blake3::hash(&data).as_bytes(),
        byte_len: data.len() as u32,
    };
    let path = blob_read_path(&read_request.cid);
    let original = raw_read(&path, &read_request);
    let read = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",
        hex::encode(original),
        hex::encode(fixture.cert.encode())
    );
    drop(fixture);
    assert!(exchange(&http, read.as_bytes()).starts_with(b"HTTP/1.1 429 "));
    std::thread::scope(|scope| {
        let mut peers = Vec::new();
        let mut workers = Vec::new();
        for (n, header) in staged.into_iter().enumerate() {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            peer.write_all(&header).unwrap();
            let borrowed = &http;
            workers.push(scope.spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                borrowed.serve_connection(&mut socket)
            }));
            peers.push(peer);
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while f.budget.used() != baseline + (n + 1) * 512 * 1024 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "real upload workspace not acquired at phase {n}"
                );
                std::thread::yield_now();
            }
        }
        assert_eq!(f.budget.used(), baseline + 8 * 1024 * 1024);
        assert!(exchange(&http, read.as_bytes()).starts_with(b"HTTP/1.1 429 "));
        drop(peers);
        for worker in workers {
            let _ = worker.join().unwrap();
        }
    });
    assert_eq!(f.budget.used(), baseline);
    drop(http);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}
fn raw_read(path: &str, request: &BlobReadRequest) -> Vec<u8> {
    super::raw(path, request, 8)
}

#[test]
fn data_http_completed_history_capacity_and_revocation_never_evict_live_authority() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(10));
    let data = vec![29; 1024];
    f.upload(&data);
    for nonce in 1..=64 {
        let (req, raw, cert) = request(&f, &data, nonce);
        assert_eq!(
            verify(
                &f,
                &signer,
                &raw,
                req,
                None,
                &exchange(&http, &presign(&raw, &cert))
            ),
            StorageResult::AlreadyPresent
        );
    }
    let (_, raw, cert) = request(&f, &data, 65);
    assert!(exchange(&http, &presign(&raw, &cert)).starts_with(b"HTTP/1.1 429 "));
    let (req, raw, cert) = request(&f, &data, 1);
    assert_eq!(
        verify(
            &f,
            &signer,
            &raw,
            req,
            None,
            &exchange(&http, &presign(&raw, &cert))
        ),
        StorageResult::AlreadyPresent
    );
    f.revoke();
    assert!(exchange(&http, &presign(&raw, &cert)).starts_with(b"HTTP/1.1 403 "));
}
#[test]
fn data_http_header_eight_capacity_is_one_owner_for_all_methods() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(2));
    let baseline = f.budget.used();
    std::thread::scope(|scope| {
        let mut peers = Vec::new();
        let mut workers = Vec::new();
        for _ in 0..8 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            peer.write_all(b"POST /v1/blobs/presign HTTP/1.1\r\n")
                .unwrap();
            let http = &http;
            workers.push(scope.spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                http.serve_connection(&mut socket)
            }));
            peers.push(peer);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while http.active_headers() != 8 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(exchange(&http, b"").starts_with(b"HTTP/1.1 429 "));
        drop(peers);
        for worker in workers {
            let _ = worker.join().unwrap();
        }
    });
    assert_eq!(f.budget.used(), baseline);
}
#[test]
fn production_native_upload_consumes_real_shared_http_and_cas() {
    use oasis7_game_client::native_blob_upload::{UploadConfig, UploadSource, upload_blob};
    struct Source(std::io::Cursor<Vec<u8>>, Vec<Vec<[u8; 32]>>);
    impl Read for Source {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(out)
        }
    }
    impl UploadSource for Source {
        fn proof(&mut self, index: u32) -> std::io::Result<Vec<[u8; 32]>> {
            Ok(self.1[index as usize].clone())
        }
    }
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(5));
    let data = vec![41; 262145];
    let (mut req, _, cert) = request(&f, &data, 1);
    let left = leaf_hash(0, &data[..262144]);
    let right = leaf_hash(1, &data[262144..]);
    let mut parent = blake3::Hasher::new_derive_key("oasis7.cas.parent.v1");
    parent.update(&left);
    parent.update(&right);
    req.proof_root = *parent.finalize().as_bytes();
    std::thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let config = UploadConfig {
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            world: f.provider.identity().clone(),
            service_public_key: hex::encode(signer.verifying_key().to_bytes()),
            timeout: Duration::from_secs(5),
        };
        let borrowed = &http;
        let worker = scope.spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            for _ in 0..3 {
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(std::time::Instant::now() < deadline);
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                borrowed.serve_connection(&mut socket).unwrap();
            }
        });
        let read_request = BlobReadRequest {
            world_wire_id: req.world_wire_id,
            actor_pubkey: req.actor_pubkey,
            session_epoch: req.session_epoch,
            nonce: 2.into(),
            cid: req.cid,
            byte_len: req.byte_len,
        };
        let stored = upload_blob(
            &config,
            req,
            &cert,
            &SigningKey::from_bytes(&[8; 32]),
            Source(
                std::io::Cursor::new(data.clone()),
                vec![vec![right], vec![left]],
            ),
        )
        .unwrap();
        assert!(matches!(stored.reply().result, StorageResult::Stored(_)));
        let download = oasis7_game_client::native_blob_download::DownloadConfig {
            endpoint: config.endpoint.clone(),
            world: config.world.clone(),
            service_public_key: config.service_public_key.clone(),
            timeout: config.timeout,
        };
        let mut downloaded = Vec::new();
        oasis7_game_client::native_blob_download::download_blob(
            &download,
            read_request,
            &cert,
            &SigningKey::from_bytes(&[8; 32]),
            |bytes| {
                downloaded.extend_from_slice(bytes);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(downloaded, data);
        worker.join().unwrap();
    });
    let mut output = Vec::new();
    f.provider
        .read(&f.current, &f.read_token(&data), |bytes| {
            output.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(output, data);
}

#[test]
fn data_http_existing_ack_holds_real_lease_and_rechecks_revocation_at_tail() {
    struct Tail<'a> {
        real: &'a Current,
        calls: std::sync::atomic::AtomicUsize,
        at: Box<dyn Fn() + Sync + 'a>,
    }
    impl CurrentWorld for Tail<'_> {
        fn with_current<T>(
            &self,
            read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
        ) -> crate::orthogonal_blob::Result<T> {
            if self.calls.fetch_add(1, Ordering::AcqRel) == 3 {
                (self.at)();
            }
            self.real.with_current(read)
        }
    }
    for revoke in [false, true] {
        let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
        let signer = SigningKey::from_bytes(&[31; 32]);
        let data = vec![51; 1024];
        f.upload(&data);
        let (req, raw, cert) = request(&f, &data, 1);
        let current = Tail {
            real: &f.current,
            calls: std::sync::atomic::AtomicUsize::new(0),
            at: Box::new(|| {
                assert!(matches!(
                    f.provider.expire(1000),
                    Err(BlobError::Retention(RetentionError::Backpressure))
                ));
                f.store.prune_orphan_blobs().unwrap();
                if revoke {
                    f.revoke();
                }
            }),
        };
        let http = BlobDataHttp::new(
            &f.provider,
            &current,
            &signer,
            hex::encode(signer.verifying_key().to_bytes()),
            vec![],
            Duration::from_secs(2),
        )
        .unwrap();
        let wire = String::from_utf8(presign(&raw, &cert))
            .unwrap()
            .replace("Origin: https://viewer.example\r\n", "");
        let response = exchange(&http, wire.as_bytes());
        assert!(current.calls.load(Ordering::Acquire) >= 4);
        if revoke {
            assert!(response.starts_with(b"HTTP/1.1 403 "));
        } else {
            assert_eq!(
                verify(&f, &signer, &raw, req, None, &response),
                StorageResult::AlreadyPresent
            );
        }
        assert_eq!(f.provider.expire(1000).unwrap(), 1);
    }
}

fn changing_tail(
    f: &Storage,
    signer: &SigningKey,
    data: &[u8],
    existing: bool,
    change: (u64, bool, usize),
) -> (PresignRequest, Vec<u8>, Vec<u8>) {
    let (tick, revoke, at) = change;
    struct Change<'a> {
        f: &'a Storage,
        calls: std::sync::atomic::AtomicUsize,
        at: usize,
        tick: u64,
        revoke: bool,
    }
    impl CurrentWorld for Change<'_> {
        fn with_current<T>(
            &self,
            read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
        ) -> crate::orthogonal_blob::Result<T> {
            if self.calls.fetch_add(1, Ordering::AcqRel) == self.at {
                if self.revoke {
                    self.f.revoke();
                } else {
                    self.f.current.tick.store(self.tick, Ordering::Release);
                }
            }
            self.f.current.with_current(read)
        }
    }
    if existing {
        f.upload(data);
    }
    let (req, raw, cert) = request(f, data, 1);
    let current = Change {
        f,
        calls: std::sync::atomic::AtomicUsize::new(0),
        at,
        tick,
        revoke,
    };
    let http = BlobDataHttp::new(
        &f.provider,
        &current,
        signer,
        hex::encode(signer.verifying_key().to_bytes()),
        vec!["https://viewer.example".into()],
        Duration::from_secs(2),
    )
    .unwrap();
    let response = exchange(&http, &presign(&raw, &cert));
    (req, raw, response)
}
#[test]
fn data_http_existing_ack_uses_final_authorized_tick_and_renews_that_six_hundred_window() {
    let f = Storage::with_extra(
        Fixture::with_expiry(SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ, 10000),
        HTTP_DATA_ADMISSION_BYTES,
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let (req, raw, response) = changing_tail(&f, &signer, &vec![61; 1024], true, (90, false, 3));
    assert_eq!(
        verify(&f, &signer, &raw, req.clone(), None, &response),
        StorageResult::AlreadyPresent
    );
    let n = response.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
    let checked = ExpectedStorageReply::new(
        f.provider.identity().clone(),
        hex::encode(signer.verifying_key().to_bytes()),
        &raw,
        req,
        None,
    )
    .unwrap()
    .verify(&response[n..])
    .unwrap();
    assert_eq!(checked.payload().current_tick.get(), 90);
    assert_eq!(f.provider.expire(650).unwrap(), 0);
    assert_eq!(f.provider.expire(690).unwrap(), 0);
    assert_eq!(f.provider.expire(691).unwrap(), 1);
}
#[test]
fn data_http_expiry_between_tail_world_reads_never_acknowledges_dead_asset() {
    let f = Storage::with_extra(
        Fixture::with_expiry(SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ, 10000),
        HTTP_DATA_ADMISSION_BYTES,
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let (_, _, response) = changing_tail(&f, &signer, &vec![62; 1024], true, (650, false, 3));
    assert!(
        response.starts_with(b"HTTP/1.1 503 "),
        "{}",
        String::from_utf8_lossy(&response)
    );
}
#[test]
fn data_http_upload_ticket_last_world_read_revalidates_revocation_not_only_tick() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let (_, _, response) = changing_tail(&f, &signer, &vec![63; 1024], false, (3, true, 3));
    assert!(
        response.starts_with(b"HTTP/1.1 403 "),
        "{}",
        String::from_utf8_lossy(&response)
    );
}

#[test]
fn data_http_world_change_across_renew_io_requires_stable_final_authorization() {
    for revoke in [false, true] {
        let f = Storage::with_extra(
            Fixture::with_expiry(SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ, 10000),
            HTTP_DATA_ADMISSION_BYTES,
        );
        let signer = SigningKey::from_bytes(&[31; 32]);
        let (_, _, response) = changing_tail(&f, &signer, &vec![64; 1024], true, (90, revoke, 4));
        let status = if revoke { 403 } else { 503 };
        assert!(
            response.starts_with(format!("HTTP/1.1 {status} ").as_bytes()),
            "{}",
            String::from_utf8_lossy(&response)
        );
    }
}

#[test]
fn data_http_restart_invalidates_old_generation_without_consuming_current_ticket() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let data = vec![71; 1024];
    let (req, raw, cert) = request(&f, &data, 1);
    let old = {
        let http = service(&f, &signer, Duration::from_secs(2));
        let StorageResult::Upload(ticket) = verify(
            &f,
            &signer,
            &raw,
            req.clone(),
            None,
            &exchange(&http, &presign(&raw, &cert)),
        ) else {
            panic!()
        };
        ticket
    };
    assert_eq!(f.budget.used(), INDEX_BYTES);
    let http = service(&f, &signer, Duration::from_secs(2));
    assert!(exchange(&http, &upload(&raw, &cert, &old, &data)).starts_with(b"HTTP/1.1 410 "));
    let StorageResult::Upload(current) = verify(
        &f,
        &signer,
        &raw,
        req.clone(),
        None,
        &exchange(&http, &presign(&raw, &cert)),
    ) else {
        panic!()
    };
    assert_ne!(old.generation, current.generation);
    assert!(exchange(&http, &upload(&raw, &cert, &old, &data)).starts_with(b"HTTP/1.1 410 "));
    let mut bad_cert = cert.clone();
    *bad_cert.last_mut().unwrap() ^= 1;
    assert!(
        exchange(&http, &upload(&raw, &bad_cert, &current, &data)).starts_with(b"HTTP/1.1 403 ")
    );
    assert_eq!(
        verify(
            &f,
            &signer,
            &raw,
            req,
            Some(current.clone()),
            &exchange(&http, &upload(&raw, &cert, &current, &data))
        ),
        StorageResult::Stored(current)
    );
}

#[test]
fn stored_ack_callback_keeps_only_real_tail_lease_and_slot_across_physical_write() {
    let f = Storage::new();
    let data = vec![81; 1024];
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(&data)).unwrap()
    else {
        panic!()
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    upload.push_chunk(&f.current, &data, &[]).unwrap();
    let baseline = INDEX_BYTES;
    assert_eq!(f.budget.used(), baseline + 512 * 1024);
    std::thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let f = &f;
        let server = scope.spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            upload
                .finish_transport(&f.current, |stored, _| {
                    assert!(f.budget.used() > baseline && f.budget.used() < baseline + 64 * 1024);
                    assert!(matches!(
                        f.provider.expire(1000),
                        Err(BlobError::Retention(RetentionError::Backpressure))
                    ));
                    f.store.prune_orphan_blobs().unwrap();
                    let mut slots = Vec::new();
                    for byte in 90..105 {
                        let BlobAdmission::Upload(slot) = f
                            .provider
                            .presign(&f.current, f.authorize(&vec![byte; 1024]))
                            .unwrap()
                        else {
                            panic!()
                        };
                        slots.push(slot);
                    }
                    assert!(matches!(
                        f.provider
                            .presign(&f.current, f.authorize(&vec![105; 1024])),
                        Err(BlobError::Retention(RetentionError::Backpressure))
                    ));
                    socket.write_all(&stored.request().cid)?;
                    assert!(matches!(
                        f.provider.expire(1000),
                        Err(BlobError::Retention(RetentionError::Backpressure))
                    ));
                    drop(slots);
                    Ok(())
                })
                .unwrap();
        });
        let mut ack = [0; 32];
        client.read_exact(&mut ack).unwrap();
        assert_eq!(ack, *blake3::hash(&data).as_bytes());
        server.join().unwrap();
    });
    assert_eq!(f.budget.used(), baseline);
    assert_eq!(f.provider.expire(1000).unwrap(), 1);
}
#[test]
fn shared_get_final_check_retains_read_phase_and_lease_until_footer() {
    struct Tail<'a> {
        f: &'a Storage,
        calls: std::sync::atomic::AtomicUsize,
        funded_check: std::sync::atomic::AtomicUsize,
        baseline: usize,
    }
    impl CurrentWorld for Tail<'_> {
        fn with_current<T>(
            &self,
            read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
        ) -> crate::orthogonal_blob::Result<T> {
            let n = self.calls.fetch_add(1, Ordering::AcqRel);
            let used = self.f.budget.used();
            if n >= 2 && used >= self.baseline + 512 * 1024 {
                assert!(matches!(
                    self.f.provider.expire(1000),
                    Err(BlobError::Retention(RetentionError::Backpressure))
                ));
                self.f.store.prune_orphan_blobs().unwrap();
                self.funded_check.store(n + 1, Ordering::Release);
            }
            self.f.current.with_current(read)
        }
    }
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let data = vec![82; 1024];
    f.upload(&data);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let current = Tail {
        f: &f,
        calls: std::sync::atomic::AtomicUsize::new(0),
        funded_check: std::sync::atomic::AtomicUsize::new(0),
        baseline: INDEX_BYTES + HTTP_DATA_ADMISSION_BYTES,
    };
    let http = BlobDataHttp::new(
        &f.provider,
        &current,
        &signer,
        hex::encode(signer.verifying_key().to_bytes()),
        vec![],
        Duration::from_secs(2),
    )
    .unwrap();
    let response = exchange(&http, &get_wire(&f, &data));
    assert!(response.starts_with(b"HTTP/1.1 200 ") && response.ends_with(b"0\r\n\r\n"));
    let checks = current.calls.load(Ordering::Acquire);
    assert!(checks >= 3);
    assert_eq!(current.funded_check.load(Ordering::Acquire), checks);
    assert_eq!(f.budget.used(), current.baseline);
    assert_eq!(f.provider.expire(1000).unwrap(), 1);
}
fn get_wire(f: &Storage, data: &[u8]) -> Vec<u8> {
    let fixture = f.current.fixture.lock().unwrap();
    let request = BlobReadRequest {
        world_wire_id: fixture.cert.world_id,
        actor_pubkey: fixture.cert.actor_id,
        session_epoch: 0,
        nonce: 1.into(),
        cid: *blake3::hash(data).as_bytes(),
        byte_len: data.len() as u32,
    };
    let path = blob_read_path(&request.cid);
    let original = raw_read(&path, &request);
    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",hex::encode(original),hex::encode(fixture.cert.encode())).into_bytes()
}
#[test]
fn shared_get_lazily_reclaims_expired_pending_capacity_and_rejects_old_ticket() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let data = vec![83; 1024];
    f.upload(&data);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(3));
    let mut first = None;
    for nonce in 1..=16 {
        let bytes = vec![nonce as u8; 1024];
        let (req, raw, cert) = request(&f, &bytes, nonce);
        let StorageResult::Upload(ticket) = verify(
            &f,
            &signer,
            &raw,
            req,
            None,
            &exchange(&http, &presign(&raw, &cert)),
        ) else {
            panic!()
        };
        if nonce == 1 {
            first = Some((raw, cert, ticket, bytes));
        }
    }
    assert!(exchange(&http, &get_wire(&f, &data)).starts_with(b"HTTP/1.1 429 "));
    std::thread::sleep(Duration::from_millis(3200));
    let response = exchange(&http, &get_wire(&f, &data));
    assert!(response.starts_with(b"HTTP/1.1 200 ") && response.ends_with(b"0\r\n\r\n"));
    let (raw, cert, ticket, bytes) = first.unwrap();
    assert!(exchange(&http, &upload(&raw, &cert, &ticket, &bytes)).starts_with(b"HTTP/1.1 410 "));
}

#[test]
fn stored_ack_io_error_and_unwind_release_the_actual_tail_without_retracting_storage() {
    for unwind in [false, true] {
        let f = Storage::new();
        let data = vec![82; 1024];
        let BlobAdmission::Upload(permit) =
            f.provider.presign(&f.current, f.authorize(&data)).unwrap()
        else {
            panic!("new object")
        };
        let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
        upload.push_chunk(&f.current, &data, &[]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (mut socket, _) = listener.accept().unwrap();
        socket.shutdown(std::net::Shutdown::Write).unwrap();
        let entered = std::cell::Cell::new(false);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            upload.finish_transport(&f.current, |stored, _| {
                entered.set(true);
                assert!(f.budget.used() > INDEX_BYTES && f.budget.used() < INDEX_BYTES + 64 * 1024);
                assert!(matches!(
                    f.provider.expire(1000),
                    Err(BlobError::Retention(RetentionError::Backpressure))
                ));
                f.store.prune_orphan_blobs().unwrap();
                assert!(f.store.has(&hex::encode(stored.request().cid)).unwrap());
                let mut slots = Vec::new();
                for byte in 90..105 {
                    let BlobAdmission::Upload(slot) = f
                        .provider
                        .presign(&f.current, f.authorize(&vec![byte; 1024]))
                        .unwrap()
                    else {
                        panic!()
                    };
                    slots.push(slot);
                }
                assert!(matches!(
                    f.provider
                        .presign(&f.current, f.authorize(&vec![105; 1024])),
                    Err(BlobError::Retention(RetentionError::Backpressure))
                ));
                if unwind {
                    panic!("physical ACK unwound");
                }
                socket.write_all(&stored.request().cid)
            })
        }));
        assert!(entered.get());
        if unwind {
            assert!(result.is_err());
        } else {
            assert!(matches!(result.unwrap(), Err(BlobError::Stream(_))));
        }
        let mut byte = [0];
        assert_eq!(client.read(&mut byte).unwrap(), 0);
        assert_eq!(f.budget.used(), INDEX_BYTES);
        assert!(matches!(
            f.provider.presign(&f.current, f.authorize(&data)),
            Ok(BlobAdmission::Existing(_))
        ));
        let mut slots = Vec::new();
        for byte in 110..126 {
            let BlobAdmission::Upload(slot) = f
                .provider
                .presign(&f.current, f.authorize(&vec![byte; 1024]))
                .unwrap()
            else {
                panic!()
            };
            slots.push(slot);
        }
        assert!(matches!(
            f.provider
                .presign(&f.current, f.authorize(&vec![126; 1024])),
            Err(BlobError::Retention(RetentionError::Backpressure))
        ));
        drop(slots);
        assert_eq!(f.budget.used(), INDEX_BYTES);
        assert_eq!(f.provider.expire(1000).unwrap(), 1);
    }
}

#[test]
fn native_route_consumption_of_compact_fields_preserves_first_rejection() {
    let f = Storage::with_extra(Fixture::new(), HTTP_DATA_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(2));
    let cid = "ab".repeat(32);
    let read = format!("/v1/blobs/{cid}");
    let (_, _, cert) = request(&f, b"data", 1);
    let cert = hex::encode(cert);
    let oversized = format!("X-Oasis7-Signed-Request: {}\r\n", "ab".repeat(4097));

    for (method, route, access, list, length, other, status) in [
        (
            "OPTIONS",
            read.as_str(),
            "GET",
            "x-oasis7-signed-request",
            "",
            "",
            204,
        ),
        (
            "OPTIONS",
            read.as_str(),
            "GET",
            "content-type",
            "",
            &oversized,
            400,
        ),
        (
            "OPTIONS",
            read.as_str(),
            "GET",
            "x-oasis7-session-certificate",
            "Content-Length: 0\r\n",
            &oversized,
            413,
        ),
        (
            "GET",
            read.as_str(),
            "GET",
            "content-type",
            "",
            &oversized,
            413,
        ),
        (
            "GET",
            read.as_str(),
            "GET",
            "",
            "Content-Length: 00\r\n",
            &oversized,
            400,
        ),
        (
            "OPTIONS",
            PRESIGN_PATH,
            "POST",
            "Content-Type, X-Oasis7-Session-Certificate",
            "Content-Length: 0\r\n",
            "",
            204,
        ),
        (
            "OPTIONS",
            PRESIGN_PATH,
            "POST",
            "content-type",
            "Content-Length:  0\r\n",
            "",
            400,
        ),
        (
            "OPTIONS",
            PRESIGN_PATH,
            "POST",
            "x-oasis7-signed-request",
            "",
            "",
            400,
        ),
        (
            "OPTIONS",
            UPLOAD_PATH,
            "POST",
            "x-oasis7-signed-request,x-oasis7-upload-token",
            "",
            "",
            204,
        ),
        (
            "OPTIONS",
            UPLOAD_PATH,
            "POST",
            "x-oasis7-upload-token,",
            "",
            "",
            400,
        ),
        (
            "POST",
            UPLOAD_PATH,
            "POST",
            "content-type",
            "",
            &oversized,
            411,
        ),
        (
            "POST",
            PRESIGN_PATH,
            "POST",
            "content-type",
            "Content-Length: 18446744073709551616\r\n",
            "",
            400,
        ),
    ] {
        let head = format!(
            "{method} {route} HTTP/1.1\r\nHost: x\r\nOrigin: https://viewer.example\r\nAccess-Control-Request-Method: {access}\r\nAccess-Control-Request-Headers: {list}\r\n{length}{other}\r\n"
        );
        let response = exchange(&http, head.as_bytes());
        assert!(
            response.starts_with(format!("HTTP/1.1 {status} ").as_bytes()),
            "{method} {route} {length:?} {list:?}: {}",
            String::from_utf8_lossy(&response)
        );
        assert!(String::from_utf8_lossy(&response).contains("Access-Control-Allow-Origin:"));
    }

    for (certificate, status) in [("00", 400), (cert.as_str(), 413)] {
        let wire = format!(
            "POST {PRESIGN_PATH} HTTP/1.1\r\nHost: x\r\nContent-Length: 4097\r\nContent-Type: application/json\r\nX-Oasis7-Session-Certificate: {certificate}\r\n\r\n"
        );
        assert!(
            exchange(&http, wire.as_bytes()).starts_with(format!("HTTP/1.1 {status} ").as_bytes())
        );
    }
}

#[path = "orthogonal_blob_data_http_routing_tests.rs"]
mod native_routing_tests;

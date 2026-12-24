use super::*;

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
    let http = service(&f, &signer, Duration::from_secs(30));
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
    http.expire_records_for_test();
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
            let Err(panic_payload) = result else {
                panic!("expected physical ACK unwind panic");
            };
            let msg = panic_payload
                .downcast_ref::<&str>()
                .copied()
                .unwrap_or_default();
            assert_eq!(msg, "physical ACK unwound");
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

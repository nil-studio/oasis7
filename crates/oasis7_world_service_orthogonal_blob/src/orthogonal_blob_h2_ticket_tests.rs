use super::super::super::super::data_http::{exchange, presign, request, service, verify};
use super::*;
use crate::orthogonal_blob_read_http::tls13_input::native_owner::{
    PaidHeaderSyntax, SlotHandshake,
};
use oasis7_cas::BlobStore;
use oasis7_client_api::orthogonal_blob_upload::{ExpectedStorageReply, StorageResult};

fn field(block: &mut Vec<u8>, name: &str, value: &str) {
    block.extend_from_slice(&[0, name.len() as u8]);
    block.extend_from_slice(name.as_bytes());
    let mut length = value.len();
    if length >= 127 {
        block.push(127);
        length -= 127;
        while length >= 128 {
            block.push((length as u8 & 127) | 128);
            length >>= 7;
        }
    }
    block.push(length as u8);
    block.extend_from_slice(value.as_bytes());
}

#[test]
fn h2_claim_binds_original_certificate_and_one_use_ticket_before_publication() {
    check_upload(false, false);
}

#[test]
fn h2_reset_before_ack_keeps_publication_and_consumes_ticket() {
    check_upload(true, true);
}

#[test]
fn native_h2_presign_upload_and_reconcile_stored_bytes() {
    check_upload(false, true);
}

fn check_upload(reset: bool, native: bool) {
    use std::io::Read;
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(20));
    let syntax = PaidHeaderSyntax::prepare(&f.provider).unwrap();
    let baseline = f.budget.used();
    let (req, raw, cert) = request(&f, b"abc", 1);
    let (_, different, _) = request(&f, b"xyz", 1);
    let presign_h2 = |mode: &str| {
        let slot = http.admit_native().unwrap();
        let (profile, mut client) = verified_ring_flight_pair();
        let (mut socket, mut peer) = tcp_pair();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut input = timed(&mut peer);
        write_flight_fixture_client_hello(&mut client, &mut socket);
        let pending = SlotHandshake::start(&mut input, &slot, &profile).unwrap();
        while client.is_handshaking() {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            client.process_new_packets().unwrap();
        }
        let mut block = vec![0x83, 0x87];
        field(&mut block, ":authority", "example:443");
        field(
            &mut block,
            ":path",
            oasis7_client_api::orthogonal_control::PRESIGN_PATH,
        );
        field(&mut block, "origin", "https://viewer.example");
        field(&mut block, "content-type", "application/json");
        let length = match mode {
            "large" => 4097,
            "short" => raw.len() + 1,
            _ => raw.len(),
        };
        field(&mut block, "content-length", &length.to_string());
        field(
            &mut block,
            "x-oasis7-session-certificate",
            &hex::encode(&cert),
        );
        if mode == "ambiguous" {
            field(&mut block, "x-oasis7-signed-request", "01");
        }
        let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        let [hi, lo] = u16::try_from(block.len()).unwrap().to_be_bytes();
        wire.extend_from_slice(&[0, hi, lo, 1, 4, 0, 0, 0, 1]);
        wire.extend_from_slice(&block);
        let [hi, lo] = u16::try_from(raw.len()).unwrap().to_be_bytes();
        wire.extend_from_slice(&[0, hi, lo, 0, 1, 0, 0, 0, 1]);
        wire.extend_from_slice(&raw);
        if mode == "tampered" {
            *wire.last_mut().unwrap() ^= 1;
        }
        client.writer().write_all(&wire).unwrap();
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
        }
        let result = http.serve_h2_data(pending.finish().unwrap(), &syntax, "example:443");
        if mode != "valid" {
            assert_eq!(
                result.unwrap_err(),
                match mode {
                    "large" => 413,
                    "tampered" => 403,
                    _ => 400,
                },
                "{mode}"
            );
            return None;
        }
        result.unwrap();
        loop {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            if client.process_new_packets().unwrap().peer_has_closed() {
                break;
            }
        }
        let mut reply = Vec::new();
        client.reader().read_to_end(&mut reply).unwrap();
        assert_eq!(&reply[24..37], &[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, hi, lo]);
        let expected = ExpectedStorageReply::new(
            f.provider.identity().clone(),
            hex::encode(signer.verifying_key().to_bytes()),
            &raw,
            req.clone(),
            None,
        )
        .unwrap();
        Some(
            expected
                .verify(signed_response(&reply[37..]))
                .unwrap()
                .payload()
                .result
                .clone(),
        )
    };
    let granted = if native {
        for mode in ["large", "short", "ambiguous", "tampered"] {
            assert!(presign_h2(mode).is_none());
            assert_eq!(http.active_headers(), 0);
            assert_eq!(f.budget.used(), baseline);
        }
        presign_h2("valid").unwrap()
    } else {
        let first = exchange(&http, &presign(&raw, &cert));
        verify(&f, &signer, &raw, req.clone(), None, &first)
    };
    let StorageResult::Upload(ticket) = granted else {
        panic!()
    };
    let expected = ExpectedStorageReply::new(
        f.provider.identity().clone(),
        hex::encode(signer.verifying_key().to_bytes()),
        &raw,
        req.clone(),
        Some(ticket.clone()),
    )
    .unwrap();
    let cid = hex::encode(req.cid);
    for (case, status) in [
        ("token", 403),
        ("generation", 410),
        ("different", 409),
        ("length", 400),
        ("certificate", 403),
        ("stored", if reset { 503 } else { 200 }),
        ("repeated", 409),
    ] {
        let slot = http.admit_native().unwrap();
        let (profile, mut client) = verified_ring_flight_pair();
        let (mut socket, mut peer) = tcp_pair();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut input = timed(&mut peer);
        write_flight_fixture_client_hello(&mut client, &mut socket);
        let pending = SlotHandshake::start(&mut input, &slot, &profile).unwrap();
        while client.is_handshaking() {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            client.process_new_packets().unwrap();
        }
        let mut supplied = ticket.clone();
        let mut certificate = cert.clone();
        match case {
            "token" => supplied.token[0] ^= 1,
            "generation" => supplied.generation[0] ^= 1,
            "certificate" => *certificate.last_mut().unwrap() ^= 1,
            _ => {}
        }
        let original = if case == "different" {
            &different
        } else {
            &raw
        };
        let mut block = vec![0x83, 0x87];
        field(&mut block, ":authority", "example:443");
        field(&mut block, ":path", "/v1/blobs/upload");
        field(&mut block, "origin", "https://viewer.example");
        field(&mut block, "content-type", "application/octet-stream");
        field(
            &mut block,
            "content-length",
            if case == "length" { "10" } else { "11" },
        );
        field(
            &mut block,
            "x-oasis7-signed-request",
            &hex::encode(original),
        );
        field(
            &mut block,
            "x-oasis7-session-certificate",
            &hex::encode(certificate),
        );
        field(
            &mut block,
            "x-oasis7-upload-token",
            &format!(
                "{}.{}",
                hex::encode(supplied.generation),
                hex::encode(supplied.token)
            ),
        );
        let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        let [hi, lo] = u16::try_from(block.len()).unwrap().to_be_bytes();
        wire.extend_from_slice(&[0, hi, lo, 1, 4, 0, 0, 0, 1]);
        wire.extend_from_slice(&block);
        wire.extend_from_slice(&[
            0, 0, 11, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 3, 0, 0, 0, b'a', b'b', b'c',
        ]);
        if reset && case == "stored" {
            wire.extend_from_slice(&[0, 0, 4, 3, 0, 0, 0, 0, 1, 0, 0, 0, 8]);
        }
        client.writer().write_all(&wire).unwrap();
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
        }
        let result = http.serve_h2_data(pending.finish().unwrap(), &syntax, "example:443");
        assert_eq!(result.map(|_| 200).unwrap_or_else(|s| s), status, "{case}");
        if case == "stored" {
            // The original admission is still in scope, including on reset.
            assert_eq!(http.active_headers(), 0);
            assert_orthogonal_blob_h2_ticket_err(&slot.buffer(1), "slot.buffer(1)");
            assert_eq!(f.budget.used(), baseline);
            let replacement = http.admit_native().unwrap();
            drop(slot);
            assert_eq!(http.active_headers(), 1);
            drop(replacement);
            assert_eq!(f.store.get(&cid).unwrap(), b"abc");
            loop {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                if client.process_new_packets().unwrap().peer_has_closed() {
                    break;
                }
            }
            let mut reply = Vec::new();
            client.reader().read_to_end(&mut reply).unwrap();
            // Server SETTINGS, SETTINGS ACK and connection WINDOW_UPDATE.
            assert_eq!(&reply[24..37], &[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 11]);
            if reset {
                assert_eq!(reply.len(), 37);
            } else {
                let body = signed_response(&reply[37..]);
                assert_eq!(
                    expected.verify(body).unwrap().payload().result,
                    StorageResult::Stored(ticket.clone())
                );
            }
        } else {
            drop(slot);
        }
        assert_eq!(
            f.store.has(&cid).unwrap(),
            matches!(case, "stored" | "repeated")
        );
        assert_eq!(http.active_headers(), 0);
    }
    if native {
        assert_eq!(presign_h2("valid"), Some(StorageResult::AlreadyPresent));
        assert_eq!(http.active_headers(), 0);
    }
    assert_eq!(f.budget.used(), baseline);
}

fn signed_response(response: &[u8]) -> &[u8] {
    fn frame(bytes: &[u8], kind: u8, flags: u8, stream: u8) -> (&[u8], &[u8]) {
        assert_eq!(&bytes[3..9], &[kind, flags, 0, 0, 0, stream]);
        let len = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
        bytes[9..].split_at(len as usize)
    }
    let (fields, rest) = frame(response, 1, 4, 1);
    let (body, rest) = frame(rest, 0, 1, 1);
    let (goaway, rest) = frame(rest, 7, 0, 0);
    assert_eq!(goaway, &[0, 0, 0, 1, 0, 0, 0, 0]);
    assert!(rest.is_empty());
    let mut expected = b"\x88\x0f\x10\x10application/json\x0f\x0d".to_vec();
    let length = body.len().to_string();
    expected.push(length.len() as u8);
    expected.extend_from_slice(length.as_bytes());
    expected.extend_from_slice(b"\x0f\x05\x16https://viewer.example\x0f\x2c\x06Origin");
    assert_eq!(fields, expected.as_slice());
    body
}

#[test]
fn native_h2_preflight_reuses_route_policy_and_ends_in_headers() {
    use oasis7_client_api::{
        orthogonal_blob_upload::UPLOAD_PATH, orthogonal_control::PRESIGN_PATH,
    };
    use std::io::Read;
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(20));
    let syntax = PaidHeaderSyntax::prepare(&f.provider).unwrap();
    let baseline = f.budget.used();
    let read = format!("/v1/blobs/{}", "ab".repeat(32));
    let get = "X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate";
    let post = "Content-Type, X-Oasis7-Session-Certificate";
    let upload = "Content-Type, X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate, X-Oasis7-Upload-Token";
    for (path, method, requested, mode, status) in [
        (read.as_str(), "GET", get, "ok", 204),
        (PRESIGN_PATH, "POST", post, "ok", 204),
        (UPLOAD_PATH, "POST", upload, "ok", 204),
        (read.as_str(), "GET", upload, "wrong headers", 400),
        (PRESIGN_PATH, "POST", upload, "wrong headers", 400),
        (UPLOAD_PATH, "GET", get, "wrong method", 400),
        (UPLOAD_PATH, "POST", upload, "origin", 403),
        (UPLOAD_PATH, "POST", upload, "length", 400),
        (PRESIGN_PATH, "POST", post, "data", 400),
    ] {
        let slot = http.admit_native().unwrap();
        let (profile, mut client) = verified_ring_flight_pair();
        let (mut socket, mut peer) = tcp_pair();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut input = timed(&mut peer);
        write_flight_fixture_client_hello(&mut client, &mut socket);
        let pending = SlotHandshake::start(&mut input, &slot, &profile).unwrap();
        while client.is_handshaking() {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            client.process_new_packets().unwrap();
        }
        let mut block = vec![0x87];
        field(&mut block, ":method", "OPTIONS");
        field(&mut block, ":authority", "example:443");
        field(&mut block, ":path", path);
        field(
            &mut block,
            "origin",
            if mode == "origin" {
                "https://other.example"
            } else {
                "https://viewer.example"
            },
        );
        field(&mut block, "access-control-request-method", method);
        field(
            &mut block,
            "access-control-request-headers",
            &requested.to_ascii_lowercase(),
        );
        if mode == "length" {
            field(&mut block, "content-length", "1");
        }
        let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        let [hi, lo] = u16::try_from(block.len()).unwrap().to_be_bytes();
        let flags = if mode == "data" { 4 } else { 5 };
        wire.extend_from_slice(&[0, hi, lo, 1, flags, 0, 0, 0, 1]);
        wire.extend_from_slice(&block);
        if mode == "data" {
            wire.extend_from_slice(&[0, 0, 1, 0, 1, 0, 0, 0, 1, 1]);
        }
        client.writer().write_all(&wire).unwrap();
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
        }
        let result = http.serve_h2_data(pending.finish().unwrap(), &syntax, "example:443");
        assert_eq!(result.map_or_else(|s| s, |_| 204), status, "{path} {mode}");
        if status == 204 {
            loop {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                if client.process_new_packets().unwrap().peer_has_closed() {
                    break;
                }
            }
            let mut reply = Vec::new();
            client.reader().read_to_end(&mut reply).unwrap();
            let mut headers = b"\x89\x0f\x05\x16https://viewer.example\x0f\x2c\x06Origin".to_vec();
            field(&mut headers, "access-control-allow-methods", method);
            field(&mut headers, "access-control-allow-headers", requested);
            let [hi, lo] = u16::try_from(headers.len()).unwrap().to_be_bytes();
            let mut expected = vec![0, hi, lo, 1, 5, 0, 0, 0, 1];
            expected.extend_from_slice(&headers);
            expected.extend_from_slice(&[0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
            assert_eq!(&reply[24..], expected);
        }
        drop(slot);
        assert_eq!(http.active_headers(), 0);
        assert_eq!(f.budget.used(), baseline);
    }
}

#[path = "orthogonal_blob_h2_download_tests.rs"]
mod download;

#[path = "orthogonal_blob_data_socket_tests.rs"]
mod socket;

#[test]
fn sixteen_partial_h2_uploads_exhaust_shared_io_without_publishing() {
    concurrent_uploads(Ending::Disconnect);
}

#[test]
fn sixteen_concurrent_h2_publications_return_distinct_verified_receipts() {
    concurrent_uploads(Ending::Publish);
}

#[test]
fn h2_signed_length_rejects_short_and_long_streams_without_content_length() {
    concurrent_uploads(Ending::WrongLength);
}

#[derive(PartialEq, Eq)]
enum Ending {
    Disconnect,
    Publish,
    WrongLength,
}

fn concurrent_uploads(ending: Ending) {
    let publish = ending == Ending::Publish;
    use crate::orthogonal_blob_data_http::data_socket::NativeDataSockets;
    use std::io::Read;
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    f.upload(b"existing");
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(45));
    let (profile, _) = verified_ring_flight_pair();
    let sockets = NativeDataSockets::prepare(&http, &profile, "example:443").unwrap();
    let _scratch = f
        .provider
        .reserve_transport_ordinary(
            PaidHeaderSyntax::startup_bytes() - PaidHeaderSyntax::retained_bytes(),
        )
        .unwrap();
    let baseline = f.budget.used();
    let mut staged = Vec::new();
    for nonce in 1..=16 {
        let bytes = [nonce as u8; 3];
        let (req, raw, cert) = request(&f, &bytes, nonce);
        let cid = hex::encode(req.cid);
        let response = exchange(&http, &presign(&raw, &cert));
        let StorageResult::Upload(ticket) = verify(&f, &signer, &raw, req.clone(), None, &response)
        else {
            panic!("ticket denied")
        };
        let expected = ExpectedStorageReply::new(
            f.provider.identity().clone(),
            hex::encode(signer.verifying_key().to_bytes()),
            &raw,
            req,
            Some(ticket.clone()),
        )
        .unwrap();
        let mut block = vec![0x83, 0x87];
        field(&mut block, ":authority", "example:443");
        field(&mut block, ":path", "/v1/blobs/upload");
        field(&mut block, "origin", "https://viewer.example");
        field(&mut block, "content-type", "application/octet-stream");
        if ending != Ending::WrongLength {
            field(&mut block, "content-length", "11");
        }
        field(&mut block, "x-oasis7-signed-request", &hex::encode(raw));
        field(
            &mut block,
            "x-oasis7-session-certificate",
            &hex::encode(cert),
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
        wire.extend(block);
        wire.extend_from_slice(&[
            0, 0, 10, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 3, 0, 0, 0, bytes[0], bytes[1],
        ]);
        staged.push((cid, wire, (bytes, ticket, expected)));
    }
    let (get, _) = download::request_block(&f, b"existing");
    std::thread::scope(|scope| {
        let owner = &sockets;
        let mut held = Vec::new();
        let connect = |wire: &[u8]| {
            let (_, mut client) = verified_ring_flight_pair();
            let (mut socket, peer) = tcp_pair();
            socket
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let task = scope.spawn(move || owner.serve(peer));
            client.complete_io(&mut socket).unwrap();
            client.writer().write_all(wire).unwrap();
            while client.wants_write() {
                assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
            }
            (client, socket, task)
        };
        for (cid, wire, receipt) in staged {
            let (mut client, mut socket, task) = connect(&wire);
            // SETTINGS + ACK, then connection and stream WINDOW_UPDATE.
            let mut reply = Vec::new();
            while reply.len() < 50 {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                let state = client.process_new_packets().unwrap();
                let start = reply.len();
                reply.resize(start + state.plaintext_bytes_to_read(), 0);
                client.reader().read_exact(&mut reply[start..]).unwrap();
            }
            assert_eq!(&reply[24..37], &[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 10]);
            assert_eq!(&reply[37..], &[0, 0, 4, 8, 0, 0, 0, 0, 1, 0, 0, 0, 10]);
            held.push((cid.clone(), client, socket, task, receipt));
            assert_eq!(http.active_headers(), 0);
            assert_eq!(f.budget.used(), baseline + held.len() * 512 * 1024);
            assert!(!f.store.has(&cid).unwrap());
        }
        assert_orthogonal_blob_h2_ticket_err(
            &f.budget.reserve_ordinary(1),
            "f.budget.reserve_ordinary(1)",
        );
        let (_client, _socket, denied) = connect(&get);
        assert_eq!(denied.join().unwrap(), Err(429));
        with_full_hpack(owner, || {
            assert_eq!(http.active_headers(), 8);
            assert_eq!(f.budget.used(), baseline + 8 * 1024 * 1024);
            assert_orthogonal_blob_h2_ticket_err(
                &f.budget.reserve_ordinary(1),
                "f.budget.reserve_ordinary(1)",
            );
            assert!(matches!(http.admit_native(), Err(429)));
            if publish {
                // No sender can release the final byte until all 16 clients are ready.
                let start = std::sync::Barrier::new(held.len());
                std::thread::scope(|senders| {
                    for (_, client, socket, _, (bytes, _, _)) in &mut held {
                        let start = &start;
                        senders.spawn(move || {
                            start.wait();
                            client
                                .writer()
                                .write_all(&[0, 0, 1, 0, 1, 0, 0, 0, 1, bytes[2]])
                                .unwrap();
                            while client.wants_write() {
                                assert_ne!(client.write_tls(socket).unwrap(), 0);
                            }
                        });
                    }
                });
            }
            while let Some((cid, mut client, mut socket, task, (bytes, ticket, expected))) =
                held.pop()
            {
                if publish {
                    loop {
                        assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                        if client.process_new_packets().unwrap().peer_has_closed() {
                            break;
                        }
                    }
                    let mut reply = Vec::new();
                    client.reader().read_to_end(&mut reply).unwrap();
                    task.join().unwrap().unwrap();
                    assert_eq!(&reply[..13], &[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
                    let signed = expected.verify(signed_response(&reply[13..])).unwrap();
                    assert_eq!(signed.payload().result, StorageResult::Stored(ticket));
                    assert_eq!(f.store.get(&cid).unwrap(), bytes);
                    assert_eq!(http.active_headers(), 8);
                    continue;
                }
                if ending == Ending::WrongLength {
                    // The signed body has exactly one byte remaining.
                    let mut frame = vec![0, 0, 0, 0, 1, 0, 0, 0, 1];
                    if held.len() % 2 == 0 {
                        frame[2] = 2;
                        frame.extend([bytes[2], 0]);
                    }
                    client.writer().write_all(&frame).unwrap();
                    while client.wants_write() {
                        assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
                    }
                    assert_eq!(task.join().unwrap(), Err(400));
                } else {
                    drop((client, socket));
                    assert_orthogonal_blob_h2_ticket_err(
                        &task.join().unwrap(),
                        "task.join().unwrap()",
                    );
                }
                assert_eq!(http.active_headers(), 8);
                assert_eq!(f.budget.used(), baseline + held.len() * 512 * 1024);
                assert!(!f.store.has(&cid).unwrap());
            }
            assert_eq!(f.budget.used(), baseline);
        });
        for peak in http.returned_header_peaks() {
            assert!(peak <= 24 * 1024);
        }
    });
    assert_eq!(http.active_headers(), 0);
    assert_eq!(f.budget.used(), baseline);
}

// Occupy the real header and table owners alongside sixteen live I/O
// phases. A PING reply is emitted from first_headers only after the
// connection has acquired and initialized its dynamic table.
fn with_full_hpack<C: crate::orthogonal_blob::CurrentWorld + Sync>(
    owner: &crate::orthogonal_blob_data_http::data_socket::NativeDataSockets<'_, '_, C>,
    finish_transfers: impl FnOnce(),
) {
    use std::io::Read;
    const TABLE: usize = bounded_h2::unbuffered::HPACK_DYNAMIC_TABLE_BYTES;
    assert_eq!(owner.table_balance().0, 8 * TABLE);
    std::thread::scope(|scope| {
        let mut held = Vec::new();
        for index in 0..8usize {
            let (_, mut client) = verified_ring_flight_pair();
            let (mut socket, peer) = tcp_pair();
            socket
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let task = scope.spawn(move || owner.serve(peer));
            client.complete_io(&mut socket).unwrap();
            assert_eq!(client.alpn_protocol(), Some(b"h2".as_slice()));
            let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
            wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
            let mut ping = [0, 0, 8, 6, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, index as u8];
            wire.extend_from_slice(&ping);
            client.writer().write_all(&wire).unwrap();
            while client.wants_write() {
                assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
            }
            let mut reply = Vec::new();
            while reply.len() < 24 + ping.len() {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                let state = client.process_new_packets().unwrap();
                let start = reply.len();
                reply.resize(start + state.plaintext_bytes_to_read(), 0);
                client.reader().read_exact(&mut reply[start..]).unwrap();
            }
            ping[4] = 1;
            assert_eq!(&reply[24..], &ping);
            assert_eq!(owner.table_balance().0, (7 - index) * TABLE);
            held.push((client, socket, task));
        }
        assert_eq!(owner.table_balance(), (0, 0));
        // Reject the ninth socket before TLS, without even a ClientHello.
        let (_client, peer) = tcp_pair();
        assert_eq!(owner.serve(peer), Err(429));
        finish_transfers();
        assert_eq!(owner.table_balance(), (0, 0));
        while let Some((client, socket, task)) = held.pop() {
            drop((client, socket));
            assert_orthogonal_blob_h2_ticket_err(&task.join().unwrap(), "task.join().unwrap()");
            assert_eq!(owner.table_balance(), ((8 - held.len()) * TABLE, 0));
        }
    });
}

#[allow(dead_code)]
fn assert_orthogonal_blob_h2_ticket_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected orthogonal blob H2 ticket rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

//! Actual Native wire buffers, original parser, real sockets and parent budget.
//! This does not qualify a TLS record/crypto peak.
use super::*;
use crate::orthogonal_blob_read_http::{BlobMethod, Cors, HeaderScope, Timed, get_request, read_head};
#[test]
fn eight_actual_slots_fund_wire_and_decoded_headers_from_the_same_credit() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let server = http(&f, &f.current, &signer);
    let baseline = f.budget.used();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let raw_hex = "ab".repeat(4096);
    let certificate_hex = "cd".repeat(256);
    let cid = "00".repeat(32);
    let mut wire = format!(
        "OPTIONS /v1/blobs/{cid} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nAccess-Control-Request-Method: GET\r\nX-Oasis7-Signed-Request: {raw_hex}\r\nX-Oasis7-Session-Certificate: {certificate_hex}\r\nX-Ignored: "
    )
    .into_bytes();
    wire.resize(16384 - 4, b'x');
    wire.extend_from_slice(b"\r\n\r\n");
    let mut slots = Vec::new();
    let mut buffers = Vec::new();
    for _ in 0..8 {
        let mut slot = HeaderScope::new();
        slot.admission = Some(server.admit().unwrap());
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(&wire).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let mut input = Timed {
            socket: &mut peer,
            deadline: Instant::now() + Duration::from_secs(2),
        };
        let buffer = read_head(&mut input, &slot, &server.origins).unwrap();
        assert_eq!(buffer.bytes(), wire.as_slice());
        let mut cors = Cors::default();
        let head = buffer.parse(&mut cors, true).unwrap();
        assert_eq!(head.method, BlobMethod::Options);
        assert_eq!(
            cors.to_string(),
            "Access-Control-Allow-Origin: https://viewer.example\r\nVary: Origin\r\n"
        );
        let request = get_request(head, &slot, &input).unwrap();
        assert_eq!(&*request.raw, &[0xab; 4096]);
        assert_eq!(&*request.certificate, &[0xcd; 256]);
        #[cfg(target_os = "linux")]
        {
            let admission = slot.admission.as_ref().unwrap();
            assert!(matches!(
                crate::orthogonal_blob_read_http::decode_header_hex(
                    &raw_hex, 4096, admission, &input
                ),
                Err(503)
            ));
        }
        buffers.push((request, buffer));
        slots.push(slot);
        assert_eq!(f.budget.used(), baseline);
    }
    assert_eq!(server.active_headers(), 8);
    assert!(matches!(server.admit(), Err(429)));
    // Releasing a financial source handle alone is not used as proof that its
    // actual old bytes disappeared. Production does this value-first order.
    drop(buffers.pop().unwrap());
    drop(slots.pop().unwrap());
    assert_eq!(server.active_headers(), 7);
    let replacement = server.admit().unwrap();
    assert_eq!(server.active_headers(), 8);
    drop(replacement);
    drop(buffers);
    drop(slots);
    assert_eq!(server.active_headers(), 0);
    assert_eq!(f.budget.used(), baseline);
    drop(server);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

#[test]
fn native_header_read_leaves_the_body_from_the_same_write() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let server = http(&f, &f.current, &signer);
    let mut slot = HeaderScope::new();
    slot.admission = Some(server.admit().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let head = b"POST /v1/blobs/upload HTTP/1.1\r\nHost: localhost\r\nContent-Length: 6\r\n\r\n";
    let body = b"\xff\r\n\r\n\x80";
    let mut wire = head.to_vec();
    wire.extend_from_slice(body);
    client.write_all(&wire).unwrap();

    let (mut peer, _) = listener.accept().unwrap();
    let mut input = Timed {
        socket: &mut peer,
        deadline: Instant::now() + Duration::from_secs(2),
    };
    let buffer = read_head(&mut input, &slot, &server.origins).unwrap();
    assert_eq!(buffer.bytes(), head);
    let mut actual = [0; 6];
    input.read_exact(&mut actual).unwrap();
    assert_eq!(&actual, body);
}

#[test]
fn signed_field_payload_keeps_late_syntax_ahead_of_sink_failure() {
    use crate::orthogonal_blob_read_http::head_hex::HexPayload;

    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let server = http(&f, &f.current, &signer);
    let slot = server.admit().unwrap();

    for limit in [256, 4096] {
        for (length, last, expected) in [
            (limit * 2, b'b', 408),
            (limit * 2, b'B', 400),
            (limit * 2 - 1, b'b', 400),
            (limit * 2 + 1, b'b', 413),
            ((limit + 1) * 2, b'B', 413),
        ] {
            let mut candidate = HexPayload::new(limit, limit, &slot, |_, _| Ok(()));
            for (index, byte) in std::iter::repeat_n(b'a', length - 1)
                .chain([last])
                .enumerate()
            {
                candidate.feed(byte, |_, _| {
                    assert!(index <= 3, "a failed sink must never be called again");
                    if index == 3 {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    Ok(())
                });
            }
            assert!(matches!(candidate.finish(), Err(status) if status == expected));
        }

        let mut exact = HexPayload::new(limit, limit, &slot, |_, _| Ok(()));
        for byte in std::iter::repeat_n(b'a', limit * 2) {
            exact.feed(byte, |_, _| Ok(()));
        }
        let result = exact.finish().unwrap();
        assert_eq!(result.len(), limit);
        assert!(result.iter().all(|byte| *byte == 0xaa));

        let mut fixed = HexPayload::new(limit, 1, &slot, |_, _| Ok(()));
        for byte in b"aabb" {
            fixed.feed(*byte, |_, _| Ok(()));
        }
        assert!(matches!(fixed.finish(), Err(503)));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn signed_field_cancel_releases_the_actual_same_slot_backing() {
    use crate::orthogonal_blob_read_http::head_hex::HexPayload;
    use oasis7_transport_storage::Account;

    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let server = http(&f, &f.current, &signer);
    let slot = server.admit().unwrap();
    let baseline = f.budget.used();

    for limit in [256, 4096] {
        let probe = || {
            let size = 24 * 1024 - Account::prepaid_control_bytes() - limit / 2;
            HexPayload::new(size, size, &slot, |_, _| Ok(())).finish()
        };
        assert!(probe().is_ok());
        let mut candidate = HexPayload::new(limit, limit, &slot, |_, _| Ok(()));
        candidate.feed(b'a', |_, _| Ok(()));
        candidate.feed(b'b', |_, _| Ok(()));
        assert!(matches!(probe(), Err(503)));
        drop(candidate);
        assert!(probe().is_ok());

        let mut candidate = HexPayload::new(limit, limit, &slot, |_, _| Ok(()));
        candidate.feed(b'a', |_, _| Ok(()));
        assert!(matches!(probe(), Err(503)));
        candidate.feed(b'b', |_, _| Err(io::ErrorKind::TimedOut.into()));
        assert!(probe().is_ok());
        assert!(matches!(candidate.finish(), Err(408)));
        assert_eq!(f.budget.used(), baseline);
    }
    drop(slot);
    drop(server);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

#[cfg(target_os = "linux")]
#[test]
fn native_signed_fields_share_the_exact_record_stand_in_budget() {
    use crate::orthogonal_blob_read_http::{
        head_hex::HexPayload, head_semantics::HeadScan, header_framing::HeaderProgress,
        parse_borrowed_head, read_presign_bytes,
    };
    use oasis7_transport_storage::Account;

    const SLOT: usize = 24 * 1024;
    const RECORD: usize = 5 + (1 << 14) + 256;
    const RAW: usize = 4096;
    const CERT: usize = 256;
    let control = Account::prepaid_control_bytes();
    let phase_size = SLOT - control - RECORD - RAW - CERT;
    #[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
    assert_eq!((control, phase_size), (96, 3483));

    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let server = http(&f, &f.current, &signer);
    let parent_baseline = f.budget.used();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cid = "00".repeat(32);
    for (extra_phase, raw_count, cert_count) in [(0, RAW, CERT), (1, 1, 1)] {
        let mut scope = HeaderScope::new();
        scope.admission = Some(server.admit().unwrap());
        let slot = scope.admission.as_ref().unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let mut input = Timed {
            socket: &mut peer,
            deadline: Instant::now() + Duration::from_secs(2),
        };

        let head = format!(
            "OPTIONS /v1/blobs/{cid} HTTP/1.1\r\nHost: localhost\r\nAccess-Control-Request-Method: GET\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",
            "ab".repeat(raw_count),
            "cd".repeat(cert_count),
        );
        let tail = b"\xff\r\n\r\nbody";
        let mut wire = head.as_bytes().to_vec();
        wire.extend_from_slice(tail);
        wire.resize(RECORD + phase_size + extra_phase, 0);
        wire.extend_from_slice(b"!?");
        client.write_all(&wire).unwrap();

        // Timed performs actual TCP reads into backing leased from this slot.
        let record = read_presign_bytes(RECORD, slot, &mut input).unwrap();
        let phase = read_presign_bytes(phase_size + extra_phase, slot, &mut input).unwrap();
        let mut scan = HeadScan::new(&server.origins);
        assert_eq!(
            scan.feed(&record[..head.len() + tail.len()]),
            (head.len(), HeaderProgress::Complete)
        );
        assert_eq!(&record[head.len()..head.len() + tail.len()], tail);
        assert!(matches!(
            read_head(&mut input, &scope, &server.origins),
            Err(503)
        ));

        let mut cors = Cors::default();
        let head =
            parse_borrowed_head(&record[..head.len()], &server.origins, &mut cors, false).unwrap();
        if extra_phase == 0 {
            let stage = |key, capacity| {
                let mut candidate = HexPayload::new(capacity, capacity, slot, |_, _| Ok(()));
                for byte in head.fields.get(key).unwrap().bytes() {
                    candidate.feed(byte, |_, _| Ok(()));
                }
                let ptr = candidate.backing_ptr();
                let payload = candidate.finish().unwrap();
                assert_eq!(payload.as_ptr(), ptr);
                payload
            };
            let raw = stage("x-oasis7-signed-request", RAW);
            let cert = stage("x-oasis7-session-certificate", CERT);
            assert_eq!(&*raw, &[0xab; RAW]);
            assert_eq!(&*cert, &[0xcd; CERT]);
            assert!(matches!(read_presign_bytes(1, slot, &mut input), Err(503)));
            drop(cert);
            let fill = HexPayload::new(CERT - 1, CERT - 1, slot, |_, _| Ok(()))
                .finish()
                .unwrap();
            let byte = read_presign_bytes(1, slot, &mut input).unwrap();
            assert_eq!(&*byte, b"!");
            assert!(matches!(read_presign_bytes(1, slot, &mut input), Err(503)));
            drop(byte);
            let next = read_presign_bytes(1, slot, &mut input).unwrap();
            assert_eq!(&*next, b"?");
            drop(next);
            drop(fill);
            drop(raw);
        } else {
            let raw_max = HexPayload::new(RAW, RAW, slot, |_, _| Ok(()))
                .finish()
                .unwrap();
            assert!(matches!(
                HexPayload::new(CERT, CERT, slot, |_, _| Ok(())).finish(),
                Err(503)
            ));
            drop(raw_max);
            let actual = get_request(head, &scope, &input).unwrap();
            assert_eq!(&*actual.raw, &[0xab]);
            assert_eq!(&*actual.certificate, &[0xcd]);
        }
        drop(phase);
        drop(record);
        let available = SLOT - control;
        assert!(
            HexPayload::new(available, available, slot, |_, _| Ok(()))
                .finish()
                .is_ok()
        );
        assert_eq!(f.budget.used(), parent_baseline);
    }
    assert_eq!(server.active_headers(), 0);
    drop(server);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

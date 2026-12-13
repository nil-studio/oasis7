use super::super::super::super::data_http::{presign, request, service, upload, verify};
use super::*;
use crate::orthogonal_blob_read_http::tls13_input::native_owner::SlotHandshake;
use oasis7_cas::BlobStore;
use oasis7_client_api::orthogonal_blob_upload::StorageResult;
use std::io::Read;

#[test]
fn native_h1_signed_storage_download_and_no_publication_with_extra_bytes() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(20));
    let baseline = f.budget.used();
    let exchange = |wire: &[u8], suffix: &str| {
        let slot = http.admit_native().unwrap();
        let (profile, mut client) = verified_ring_pair_for(b"http/1.1");
        let (mut socket, mut peer) = tcp_pair();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut input = timed(&mut peer);
        write_flight_fixture_client_hello(&mut client, &mut socket);
        let pending = SlotHandshake::start(&mut input, &slot, &profile).unwrap();
        while client.is_handshaking() {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            client.process_new_packets().unwrap();
        }
        client.writer().write_all(wire).unwrap();
        let mut flight = Vec::new();
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut flight).unwrap(), 0);
        }
        match suffix {
            "record" => client.writer().write_all(b"!").unwrap(),
            "notify" => client.send_close_notify(),
            "fin" | "none" => {}
            _ => unreachable!(),
        }
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut flight).unwrap(), 0);
        }
        socket.write_all(&flight).unwrap();
        if suffix == "fin" {
            socket.shutdown(std::net::Shutdown::Write).unwrap();
        }
        http.serve_h1_data(pending.finish().unwrap(), "localhost")
            .unwrap();
        let mut reply = Vec::new();
        loop {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            let state = client.process_new_packets().unwrap();
            let start = reply.len();
            reply.resize(start + state.plaintext_bytes_to_read(), 0);
            client.reader().read_exact(&mut reply[start..]).unwrap();
            if state.peer_has_closed() {
                break;
            }
        }
        if wire.starts_with(b"POST /v1/blobs/upload ")
            || (wire.starts_with(b"GET ") && reply.starts_with(b"HTTP/1.1 200 "))
        {
            assert_eq!(http.active_headers(), 0);
            assert_eq!(f.budget.used(), baseline);
            assert!(slot.buffer(1).is_err());
            let next = http.admit_native().unwrap();
            drop(slot);
            assert_eq!(http.active_headers(), 1);
            drop(next);
        } else {
            assert_eq!(http.active_headers(), 1);
            drop(slot);
        }
        assert_eq!(http.active_headers(), 0);
        reply
    };
    let send = |wire: &[u8]| exchange(wire, "none");
    for (nonce, data, suffix) in [
        (1, b"bad", "same"),
        (2, b"xyz", "record"),
        (3, b"fin", "fin"),
        (4, b"abc", "notify"),
    ] {
        let (req, raw, cert) = request(&f, data, nonce);
        let first = send(&presign(&raw, &cert));
        let StorageResult::Upload(ticket) = verify(&f, &signer, &raw, req.clone(), None, &first)
        else {
            panic!("expected ticket")
        };
        let mut wire = upload(&raw, &cert, &ticket, data);
        if suffix != "notify" {
            let rejected = if suffix == "same" {
                wire.push(1);
                send(&wire)
            } else {
                exchange(&wire, suffix)
            };
            assert!(rejected.starts_with(b"HTTP/1.1 400 "));
            assert_eq!(f.budget.used(), baseline);
            assert!(!f.store.has(&hex::encode(req.cid)).unwrap());
            continue;
        }
        let reply = exchange(&wire, suffix);
        assert_eq!(
            verify(&f, &signer, &raw, req.clone(), Some(ticket.clone()), &reply),
            StorageResult::Stored(ticket)
        );
        assert_eq!(
            verify(
                &f,
                &signer,
                &raw,
                req.clone(),
                None,
                &send(&presign(&raw, &cert))
            ),
            StorageResult::AlreadyPresent
        );
        let path = blob_read_path(&req.cid);
        let options = format!(
            "OPTIONS {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nAccess-Control-Request-Method: GET\r\nAccess-Control-Request-Headers: x-oasis7-signed-request, x-oasis7-session-certificate\r\n\r\n"
        );
        assert!(send(options.as_bytes()).starts_with(b"HTTP/1.1 204 "));
        let (get, original) = carrier(&f, data);
        let reply = send(get.as_bytes());
        let split = reply.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
        let headers = std::str::from_utf8(&reply[..split]).unwrap();
        assert!(headers.starts_with("HTTP/1.1 200 "));
        let metadata = hex::decode(field(headers, "X-Oasis7-Blob-Metadata")).unwrap();
        ExpectedReadMetadata::new(
            f.provider.identity(),
            &hex::encode(signer.verifying_key().to_bytes()),
            &original,
            req.cid,
            3,
        )
        .unwrap()
        .verify(&metadata)
        .unwrap();
        assert_eq!(&reply[split..], b"3\r\nabc\r\n0\r\n\r\n");
        assert_eq!(f.budget.used(), baseline);
        f.revoke();
        assert!(send(get.as_bytes()).starts_with(b"HTTP/1.1 403 "));
    }
}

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
    let first = exchange(&http, &presign(&raw, &cert));
    let StorageResult::Upload(ticket) = verify(&f, &signer, &raw, req.clone(), None, &first) else {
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
        ("stored", 200),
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
        client.writer().write_all(&wire).unwrap();
        while client.wants_write() {
            assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
        }
        let mut called = false;
        let result = http.serve_h2_upload(
            pending.finish().unwrap(),
            &syntax,
            "example:443",
            |done, origin, body| {
                called = true;
                assert_eq!(case, "stored");
                assert_eq!(origin, Some("https://viewer.example"));
                assert_eq!(f.store.get(&cid).unwrap(), b"abc");
                assert_eq!(
                    expected.verify(body).unwrap().payload().result,
                    StorageResult::Stored(ticket.clone())
                );
                done.headers.opening.traffic.close()
            },
        );
        assert_eq!(result.map(|_| 200).unwrap_or_else(|s| s), status, "{case}");
        assert_eq!(called, case == "stored");
        assert_eq!(
            f.store.has(&cid).unwrap(),
            matches!(case, "stored" | "repeated")
        );
        drop(slot);
        assert_eq!(http.active_headers(), 0);
    }
    assert_eq!(f.budget.used(), baseline);
}

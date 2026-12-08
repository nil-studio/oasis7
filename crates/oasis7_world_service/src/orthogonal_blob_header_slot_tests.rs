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

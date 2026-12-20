use super::*;
use oasis7_client_api::orthogonal_blob_read::ExpectedReadMetadata;
use std::io::Read;

pub(super) fn request_block(f: &Storage, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let f = f.current.fixture.lock().unwrap();
    let request = BlobReadRequest {
        world_wire_id: f.cert.world_id,
        actor_pubkey: f.cert.actor_id,
        session_epoch: 0,
        nonce: 1.into(),
        cid: *blake3::hash(data).as_bytes(),
        byte_len: data.len() as u32,
    };
    let path = blob_read_path(&request.cid);
    let original = raw(&path, request, 8);
    let mut block = vec![0x82, 0x87];
    field(&mut block, ":authority", "example:443");
    field(&mut block, ":path", &path);
    field(&mut block, "origin", "https://viewer.example");
    field(
        &mut block,
        "x-oasis7-signed-request",
        &hex::encode(&original),
    );
    field(
        &mut block,
        "x-oasis7-session-certificate",
        &hex::encode(f.cert.encode()),
    );
    let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
    wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
    let [hi, lo] = u16::try_from(block.len()).unwrap().to_be_bytes();
    wire.extend_from_slice(&[0, hi, lo, 1, 5, 0, 0, 0, 1]);
    wire.extend_from_slice(&block);
    (wire, original)
}

pub(super) fn metadata(fields: &[u8]) -> Vec<u8> {
    let mut prefix=b"\x88\x0f\x10\x18application/octet-stream\x0f\x05\x16https://viewer.example\x0f\x2c\x06Origin".to_vec();
    let name = "x-oasis7-blob-metadata";
    field(&mut prefix, "access-control-expose-headers", name);
    prefix.extend_from_slice(&[0, name.len() as u8]);
    prefix.extend_from_slice(name.as_bytes());
    prefix.push(127);
    let mut value = fields.strip_prefix(prefix.as_slice()).unwrap();
    let mut length = 127usize;
    let mut shift = 0;
    loop {
        let b = value[0];
        value = &value[1..];
        length += usize::from(b & 127) << shift;
        if b < 128 {
            break;
        }
        shift += 7;
    }
    assert_eq!(value.len(), length);
    hex::decode(value).unwrap()
}

#[test]
fn signed_h2_download_rechecks_authority_when_both_windows_reopen() {
    for revoke in [false, true] {
        let f = Storage::with_extra(
            Fixture::new(),
            HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
        );
        let data = vec![42; 65536];
        f.upload(&data);
        let signer = SigningKey::from_bytes(&[31; 32]);
        let http = service(&f, &signer, Duration::from_secs(20));
        let syntax = PaidHeaderSyntax::prepare(&f.provider).unwrap();
        let baseline = f.budget.used();
        let (wire, original) = request_block(&f, &data);
        let expected = ExpectedReadMetadata::new(
            f.provider.identity(),
            &hex::encode(signer.verifying_key().to_bytes()),
            &original,
            *blake3::hash(&data).as_bytes(),
            data.len() as u32,
        )
        .unwrap();
        let (profile, mut client) = verified_ring_flight_pair();
        let (mut socket, mut peer) = tcp_pair();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        std::thread::scope(|scope| {
            let http = &http;
            let syntax = &syntax;
            let server = scope.spawn(move || {
                let slot = http.admit_native().unwrap();
                let mut input = timed(&mut peer);
                let pending = SlotHandshake::start(&mut input, &slot, &profile).unwrap();
                http.serve_h2_data(pending.finish().unwrap(), syntax, "example:443")
            });
            write_flight_fixture_client_hello(&mut client, &mut socket);
            while client.is_handshaking() {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                client.process_new_packets().unwrap();
            }
            client.writer().write_all(&wire).unwrap();
            let mut pending = Vec::new();
            let mut body = Vec::new();
            let mut frame = 0;
            let mut extended = false;
            let mut closed = false;
            loop {
                while client.wants_write() {
                    assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
                }
                if client.read_tls(&mut socket).unwrap() == 0 {
                    break;
                }
                let state = client.process_new_packets().unwrap();
                let start = pending.len();
                pending.resize(start + state.plaintext_bytes_to_read(), 0);
                client.reader().read_exact(&mut pending[start..]).unwrap();
                while pending.len() >= 9 {
                    let len = u32::from_be_bytes([0, pending[0], pending[1], pending[2]]) as usize;
                    if pending.len() < 9 + len {
                        break;
                    }
                    let payload = &pending[9..9 + len];
                    match (frame, &pending[3..9]) {
                        (0, [4, 0, 0, 0, 0, 0]) | (1, [4, 1, 0, 0, 0, 0]) => frame += 1,
                        (2, [1, 4, 0, 0, 0, 1]) => {
                            expected.verify(&metadata(payload)).unwrap();
                            frame += 1;
                        }
                        (3, [0, 0, 0, 0, 0, 1]) => {
                            assert!((1..=16384).contains(&len));
                            body.extend_from_slice(payload);
                            if !extended && body.len() == 65535 {
                                if revoke {
                                    f.revoke();
                                }
                                for stream in [0, 1] {
                                    client
                                        .writer()
                                        .write_all(&[0, 0, 4, 8, 0, 0, 0, 0, stream, 0, 0, 0, 1])
                                        .unwrap();
                                }
                                extended = true;
                            }
                        }
                        (3, [0, 1, 0, 0, 0, 1]) => {
                            assert!(payload.is_empty());
                            frame += 1;
                        }
                        (4, [7, 0, 0, 0, 0, 0]) => {
                            assert_eq!(payload, &[0, 0, 0, 1, 0, 0, 0, 0]);
                            frame += 1;
                        }
                        _ => panic!("unexpected frame {:?}", &pending[..9]),
                    }
                    pending.drain(..9 + len);
                }
                if state.peer_has_closed() {
                    closed = true;
                    break;
                }
            }
            assert!(extended && pending.is_empty());
            let result = server.join().unwrap();
            if revoke {
                assert_eq!(result, Err(403));
                assert_eq!(frame, 3);
                assert_eq!(body, &data[..65535]);
            } else {
                result.unwrap();
                assert!(closed);
                assert_eq!(frame, 5);
                assert_eq!(body, data);
            }
        });
        assert_eq!(http.active_headers(), 0);
        assert_eq!(f.budget.used(), baseline);
    }
}

#[test]
fn sixteen_zero_window_downloads_return_header_slots_before_data() {
    use crate::orthogonal_blob_data_http::data_socket::NativeDataSockets;
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let data = b"abc";
    f.upload(data);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(45));
    let (profile, _) = verified_ring_flight_pair();
    let sockets = NativeDataSockets::prepare(&http, &profile, "example:443").unwrap();
    // Fence off even the temporary HPACK startup scratch.
    let _scratch = f
        .provider
        .reserve_transport_ordinary(
            PaidHeaderSyntax::startup_bytes() - PaidHeaderSyntax::retained_bytes(),
        )
        .unwrap();
    let baseline = f.budget.used();
    let (mut wire, original) = request_block(&f, data);
    wire.splice(24..33, [0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
    // Leave a buffered TLS suffix across the phase transition.
    wire.extend_from_slice(&[0, 0, 0, 4, 1, 0, 0, 0, 0]);
    let expected = ExpectedReadMetadata::new(
        f.provider.identity(),
        &hex::encode(signer.verifying_key().to_bytes()),
        &original,
        *blake3::hash(data).as_bytes(),
        data.len() as u32,
    )
    .unwrap();
    std::thread::scope(|scope| {
        let owner = &sockets;
        let mut held = Vec::new();
        for n in 1..=17 {
            let (_, mut client) = verified_ring_flight_pair();
            let (mut socket, peer) = tcp_pair();
            socket
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let task = scope.spawn(move || owner.serve(peer));
            client.complete_io(&mut socket).unwrap();
            client.writer().write_all(&wire).unwrap();
            while client.wants_write() {
                assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
            }
            if n == 17 {
                assert_eq!(task.join().unwrap(), Err(429));
                assert!(f.budget.reserve_ordinary(1).is_err());
                break;
            }
            let mut reply = Vec::new();
            while reply.len() < 33
                || reply.len() < 33 + usize::from(u16::from_be_bytes([reply[25], reply[26]]))
            {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                let state = client.process_new_packets().unwrap();
                let start = reply.len();
                reply.resize(start + state.plaintext_bytes_to_read(), 0);
                client.reader().read_exact(&mut reply[start..]).unwrap();
            }
            assert_eq!(&reply[27..33], &[1, 4, 0, 0, 0, 1]);
            expected.verify(&metadata(&reply[33..])).unwrap();
            assert_eq!(http.active_headers(), 0);
            assert_eq!(f.budget.used(), baseline + n * 512 * 1024);
            held.push((socket, client, task));
        }
        with_full_hpack(owner, || {
            assert_eq!(http.active_headers(), 8);
            assert_eq!(f.budget.used(), baseline + 8 * 1024 * 1024);
            assert!(f.budget.reserve_ordinary(1).is_err());
            assert!(matches!(http.admit_native(), Err(429)));
            for (socket, client, task) in held {
                drop((socket, client));
                assert!(task.join().unwrap().is_err());
                assert_eq!(http.active_headers(), 8);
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

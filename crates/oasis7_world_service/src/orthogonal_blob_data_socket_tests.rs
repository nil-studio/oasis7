use super::*;
use crate::orthogonal_blob_data_http::data_socket::NativeDataSockets;
use std::io::Read;

fn handshake(listener: &TcpListener, protocol: &[u8]) -> (ClientConnection, TcpStream, TcpStream) {
    let (_, client) = verified_ring_pair_for(protocol);
    let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(6)))
        .unwrap();
    let (peer, _) = listener.accept().unwrap();
    (client, socket, peer)
}

fn send(mut client: ClientConnection, mut socket: TcpStream, request: &[u8]) -> Vec<u8> {
    client.writer().write_all(request).unwrap();
    while client.wants_write() {
        assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
    }
    loop {
        assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
        if client.process_new_packets().unwrap().peer_has_closed() {
            break;
        }
    }
    let mut reply = Vec::new();
    client.reader().read_to_end(&mut reply).unwrap();
    reply
}

#[test]
fn mixed_alpn_shares_ticket_history_and_rejects_ninth_before_tls() {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(20));
    let (profile, _) =
        verified_ring_pair_with_server(b"h2", vec![b"h2".to_vec(), b"http/1.1".to_vec()]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    assert!(NativeDataSockets::prepare(&http, &profile, "bad:port").is_err());
    let sockets = NativeDataSockets::prepare(&http, &profile, "localhost").unwrap();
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
            let (mut client, mut socket, peer) = handshake(&listener, protocol);
            let task = scope.spawn(move || owner.serve(peer));
            client.complete_io(&mut socket).unwrap();
            assert_eq!(client.alpn_protocol(), Some(protocol));
            held.push((client, socket, task));
        }
        assert_eq!(http.active_headers(), 8);
        let mut ninth = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        ninth
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(sockets.serve(listener.accept().unwrap().0), Err(429));
        assert_eq!(ninth.read(&mut [0; 1]).unwrap(), 0);
        assert_eq!(http.active_headers(), 8);
        let (req, raw, cert) = request(&f, b"abc", 1);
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
        field(&mut block, "content-length", "11");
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
        wire.extend_from_slice(&[
            0, 0, 11, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 3, 0, 0, 0, b'a', b'b', b'c',
        ]);
        let (client, socket, task) = held.remove(0);
        let reply = send(client, socket, &wire);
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
                .verify(signed_response(&reply[37..]))
                .unwrap()
                .payload()
                .result,
            StorageResult::Stored(ticket)
        );
        assert_eq!(f.store.get(&hex::encode(req.cid)).unwrap(), b"abc");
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
            assert!(task.join().unwrap().is_err());
        }
        assert_eq!(http.active_headers(), 0);
        let (mut client, mut socket, peer) = handshake(&listener, b"http/1.1");
        let task = scope.spawn(move || owner.serve(peer));
        client.complete_io(&mut socket).unwrap();
        let reply = send(client, socket, &presign(&raw, &cert));
        task.join().unwrap().unwrap();
        assert_eq!(
            verify(&f, &signer, &raw, req, None, &reply),
            StorageResult::AlreadyPresent
        );
    });
    assert_eq!(http.active_headers(), 0);
    assert_eq!(f.budget.used(), baseline);
}

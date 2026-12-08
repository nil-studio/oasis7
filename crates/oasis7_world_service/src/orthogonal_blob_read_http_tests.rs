use super::*;
use crate::orthogonal_blob_read_http::{BlobReadHttp, HTTP_ADMISSION_BYTES};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};
fn carrier(f: &Storage, data: &[u8]) -> String {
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
    format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",
        hex::encode(raw(&path, request, 8)),
        hex::encode(f.cert.encode())
    )
}
fn exchange<C: CurrentWorld + Sync>(service: &BlobReadHttp<'_, C>, request: &[u8]) -> Vec<u8> {
    std::thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (release, hold) = std::sync::mpsc::channel();
        let server = scope.spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let result = service.serve_connection(&mut socket);
            // Keep the actual descriptor alive: EOF must come from the service.
            hold.recv_timeout(Duration::from_secs(4)).unwrap();
            result
        });
        client.write_all(request).unwrap();
        let mut response = Vec::new();
        let read = client.read_to_end(&mut response);
        release.send(()).unwrap();
        server.join().unwrap().unwrap();
        read.unwrap();
        response
    })
}
#[test]
fn real_tcp_download_carrier_faults_cors_and_timeout_close() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let data = vec![42; 65536];
    f.upload(&data);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let service = BlobReadHttp::new(
        &f.provider,
        &f.current,
        &signer,
        hex::encode(signer.verifying_key().to_bytes()),
        vec!["https://viewer.example".into()],
        Duration::from_millis(150),
    )
    .unwrap();
    let baseline = f.budget.used();
    let request = carrier(&f, &data);
    let response = exchange(&service, request.as_bytes());
    let split = response.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
    let headers = std::str::from_utf8(&response[..split]).unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 "));
    assert!(headers.contains("Access-Control-Allow-Origin: https://viewer.example\r\n"));
    assert!(headers.contains("X-Oasis7-Blob-Metadata: "));
    let mut body = &response[split..];
    let mut decoded = Vec::new();
    loop {
        let end = body.windows(2).position(|v| v == b"\r\n").unwrap();
        let n = usize::from_str_radix(std::str::from_utf8(&body[..end]).unwrap(), 16).unwrap();
        body = &body[end + 2..];
        if n == 0 {
            assert_eq!(body, b"\r\n");
            break;
        }
        assert!(n <= 65536);
        decoded.extend_from_slice(&body[..n]);
        assert_eq!(&body[n..n + 2], b"\r\n");
        body = &body[n + 2..];
    }
    assert_eq!(decoded, data);
    let faults = [
        (request.replace("GET ", "POST "), 405),
        (request.replace(" HTTP/1.1", "?bad HTTP/1.1"), 404),
        (
            request.replace("Host: localhost", "Host: localhost\r\nHost: duplicate"),
            400,
        ),
        (
            request.replace("Host: localhost", "Host: localhost\r\nContent-Length: 1"),
            400,
        ),
        (
            request.replace(
                "Host: localhost",
                "Host: localhost\r\nTransfer-Encoding: chunked",
            ),
            400,
        ),
        (
            request.replace(
                "Host: localhost",
                "Host: localhost\r\nContent-Encoding: gzip",
            ),
            400,
        ),
        (
            request.replace(
                "Host: localhost",
                "Host: localhost\r\nX-Oasis7-Upload-Token: x",
            ),
            400,
        ),
        (
            request.replace("X-Oasis7-Signed-Request: ", "X-Oasis7-Signed-Request: ff"),
            400,
        ),
        (
            request.replace(
                "X-Oasis7-Session-Certificate: ",
                "X-Oasis7-Session-Certificate: ff",
            ),
            400,
        ),
        (
            request.replace(
                request.lines().find(|v| v.starts_with("X-Oasis7-Signed-Request: ")).unwrap(),
                &format!("X-Oasis7-Signed-Request: {}", "a".repeat(8194)),
            ),
            413,
        ),
    ];
    for (wire, status) in faults {
        let response = String::from_utf8(exchange(&service, wire.as_bytes())).unwrap();
        assert!(
            response.starts_with(&format!("HTTP/1.1 {status} ")),
            "{response}"
        );
        assert!(response.contains("Access-Control-Allow-Origin: https://viewer.example\r\n"));
        assert_eq!(f.budget.used(), baseline);
    }
    for wire in [
        request.replace("https://viewer.example", "https://evil.example"),
        request.replace("Origin: ", "Origin: https://viewer.example\r\nOrigin: "),
    ] {
        let response = String::from_utf8(exchange(&service, wire.as_bytes())).unwrap();
        assert!(!response.contains("Access-Control-Allow-Origin:"));
    }
    assert!(exchange(&service, b"GET ").starts_with(b"HTTP/1.1 408 "));
    assert!(exchange(&service, &vec![b'x'; 16384]).starts_with(b"HTTP/1.1 413 "));
    f.revoke();
    assert!(exchange(&service, request.as_bytes()).starts_with(b"HTTP/1.1 403 "));
    assert_eq!(f.budget.used(), baseline);
}
#[test]
fn eof_callback_keeps_real_shared_slot_and_releases_after_failure() {
    let f = Storage::new();
    let data = vec![71; 65536];
    f.upload(&data);
    let token = f.read_token(&data);
    let mut uploads = Vec::new();
    for n in 80..95 {
        let BlobAdmission::Upload(permit) =
            f.provider.presign(&f.current, f.authorize(&[n])).unwrap()
        else {
            panic!()
        };
        uploads.push(f.provider.start_upload(&f.current, permit).unwrap());
    }
    let mut bytes = 0;
    assert!(
        f.provider
            .read_transport(&f.current, &token, |part| {
                if let Some(part) = part {
                    bytes += part.len();
                    return Ok(());
                }
                assert_eq!(bytes, data.len());
                assert!(matches!(
                    f.provider.presign(&f.current, f.authorize(&[99])),
                    Err(BlobError::Retention(RetentionError::Backpressure))
                ));
                assert!(f.provider.expire(1000).is_err());
                Err(io::ErrorKind::BrokenPipe.into())
            })
            .is_err()
    );
    drop(uploads);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.provider.read(&f.current, &token, |_| Ok(())).unwrap();
}

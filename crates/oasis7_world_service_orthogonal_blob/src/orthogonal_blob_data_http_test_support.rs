//! Shared HTTP socket and tail-mutation helpers for orthogonal blob data HTTP tests.
use super::*;

pub(in super::super) fn service<'a>(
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
pub(in super::super) fn request(
    f: &Storage,
    data: &[u8],
    nonce: u64,
) -> (PresignRequest, Vec<u8>, Vec<u8>) {
    let fixture = f.current.fixture.lock().unwrap();
    let mut request = fixture.request();
    request.cid = *blake3::hash(data).as_bytes();
    request.byte_len = data.len() as u32;
    request.proof_root = leaf_hash(0, data);
    request.nonce = nonce.into();
    let original = raw(PRESIGN_PATH, &request, 8);
    (request, original, fixture.cert.encode().to_vec())
}
pub(in super::super) fn exchange<C: CurrentWorld + Sync>(
    server: &BlobDataHttp<'_, C>,
    request: &[u8],
) -> Vec<u8> {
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
pub(in super::super) fn presign(raw: &[u8], cert: &[u8]) -> Vec<u8> {
    let mut bytes = format!("POST {PRESIGN_PATH} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n", raw.len(), hex::encode(cert)).into_bytes();
    bytes.extend(raw);
    bytes
}
pub(in super::super) fn upload(
    raw: &[u8],
    cert: &[u8],
    ticket: &UploadTicket,
    data: &[u8],
) -> Vec<u8> {
    let mut bytes = format!("POST {UPLOAD_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\nX-Oasis7-Upload-Token: {}.{}\r\n\r\n", data.len()+8, hex::encode(raw),hex::encode(cert),hex::encode(ticket.generation),hex::encode(ticket.token)).into_bytes();
    bytes.extend(0_u32.to_le_bytes());
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    bytes
}
pub(in super::super) fn verify(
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

pub(in super::super) fn changing_tail(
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

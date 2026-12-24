use super::*;
use oasis7_client_api::world_service::{SignedReadRequest, verify_read_request};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    thread,
};
const DATA: &[u8] = b"download-body";
#[derive(serde::Deserialize)]
struct Fixture {
    config: DownloadConfig,
    request: BlobReadRequest,
    certificate: Vec<u8>,
    #[serde(skip, default = "test_session")]
    session: SigningKey,
}
fn test_session() -> SigningKey {
    SigningKey::from_bytes(&[8; 32])
}
impl Fixture {
    fn new(endpoint: String) -> Self {
        let mut fixture: Self = serde_json::from_str(include_str!(
            "../../../fixtures/orthogonal-blob-download/download.json"
        ))
        .unwrap();
        fixture.config.endpoint = endpoint;
        fixture
    }
}
fn accept(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "download endpoint was not contacted"
                );
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("download accept: {e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
}
fn respond<S: Read + Write>(socket: &mut S, mode: &str, data: &[u8]) -> io::Result<()> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        assert!(header.len() < 16384);
        let mut byte = [0];
        socket.read_exact(&mut byte)?;
        header.push(byte[0]);
    }
    let text = std::str::from_utf8(&header).unwrap();
    let field = |name: &str| {
        text.lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case(name).then(|| value.trim())
            })
            .unwrap()
    };
    let raw = hex::decode(field("x-oasis7-signed-request")).unwrap();
    let signed: SignedReadRequest<BlobReadRequest> = serde_json::from_slice(&raw).unwrap();
    let path = blob_read_path(&signed.request.cid);
    assert!(text.starts_with(&format!("GET {path} HTTP/1.1\r\n")));
    verify_read_request(&path, &signed).unwrap();
    let cert =
        SessionDelegationCert::decode(&hex::decode(field("x-oasis7-session-certificate")).unwrap())
            .unwrap();
    cert.verify(2, 0, SCOPE_PROJECTION_READ, 0).unwrap();
    assert_eq!(signed.subject_public_key, hex::encode(cert.session_pubkey));
    assert_eq!(signed.request.cid, *blake3::hash(data).as_bytes());
    assert_eq!(signed.request.byte_len as usize, data.len());
    let fixture = Fixture::new("http://127.0.0.1/".into());
    let mut exact = raw.clone();
    if mode == "wrong-raw" {
        exact.push(b' ');
    }
    let expected = ExpectedReadMetadata::new(
        &fixture.config.world,
        &fixture.config.service_public_key,
        &exact,
        signed.request.cid,
        signed.request.byte_len,
    )
    .unwrap();
    let mut metadata = expected.sign(2, &hex::encode([31; 32])).unwrap();
    if mode == "bad-signature" || mode == "unknown" {
        let mut value: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
        if mode == "unknown" {
            value["extra"] = true.into();
        } else {
            value["payload"]["current_tick"] = "3".into();
        }
        metadata = serde_json::to_vec(&value).unwrap();
    }
    let mut carrier = hex::encode(metadata);
    if mode == "oversize" {
        carrier = "a".repeat(8194);
    }
    if mode == "bad-hex" {
        carrier = "A".repeat(64);
    }
    let status = match mode {
        "status" => "429 Rejected",
        "redirect" => "307 Temporary Redirect",
        _ => "200 OK",
    };
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\n"
    )?;
    if mode != "missing" {
        write!(socket, "X-Oasis7-Blob-Metadata: {carrier}\r\n")?;
    }
    if mode == "duplicate" {
        write!(socket, "X-Oasis7-Blob-Metadata: {carrier}\r\n")?;
    }
    if mode == "encoding" {
        socket.write_all(b"Content-Encoding: gzip\r\n")?;
    }
    if mode == "redirect" {
        socket.write_all(b"Location: http://127.0.0.1:1/\r\n")?;
    }
    if mode == "length" {
        write!(socket, "Content-Length: {}\r\n\r\n", data.len())?;
        return socket.write_all(data);
    }
    if mode == "conflicting-length" {
        socket.write_all(b"Content-Length: 1\r\nContent-Length: 2\r\n\r\nx")?;
        return Ok(());
    }
    socket.write_all(b"Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
    if mode == "bad-frame" {
        return socket.write_all(b"z\r\ninvalid\r\n");
    }
    if mode == "empty" {
        return Ok(());
    }
    let mut bytes = data.to_vec();
    if mode == "short" {
        bytes.pop();
    }
    if mode == "long" {
        bytes.push(0);
    }
    if mode == "cid" {
        bytes[0] ^= 1;
    }
    for part in bytes.chunks(19457) {
        let line = format!("{:x}\r\n", part.len());
        for fragment in line.as_bytes().chunks(2) {
            socket.write_all(fragment)?;
        }
        socket.write_all(part)?;
        socket.write_all(b"\r\n")?;
    }
    if mode != "incomplete" && mode != "stall" {
        socket.write_all(b"0\r\n\r\n")?;
    }
    if mode == "stall" {
        let _ = socket.read(&mut [0]);
    }
    Ok(())
}
fn exchange(
    mode: &str,
    data: &[u8],
    callback: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<VerifiedDownload> {
    exchange_with_timeout(mode, data, None, callback)
}
fn exchange_with_timeout(
    mode: &str,
    data: &[u8],
    timeout: Option<Duration>,
    callback: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<VerifiedDownload> {
    thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut f = Fixture::new(format!("http://{}/", listener.local_addr().unwrap()));
        if let Some(timeout) = timeout {
            f.config.timeout = timeout;
        }
        f.request.cid = *blake3::hash(data).as_bytes();
        f.request.byte_len = data.len() as u32;
        let server = scope.spawn(move || {
            let mut socket = accept(&listener);
            respond(&mut socket, mode, data)
        });
        let result = download_blob(&f.config, f.request, &f.certificate, &f.session, callback);
        // Early rejection may close a real socket while the peer is writing.
        if let Err(error) = server.join().unwrap() {
            assert!(matches!(
                error.kind(),
                io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
            ));
        }
        result
    })
}
#[test]
fn actual_chunked_and_length_downloads_verify_exact_bytes_and_request() {
    for mode in ["ok", "length"] {
        let bytes = vec![23; 131073];
        let mut output = Vec::new();
        let receipt = exchange(mode, &bytes, |part| {
            assert!(part.len() <= 65536);
            output.extend_from_slice(part);
            Ok(())
        })
        .unwrap();
        assert_eq!(output, bytes);
        assert_eq!(receipt.metadata().cid, *blake3::hash(&bytes).as_bytes());
        assert_eq!(receipt.metadata().current_tick.get(), 2);
    }
}
#[test]
fn carrier_failures_precede_every_provisional_callback() {
    for mode in [
        "missing",
        "wrong-raw",
        "bad-signature",
        "unknown",
        "oversize",
        "bad-hex",
        "duplicate",
        "encoding",
        "status",
        "redirect",
        "conflicting-length",
    ] {
        assert_native_blob_download_err(
            &exchange(mode, DATA, |_| panic!("unverified bytes: {mode}")),
            mode,
        );
    }
}
#[test]
fn late_framing_hash_length_timeout_and_sink_failures_never_complete() {
    for mode in [
        "short",
        "long",
        "cid",
        "incomplete",
        "bad-frame",
        "empty",
        "stall",
    ] {
        assert_native_blob_download_err(&exchange(mode, DATA, |_| Ok(())), mode);
    }
    assert_native_blob_download_err(
        &exchange("ok", DATA, |_| Err(io::ErrorKind::BrokenPipe.into())),
        "exchange(\"ok\", DATA, |_| Err(io::ErrorKind::BrokenPipe.into()))",
    );
    assert_native_blob_download_err(
        &exchange_with_timeout("length", DATA, Some(Duration::from_millis(100)), |_| {
            thread::sleep(Duration::from_millis(180));
            Ok(())
        }),
        "exchange_with_timeout(\"length\", DATA, Some(Duration::from_millis(100)...",
    );
}
#[test]
fn invalid_local_inputs_do_not_contact_the_endpoint() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    for case in 0..19 {
        let mut f = Fixture::new(format!("http://{}/", listener.local_addr().unwrap()));
        match case {
            0 => f.config.endpoint = "http://example.invalid/".into(),
            1 => f.config.endpoint.push_str("?token=hidden"),
            2 => f.config.endpoint.push_str("#fragment"),
            3 => f.config.endpoint = f.config.endpoint.replace("://", "://user@"),
            4 => f.config.timeout = Duration::ZERO,
            5 => f.request.byte_len = 0,
            10 => f.config.timeout = Duration::from_secs(121),
            11 => f.config.endpoint = f.config.endpoint.replace("127.0.0.1", "127.1"),
            12 => f.config.endpoint = f.config.endpoint.replace("127.0.0.1", "0x7f000001"),
            13 => f.config.endpoint.push(' '),
            14 => f.config.world.world_id = "w".repeat(513),
            15 => f.config.world.genesis_digest = "g".repeat(513),
            16 => f.config.service_public_key = "a".repeat(65),
            17 => f.request.nonce = 0.into(),
            18 => *f.certificate.last_mut().unwrap() ^= 1,
            6 => f.request.actor_pubkey[0] ^= 1,
            7 => f.config.service_public_key = "00".repeat(32),
            8 => f.certificate[0] ^= 1,
            _ => f.session = SigningKey::from_bytes(&[9; 32]),
        }
        assert_native_blob_download_err(
            &download_blob(
                &f.config,
                f.request,
                &f.certificate,
                &f.session,
                |_| panic!(),
            ),
            "download_blob( &f.config, f.request, &f.certificate, &f.session, |_| ...",
        );
        assert!(matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    }
}
#[path = "native_blob_download_tls_tests.rs"]
mod tls;

fn assert_native_blob_download_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

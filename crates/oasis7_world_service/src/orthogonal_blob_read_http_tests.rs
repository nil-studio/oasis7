use super::*;
use crate::orthogonal_blob_read_http::{BlobReadHttp, HTTP_ADMISSION_BYTES};
use oasis7_client_api::orthogonal_blob_read::ExpectedReadMetadata;
use std::{
    cell::Cell,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};
fn carrier(f: &Storage, data: &[u8]) -> (String, Vec<u8>) {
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
    let header = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {}\r\n\r\n",
        hex::encode(&original),
        hex::encode(f.cert.encode())
    );
    (header, original)
}
fn http<'a, C: CurrentWorld>(
    f: &'a Storage,
    current: &'a C,
    signer: &'a SigningKey,
) -> BlobReadHttp<'a, C> {
    BlobReadHttp::new(
        &f.provider,
        current,
        signer,
        hex::encode(signer.verifying_key().to_bytes()),
        vec!["https://viewer.example".into()],
        Duration::from_secs(2),
    )
    .unwrap()
}
thread_local! { static SEQUENCE: Cell<usize> = const { Cell::new(0) }; }
struct Observed<'a, F> {
    real: &'a Current,
    calls: std::sync::atomic::AtomicUsize,
    before: F,
}
impl<F: Fn(usize) + Sync> CurrentWorld for Observed<'_, F> {
    fn with_current<T>(
        &self,
        read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
    ) -> crate::orthogonal_blob::Result<T> {
        self.calls.fetch_add(1, Ordering::AcqRel);
        let n = SEQUENCE.with(|value| {
            let n = value.get() + 1;
            value.set(n);
            n
        });
        (self.before)(n);
        self.real.with_current(read)
    }
}
fn wait_until(ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !ready() {
        assert!(Instant::now() < deadline, "HTTP fixture deadline");
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn with_connection<C: CurrentWorld + Sync, T>(
    service: &BlobReadHttp<'_, C>,
    read: impl FnOnce(&mut TcpStream) -> T,
) -> T {
    std::thread::scope(|scope| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let (release, hold) = std::sync::mpsc::channel();
        let server = scope.spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            SEQUENCE.with(|value| value.set(0));
            let result = service.serve_connection(&mut socket);
            // EOF must come from service shutdown, while this descriptor lives.
            let _ = hold.recv();
            result
        });
        let result = read(&mut client);
        release.send(()).unwrap();
        let _ = server.join().unwrap();
        result
    })
}
fn exchange<C: CurrentWorld + Sync>(service: &BlobReadHttp<'_, C>, request: &[u8]) -> Vec<u8> {
    with_connection(service, |socket| {
        socket.write_all(request).unwrap();
        let mut response = Vec::new();
        socket.read_to_end(&mut response).unwrap();
        response
    })
}
#[test]
fn native_typed_read_preserves_legacy_authority_and_raw_metadata() {
    use oasis7_client_api::orthogonal_control::MAX_CONTROL_BYTES;

    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[11; 32]);
    let data = b"typed read authority";
    f.upload(data);
    let service = http(&f, &f.current, &signer);
    let cid = *blake3::hash(data).as_bytes();
    let route = blob_read_path(&cid);
    let (_, original) = carrier(&f, data);
    let certificate = f.current.fixture.lock().unwrap().cert.encode();
    let cert_header = hex::encode(&certificate);
    let world = f
        .current
        .with_current(|a| Ok(a.identity().clone()))
        .unwrap();
    let service_key = hex::encode(signer.verifying_key().to_bytes());

    let escaped = std::str::from_utf8(&original)
        .unwrap()
        .replace(r#""signature_hex""#, r#""signatu\u0072e_hex""#)
        .into_bytes();
    let envelope: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let subject = envelope["subject_public_key"].as_str().unwrap();
    let escaped_subject = std::str::from_utf8(&original)
        .unwrap()
        .replace(
            &format!(r#""subject_public_key":"{subject}""#),
            &format!(
                r#""subject_public_key":"\u{:04x}{}""#,
                subject.as_bytes()[0],
                &subject[1..]
            ),
        )
        .into_bytes();
    let tuple = serde_json::to_vec(&[
        &envelope["request"],
        &envelope["subject_public_key"],
        &envelope["signature_hex"],
    ])
    .unwrap();
    let mut positional = envelope.clone();
    positional["request"] = serde_json::Value::Array(
        [
            "world_wire_id",
            "actor_pubkey",
            "session_epoch",
            "nonce",
            "cid",
            "byte_len",
        ]
        .into_iter()
        .map(|field| envelope["request"][field].clone())
        .collect(),
    );
    let positional = serde_json::to_vec(&positional).unwrap();
    let mut wrong = envelope;
    wrong["signature_hex"] = "f".repeat(128).into();
    let mut zero_length = wrong.clone();
    zero_length["request"]["byte_len"] = 0.into();
    let zero_length = serde_json::to_vec(&zero_length).unwrap();
    let wrong = serde_json::to_vec(&wrong).unwrap();
    let duplicate = [
        &original[..original.len() - 1],
        br#","signatu\u0072e_hex":""}"#,
    ]
    .concat();
    let unknown = [br#"{"unknown":0,"#.as_slice(), &original[1..]].concat();
    let mut maximum = original.clone();
    maximum.resize(MAX_CONTROL_BYTES, b' ');
    let mut oversized = maximum.clone();
    oversized.push(b' ');

    let cases = [
        ("object", original.clone(), 200),
        ("escaped key", escaped, 200),
        ("escaped subject", escaped_subject, 200),
        ("envelope tuple", tuple, 200),
        ("request tuple", positional, 200),
        ("escaped duplicate", duplicate, 400),
        ("unknown field", unknown, 400),
        ("invalid signature", wrong, 403),
        ("zero length before invalid signature", zero_length, 400),
        ("exact raw limit", maximum, 200),
        ("above raw limit", oversized, 413),
    ];
    let baseline = f.budget.used();
    for (case, raw, status) in cases {
        let legacy = f.current.with_current(|a| {
            a.authorize_blob_read(&raw, &certificate)
                .map_err(BlobError::Authority)
        });
        assert_eq!(legacy.is_ok(), status == 200, "{case}");
        let wire = format!(
            "GET {route} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://viewer.example\r\nX-Oasis7-Signed-Request: {}\r\nX-Oasis7-Session-Certificate: {cert_header}\r\n\r\n",
            hex::encode(&raw)
        );
        let response = exchange(&service, wire.as_bytes());
        let header = head(&mut response.as_slice());
        let header = std::str::from_utf8(&header).unwrap();
        assert!(
            header.starts_with(&format!("HTTP/1.1 {status} ")),
            "{case}: {header}"
        );
        if status == 200 {
            let metadata = hex::decode(field(header, "X-Oasis7-Blob-Metadata")).unwrap();
            ExpectedReadMetadata::new(&world, &service_key, &raw, cid, data.len() as u32)
                .unwrap()
                .verify(&metadata)
                .unwrap();
            if raw != original {
                assert!(
                    ExpectedReadMetadata::new(
                        &world,
                        &service_key,
                        &original,
                        cid,
                        data.len() as u32
                    )
                    .unwrap()
                    .verify(&metadata)
                    .is_err(),
                    "{case}"
                );
            }
        }
        assert_eq!(f.budget.used(), baseline, "{case}");
    }
}

fn field<'a>(header: &'a str, name: &str) -> &'a str {
    header
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            (key == name).then_some(value)
        })
        .unwrap()
}
fn head(input: &mut impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        assert!(bytes.len() < 16384);
        let mut byte = [0];
        input.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
    }
    bytes
}
fn frame(input: &mut impl Read) -> Vec<u8> {
    let mut line = Vec::new();
    while !line.ends_with(b"\r\n") {
        assert!(line.len() < 16);
        let mut byte = [0];
        input.read_exact(&mut byte).unwrap();
        line.push(byte[0]);
    }
    let n =
        usize::from_str_radix(std::str::from_utf8(&line[..line.len() - 2]).unwrap(), 16).unwrap();
    assert!(n <= 65536);
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes).unwrap();
    let mut end = [0; 2];
    input.read_exact(&mut end).unwrap();
    assert_eq!(&end, b"\r\n");
    bytes
}
#[test]
fn real_tcp_download_carrier_faults_cors_and_timeout_close() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let data = vec![42; 65536];
    f.upload(&data);
    let signer = SigningKey::from_bytes(&[31; 32]);
    let service = http(&f, &f.current, &signer);
    let baseline = f.budget.used();
    let (request, raw) = carrier(&f, &data);
    let response = exchange(&service, request.as_bytes());
    let split = response.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
    let headers = std::str::from_utf8(&response[..split]).unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 "));
    assert!(headers.contains("Access-Control-Allow-Origin: https://viewer.example\r\n"));
    assert!(headers.contains("X-Oasis7-Blob-Metadata: "));
    let mut body = std::io::Cursor::new(&response[split..]);
    let mut decoded = Vec::new();
    loop {
        let bytes = frame(&mut body);
        if bytes.is_empty() {
            break;
        }
        decoded.extend(bytes);
    }
    assert_eq!(body.position() as usize, response.len() - split);
    let metadata = hex::decode(field(headers, "X-Oasis7-Blob-Metadata")).unwrap();
    let world = f
        .current
        .with_current(|a| Ok(a.identity().clone()))
        .unwrap();
    ExpectedReadMetadata::new(
        &world,
        &hex::encode(signer.verifying_key().to_bytes()),
        &raw,
        *blake3::hash(&data).as_bytes(),
        data.len() as u32,
    )
    .unwrap()
    .verify(&metadata)
    .unwrap();
    assert_eq!(decoded, data);
    let inputs: Vec<(String, String, u16)> = serde_json::from_str(include_str!(
        "../../../fixtures/orthogonal-control/blob-get-carriers.json"
    ))
    .unwrap();
    assert_eq!(inputs.len(), 16);
    let mut faults: Vec<_> = inputs
        .into_iter()
        .map(|(from, to, status)| (request.replace(from.as_str(), &to), status))
        .collect();
    faults.push((
        request.replace(
            request
                .lines()
                .find(|v| v.starts_with("X-Oasis7-Signed-Request: "))
                .unwrap(),
            &format!("X-Oasis7-Signed-Request: {}", "a".repeat(8194)),
        ),
        413,
    ));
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
    let timeout = exchange(&service, b"GET ");
    assert!(timeout.is_empty() || timeout.starts_with(b"HTTP/1.1 408 "));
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

#[path = "orthogonal_blob_read_http_concurrency_tests.rs"]
mod concurrency;
#[path = "orthogonal_blob_read_http_late_tests.rs"]
mod late;

#[path = "orthogonal_blob_read_transport_tests.rs"]
mod transport;

#[cfg(target_os = "linux")]
#[path = "orthogonal_blob_tls13_input_tests.rs"]
mod tls13_input_tests;

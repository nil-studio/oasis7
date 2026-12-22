//! Real ALPN, TLS and HPACK on the same listener as CAS. Only the writer
//! callback is substituted, after transport authorization and admission.
use super::*;
use crate::orthogonal_blob_data_http::{BlobDataHttp, NativeControl};
use oasis7_client_api::{orthogonal_control::ResumeRequest, orthogonal_response::ControlKind};

fn wire(block: &[u8], data: Option<&[u8]>) -> Vec<u8> {
    let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
    wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
    let [hi, lo] = u16::try_from(block.len()).unwrap().to_be_bytes();
    let flags = if data.is_some() { 4 } else { 5 };
    wire.extend_from_slice(&[0, hi, lo, 1, flags, 0, 0, 0, 1]);
    wire.extend_from_slice(block);
    if let Some(data) = data {
        let [hi, lo] = u16::try_from(data.len()).unwrap().to_be_bytes();
        wire.extend_from_slice(&[0, hi, lo, 0, 1, 0, 0, 0, 1]);
        wire.extend_from_slice(data);
    }
    wire
}

fn check_reply(mut wire: &[u8], status: u16, expected: &[u8]) {
    let mut body = Vec::new();
    let mut head = false;
    let mut end_stream = false;
    let mut closed = false;
    while !wire.is_empty() {
        assert!(!closed, "bytes after GOAWAY");
        let size = u32::from_be_bytes([0, wire[0], wire[1], wire[2]]) as usize;
        let kind = wire[3];
        let flags = wire[4];
        let (frame, rest) = wire[9..].split_at(size);
        wire = rest;
        match kind {
            4 | 8 => continue, // SETTINGS and WINDOW_UPDATE
            1 => {
                assert!(!head);
                head = true;
                if status == 200 {
                    assert!(frame.starts_with(b"\x88"));
                } else {
                    assert!(frame.starts_with(format!("\x08\x03{status}").as_bytes()));
                }
                assert!(frame.windows(8).any(|part| part == b"no-store"));
                assert_eq!(frame.ends_with(&[0x0f, 38, 1, b'1']), status == 429);
                end_stream = flags & 1 != 0;
            }
            0 => {
                assert!(head && !end_stream && size <= 16 * 1024);
                body.extend_from_slice(frame);
                end_stream = flags & 1 != 0;
            }
            7 => {
                assert_eq!(frame, &[0, 0, 0, 1, 0, 0, 0, 0]);
                closed = true;
            }
            _ => panic!("unexpected frame {kind}"),
        }
    }
    assert!(closed && head && end_stream);
    assert_eq!(body, expected);
}

#[test]
fn h2_delegation_is_same_origin_only_and_preserves_control_statuses() {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = BlobDataHttp::new(
        &f.provider,
        &f.current,
        &signer,
        hex::encode(signer.verifying_key().to_bytes()),
        vec!["https://localhost".into(), "https://viewer.example".into()],
        Duration::from_secs(10),
    )
    .unwrap();
    let (profile, _) = verified_ring_pair_for(b"h2");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = NativeDataListener::new(listener, &http, &profile, "localhost").unwrap();
    let cert = f.current.fixture.lock().unwrap().cert.encode();
    let baseline = f.budget.used();
    for status in [404, 403, 413, 422, 429, 200] {
        let mut block = vec![0x83, 0x87];
        field(&mut block, ":authority", "localhost");
        field(&mut block, ":path", ControlKind::Register.path());
        let origin = if status == 403 {
            "https://viewer.example"
        } else {
            "https://localhost"
        };
        field(&mut block, "origin", origin);
        field(&mut block, "content-type", "application/octet-stream");
        let length = if status == 413 { 4097 } else { cert.len() };
        field(&mut block, "content-length", &length.to_string());
        // 413 must not wait for DATA or invoke the writer.
        let request = wire(&block, (status != 413).then_some(cert.as_slice()));
        let (mut client, mut socket) = handshake(addr, b"h2");
        let admitted = endpoint.accept().unwrap().unwrap();
        let mut calls = 0;
        let reply = std::thread::scope(|scope| {
            let task = scope.spawn(move || {
                client.complete_io(&mut socket).unwrap();
                send(client, socket, &request)
            });
            if status == 404 {
                admitted
                    .serve_with_resume(|_, _| panic!("unexpected resume"))
                    .unwrap();
            } else {
                admitted
                    .serve_with_controls(|request, body| {
                        calls += 1;
                        let NativeControl::Register(raw, scope) = request else {
                            panic!("expected registration")
                        };
                        assert_eq!(raw, cert.as_slice());
                        assert!(std::ptr::eq(scope, f.provider.intent_scope()));
                        if status != 200 {
                            return Err(status);
                        }
                        body[..2].copy_from_slice(b"{}");
                        Ok(2)
                    })
                    .unwrap();
            }
            task.join().unwrap()
        });
        assert_eq!(
            calls,
            if matches!(status, 422 | 429 | 200) {
                1
            } else {
                0
            }
        );
        check_reply(&reply, status, if status == 200 { b"{}" } else { b"" });
        assert_eq!(http.active_headers(), 0);
        assert_eq!(f.budget.used(), baseline);
    }
}

#[test]
fn h2_resume_authenticates_header_original_and_frames_prepaid_large_reply() {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = service(&f, &signer, Duration::from_secs(10));
    let (profile, _) = verified_ring_pair_for(b"h2");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = NativeDataListener::new(listener, &http, &profile, "localhost").unwrap();
    let (req, _, certificate) = request(&f, b"abc", 1);
    let path = ControlKind::Resume.path();
    let baseline = f.budget.used();
    for (seed, status) in [(7, 403), (8, 200)] {
        let original = raw(
            path,
            ResumeRequest {
                actor_pubkey: req.actor_pubkey,
                world_wire_id: req.world_wire_id,
                session_epoch: req.session_epoch,
                requested_session_epoch: req.session_epoch,
                nonce: 1u64.into(),
            },
            seed,
        );
        let mut block = vec![0x82, 0x87];
        field(&mut block, ":authority", "localhost");
        field(&mut block, ":path", path);
        field(
            &mut block,
            "x-oasis7-signed-request",
            &hex::encode(&original),
        );
        field(
            &mut block,
            "x-oasis7-session-certificate",
            &hex::encode(&certificate),
        );
        let request = wire(&block, None);
        let (mut client, mut socket) = handshake(addr, b"h2");
        let admitted = endpoint.accept().unwrap().unwrap();
        let mut expected = Vec::new();
        if status == 200 {
            expected.extend_from_slice(b"{}");
            expected.resize(32769, b' ');
        }
        let reply = std::thread::scope(|scope| {
            let task = scope.spawn(move || {
                client.complete_io(&mut socket).unwrap();
                send(client, socket, &request)
            });
            admitted
                .serve_with_resume(|verified, body| {
                    assert_eq!(status, 200);
                    assert_eq!(verified.original(), original.as_slice());
                    body[..expected.len()].copy_from_slice(&expected);
                    Ok(expected.len())
                })
                .unwrap();
            task.join().unwrap()
        });
        check_reply(&reply, status, &expected);
        assert_eq!(http.active_headers(), 0);
        assert_eq!(f.budget.used(), baseline);
    }
}

#[test]
fn browser_assets_use_native_slots_without_dispatching_the_writer() {
    let f = Storage::with_extra(
        Fixture::new(),
        HTTP_ADMISSION_BYTES + PaidHeaderSyntax::startup_bytes(),
    );
    let signer = SigningKey::from_bytes(&[31; 32]);
    let http = BlobDataHttp::new(
        &f.provider,
        &f.current,
        &signer,
        hex::encode(signer.verifying_key().to_bytes()),
        vec!["https://localhost".into(), "https://viewer.example".into()],
        Duration::from_secs(10),
    )
    .unwrap();
    let (profile, _) =
        verified_ring_pair_with_server(b"h2", vec![b"h2".to_vec(), b"http/1.1".to_vec()]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let script = [b'x'; 32769];
    let assets: crate::browser::Assets<'_> = &[("/", b"page"), ("/client.js", &script)];
    let endpoint = NativeDataListener::new(listener, &http, &profile, "localhost")
        .unwrap()
        .with_browser(assets)
        .unwrap();
    let baseline = f.budget.used();
    // A speculative TCP connection must not consume the full 10s allowance.
    let idle = TcpStream::connect(addr).unwrap();
    let started = Instant::now();
    assert!(endpoint.accept().unwrap().unwrap().serve().is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(idle);
    for (path, method, field_value, status, expected) in [
        ("/", "GET", None, 200, b"page".as_slice()),
        (
            "/client.js",
            "GET",
            Some(("origin", "https://localhost")),
            200,
            &script,
        ),
        ("/other.js", "GET", None, 404, b""),
        ("/", "POST", None, 405, b""),
        (
            "/",
            "GET",
            Some(("origin", "https://viewer.example")),
            403,
            b"",
        ),
        ("/", "GET", Some(("content-length", "1")), 400, b""),
        (
            "/",
            "GET",
            Some(("x-oasis7-session-certificate", "aa")),
            400,
            b"",
        ),
    ] {
        for protocol in [b"h2".as_slice(), b"http/1.1"] {
            let request = if protocol == b"h2" {
                let mut block = vec![if method == "GET" { 0x82 } else { 0x83 }, 0x87];
                field(&mut block, ":authority", "localhost");
                field(&mut block, ":path", path);
                if let Some((name, value)) = field_value {
                    field(&mut block, name, value);
                }
                wire(&block, None)
            } else {
                let extra = field_value
                    .map(|(name, value)| format!("{name}: {value}\r\n"))
                    .unwrap_or_default();
                format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{extra}\r\n").into_bytes()
            };
            let (mut client, mut socket) = handshake(addr, protocol);
            let admitted = endpoint.accept().unwrap().unwrap();
            let reply = std::thread::scope(|scope| {
                let task = scope.spawn(move || {
                    client.complete_io(&mut socket).unwrap();
                    send(client, socket, &request)
                });
                admitted
                    .serve_with_controls(|_, _| panic!("browser invoked writer"))
                    .unwrap();
                task.join().unwrap()
            });
            if protocol == b"h2" {
                check_reply(&reply, status, expected);
            } else {
                assert!(reply.starts_with(format!("HTTP/1.1 {status} ").as_bytes()));
                let start = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                assert_eq!(&reply[start..], expected);
            }
            if status == 200 {
                for (name, value) in crate::browser::POLICY {
                    for needle in [name, value] {
                        assert!(
                            reply.windows(needle.len()).any(|w| w == needle.as_bytes()),
                            "{needle}"
                        );
                    }
                }
            }
            assert_eq!(http.active_headers(), 0);
            assert!(http.returned_header_peaks().iter().all(|&n| n <= 24 * 1024));
            assert_eq!(f.budget.used(), baseline);
        }
    }
}

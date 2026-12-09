use super::*;
use crate::orthogonal_blob_read_http::{
    Admission, Timed,
    tls13_input::{
        PLAINTEXT_HANDSHAKE_READ_WINDOW, PreClientHelloRecord, RecordReadError,
        TLS13_MAX_WIRE_RECORD, Tls13ServerProfile,
        client_hello::{ClientHelloCursor, ClientHelloFragment, HandshakeHeader},
    },
};
use bounded_rustls::{
    ClientConfig, ClientConnection, ContentType, Error, InvalidMessage, PeerMisbehaved,
    ProtocolVersion, RootCertStore,
    pki_types::ServerName,
    server::ResolvesServerCertUsingSni,
    unbuffered::{RingClientHelloPrefix, TLS_RECORD_HEADER_BYTES, record_wire_len},
};
use std::{io, net::Shutdown, sync::Arc, thread};

fn with_slot(run: impl FnOnce(&Tls13ServerProfile, &Admission<'_>)) {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let server = http(&f, &f.current, &signer);
    let baseline = f.budget.used();
    let profile = Tls13ServerProfile::new(Arc::new(ResolvesServerCertUsingSni::new())).unwrap();
    let slot = server.admit().unwrap();
    run(&profile, &slot);
    assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
    assert_eq!(f.budget.used(), baseline);
    drop(slot);
    drop(server);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (peer, _) = listener.accept().unwrap();
    (client, peer)
}

fn timed(socket: &mut TcpStream) -> Timed<'_> {
    Timed {
        socket,
        deadline: Instant::now() + Duration::from_secs(2),
    }
}

fn record_header(content_type: u8, payload: usize) -> [u8; TLS_RECORD_HEADER_BYTES] {
    let [high, low] = u16::try_from(payload).unwrap().to_be_bytes();
    [content_type, 0x03, 0x03, high, low]
}

fn test_client() -> ClientConnection {
    let config = ClientConfig::builder_with_provider(Arc::new(
        bounded_rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&bounded_rustls::version::TLS13])
    .unwrap()
    .with_root_certificates(RootCertStore::empty())
    .with_no_client_auth();
    ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap()).unwrap()
}

fn write_record(socket: &mut TcpStream, kind: ContentType, version: [u8; 2], payload: &[u8]) {
    let mut header = record_header(kind.into(), payload.len());
    header[1..3].copy_from_slice(&version);
    socket.write_all(&header).unwrap();
    socket.write_all(payload).unwrap();
}

#[test]
fn paid_tls13_reads_a_full_split_record_and_leaves_the_following_record() {
    with_slot(|profile, slot| {
        let payload = TLS13_MAX_WIRE_RECORD - TLS_RECORD_HEADER_BYTES;
        let mut wire = record_header(0x17, payload).to_vec();
        wire.resize(TLS13_MAX_WIRE_RECORD, 0x42);
        let next = [0x17, 0x03, 0x03, 0x00, 0x01, 0x61];
        let (mut client, mut peer) = tcp_pair();
        let competing = slot
            .buffer(slot.test_buffer_capacity() - TLS13_MAX_WIRE_RECORD)
            .unwrap();
        thread::scope(|scope| {
            let wire = wire.as_slice();
            scope.spawn(move || {
                client.set_nodelay(true).unwrap();
                client.write_all(&wire[..2]).unwrap();
                thread::sleep(Duration::from_millis(10));
                client
                    .write_all(&wire[2..TLS_RECORD_HEADER_BYTES + 1])
                    .unwrap();
                thread::sleep(Duration::from_millis(10));
                client
                    .write_all(&wire[TLS_RECORD_HEADER_BYTES + 1..])
                    .unwrap();
                client.write_all(&next).unwrap();
            });
            let mut input = timed(&mut peer);
            let received = profile.read_record(&mut input, slot).unwrap().unwrap();
            assert_eq!(&*received, wire);
            assert!(matches!(slot.buffer(1), Err(503)));
            drop(received);
            assert!(slot.buffer(TLS13_MAX_WIRE_RECORD).is_ok());
            let following = profile.read_record(&mut input, slot).unwrap().unwrap();
            assert_eq!(&*following, &next);
            assert!(profile.read_record(&mut input, slot).unwrap().is_none());
        });
        drop(competing);
    });
}

#[test]
fn paid_tls13_rejects_headers_and_budget_before_touching_a_payload() {
    with_slot(|profile, slot| {
        let full_capacity = slot.buffer(slot.test_buffer_capacity()).unwrap();
        let oversized = record_header(0x17, TLS13_MAX_WIRE_RECORD + 1 - TLS_RECORD_HEADER_BYTES);
        assert_eq!(
            record_wire_len(&oversized),
            Ok(Some(TLS13_MAX_WIRE_RECORD + 1))
        );
        for (header, expected) in [
            (oversized, None),
            (
                record_header(0xff, 1),
                Some(InvalidMessage::InvalidContentType),
            ),
            (
                [0x16, 0x01, 0x03, 0, 1],
                Some(InvalidMessage::UnknownProtocolVersion),
            ),
            (
                record_header(0x16, 0),
                Some(InvalidMessage::InvalidEmptyPayload),
            ),
            (
                record_header(0x17, 18_432),
                Some(InvalidMessage::MessageTooLarge),
            ),
        ] {
            let (mut client, mut peer) = tcp_pair();
            client.write_all(&header).unwrap();
            client.write_all(b"!").unwrap();
            let mut input = timed(&mut peer);
            let result = profile.read_record(&mut input, slot);
            match expected {
                None => assert!(matches!(
                    result,
                    Err(RecordReadError::Oversized { wire_len }) if wire_len == TLS13_MAX_WIRE_RECORD + 1
                )),
                Some(expected) => assert!(matches!(
                    result,
                    Err(RecordReadError::Header(error)) if error == expected
                )),
            }
            let mut marker = [0];
            input.read_exact(&mut marker).unwrap();
            assert_eq!(&marker, b"!");
        }
        drop(full_capacity);

        let requested = TLS13_MAX_WIRE_RECORD;
        let competing = slot
            .buffer(slot.test_buffer_capacity() - requested + 1)
            .unwrap();
        let header = record_header(0x17, requested - TLS_RECORD_HEADER_BYTES);
        let (mut client, mut peer) = tcp_pair();
        client.write_all(&header).unwrap();
        client.write_all(b"payload").unwrap();
        let mut input = timed(&mut peer);
        assert!(matches!(
            profile.read_record(&mut input, slot),
            Err(RecordReadError::Storage)
        ));
        let mut marker = [0; 7];
        input.read_exact(&mut marker).unwrap();
        assert_eq!(&marker, b"payload");
        assert!(slot.buffer(requested - 1).is_ok());
        drop(competing);
    });
}

#[test]
fn paid_tls13_refunds_incomplete_and_expired_records() {
    with_slot(|profile, slot| {
        let header = record_header(0x17, 4);
        let mut truncated = header.to_vec();
        truncated.extend_from_slice(b"12");
        for (sent, clean_eof) in [(&[][..], true), (&header[..2], false), (&truncated, false)] {
            let (mut client, mut peer) = tcp_pair();
            client.write_all(sent).unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            let result = profile.read_record(&mut timed(&mut peer), slot);
            if clean_eof {
                assert!(matches!(result, Ok(None)));
            } else {
                assert!(matches!(
                    result,
                    Err(RecordReadError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof
                ));
            }
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        }

        let (mut client, mut peer) = tcp_pair();
        client.write_all(&header).unwrap();
        let mut input = timed(&mut peer);
        input.deadline = Instant::now();
        assert!(matches!(
            profile.read_record(&mut input, slot),
            Err(RecordReadError::Io(error)) if error.kind() == io::ErrorKind::TimedOut
        ));
        input.deadline = Instant::now() + Duration::from_millis(50);
        assert!(matches!(
            profile.read_record(&mut input, slot),
            Err(RecordReadError::Io(error)) if matches!(error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
        ));
        assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
    });
}

#[test]
fn paid_tls13_profile_negotiates_the_version_independently_of_record_legacy_version() {
    with_slot(|profile, slot| {
        let client = ClientConfig::builder_with_provider(Arc::new(
            bounded_rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&bounded_rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
        let mut client =
            ClientConnection::new(Arc::new(client), ServerName::try_from("localhost").unwrap())
                .unwrap();
        let (mut local, mut peer) = tcp_pair();
        client.write_tls(&mut local).unwrap();
        let mut wire = profile
            .read_record(&mut timed(&mut peer), slot)
            .unwrap()
            .unwrap();
        assert_ne!(&wire[1..3], &[0x03, 0x04]);
        let mut server = profile.new_connection().unwrap();
        assert_eq!(server.protocol_version(), None);
        // This resolver intentionally has no certificates. Rustls selects the
        // protocol from the real ClientHello before requesting a cert.
        let status = server.process_tls_records_borrowed(&mut wire);
        assert!(matches!(
            status.state,
            Err(bounded_rustls::Error::General(_))
        ));
        assert_eq!(server.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    });
}

#[test]
fn paid_tls13_client_hello_cursor_yields_only_current_record_backing() {
    let mut encoded = Vec::new();
    test_client().write_tls(&mut encoded).unwrap();
    assert_eq!(record_wire_len(&encoded), Ok(Some(encoded.len())));
    assert_eq!(ContentType::from(encoded[0]), ContentType::Handshake);
    let version = [encoded[1], encoded[2]];
    let hello = &encoded[TLS_RECORD_HEADER_BYTES..];
    let encoded_header = *hello.first_chunk::<4>().unwrap();
    assert_eq!(encoded_header[0], 1);
    let trailing = [0x14, 0, 0, 2, 0xaa];

    with_slot(|profile, slot| {
        for before_body in [&[1][..], &[2], &[3], &[4], &[1, 2, 3, 4]] {
            let (mut client, mut peer) = tcp_pair();
            let mut cursor = ClientHelloCursor::new();
            let mut collector = Vec::new();
            let cuts = before_body
                .iter()
                .copied()
                .chain([hello.len() / 2, hello.len()]);
            let mut start = 0;
            let mut headers = 0;
            for end in cuts {
                let mut fragment = hello[start..end].to_vec();
                let complete = end == hello.len();
                if complete {
                    fragment.extend_from_slice(&trailing);
                }
                let record_version = if start == 0 { version } else { [3, 3] };
                write_record(
                    &mut client,
                    ContentType::Handshake,
                    record_version,
                    &fragment,
                );
                let wire = profile
                    .read_record(&mut timed(&mut peer), slot)
                    .unwrap()
                    .unwrap();
                match cursor.push(&wire).unwrap() {
                    ClientHelloFragment::HeaderPending => assert!(end < 4),
                    ClientHelloFragment::Handshake {
                        header,
                        body,
                        following,
                    } => {
                        if let Some(header) = header {
                            headers += 1;
                            assert_eq!(
                                header,
                                HandshakeHeader {
                                    encoded: encoded_header,
                                    legacy_record_version: version
                                }
                            );
                            collector.extend_from_slice(&header.encoded);
                        }
                        let body_start = TLS_RECORD_HEADER_BYTES + 4_usize.saturating_sub(start);
                        assert_eq!(body.as_ptr(), wire[body_start..].as_ptr());
                        collector.extend_from_slice(body);
                        assert_eq!(following, complete.then_some(trailing.as_slice()));
                    }
                    ClientHelloFragment::Following(_)
                    | ClientHelloFragment::UnconsumedRecord(_) => {
                        panic!("expected a handshake fragment")
                    }
                }
                drop(wire);
                assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
                start = end;
            }
            assert_eq!(headers, 1);
            assert_eq!(collector, hello);
            cursor.end_of_input().unwrap();

            write_record(&mut client, ContentType::ApplicationData, [3, 3], b"next");
            let wire = profile
                .read_record(&mut timed(&mut peer), slot)
                .unwrap()
                .unwrap();
            assert!(
                matches!(cursor.push(&wire), Ok(ClientHelloFragment::UnconsumedRecord(bytes))
                if std::ptr::eq(bytes, &*wire))
            );
        }
    });
}

#[test]
fn paid_tls13_client_hello_cursor_keeps_the_upstream_length_and_interleaving_errors() {
    with_slot(|profile, slot| {
        let (mut client, mut peer) = tcp_pair();
        let mut input = timed(&mut peer);
        write_record(&mut client, ContentType::Handshake, [3, 3], &[]);
        assert!(matches!(
            profile.read_record(&mut input, slot),
            Err(RecordReadError::Header(InvalidMessage::InvalidEmptyPayload))
        ));
        assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());

        let mut cursor = ClientHelloCursor::new();
        write_record(&mut client, ContentType::Alert, [3, 3], &[2, 40]);
        let wire = profile.read_record(&mut input, slot).unwrap().unwrap();
        assert!(
            matches!(cursor.push(&wire), Ok(ClientHelloFragment::UnconsumedRecord(bytes))
            if std::ptr::eq(bytes, &*wire))
        );
        drop(wire);

        for prefix in [&[1, 0][..], &[1, 0, 0, 1]] {
            let mut cursor = ClientHelloCursor::new();
            write_record(&mut client, ContentType::Handshake, [3, 3], prefix);
            let wire = profile.read_record(&mut input, slot).unwrap().unwrap();
            cursor.push(&wire).unwrap();
            drop(wire);
            assert_eq!(
                cursor.end_of_input().unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
            write_record(&mut client, ContentType::ChangeCipherSpec, [3, 3], &[1]);
            let wire = profile.read_record(&mut input, slot).unwrap().unwrap();
            for _ in 0..2 {
                assert!(matches!(
                    cursor.push(&wire),
                    Err(Error::PeerMisbehaved(
                        PeerMisbehaved::MessageInterleavedWithHandshakeMessage
                    ))
                ));
            }
        }
        for fragments in [
            vec![&[1, 1][..], &[0, 0]],
            vec![&[1, 0, 0, 1, 0x42, 0x14, 1, 0, 0][..]],
        ] {
            let mut cursor = ClientHelloCursor::new();
            for (index, fragment) in fragments.iter().enumerate() {
                write_record(&mut client, ContentType::Handshake, [3, 3], fragment);
                let wire = profile.read_record(&mut input, slot).unwrap().unwrap();
                let result = cursor.push(&wire);
                if index + 1 == fragments.len() {
                    assert!(matches!(
                        result,
                        Err(Error::InvalidMessage(
                            InvalidMessage::HandshakePayloadTooLarge
                        ))
                    ));
                } else {
                    assert!(matches!(result, Ok(ClientHelloFragment::HeaderPending)));
                }
            }
        }
    });
}

#[test]
fn paid_tls13_client_hello_cursor_accepts_the_full_upstream_body_limit() {
    with_slot(|profile, slot| {
        let (mut client, mut peer) = tcp_pair();
        let mut input = timed(&mut peer);
        let mut cursor = ClientHelloCursor::new();
        write_record(
            &mut client,
            ContentType::Handshake,
            [3, 3],
            &[1, 0, 0xff, 0xff],
        );
        let wire = profile.read_record(&mut input, slot).unwrap().unwrap();
        assert!(matches!(
            cursor.push(&wire),
            Ok(ClientHelloFragment::Handshake {
                header: Some(_),
                body: [],
                following: None,
            })
        ));
        drop(wire);

        let fragment = [0x42; 1 << 14];
        let mut remaining = usize::from(u16::MAX);
        while remaining != 0 {
            let bytes = &fragment[..remaining.min(fragment.len())];
            write_record(&mut client, ContentType::Handshake, [3, 3], bytes);
            let wire = profile.read_record(&mut input, slot).unwrap().unwrap();
            remaining -= bytes.len();
            assert!(
                matches!(cursor.push(&wire), Ok(ClientHelloFragment::Handshake {
                header: None, body, following,
            }) if body == bytes && following == (remaining == 0).then_some(&[][..]))
            );
            drop(wire);
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        }
        cursor.end_of_input().unwrap();
    });
}

fn padded_client_hello(encoded_length: usize) -> Vec<u8> {
    let mut wire = Vec::new();
    test_client().write_tls(&mut wire).unwrap();
    let mut hello = wire.split_off(TLS_RECORD_HEADER_BYTES);
    let mut prefix = RingClientHelloPrefix::new((hello.len() - 4).try_into().unwrap());
    let extensions = prefix.push(&hello[4..]).unwrap().unwrap();
    let extensions_start = hello.len() - extensions.len();
    let previous_len = u16::from_be_bytes(*extensions.first_chunk::<2>().unwrap());
    let padding_len: u16 = (encoded_length - hello.len() - 4).try_into().unwrap();
    let extension_len = (previous_len + 4 + padding_len).to_be_bytes();
    hello[extensions_start..extensions_start + 2].copy_from_slice(&extension_len);
    hello.extend_from_slice(&[0, 21]);
    hello.extend_from_slice(&padding_len.to_be_bytes());
    hello.resize(encoded_length, 0);
    let message_len = u32::try_from(encoded_length - 4).unwrap().to_be_bytes();
    hello[1..4].copy_from_slice(&message_len[1..]);
    hello
}

#[test]
fn paid_tls13_plaintext_window_reads_the_full_legal_record_with_only_one_window() {
    const WINDOW: usize = PLAINTEXT_HANDSHAKE_READ_WINDOW;
    let hello = padded_client_hello((1 << 14) + 1);
    with_slot(|profile, slot| {
        let (mut client, mut peer) = tcp_pair();
        write_record(&mut client, ContentType::Handshake, [3, 1], &hello[..1]);
        write_record(&mut client, ContentType::Handshake, [3, 3], &hello[1..]);
        write_record(&mut client, ContentType::ApplicationData, [3, 3], b"next");
        let mut input = timed(&mut peer);
        let competing = slot.buffer(slot.test_buffer_capacity() - WINDOW).unwrap();
        let mut cursor = ClientHelloCursor::new();
        let mut collector = Vec::new();
        let mut backing = None;
        for capacity in [1, WINDOW] {
            let Some(PreClientHelloRecord::Handshake(mut record)) =
                profile.read_pre_client_hello(&mut input, slot).unwrap()
            else {
                panic!("expected a windowed plaintext record");
            };
            if capacity == WINDOW {
                assert!(matches!(slot.buffer(1), Err(503)));
            } else {
                assert!(slot.buffer(WINDOW - 1).is_ok());
                assert!(matches!(slot.buffer(WINDOW), Err(503)));
            }
            while let Some(chunk) = record.read_next().unwrap() {
                match cursor.push_window(chunk).unwrap() {
                    ClientHelloFragment::HeaderPending => assert_eq!(capacity, 1),
                    ClientHelloFragment::Handshake {
                        header,
                        body,
                        following,
                    } => {
                        if let Some(header) = header {
                            assert_eq!(header.legacy_record_version, [3, 1]);
                            collector.extend_from_slice(&header.encoded);
                        } else {
                            let address = body.as_ptr();
                            assert_eq!(*backing.get_or_insert(address), address);
                        }
                        collector.extend_from_slice(body);
                        assert_eq!(following, cursor.record_checked().then_some(&[][..]));
                    }
                    _ => panic!("expected part of the ClientHello"),
                }
            }
            drop(record);
            assert!(slot.buffer(WINDOW).is_ok());
        }
        assert_eq!(collector, hello);
        assert!(cursor.record_checked());

        let Some(PreClientHelloRecord::Other(other)) =
            profile.read_pre_client_hello(&mut input, slot).unwrap()
        else {
            panic!("expected the unchanged encrypted-record route");
        };
        assert_eq!(other.content_type(), ContentType::ApplicationData);
        assert!(slot.buffer(WINDOW).is_ok());
        cursor.check_unrelated_record().unwrap();
        assert_eq!(
            &*other.read_whole(slot).unwrap(),
            &[0x17, 3, 3, 0, 4, b'n', b'e', b'x', b't']
        );
        drop(competing);

        let mut wire = record_header(0x16, 1).to_vec();
        wire[2] = 1;
        wire.push(hello[0]);
        wire.extend_from_slice(&record_header(0x16, hello.len() - 1));
        wire.extend_from_slice(&hello[1..]);
        let mut server = profile.new_connection().unwrap();
        let status = server.process_tls_records_borrowed(&mut wire);
        assert!(matches!(status.state, Err(Error::General(ref detail))
            if detail == "no server certificate chain resolved"));
        assert_eq!(server.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    });
}

#[test]
fn paid_tls13_plaintext_window_checks_following_headers_at_the_real_record_boundary() {
    const WINDOW: usize = PLAINTEXT_HANDSHAKE_READ_WINDOW;
    let hello = padded_client_hello(400);
    with_slot(|profile, slot| {
        for high_length in [0, 1] {
            let (mut client, mut peer) = tcp_pair();
            let mut payload = hello.clone();
            let middle = u16::try_from(WINDOW - 2 - hello.len() - 4).unwrap();
            let [middle_high, middle_low] = middle.to_be_bytes();
            payload.extend_from_slice(&[0x14, 0, middle_high, middle_low]);
            payload.resize(WINDOW - 2, 0xff);
            payload.extend_from_slice(&[0x14, high_length, 0, 1, 0x42]);
            write_record(&mut client, ContentType::Handshake, [3, 3], &payload);
            let mut input = timed(&mut peer);
            let Some(PreClientHelloRecord::Handshake(mut record)) =
                profile.read_pre_client_hello(&mut input, slot).unwrap()
            else {
                panic!("expected a windowed plaintext record");
            };
            let mut cursor = ClientHelloCursor::new();
            let first = cursor
                .push_window(record.read_next().unwrap().unwrap())
                .unwrap();
            assert!(
                matches!(first, ClientHelloFragment::Handshake { following: Some(bytes), .. }
                if bytes == &payload[hello.len()..WINDOW])
            );
            assert!(!cursor.record_checked());
            let last = cursor.push_window(record.read_next().unwrap().unwrap());
            if high_length == 0 {
                assert!(matches!(last, Ok(ClientHelloFragment::Following(bytes))
                    if bytes == &payload[WINDOW..]));
                assert!(cursor.record_checked());
            } else {
                assert!(matches!(
                    last,
                    Err(Error::InvalidMessage(
                        InvalidMessage::HandshakePayloadTooLarge
                    ))
                ));
            }
            assert!(record.read_next().unwrap().is_none());
        }
    });
}

#[test]
fn paid_tls13_plaintext_window_denies_capacity_before_reading_and_refunds_truncation() {
    const WINDOW: usize = PLAINTEXT_HANDSHAKE_READ_WINDOW;
    with_slot(|profile, slot| {
        let (mut client, mut peer) = tcp_pair();
        let competing = slot
            .buffer(slot.test_buffer_capacity() - WINDOW + 1)
            .unwrap();
        client.write_all(&record_header(0x16, WINDOW + 2)).unwrap();
        client.write_all(b"!").unwrap();
        let mut input = timed(&mut peer);
        assert!(matches!(
            profile.read_pre_client_hello(&mut input, slot),
            Err(RecordReadError::Storage)
        ));
        assert!(slot.buffer(WINDOW - 1).is_ok());
        let mut marker = [0];
        input.read_exact(&mut marker).unwrap();
        assert_eq!(&marker, b"!");
        drop(competing);

        let (mut client, mut peer) = tcp_pair();
        client.write_all(&record_header(0x16, WINDOW)).unwrap();
        client.write_all(b"short").unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut input = timed(&mut peer);
        let Some(PreClientHelloRecord::Handshake(mut record)) =
            profile.read_pre_client_hello(&mut input, slot).unwrap()
        else {
            panic!("expected a windowed plaintext record");
        };
        for _ in 0..2 {
            assert!(matches!(record.read_next(), Err(RecordReadError::Io(error))
                if error.kind() == io::ErrorKind::UnexpectedEof));
        }
        drop(record);
        assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
    });
}

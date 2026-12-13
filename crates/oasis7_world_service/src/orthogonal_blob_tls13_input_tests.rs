use super::*;
use crate::orthogonal_blob_read_http::{
    Admission, Timed,
    tls13_input::{
        InitialRingServerFlightError, PLAINTEXT_HANDSHAKE_READ_WINDOW, PreClientHelloRecord,
        RecordReadError, RingClientHelloReadError, TLS13_MAX_WIRE_RECORD, Tls13ServerProfile,
        client_hello::{ClientHelloCursor, ClientHelloFragment, HandshakeHeader},
        prepare_initial_ring_client_hello, send_initial_ring_server_flight,
    },
};
use bounded_rustls::{
    ClientConfig, ClientConnection, ContentType, Error, InvalidMessage, NamedGroup, PeerMisbehaved,
    ProtocolVersion, RootCertStore,
    crypto::ring::{default_provider, kx_group::SECP256R1},
    pki_types::{PrivatePkcs8KeyDer, ServerName, UnixTime},
    server::{
        ResolvesServerCertUsingSni, RingBackingError, RingHandshakeAcceptError,
        RingServerAllocation, RingTls13ServerProfile,
    },
    time_provider::TimeProvider,
    unbuffered::{
        CLIENT_HELLO_EXTENSION_BITMAP_BYTES, RingClientHelloPrefix, TLS_RECORD_HEADER_BYTES,
        record_wire_len,
    },
};
use oasis7_transport_storage::{Account, AllocationLease};
use std::{
    alloc::Layout,
    convert::Infallible,
    io,
    net::Shutdown,
    sync::{Arc, Mutex},
    thread,
};

fn with_slot(run: impl FnOnce(&Tls13ServerProfile, &Admission<'_>)) {
    with_slot_and_connection_credit(0, |profile, slot, _| run(profile, slot));
}

fn with_slot_and_connection_credit(
    native_credit: usize,
    run: impl FnOnce(&Tls13ServerProfile, &Admission<'_>, &Storage),
) {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES + native_credit);
    let signer = SigningKey::from_bytes(&[61; 32]);
    let server = http(&f, &f.current, &signer);
    let baseline = f.budget.used();
    let profile = Tls13ServerProfile::new(Arc::new(ResolvesServerCertUsingSni::new())).unwrap();
    let slot = server.admit().unwrap();
    run(&profile, &slot, &f);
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
    test_client_with_alpn(Vec::new())
}

fn test_client_with_alpn(alpn_protocols: Vec<Vec<u8>>) -> ClientConnection {
    let mut config = ClientConfig::builder_with_provider(Arc::new(
        bounded_rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&bounded_rustls::version::TLS13])
    .unwrap()
    .with_root_certificates(RootCertStore::empty())
    .with_no_client_auth();
    config.alpn_protocols = alpn_protocols;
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

fn staged_ring_profile() -> RingTls13ServerProfile {
    // Disposable fixture generated for this test only, never a deployed identity.
    // ClientHello acceptance does not depend on trusting this self-signed certificate.
    let cert = hex::decode(concat!(
        "3082013c3081efa003020102021444861003755fc449bcef29b2672ca9a7fb5ae7ea300506032b65",
        "7030143112301006035504030c096c6f63616c686f7374301e170d3236313231303130303233315a",
        "170d3336313230373130303233315a30143112301006035504030c096c6f63616c686f7374302a30",
        "0506032b6570032100f2dd7ddf76ab2a25e6bfc2417783bbf60e077f8dc5e1db4f7d3b0a699ac49c",
        "2aa3533051301d0603551d0e04160414fa11560b01f7fb7edacb0ab91b8b22105a5270bb301f0603",
        "551d23041830168014fa11560b01f7fb7edacb0ab91b8b22105a5270bb300f0603551d130101ff04",
        "0530030101ff300506032b65700341004c571321d6a0c41b15da365f59c34802f0fcd8b410eab147",
        "e5795fde6b6298d1d62209e63d994326bc1ce29f4563b97ed0bda4200f5f5807709dd52b1b5c6b00",
    ))
    .unwrap();
    let fixture_key = hex::decode(concat!(
        "302e020100300506032b6570042204206c9ee223c267c5ab6a3e5402e491e33c69ceec434c4b14f3",
        "a1d55484b73556f3",
    ))
    .unwrap();
    RingTls13ServerProfile::new(
        vec![cert.into()],
        PrivatePkcs8KeyDer::from(fixture_key).into(),
        vec![b"h2".to_vec()],
    )
    .unwrap()
}

#[test]
fn initial_ring_client_hello_uses_paid_tcp_windows_and_leaves_next_record() {
    with_slot(|profile, slot| {
        let ring = staged_ring_profile();
        let mut connection = ring.start().unwrap();
        let alpn = std::iter::once(b"h2".to_vec())
            .chain((b'a'..=b'f').map(|letter| vec![letter; 240]))
            .collect();
        let mut client = test_client_with_alpn(alpn);
        let mut wire = Vec::new();
        client.write_tls(&mut wire).unwrap();
        assert_eq!(wire.len(), record_wire_len(&wire).unwrap().unwrap());
        let body = &wire[TLS_RECORD_HEADER_BYTES..];
        assert!(body.len() - 1 > PLAINTEXT_HANDSHAKE_READ_WINDOW);
        let (mut sender, mut peer) = tcp_pair();
        // Cross a real record boundary inside the native handshake header.
        write_record(&mut sender, ContentType::Handshake, [3, 1], &body[..1]);
        write_record(&mut sender, ContentType::Handshake, [3, 3], &body[1..]);
        write_record(&mut sender, ContentType::ApplicationData, [3, 3], b"next");
        let mut input = timed(&mut peer);
        let handoff_bytes =
            2 * CLIENT_HELLO_EXTENSION_BITMAP_BYTES + PLAINTEXT_HANDSHAKE_READ_WINDOW;
        let other = slot
            .buffer(slot.test_buffer_capacity() - handoff_bytes)
            .unwrap();
        let prepared =
            prepare_initial_ring_client_hello(&mut input, slot, &mut connection).unwrap();
        // Prepared retains the Ring state, not the two paid bitmaps or input window.
        assert!(slot.buffer(handoff_bytes).is_ok());
        prepared.accept().unwrap();
        let native = connection.native();
        assert_eq!(native.protocol_version(), Some(ProtocolVersion::TLSv1_3));
        assert!(native.negotiated_cipher_suite().is_some());
        assert_eq!(native.alpn_protocol(), Some(b"h2".as_slice()));
        drop(other);
        let next = profile.read_record(&mut input, slot).unwrap().unwrap();
        assert_eq!(&next[TLS_RECORD_HEADER_BYTES..], b"next");
    });
}

#[test]
fn initial_ring_client_hello_denies_unfunded_bitmaps_before_socket_read() {
    with_slot(|profile, slot| {
        let ring = staged_ring_profile();
        let mut connection = ring.start().unwrap();
        let (mut sender, mut peer) = tcp_pair();
        write_record(&mut sender, ContentType::Handshake, [3, 3], b"untouched");
        let mut input = timed(&mut peer);
        let other = slot
            .buffer(slot.test_buffer_capacity() - 2 * CLIENT_HELLO_EXTENSION_BITMAP_BYTES + 1)
            .unwrap();
        assert!(matches!(
            prepare_initial_ring_client_hello(&mut input, slot, &mut connection),
            Err(RingClientHelloReadError::Record(RecordReadError::Storage))
        ));
        drop(other);
        let record = profile.read_record(&mut input, slot).unwrap().unwrap();
        assert_eq!(&record[TLS_RECORD_HEADER_BYTES..], b"untouched");
    });
}

#[test]
fn initial_ring_client_hello_refunds_after_truncation() {
    with_slot(|_, slot| {
        let ring = staged_ring_profile();
        let mut connection = ring.start().unwrap();
        let (mut sender, mut peer) = tcp_pair();
        let mut client = test_client();
        let mut wire = Vec::new();
        client.write_tls(&mut wire).unwrap();
        sender.write_all(&wire[..wire.len() - 1]).unwrap();
        sender.shutdown(Shutdown::Write).unwrap();
        assert!(matches!(
            prepare_initial_ring_client_hello(&mut timed(&mut peer), slot, &mut connection),
            Err(RingClientHelloReadError::Record(RecordReadError::Io(ref e)))
                if e.kind() == io::ErrorKind::UnexpectedEof
        ));
        assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
    });
}

#[derive(Debug)]
struct FlightFixtureTime;

impl TimeProvider for FlightFixtureTime {
    fn current_time(&self) -> Option<UnixTime> {
        // A fixed instant within both fixture certificates' validity.
        Some(UnixTime::since_unix_epoch(Duration::from_secs(
            1_893_456_000,
        )))
    }
}

fn verified_ring_flight_pair() -> (RingTls13ServerProfile, ClientConnection) {
    // Disposable test-only CA and server leaf, never a deployment identity.
    let root = hex::decode(concat!(
        "3082015530820107a00302010202010b300506032b65703020311e301c06035504030c154f41",
        "5349533720466c696768742054657374204341301e170d3236313231303130353831305a170d",
        "3336313230373130353831305a3020311e301c06035504030c154f415349533720466c696768",
        "742054657374204341302a300506032b65700321000afcf403d175c12e08a8d6f6b80bbb19af",
        "e883ed6fa1f2b9add659f62e3561aea3663064301d0603551d0e041604146e6bfbecbe2e7fc3",
        "98d9a7c890b871c2c92219b3301f0603551d230418301680146e6bfbecbe2e7fc398d9a7c890",
        "b871c2c92219b330120603551d130101ff040830060101ff020100300e0603551d0f0101ff04",
        "0403020106300506032b65700341000f87099586180105bce585e573dc35e8123a52fbf5c441",
        "fce38f7bdf96dc238a766417c5bbab85c47359bfeb76a0d13faa0db94feeabefb849b4a27274",
        "73ae0f",
    ))
    .unwrap();
    let leaf = hex::decode(concat!(
        "3082017030820122a00302010202010c300506032b65703020311e301c06035504030c154f41",
        "5349533720466c696768742054657374204341301e170d3236313231303130353831305a170d",
        "3336313230373130353831305a30143112301006035504030c096c6f63616c686f7374302a30",
        "0506032b657003210013e56a720efbe4c59256037dc4c872c81ae01b2f48b68ae4f58e75c846",
        "e61f4ca3818c308189300c0603551d130101ff04023000300e0603551d0f0101ff0404030207",
        "8030130603551d25040c300a06082b0601050507030130140603551d11040d300b82096c6f63",
        "616c686f7374301d0603551d0e04160414685d94c1a506a9e8c7e8c2b7d131e49904b3372c30",
        "1f0603551d230418301680146e6bfbecbe2e7fc398d9a7c890b871c2c92219b3300506032b65",
        "700341008dbd55da018eb8d1f5143912097c01c6d10493430d4c1d86b520ed0e40f87c583fe1",
        "a1bc1b1bd3dd0733a1af4df36ce3eb0fc1656d5358da404d98236d601802",
    ))
    .unwrap();
    let key = hex::decode(concat!(
        "302e020100300506032b6570042204204ce0e895288e0de7e79e67038647b26a7913c38f07e4",
        "87512c0afaf0d3ea8f1e",
    ))
    .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(root.into()).unwrap();
    let mut provider = default_provider();
    provider.kx_groups = vec![SECP256R1];
    let mut config =
        ClientConfig::builder_with_details(Arc::new(provider), Arc::new(FlightFixtureTime))
            .with_protocol_versions(&[&bounded_rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let client =
        ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap())
            .unwrap();
    let server = RingTls13ServerProfile::new(
        vec![leaf.into()],
        PrivatePkcs8KeyDer::from(key).into(),
        vec![b"h2".to_vec()],
    )
    .unwrap();
    (server, client)
}

// A fixture-only bridge to real same-parent Ordinary allocations. The Arc
// and table are test harness metadata, not proof of their production funding.
struct RingFlightCredits {
    account: Account,
    observed: Mutex<ObservedRingFlightCredits>,
}

#[derive(Default)]
struct ObservedRingFlightCredits {
    live: [Option<AllocationLease>; 8],
    peak: usize,
}

impl ObservedRingFlightCredits {
    fn live_bytes(&self) -> usize {
        self.live
            .iter()
            .flatten()
            .map(|lease| lease.layout().size())
            .sum()
    }
}

impl RingFlightCredits {
    fn new(storage: &Storage, native_bytes: usize) -> Arc<Self> {
        let reserved = storage
            .provider
            .reserve_transport_ordinary(Account::prepaid_control_bytes() + native_bytes)
            .unwrap();
        let account = storage.provider.transport_account(reserved).unwrap();
        assert!(account.uses_parent(&storage.budget));
        Arc::new(Self {
            account,
            observed: Mutex::default(),
        })
    }
}

impl RingServerAllocation for RingFlightCredits {
    fn acquire(&self, layout: Layout) -> std::result::Result<usize, RingBackingError> {
        let mut observed = self.observed.lock().map_err(|_| RingBackingError::Denied)?;
        let token = observed
            .live
            .iter()
            .position(Option::is_none)
            .ok_or(RingBackingError::Denied)?;
        observed.live[token] = Some(
            self.account
                .acquire(layout, |_, _| Ok::<(), Infallible>(()))
                .map_err(|_| RingBackingError::Denied)?,
        );
        observed.peak = observed.peak.max(observed.live_bytes());
        Ok(token)
    }

    fn release(&self, token: usize) {
        let mut observed = self
            .observed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lease = observed.live.get_mut(token).and_then(Option::take);
        drop(lease);
    }
}

fn write_flight_fixture_client_hello(client: &mut ClientConnection, socket: &mut TcpStream) {
    while client.wants_write() {
        assert!(client.write_tls(socket).unwrap() > 0);
    }
}

#[test]
fn paid_initial_ring_server_flight_authenticates_and_refunds() {
    const NATIVE_ROOM: usize = 16 * 1024;
    with_slot_and_connection_credit(
        Account::prepaid_control_bytes() + NATIVE_ROOM,
        |_, slot, storage| {
            let baseline = storage.budget.used();
            let (profile, mut client) = verified_ring_flight_pair();
            let (mut client_socket, mut peer) = tcp_pair();
            client_socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write_flight_fixture_client_hello(&mut client, &mut client_socket);
            // This slot cannot hold both the admission for a whole ClientHello
            // handoff and a flight. Success proves sequential reuse.
            let room = 2 * CLIENT_HELLO_EXTENSION_BITMAP_BYTES + PLAINTEXT_HANDSHAKE_READ_WINDOW;
            let competing = slot.buffer(slot.test_buffer_capacity() - room).unwrap();
            let credits = RingFlightCredits::new(storage, NATIVE_ROOM);
            let mut connection = send_initial_ring_server_flight(
                &mut timed(&mut peer),
                slot,
                &profile,
                credits.clone(),
            )
            .unwrap();
            assert!(slot.buffer(room).is_ok());
            let negotiated = connection.native();
            assert_eq!(
                negotiated.protocol_version(),
                Some(ProtocolVersion::TLSv1_3)
            );
            assert_eq!(negotiated.alpn_protocol(), Some(b"h2".as_slice()));
            assert!(negotiated.is_handshaking());
            while client.is_handshaking() {
                assert!(client.read_tls(&mut client_socket).unwrap() > 0);
                client.process_new_packets().unwrap();
            }
            assert_eq!(client.alpn_protocol(), Some(b"h2".as_slice()));
            assert_eq!(
                client.negotiated_key_exchange_group().unwrap().name(),
                NamedGroup::secp256r1,
            );
            assert!(client.wants_write()); // Never send the client's Finished.
            assert!(connection.native().is_handshaking());
            let peak = {
                let observed = credits.observed.lock().unwrap();
                let live = observed.live_bytes();
                assert!(live > 0, "the native connection still owns state and keys");
                assert!(
                    observed.peak > live,
                    "transient key exchange backing was released"
                );
                observed.peak
            };
            drop(connection);
            assert!(
                credits
                    .observed
                    .lock()
                    .unwrap()
                    .live
                    .iter()
                    .all(Option::is_none)
            );
            drop(credits);
            assert_eq!(storage.budget.used(), baseline);

            // Use the same actual layouts with one byte less than their
            // observed simultaneous demand, not a mock allocator refusal.
            let (profile, mut client) = verified_ring_flight_pair();
            let (mut client_socket, mut peer) = tcp_pair();
            client_socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write_flight_fixture_client_hello(&mut client, &mut client_socket);
            let short = RingFlightCredits::new(storage, peak - 1);
            let result = send_initial_ring_server_flight(
                &mut timed(&mut peer),
                slot,
                &profile,
                short.clone(),
            );
            assert!(matches!(
                result,
                Err(InitialRingServerFlightError::Accept(
                    RingHandshakeAcceptError::Backing(RingBackingError::Denied),
                )),
            ));
            peer.shutdown(Shutdown::Write).unwrap();
            assert_eq!(client_socket.read(&mut [0; 1]).unwrap(), 0);
            assert!(
                short
                    .observed
                    .lock()
                    .unwrap()
                    .live
                    .iter()
                    .all(Option::is_none)
            );
            assert!(slot.buffer(room).is_ok());
            drop(short);
            drop(competing);
            assert_eq!(storage.budget.used(), baseline);
        },
    );
}

#[test]
fn paid_finished_releases_each_wire_slot_and_leaves_the_first_application_record() {
    use crate::orthogonal_blob_read_http::tls13_input::finish_ring_handshake;
    use bounded_rustls::server::RingApplicationRecord;

    const NATIVE_ROOM: usize = 16 * 1024;
    const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
    for complete in [false, true] {
        with_slot_and_connection_credit(
            Account::prepaid_control_bytes() + NATIVE_ROOM,
            |reader, slot, storage| {
                let baseline = storage.budget.used();
                let credits = RingFlightCredits::new(storage, NATIVE_ROOM);
                let (profile, mut client) = verified_ring_flight_pair();
                let (mut socket, mut peer) = tcp_pair();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                write_flight_fixture_client_hello(&mut client, &mut socket);
                let mut transport = timed(&mut peer);
                let connection = send_initial_ring_server_flight(
                    &mut transport,
                    slot,
                    &profile,
                    credits.clone(),
                )
                .unwrap();
                while client.is_handshaking() {
                    assert!(client.read_tls(&mut socket).unwrap() > 0);
                    client.process_new_packets().unwrap();
                }
                if complete {
                    client.writer().write_all(PREFACE).unwrap();
                    while client.wants_write() {
                        assert!(client.write_tls(&mut socket).unwrap() > 0);
                    }
                }
                socket.shutdown(Shutdown::Write).unwrap();
                let result = finish_ring_handshake(connection, &mut transport, slot);
                assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
                if complete {
                    let mut connection = result.unwrap();
                    assert_eq!(connection.native().alpn_protocol(), Some(b"h2".as_slice()));
                    let mut traffic = connection.into_traffic().unwrap();
                    let mut wire = reader.read_record(&mut transport, slot).unwrap().unwrap();
                    let RingApplicationRecord::Plaintext(range) =
                        traffic.receive(&mut wire).unwrap()
                    else {
                        panic!("expected the first application record");
                    };
                    assert_eq!(&wire[range], PREFACE);
                } else {
                    assert!(matches!(result, Err(RingClientHelloReadError::Record(
                        RecordReadError::Io(ref error)
                    )) if error.kind() == io::ErrorKind::UnexpectedEof));
                }
                assert_eq!(credits.observed.lock().unwrap().live_bytes(), 0);
                drop(credits);
                assert_eq!(storage.budget.used(), baseline);
            },
        );
    }
}

#[test]
fn one_prepaid_header_slot_funds_native_state_and_wire_through_application() {
    use crate::orthogonal_blob_read_http::tls13_input::native_owner::SlotHandshake;
    use std::io::Read;
    const FIRST: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
    with_slot(|_, slot| {
        let capacity = slot.test_buffer_capacity();
        for complete in [false, true] {
            let (profile, mut client) = verified_ring_flight_pair();
            let (mut socket, mut peer) = tcp_pair();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write_flight_fixture_client_hello(&mut client, &mut socket);
            let mut transport = timed(&mut peer);
            {
                let held = slot.buffer(capacity).unwrap();
                assert!(matches!(
                    SlotHandshake::start(&mut transport, slot, &profile),
                    Err(crate::orthogonal_blob_read_http::tls13_input::native_owner::SlotError::Storage)
                ));
                drop(held);
            }
            let pending = SlotHandshake::start(&mut transport, slot, &profile).unwrap();
            assert!(slot.buffer(capacity).is_err());
            while client.is_handshaking() {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                client.process_new_packets().unwrap();
            }
            if complete {
                client.writer().write_all(FIRST).unwrap();
                while client.wants_write() {
                    assert!(client.write_tls(&mut socket).unwrap() > 0);
                }
            }
            socket.shutdown(Shutdown::Write).unwrap();
            if complete {
                let mut traffic = pending.finish().unwrap();
                assert!(slot.buffer(capacity).is_err());
                let mut preface = [0; FIRST.len()];
                traffic.read_exact(&mut preface).unwrap();
                assert_eq!(preface, FIRST);
            } else {
                assert!(pending.finish().is_err());
            }
            assert!(slot.buffer(capacity).is_ok());
        }
    });
}

#[test]
fn prepaid_application_response_round_trips_multiple_records_and_authenticated_eof() {
    use crate::orthogonal_blob_read_http::tls13_input::native_owner::SlotHandshake;
    use std::io::Read;
    with_slot(|_, slot| {
        for deny_output in [true, false] {
            let (profile, mut client) = verified_ring_flight_pair();
            let (mut socket, mut peer) = tcp_pair();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write_flight_fixture_client_hello(&mut client, &mut socket);
            let mut transport = timed(&mut peer);
            let pending = SlotHandshake::start(&mut transport, slot, &profile).unwrap();
            while client.is_handshaking() {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                client.process_new_packets().unwrap();
            }
            while client.wants_write() {
                assert!(client.write_tls(&mut socket).unwrap() > 0);
            }
            let traffic = pending.finish().unwrap();
            let response = std::array::from_fn::<_, 2057, _>(|i| (i % 251) as u8);
            if deny_output {
                let mut held = Vec::new();
                while let Ok(reservation) = slot.buffer(1024) {
                    held.push(reservation);
                }
                assert!(
                    matches!(traffic.write_application(&response), Err(error) if error.kind() == io::ErrorKind::OutOfMemory)
                );
                drop(held);
            } else {
                traffic
                    .write_application(&response)
                    .unwrap()
                    .close()
                    .unwrap();
                loop {
                    assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                    if client.process_new_packets().unwrap().peer_has_closed() {
                        break;
                    }
                }
                let mut received = Vec::new();
                client.reader().read_to_end(&mut received).unwrap();
                assert_eq!(received, response);
                // Rustls can report EOF from close_notify alone. Check TCP independently.
                assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
            }
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        }
    });
}

#[test]
fn prepaid_input_keeps_record_suffix_and_requires_authenticated_eof() {
    use crate::orthogonal_blob_read_http::tls13_input::native_owner::SlotHandshake;
    use std::io::Read;
    with_slot(|_, slot| {
        for notify in [true, false] {
            let (profile, mut client) = verified_ring_flight_pair();
            let (mut socket, mut peer) = tcp_pair();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write_flight_fixture_client_hello(&mut client, &mut socket);
            let mut transport = timed(&mut peer);
            let pending = SlotHandshake::start(&mut transport, slot, &profile).unwrap();
            while client.is_handshaking() {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                client.process_new_packets().unwrap();
            }
            for part in [b"abcde".as_slice(), b"fghijk"] {
                client.writer().write_all(part).unwrap();
                while client.wants_write() {
                    assert!(client.write_tls(&mut socket).unwrap() > 0);
                }
            }
            if notify {
                client.send_close_notify();
                while client.wants_write() {
                    assert!(client.write_tls(&mut socket).unwrap() > 0);
                }
            }
            socket.shutdown(Shutdown::Write).unwrap();
            let mut stream = pending.finish().unwrap();
            let mut head = [0; 2];
            stream.read_exact(&mut head).unwrap();
            assert_eq!(&head, b"ab");
            assert_eq!(stream.read(&mut []).unwrap(), 0);
            let mut tail = [0; 9];
            stream.read_exact(&mut tail).unwrap();
            assert_eq!(&tail, b"cdefghijk");
            if notify {
                assert_eq!(stream.read(&mut head).unwrap(), 0);
                assert_eq!(stream.read(&mut head).unwrap(), 0);
                stream.close().unwrap();
            } else {
                assert_eq!(
                    stream.read(&mut head).unwrap_err().kind(),
                    io::ErrorKind::UnexpectedEof
                );
                assert_eq!(
                    stream.read(&mut head).unwrap_err().kind(),
                    io::ErrorKind::BrokenPipe
                );
                assert!(stream.write_application(b"no").is_err());
            }
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        }
    });
}

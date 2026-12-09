use super::*;
use crate::orthogonal_blob_read_http::{
    Admission, Timed,
    tls13_input::{RecordReadError, TLS13_MAX_WIRE_RECORD, Tls13ServerProfile},
};
use bounded_rustls::{
    ClientConfig, ClientConnection, InvalidMessage, ProtocolVersion, RootCertStore,
    pki_types::ServerName,
    server::ResolvesServerCertUsingSni,
    unbuffered::{TLS_RECORD_HEADER_BYTES, record_wire_len},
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

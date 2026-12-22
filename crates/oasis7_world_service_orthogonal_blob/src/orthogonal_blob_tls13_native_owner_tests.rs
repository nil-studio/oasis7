#[path = "orthogonal_blob_h1_data_tests.rs"]
mod h1_data;

#[path = "orthogonal_blob_h2_ticket_tests.rs"]
mod ticket;

use super::*;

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
            assert_tls13_native_owner_err(&slot.buffer(capacity), "slot.buffer(capacity)");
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
                assert_tls13_native_owner_err(&slot.buffer(capacity), "slot.buffer(capacity)");
                let mut preface = [0; FIRST.len()];
                traffic.read_exact(&mut preface).unwrap();
                assert_eq!(preface, FIRST);
            } else {
                assert_tls13_native_owner_err(&pending.finish(), "pending.finish()");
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
                assert_tls13_native_owner_err(
                    &stream.write_application(b"no"),
                    "stream.write_application(b\"no\")",
                );
            }
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        }
    });
}

#[test]
fn negotiated_http_head_preserves_upload_suffix_and_never_consumes_h2() {
    use crate::orthogonal_blob_read_http::{
        BlobMethod, BlobRoute, CorsHeaders, tls13_input::native_owner::SlotHandshake,
    };
    use std::io::Read;
    with_slot(|_, slot| {
        for protocol in [b"http/1.1".as_slice(), b"h2"] {
            let (profile, mut client) = verified_ring_pair_for(protocol);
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
            assert_eq!(client.alpn_protocol(), Some(protocol));
            let fragments: &[&[u8]] = if protocol == b"h2" {
                &[b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"]
            } else {
                &[
                    b"POST /v1/blobs/upload HTTP/1.1\r\nHost: localhost\r\nContent-Len",
                    b"gth: 4\r\n\r\nbody",
                ]
            };
            for part in fragments {
                client.writer().write_all(part).unwrap();
                while client.wants_write() {
                    assert!(client.write_tls(&mut socket).unwrap() > 0);
                }
            }
            let mut stream = pending.finish().unwrap();
            let mut cors = CorsHeaders::default();
            let parsed = stream.read_http_head(&[], true, &mut cors);
            if protocol == b"h2" {
                assert!(matches!(parsed, Err(400)));
                let mut preface = [0; 24];
                stream.read_exact(&mut preface).unwrap();
                assert_eq!(preface, fragments[0]);
            } else {
                let (head, _) = parsed.unwrap();
                assert_eq!(head.method, BlobMethod::Post);
                assert_eq!(head.route, BlobRoute::Upload);
                assert_eq!(head.fields.content_length().unwrap(), 4);
                assert!(matches!(
                    stream.read_http_head(&[], true, &mut cors),
                    Err(400)
                ));
                let mut body = [0; 4];
                stream.read_exact(&mut body).unwrap();
                assert_eq!(&body, b"body");
            }
            stream.close().unwrap();
        }
    });
}

#[test]
fn negotiated_h2_exchanges_initial_settings_and_preserves_the_next_frame() {
    use crate::orthogonal_blob_read_http::tls13_input::native_owner::{
        Field, PaidHeaderSyntax, SlotHandshake, h2_headers,
    };
    use std::io::Read;
    with_slot_and_connection_credit(PaidHeaderSyntax::startup_bytes(), |_, slot, storage| {
        let syntax = PaidHeaderSyntax::prepare(&storage.provider).unwrap();
        h2_headers::tests::malformed(slot, syntax.syntax());
        let (profile, mut client) = verified_ring_flight_pair();
        let (mut socket, mut peer) = tcp_pair();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut transport = timed(&mut peer);
        write_flight_fixture_client_hello(&mut client, &mut socket);
        let pending = SlotHandshake::start(&mut transport, slot, &profile).unwrap();
        while client.is_handshaking() {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            client.process_new_packets().unwrap();
        }
        let ping = [0, 0, 8, 6, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        let mut first = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        first.extend_from_slice(&[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0]);
        let mut second = vec![0, 16, 0];
        second.extend_from_slice(&ping);
        let mut pong = ping;
        pong[4] = 1;
        second.extend_from_slice(&pong);
        second.extend_from_slice(&[0, 0, 0, 4, 1, 0, 0, 0, 0]);
        second.extend_from_slice(&[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 5, 0, 0, 128, 0]);
        second.extend_from_slice(&[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 42]);
        second.extend_from_slice(&[0, 0, 2, 0xf0, 0, 0, 0, 0, 0, 0xaa, 0xbb]);
        second.extend_from_slice(&[0, 0, 5, 2, 0, 0, 0, 0, 3, 0, 0, 0, 0, 15]);
        // Stream 1 depends on itself. Its fields must stay private but
        // its x: old table insertion must be visible on stream 3.
        second.extend_from_slice(&[
            0, 0, 12, 1, 36, 0, 0, 0, 1, 0, 0, 0, 1, 15, 0x40, 1, b'x', 3, b'o', b'l', b'd',
        ]);
        // A padded DATA frame already in flight on stream 1 refunds
        // connection credit only. The payload is never delivered.
        second.extend_from_slice(&[0, 0, 3, 0, 9, 0, 0, 0, 1, 1, b'z', 0]);
        // Padded, prioritized HEADERS. Split the indexed literal x: ok
        // between frames, then refer to dynamic index 62 in this block.
        second.extend_from_slice(&[0, 0, 14, 1, 0x28, 0, 0, 0, 3, 1, 0, 0, 0, 0, 15]);
        second.extend_from_slice(&[0x82, 0x87, 0x84, 0x40, 1, b'x', 2, 0]);
        let mut third = vec![0, 0, 4, 9, 4, 0, 0, 0, 3, b'o', b'k', 0xbe, 0xbf];
        let data = [0, 0, 1, 0, 1, 0, 0, 0, 3, b'!'];
        third.extend_from_slice(&data);
        for fragment in [first, second, third] {
            client.writer().write_all(&fragment).unwrap();
            while client.wants_write() {
                assert!(client.write_tls(&mut socket).unwrap() > 0);
            }
        }
        let opening = pending.finish().unwrap().open_http2().unwrap();
        let mut fields = Vec::new();
        let mut next = opening
            .first_headers(&syntax, |field| {
                match field {
                    Field::Begin(_) => fields.push((Vec::<u8>::new(), Vec::<u8>::new())),
                    Field::Name(part) => fields.last_mut().unwrap().0.extend_from_slice(part),
                    Field::Value(part) => fields.last_mut().unwrap().1.extend_from_slice(part),
                    Field::End => {}
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(next.opening.initial_window, 4096);
        assert_eq!(next.opening.maximum_frame, 32768);
        assert!(!next.opening.awaiting_ack);
        assert_eq!(next.opening.connection.available(), 65535 + 42);
        assert_eq!(next.stream, 3);
        assert!(!next.end_stream);
        assert_eq!(fields.len(), 6);
        assert_eq!(fields[0], (b":method".to_vec(), b"GET".to_vec()));
        assert_eq!(fields[3], (b"x".to_vec(), b"ok".to_vec()));
        assert_eq!(fields[4], fields[3]);
        assert_eq!(fields[5], (b"x".to_vec(), b"old".to_vec()));
        assert_eq!(next.table.get(62).unwrap(), (&b"x"[..], &b"ok"[..]));
        let mut body = [0; 10];
        next.opening.traffic.read_exact(&mut body).unwrap();
        assert_eq!(body, data);
        next.opening.traffic.close().unwrap();
        loop {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            if client.process_new_packets().unwrap().peer_has_closed() {
                break;
            }
        }
        let mut reply = Vec::new();
        client.reader().read_to_end(&mut reply).unwrap();
        assert_eq!(
            reply[..24],
            [
                0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 4, 1, 0, 0, 0, 0
            ]
        );
        assert_eq!(reply[24..41], pong);
        assert_eq!(reply[50..63], [0, 0, 4, 3, 0, 0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(reply[63..], [0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 3]);
        assert_eq!(reply[41..50], [0, 0, 0, 4, 1, 0, 0, 0, 0]);
    });
}

#[test]
fn staged_h2_upload_retains_borrowed_origin_and_leaves_body_framed() {
    check_h2_payloads("EXAMPLE:443", "0102");
}

#[test]
fn staged_h2_payloads_keep_decode_errors_and_release_rejected_requests() {
    check_h2_payloads("example:443", "010");
    check_h2_payloads("other:443", "0102");
}

#[test]
fn full_tls_record_with_maximum_signed_request_keeps_body_and_table() {
    check_h2_payloads("example:443", &"ab".repeat(4096));
}

#[test]
fn hpack_tables_exhaust_only_their_prepaid_account() {
    use crate::orthogonal_blob_read_http::tls13_input::native_owner::PaidHeaderSyntax;
    with_slot_and_connection_credit(PaidHeaderSyntax::startup_bytes(), |_, slot, storage| {
        let before = storage.budget.used();
        let syntax = PaidHeaderSyntax::prepare(&storage.provider).unwrap();
        assert_eq!(
            storage.budget.used(),
            before + PaidHeaderSyntax::retained_bytes()
        );
        let tables = std::array::from_fn::<_, 8, _>(|_| syntax.table(slot).unwrap());
        assert!(
            matches!(syntax.table(slot), Err(e) if e.kind() == std::io::ErrorKind::OutOfMemory)
        );
        assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        drop(tables);
        assert!(syntax.table(slot).is_ok());
    });
}

#[test]
fn h2_body_returns_padding_credit_tracks_settings_and_stops_at_end_stream() {
    exercise_h2_body("example:443", "010203", BodyCase::Multiple);
}

#[test]
fn h2_bad_stream_window_updates_reset_only_the_selected_stream() {
    exercise_h2_body("example:443", "00", BodyCase::Window(0, 1));
    exercise_h2_body("example:443", "ff", BodyCase::Window(0x7fff_ffff, 3));
}

#[test]
fn h2_trailers_terminate_complete_data_and_retain_dynamic_entries() {
    for case in [
        BodyCase::Empty,
        BodyCase::Indexed,
        BodyCase::Pseudo,
        BodyCase::Short,
        BodyCase::NoEnd,
    ] {
        exercise_h2_body("example:443", "0102", case);
    }
}

#[test]
fn h2_paid_upload_publishes_only_after_verified_chunk_and_clean_end() {
    for case in [
        BodyCase::Upload,
        BodyCase::BadChunk,
        BodyCase::LatePseudo,
        BodyCase::BadLength,
    ] {
        exercise_h2_body("example:443", "0102", case);
    }
}

#[derive(Clone, Copy)]
enum BodyCase {
    Upload,
    BadChunk,
    LatePseudo,
    BadLength,
    Single,
    Multiple,
    Window(u32, u8),
    Empty,
    Indexed,
    Pseudo,
    Short,
    NoEnd,
}

fn check_h2_payloads(expected: &str, signed: &str) {
    exercise_h2_body(expected, signed, BodyCase::Single);
}

fn exercise_h2_body(expected: &str, signed: &str, case: BodyCase) {
    use crate::orthogonal_blob_read_http::{
        BlobMethod, BlobRoute,
        tls13_input::native_owner::{PaidHeaderSyntax, SlotHandshake},
    };
    use std::io::Read;
    with_slot_and_connection_credit(PaidHeaderSyntax::startup_bytes(), |_, slot, storage| {
        let syntax = PaidHeaderSyntax::prepare(&storage.provider).unwrap();
        let origins = ["https://ui.example".to_owned()];
        let (profile, mut client) = verified_ring_flight_pair();
        let (mut socket, mut peer) = tcp_pair();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut transport = timed(&mut peer);
        write_flight_fixture_client_hello(&mut client, &mut socket);
        let pending = SlotHandshake::start(&mut transport, slot, &profile).unwrap();
        while client.is_handshaking() {
            assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
            client.process_new_packets().unwrap();
        }
        let multiple = matches!(case, BodyCase::Multiple);
        let upload = matches!(
            case,
            BodyCase::Upload | BodyCase::BadChunk | BodyCase::LatePseudo | BodyCase::BadLength
        );
        let length_two = multiple || matches!(case, BodyCase::Short);
        let length = if matches!(case, BodyCase::BadLength) {
            "8"
        } else if upload {
            "9"
        } else if length_two {
            "2"
        } else {
            "1"
        };
        let fault = match case {
            BodyCase::Window(increment, reason) => Some((increment, reason)),
            _ => None,
        };
        let mut block = vec![0x83, 0x87];
        for (name, value) in [
            (":authority", "example:443"),
            (":path", "/v1/blobs/upload"),
            ("content-length", length),
            ("origin", origins[0].as_str()),
            ("x-oasis7-signed-request", signed),
            ("x-oasis7-session-certificate", "abcd"),
        ] {
            block.extend_from_slice(&[0, name.len() as u8]);
            block.extend_from_slice(name.as_bytes());
            if value.len() == 8192 {
                block.extend_from_slice(&[127, 0x81, 0x3f]);
            } else {
                block.push(u8::try_from(value.len()).unwrap());
            }
            block.extend_from_slice(value.as_bytes());
        }
        let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        let [hi, lo] = u16::try_from(block.len()).unwrap().to_be_bytes();
        wire.extend_from_slice(&[0, hi, lo, 1, 4, 0, 0, 0, 1]);
        wire.extend_from_slice(&block);
        let data = [0, 0, 1, 0, 1, 0, 0, 0, 1, b'z'];
        let extension = [0, 0, 1, 10, 0, 0, 0, 0, 0, 42];
        if let Some((increment, _)) = fault {
            wire.extend_from_slice(&[0, 0, 4, 8, 0, 0, 0, 0, 1]);
            wire.extend_from_slice(&increment.to_be_bytes());
        }
        if multiple {
            wire.extend_from_slice(&[0, 0, 3, 0, 8, 0, 0, 0, 1, 1, b'a']);
            client.writer().write_all(&wire).unwrap();
            while client.wants_write() {
                assert!(client.write_tls(&mut socket).unwrap() > 0);
            }
            wire.clear();
            wire.push(0);
            // A PRIORITY for a separate stream cannot abort this body.
            wire.extend_from_slice(&[0, 0, 5, 2, 0, 0, 0, 0, 3, 0, 0, 0, 3, 1]);
            wire.extend_from_slice(&[0, 0, 4, 8, 0, 0, 0, 0, 1, 0, 0, 0, 7]);
            wire.extend_from_slice(&[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 10]);
        }
        let trailers = matches!(
            case,
            BodyCase::Empty
                | BodyCase::Indexed
                | BodyCase::Short
                | BodyCase::Pseudo
                | BodyCase::NoEnd
        );
        if upload {
            // Break the 8-byte LE header across DATA frames. Only the
            // separately validated trailing HEADERS ends the stream.
            wire.extend_from_slice(&[0, 0, 3, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
            let byte = if matches!(case, BodyCase::BadChunk) {
                b'q'
            } else {
                b'z'
            };
            wire.extend_from_slice(&[0, 0, 6, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, byte]);
            if matches!(case, BodyCase::LatePseudo) {
                wire.extend_from_slice(&[0, 0, 1, 1, 5, 0, 0, 0, 1, 0x82]);
            } else {
                wire.extend_from_slice(&[0, 0, 0, 1, 5, 0, 0, 0, 1]);
            }
        } else if trailers {
            wire.extend_from_slice(&[0, 0, 1, 0, 0, 0, 0, 0, 1, b'z']);
            match case {
                BodyCase::Indexed => {
                    wire.extend_from_slice(&[0, 0, 3, 1, 1, 0, 0, 0, 1, 0x40, 1, b'x']);
                    wire.extend_from_slice(&[0, 0, 3, 9, 4, 0, 0, 0, 1, 2, b'o', b'k']);
                }
                BodyCase::Pseudo => wire.extend_from_slice(&[0, 0, 1, 1, 5, 0, 0, 0, 1, 0x82]),
                BodyCase::NoEnd => wire.extend_from_slice(&[0, 0, 0, 1, 4, 0, 0, 0, 1]),
                _ => wire.extend_from_slice(&[0, 0, 0, 1, 5, 0, 0, 0, 1]),
            }
        } else {
            wire.extend_from_slice(&data);
        }
        if multiple || trailers {
            wire.extend_from_slice(&extension);
        }
        if signed.len() == 8192 {
            // A legal opaque extension after DATA fills this same record.
            let [hi, lo] = u16::try_from(16384 - wire.len() - 9).unwrap().to_be_bytes();
            wire.extend_from_slice(&[0, hi, lo, 10, 0, 0, 0, 0, 0]);
            wire.resize(16384, 0);
        }
        client.writer().write_all(&wire).unwrap();
        while client.wants_write() {
            assert!(client.write_tls(&mut socket).unwrap() > 0);
        }
        let (mut connection, head) = pending
            .finish()
            .unwrap()
            .open_http2()
            .unwrap()
            .first_request_head(&syntax, expected, &origins)
            .unwrap();
        assert!(std::ptr::eq(head.origin.unwrap(), origins[0].as_str()));
        if expected == "other:443" {
            assert!(matches!(head.request, Err(421)));
            drop(connection.table);
            connection.opening.traffic.close().unwrap();
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
            return;
        }
        let (target, request, payloads) = head.request.unwrap();
        assert_eq!(target.authority.as_str(), "example:443");
        assert_eq!(request.method, BlobMethod::Post);
        assert_eq!(request.route, BlobRoute::Upload);
        assert_eq!(
            request.fields.content_length().unwrap(),
            length.parse::<u64>().unwrap()
        );
        assert!(request.fields.has_signed_request);
        assert_eq!(&*payloads.certificate.unwrap().unwrap(), &[0xab, 0xcd]);
        let decoded = payloads.signed_request.unwrap();
        if upload {
            use crate::orthogonal_blob::BlobAdmission;
            use oasis7_cas::BlobStore;
            // Test the post-admission handoff with an independently signed
            // permit. The HPACK fixture credentials are not authentication.
            let current = &storage.current;
            let BlobAdmission::Upload(permit) = storage
                .provider
                .presign(current, storage.authorize(b"z"))
                .unwrap()
            else {
                panic!("fresh upload")
            };
            let writer = storage.provider.start_upload(current, permit).unwrap();
            let cid = hex::encode(blake3::hash(b"z").as_bytes());
            let staged = writer.stage_h2(
                current,
                connection,
                &syntax,
                request.fields.content_length().unwrap(),
                || Ok(()),
            );
            assert!(!storage.store.has(&cid).unwrap());
            if matches!(case, BodyCase::Upload) {
                let (writer, done) = staged.unwrap();
                writer.finish(current).unwrap();
                assert_eq!(storage.store.get(&cid).unwrap(), b"z");
                done.headers.opening.traffic.close().unwrap();
            } else {
                assert_tls13_native_owner_err(&staged, "staged");
            }
            return;
        }
        if trailers {
            let mut body = Vec::new();
            let result = connection.receive_body(
                &syntax,
                request.fields.content_length().unwrap(),
                |part| {
                    body.extend_from_slice(part);
                    Ok(())
                },
            );
            assert_eq!(body, b"z");
            if matches!(case, BodyCase::Pseudo | BodyCase::Short | BodyCase::NoEnd) {
                assert_tls13_native_owner_err(&result, "result");
                return;
            }
            let mut done = result.unwrap();
            if matches!(case, BodyCase::Indexed) {
                assert_eq!(done.headers.table.get(62).unwrap(), (&b"x"[..], &b"ok"[..]));
            }
            let mut next = [0; 10];
            done.headers.opening.traffic.read_exact(&mut next).unwrap();
            assert_eq!(next, extension);
            done.headers.opening.traffic.close().unwrap();
            return;
        }
        if let Some((_, reason)) = fault {
            assert_tls13_native_owner_err(
                &connection.receive_body(&syntax, 1, |_| panic!("reset body delivered")),
                "connection .receive_body(&syntax, 1, |_| panic!(\"reset body delivered\"))",
            );
            loop {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                if client.process_new_packets().unwrap().peer_has_closed() {
                    break;
                }
            }
            let mut reply = Vec::new();
            client.reader().read_to_end(&mut reply).unwrap();
            assert_eq!(&reply[24..], &[0, 0, 4, 3, 0, 0, 0, 0, 1, 0, 0, 0, reason]);
            return;
        }
        if multiple {
            assert_eq!(&*decoded.unwrap(), &[1, 2, 3]);
            let mut body = Vec::new();
            let mut done = connection
                .receive_body(&syntax, request.fields.content_length().unwrap(), |bytes| {
                    body.extend_from_slice(bytes);
                    Ok(())
                })
                .unwrap();
            assert_eq!(body, b"az");
            assert_eq!(done.send.available(), 17);
            assert_eq!(done.headers.opening.initial_window, 10);
            let mut next = [0; 10];
            done.headers.opening.traffic.read_exact(&mut next).unwrap();
            assert_eq!(next, extension);
            done.headers.opening.traffic.close().unwrap();
            loop {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                if client.process_new_packets().unwrap().peer_has_closed() {
                    break;
                }
            }
            let mut reply = Vec::new();
            client.reader().read_to_end(&mut reply).unwrap();
            assert_eq!(
                &reply[24..],
                &[
                    0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 4, 8, 0, 0, 0, 0, 1, 0, 0, 0, 3,
                    0, 0, 4, 3, 0, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 4, 1, 0, 0, 0, 0, 0, 0, 4, 8,
                    0, 0, 0, 0, 0, 0, 0, 0, 1,
                ]
            );
            return;
        }
        if signed == "0102" {
            assert_eq!(&*decoded.unwrap(), &[1, 2]);
        } else if signed.len() == 8192 {
            assert_eq!(&*decoded.unwrap(), &[0xab; 4096]);
        } else {
            assert!(matches!(decoded, Err(400)));
        }
        let mut remaining = [0; 10];
        connection
            .opening
            .traffic
            .read_exact(&mut remaining)
            .unwrap();
        assert_eq!(remaining, data);
        connection.opening.traffic.close().unwrap();
    });
}

#[test]
fn h2_storage_reply_waits_for_both_windows_and_stops_on_reset() {
    use crate::orthogonal_blob_read_http::tls13_input::native_owner::{
        PaidHeaderSyntax, SlotHandshake,
    };
    use std::io::Read;
    for (reset, buffered) in [(false, false), (true, false), (true, true)] {
        with_slot_and_connection_credit(PaidHeaderSyntax::startup_bytes(), |_, slot, storage| {
            let syntax = PaidHeaderSyntax::prepare(&storage.provider).unwrap();
            let (profile, mut client) = verified_ring_flight_pair();
            let (mut socket, mut peer) = tcp_pair();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut transport = timed(&mut peer);
            write_flight_fixture_client_hello(&mut client, &mut socket);
            let pending = SlotHandshake::start(&mut transport, slot, &profile).unwrap();
            while client.is_handshaking() {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                client.process_new_packets().unwrap();
            }
            let mut wire = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
            if buffered {
                wire.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
            } else {
                wire.extend_from_slice(&[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
            }
            wire.extend_from_slice(&[0, 0, 3, 1, 5, 0, 0, 0, 3, 0x82, 0x87, 0x84]);
            if !buffered {
                client.writer().write_all(&wire).unwrap();
                while client.wants_write() {
                    assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
                }
                wire.clear();
            }
            wire.extend_from_slice(&[0, 0, 1, 10, 0, 0, 0, 0, 0, 7]);
            wire.extend_from_slice(&[0, 0, 4, 8, 0, 0, 0, 0, 3, 0, 0, 0, 2]);
            wire.extend_from_slice(&[0, 0, 8, 6, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
            if reset {
                wire.extend_from_slice(&[0, 0, 4, 3, 0, 0, 0, 0, 3, 0, 0, 0, 8]);
            } else {
                wire.extend_from_slice(&[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 5]);
                client.writer().write_all(&wire).unwrap();
                while client.wants_write() {
                    assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
                }
                wire.clear();
                wire.extend_from_slice(&[0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
                wire.extend_from_slice(&[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 3]);
            }
            client.writer().write_all(&wire).unwrap();
            while client.wants_write() {
                assert_ne!(client.write_tls(&mut socket).unwrap(), 0);
            }
            let mut done = pending
                .finish()
                .unwrap()
                .open_http2()
                .unwrap()
                .first_headers(&syntax, |_| Ok(()))
                .unwrap()
                .receive_body(&syntax, 0, |_| unreachable!())
                .unwrap();
            if !buffered {
                assert_eq!(done.send.available(), 0);
                // Simulate a prior exhausted connection, independently of the
                // stream's advertised zero window.
                done.headers.opening.connection =
                    bounded_h2::unbuffered::SendWindow::new(0).unwrap();
            } else {
                assert_eq!(done.send.available(), 65535);
            }
            let result = done.finish_json(Some("https://ui.example"), b"[123]");
            if reset {
                assert_eq!(
                    result.unwrap_err().kind(),
                    std::io::ErrorKind::ConnectionReset
                );
            } else {
                result.unwrap();
            }
            loop {
                assert_ne!(client.read_tls(&mut socket).unwrap(), 0);
                if client.process_new_packets().unwrap().peer_has_closed() {
                    break;
                }
            }
            let mut reply = Vec::new();
            client.reader().read_to_end(&mut reply).unwrap();
            let fields=b"\x88\x0f\x10\x10application/json\x0f\x0d\x015\x0f\x05\x12https://ui.example\x0f\x2c\x06Origin";
            let mut expected = vec![0, 0, fields.len() as u8, 1, 4, 0, 0, 0, 3];
            expected.extend_from_slice(fields);
            if buffered {
                expected.clear();
            }
            expected.extend_from_slice(&[0, 0, 8, 6, 1, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
            if !reset {
                expected.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 3, b'[', b'1']);
                expected.extend_from_slice(&[0, 0, 0, 4, 1, 0, 0, 0, 0]);
                expected.extend_from_slice(&[0, 0, 3, 0, 1, 0, 0, 0, 3, b'2', b'3', b']']);
                expected.extend_from_slice(&[0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0]);
            }
            assert_eq!(&reply[24..], expected);
        });
    }
}

#[allow(dead_code)]
fn assert_tls13_native_owner_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected orthogonal blob TLS 1.3 native owner rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

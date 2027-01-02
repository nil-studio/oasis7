use alloc::boxed::Box;
use alloc::vec;

use super::ServerConnectionData;
use crate::common_state::Context;
use crate::enums::{CipherSuite, SignatureScheme};
use crate::msgs::base::PayloadU16;
use crate::msgs::enums::{Compression, NamedGroup};
use crate::msgs::handshake::{
    ClientExtensions, ClientHelloPayload, HandshakeMessagePayload, HandshakePayload, KeyShareEntry,
    Random, ServerNamePayload, SessionId, SupportedProtocolVersions,
};
use crate::msgs::message::{Message, MessagePayload};
use crate::{CommonState, Error, PeerIncompatible, PeerMisbehaved, ProtocolVersion, Side};

#[test]
fn null_compression_required() {
    assert_eq!(
        test_process_client_hello(ClientHelloPayload {
            compression_methods: vec![],
            ..minimal_client_hello()
        }),
        Err(PeerIncompatible::NullCompressionRequired.into()),
    );
}

#[test]
fn server_ignores_sni_with_ip_address() {
    let mut ch = minimal_client_hello();
    ch.extensions.server_name = Some(ServerNamePayload::IpAddress);
    std::println!("{:?}", ch.extensions);
    assert_eq!(test_process_client_hello(ch), Ok(()));
}

#[test]
fn server_rejects_sni_with_illegal_dns_name() {
    let mut ch = minimal_client_hello();
    ch.extensions.server_name = Some(ServerNamePayload::Invalid);
    std::println!("{:?}", ch.extensions);
    assert_eq!(
        test_process_client_hello(ch),
        Err(PeerMisbehaved::ServerNameMustContainOneHostName.into())
    );
}

fn test_process_client_hello(hello: ClientHelloPayload) -> Result<(), Error> {
    let m = Message {
        version: ProtocolVersion::TLSv1_2,
        payload: MessagePayload::handshake(HandshakeMessagePayload(HandshakePayload::ClientHello(
            hello,
        ))),
    };
    super::hs::process_client_hello(
        &m,
        false,
        &mut Context {
            common: &mut CommonState::new(Side::Server),
            data: &mut ServerConnectionData::default(),
            sendable_plaintext: None,
            borrowed_plaintext: None,
        },
    )
    .map(|_| ())
}

#[cfg(all(feature = "ring", feature = "std"))]
#[test]
fn borrowed_alpn_uses_native_server_selection_and_alerts() {
    use crate::common_state::Protocol;
    use crate::enums::{AlertDescription, CertificateType};
    use crate::msgs::codec::Codec;
    use crate::msgs::handshake::{ClientHelloAlpnDecoder, ProtocolName};
    use crate::server::hs::ExtensionProcessing;
    use crate::server::{ResolvesServerCertUsingSni, ServerConfig};

    let provider = crate::crypto::ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&crate::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(crate::sync::Arc::new(ResolvesServerCertUsingSni::new()));
    let server_protocols = [b"h2".to_vec(), b"http/1.1".to_vec()];
    let both = [
        ProtocolName::from(b"http/1.1".to_vec()),
        ProtocolName::from(b"h2".to_vec()),
    ];
    let no_match = [ProtocolName::from(b"unknown".to_vec())];
    for (transport, configured, offer, expected) in [
        (Protocol::Tcp, true, Some(&both[..]), Ok(Some(&b"h2"[..]))),
        (Protocol::Tcp, true, None, Ok(None)),
        (
            Protocol::Tcp,
            true,
            Some(&no_match[..]),
            Err(Error::NoApplicationProtocol),
        ),
        (Protocol::Tcp, false, Some(&no_match[..]), Ok(None)),
        (
            Protocol::Quic,
            true,
            None,
            Err(Error::NoApplicationProtocol),
        ),
        (
            Protocol::Quic,
            false,
            Some(&no_match[..]),
            Err(Error::NoApplicationProtocol),
        ),
    ] {
        config.alpn_protocols.clear();
        if configured {
            config.alpn_protocols.extend_from_slice(&server_protocols);
        }
        let mut hello = minimal_client_hello();
        hello.extensions.protocols = offer.map(<[ProtocolName]>::to_vec);
        if transport == Protocol::Tcp && expected.is_err() {
            // A bad ALPN offer wins over a later unsupported certificate type.
            hello.extensions.server_certificate_types =
                Some([CertificateType::RawPublicKey].to_vec());
        }
        let selected = hello.extensions.protocols.as_ref().map(|protocols| {
            let wire = protocols.get_encoding();
            let mut decoder = ClientHelloAlpnDecoder::new(wire.len(), &config.alpn_protocols);
            for byte in &wire {
                decoder.push(core::slice::from_ref(byte)).unwrap();
            }
            decoder.finish().unwrap()
        });
        for borrowed in [false, true] {
            let mut common = CommonState::new(Side::Server);
            common.protocol = transport;
            common.negotiated_version = Some(ProtocolVersion::TLSv1_3);
            let mut data = ServerConnectionData::default();
            let mut cx = Context {
                common: &mut common,
                data: &mut data,
                sendable_plaintext: None,
                borrowed_plaintext: None,
            };
            let mut reply = ExtensionProcessing::default();
            let result = if borrowed {
                reply.process_alpn(&mut cx, configured, selected)
            } else {
                reply.process_common(&config, &mut cx, &mut None, &hello, None)
            };
            ::core::assert_eq!(result.map(|()| common.alpn_protocol()), expected);
            ::core::assert_eq!(
                reply
                    .extensions
                    .selected_protocol
                    .as_ref()
                    .map(|name| name.as_ref().as_ref()),
                expected.as_ref().ok().copied().flatten(),
            );
            if expected.is_err() && transport == Protocol::Quic {
                ::core::assert_eq!(
                    common.quic.alert,
                    Some(AlertDescription::NoApplicationProtocol),
                );
            } else if expected.is_err() {
                let alert = common.sendable_tls.pop().unwrap();
                ::core::assert_eq!(
                    &alert[5..],
                    &[2, u8::from(AlertDescription::NoApplicationProtocol)],
                );
            }
        }
    }
}

#[cfg(feature = "ring")]
#[test]
fn borrowed_sni_uses_native_validation_and_retry_authority() {
    use crate::enums::AlertDescription;
    use crate::msgs::codec::Codec;
    use crate::msgs::handshake::ClientHelloServerNameDecoder;
    use crate::server::hs::{check_client_hello_sni, process_client_hello};

    for borrowed in [false, true] {
        let mut common = CommonState::new(Side::Server);
        let mut data = ServerConnectionData::default();
        for (host, done_retry, expected) in [
            (&b"EXample.test"[..], false, Ok(())),
            (&b"example.TEST"[..], true, Ok(())),
            (
                &b"different.test"[..],
                true,
                Err(Error::from(PeerMisbehaved::ServerNameDifferedOnRetry)),
            ),
            (
                &b"bad host"[..],
                true,
                Err(Error::from(
                    PeerMisbehaved::ServerNameMustContainOneHostName,
                )),
            ),
        ] {
            let mut cx = Context {
                common: &mut common,
                data: &mut data,
                sendable_plaintext: None,
                borrowed_plaintext: None,
            };
            let host_len = u16::try_from(host.len()).unwrap();
            let mut wire = (host_len + 3).to_be_bytes().to_vec();
            wire.push(0);
            wire.extend_from_slice(&host_len.to_be_bytes());
            wire.extend_from_slice(host);
            let result = if borrowed {
                let mut decoder = ClientHelloServerNameDecoder::new(wire.len());
                for byte in &wire {
                    decoder.push(core::slice::from_ref(byte)).unwrap();
                }
                let name = decoder.finish().unwrap();
                check_client_hello_sni(name.session_dns_name(), done_retry, &mut cx).map(|_| ())
            } else {
                let mut hello = minimal_client_hello();
                hello.extensions.server_name =
                    Some(match ServerNamePayload::read_bytes(&wire).unwrap() {
                        ServerNamePayload::SingleDnsName(name) => {
                            ServerNamePayload::SingleDnsName(name.to_owned())
                        }
                        ServerNamePayload::IpAddress => ServerNamePayload::IpAddress,
                        ServerNamePayload::Invalid => ServerNamePayload::Invalid,
                    });
                if host == b"bad host" {
                    // Invalid SNI must win over missing signature algorithms.
                    hello.extensions.signature_schemes = None;
                }
                let message = Message {
                    version: ProtocolVersion::TLSv1_2,
                    payload: MessagePayload::handshake(HandshakeMessagePayload(
                        HandshakePayload::ClientHello(hello),
                    )),
                };
                process_client_hello(&message, done_retry, &mut cx).map(|_| ())
            };
            ::core::assert_eq!(result, expected);
            ::core::assert_eq!(
                data.sni.as_ref().map(|sni| sni.as_ref()),
                Some("example.test"),
            );
            if host == b"bad host" {
                let alert = common.sendable_tls.pop().unwrap();
                ::core::assert_eq!(
                    &alert[5..],
                    &[2, u8::from(AlertDescription::IllegalParameter)],
                );
            } else {
                ::core::assert!(common.sendable_tls.is_empty());
            }
        }
    }
}

#[macro_rules_attribute::apply(test_for_each_provider)]
mod tests {
    use alloc::vec::Vec;

    use super::super::*;
    use crate::common_state::KxState;
    use crate::crypto::{
        ActiveKeyExchange, CryptoProvider, KeyExchangeAlgorithm, SupportedKxGroup,
    };
    use crate::enums::CertificateType;
    use crate::msgs::codec::{Codec, Reader};
    use crate::msgs::handshake::{
        PresharedKeyBinder, PresharedKeyIdentity, PresharedKeyOffer, PskKeyExchangeModes,
    };
    use crate::msgs::message::HEADER_SIZE;
    use crate::msgs::persist;
    use crate::pki_types::pem::PemObject;
    use crate::pki_types::{CertificateDer, PrivateKeyDer};
    use crate::server::{AlwaysResolvesServerRawPublicKeys, ServerConfig, ServerConnection};
    use crate::sign::CertifiedKey;
    use crate::sync::Arc;
    use crate::tls13::key_schedule::KeyScheduleEarly;
    use crate::{
        version, CipherSuiteCommon, SupportedCipherSuite, Tls12CipherSuite, Tls13CipherSuite,
    };

    fn server_test_roots() -> crate::RootCertStore {
        let mut roots = crate::RootCertStore::empty();
        roots.add(server_cert()[1].clone()).unwrap();
        roots
    }

    fn unbuffered_tls13_pair() -> Result<
        (
            crate::ClientConnection,
            crate::server::UnbufferedServerConnection,
        ),
        Error,
    > {
        use crate::server::UnbufferedServerConnection;
        use crate::{ClientConfig, ClientConnection};

        let provider = Arc::new(super::provider::default_provider());
        let client_config = ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_root_certificates(server_test_roots())
            .with_no_client_auth();
        let mut server_config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();
        server_config.send_tls13_tickets = 0;
        let server = UnbufferedServerConnection::new(server_config.into()).unwrap();
        let client =
            ClientConnection::new(client_config.into(), "localhost".try_into().unwrap()).unwrap();
        finish_unbuffered_tls13(client, server, Vec::new())
    }

    fn finish_unbuffered_tls13(
        mut client: crate::ClientConnection,
        mut server: crate::server::UnbufferedServerConnection,
        mut inbound: Vec<u8>,
    ) -> Result<
        (
            crate::ClientConnection,
            crate::server::UnbufferedServerConnection,
        ),
        Error,
    > {
        use crate::unbuffered::ConnectionState;

        let mut outbound = Vec::new();
        for _ in 0..16 {
            if client.wants_write() {
                client.write_tls(&mut inbound).unwrap();
            }
            let status = server.process_tls_records_borrowed(&mut inbound);
            let discard = status.discard;
            match status.state.unwrap() {
                ConnectionState::EncodeTlsData(mut state) => {
                    let offset = outbound.len();
                    outbound.resize(offset + 32 * 1024, 0);
                    let written = state.encode(&mut outbound[offset..]).unwrap();
                    outbound.truncate(offset + written);
                }
                ConnectionState::TransmitTlsData(state) => {
                    client.read_tls(&mut outbound.as_slice()).unwrap();
                    client.process_new_packets().unwrap();
                    outbound.clear();
                    state.done();
                }
                ConnectionState::WriteTraffic(_) => {
                    inbound.drain(..discard);
                    break;
                }
                ConnectionState::BlockedHandshake => {}
                _ => return Err(Error::HandshakeNotComplete),
            }
            inbound.drain(..discard);
        }
        ::core::assert!(!server.is_handshaking());
        ::core::assert!(!client.is_handshaking());
        ::core::assert!(inbound.is_empty());

        Ok((client, server))
    }

    #[cfg(feature = "ring")]
    #[test]
    fn real_psk_offer_shape_allows_full_unbuffered_ring_handshake_and_traffic() {
        use crate::crypto::ring::default_provider;
        use crate::msgs::deframer::DeframerIter;
        use crate::server::{NoServerSessionStorage, UnbufferedServerConnection};
        use crate::unbuffered::{
            ClientHelloExtensionStep, ClientHelloExtensionStream, ClientHelloPskOfferDecoder,
            RingClientHelloPrefix, CLIENT_HELLO_EXTENSION_BITMAP_BYTES,
        };
        use crate::{ClientConfig, ClientConnection};

        let provider = Arc::new(default_provider());
        let client_config = Arc::new(
            ClientConfig::builder_with_provider(provider.clone())
                .with_protocol_versions(&[&version::TLS13])
                .unwrap()
                .with_root_certificates(server_test_roots())
                .with_no_client_auth(),
        );
        let mut no_resume = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();
        let mut issue = no_resume.clone();
        issue.send_tls13_tickets = 1;
        no_resume.session_storage = Arc::new(NoServerSessionStorage {});
        no_resume.send_tls13_tickets = 0;
        ::core::assert!(!no_resume.ticketer.enabled());

        let mut client =
            ClientConnection::new(client_config.clone(), "localhost".try_into().unwrap()).unwrap();
        let mut issuer = ServerConnection::new(Arc::new(issue)).unwrap();
        let mut wire = Vec::new();
        for _ in 0..16 {
            if client.wants_write() {
                client.write_tls(&mut wire).unwrap();
                issuer.read_tls(&mut wire.as_slice()).unwrap();
                issuer.process_new_packets().unwrap();
                wire.clear();
            }
            if issuer.wants_write() {
                issuer.write_tls(&mut wire).unwrap();
                client.read_tls(&mut wire.as_slice()).unwrap();
                client.process_new_packets().unwrap();
                wire.clear();
            }
            if client.tls13_tickets_received() != 0 {
                break;
            }
        }
        ::core::assert_eq!(client.tls13_tickets_received(), 1);

        let mut client =
            ClientConnection::new(client_config, "localhost".try_into().unwrap()).unwrap();
        client.write_tls(&mut wire).unwrap();
        {
            let first = DeframerIter::new(&mut wire)
                .next()
                .unwrap()
                .unwrap()
                .into_plain_message();
            let first = Message::try_from(first).unwrap();
            let parsed = match &first.payload {
                MessagePayload::Handshake {
                    parsed: HandshakeMessagePayload(HandshakePayload::ClientHello(hello)),
                    ..
                } => Some(hello),
                _ => None,
            }
            .unwrap();
            let expected = parsed.preshared_key_offer.as_ref().unwrap().shape();
            let encoded = &encoded_handshake(&first)[4..];
            let mut prefix = RingClientHelloPrefix::new(encoded.len().try_into().unwrap());
            let mut rest = prefix.push(encoded).unwrap().unwrap();
            prefix.finish().unwrap();
            let mut seen = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
            let mut extensions = ClientHelloExtensionStream::new(rest.len(), &mut seen);
            let mut actual = None;
            loop {
                let step = extensions.push(rest).unwrap();
                let ClientHelloExtensionStep::Body {
                    typ,
                    bytes,
                    rest: next,
                    ..
                } = step
                else {
                    ::core::assert!(::core::matches!(step, ClientHelloExtensionStep::End));
                    break;
                };
                if typ == 41 {
                    let mut offer = ClientHelloPskOfferDecoder::new(bytes.len());
                    for part in bytes.chunks(3) {
                        offer.push(part).unwrap();
                    }
                    let shape = offer.finish().unwrap();
                    shape
                        .check_tls13_policy(parsed.preshared_key_modes.is_some())
                        .unwrap();
                    actual = Some(shape);
                }
                rest = next;
            }
            ::core::assert_eq!(actual, Some(expected));
        }

        let server = UnbufferedServerConnection::new(Arc::new(no_resume)).unwrap();
        let (mut client, mut server) = finish_unbuffered_tls13(client, server, wire).unwrap();
        ::core::assert_eq!(client.handshake_kind(), Some(crate::HandshakeKind::Full));
        ::core::assert_eq!(server.handshake_kind(), Some(crate::HandshakeKind::Full));
        ::core::assert_eq!(client.tls13_tickets_received(), 0);

        native_encrypted_request_reply(&mut client, &mut server);
    }

    #[cfg(feature = "ring")]
    fn native_encrypted_request_reply(
        client: &mut crate::ClientConnection,
        server: &mut crate::server::UnbufferedServerConnection,
    ) {
        use std::io::{Read, Write};

        use crate::unbuffered::ConnectionState;

        let mut ciphertext = Vec::new();
        client.writer().write_all(b"request").unwrap();
        client.write_tls(&mut ciphertext).unwrap();
        let ciphertext_len = ciphertext.len();
        let received = server.process_tls_records_borrowed(&mut ciphertext);
        ::core::assert!(::core::matches!(received.state,
            Ok(ConnectionState::BorrowedTraffic(record)) if record.payload == b"request"));
        ::core::assert_eq!(received.discard, ciphertext_len);

        let mut reply = [0; 64];
        let sent = match server.process_tls_records_borrowed(&mut []).state.unwrap() {
            ConnectionState::WriteTraffic(mut output) => {
                Some(output.encrypt(b"reply", &mut reply).unwrap())
            }
            _ => None,
        }
        .unwrap();
        client.read_tls(&mut &reply[..sent]).unwrap();
        client.process_new_packets().unwrap();
        let mut clear = [0; 5];
        client.reader().read_exact(&mut clear).unwrap();
        ::core::assert_eq!(&clear, b"reply");
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_ring_client_hello_drives_the_native_tls_connection() {
        use crate::client::{ClientSessionMemoryCache, ClientSessionStore, Resumption};
        use crate::crypto::ring::default_provider;
        use crate::pki_types::ServerName;
        use crate::server::RingTls13ServerProfile;
        use crate::{CipherSuite, ClientConfig, ClientConnection, HandshakeKind, NamedGroup};

        let server = RingTls13ServerProfile::new(
            server_cert(),
            server_key(),
            Vec::from([b"gateway".to_vec()]),
        )
        .unwrap();
        for suite in [
            CipherSuite::TLS13_AES_128_GCM_SHA256,
            CipherSuite::TLS13_AES_256_GCM_SHA384,
        ] {
            for (retry, streamed) in [(false, false), (false, true), (true, false), (true, true)] {
                let mut provider = default_provider();
                provider.cipher_suites.retain(|item| item.suite() == suite);
                let mut config = ClientConfig::builder_with_provider(provider.into())
                    .with_protocol_versions(&[&version::TLS13])
                    .unwrap()
                    .with_root_certificates(server_test_roots())
                    .with_no_client_auth();
                config.max_fragment_size = Some(512);
                config.alpn_protocols.push(b"gateway".to_vec());
                for letter in b'a'..b'f' {
                    config.alpn_protocols.push([letter; 240].to_vec());
                }
                let name = ServerName::try_from("LOCALHOST").unwrap();
                if retry {
                    let sessions = Arc::new(ClientSessionMemoryCache::new(2));
                    sessions.set_kx_hint(name.clone(), NamedGroup::secp384r1);
                    config.resumption = Resumption::store(sessions);
                }
                let mut client = ClientConnection::new(Arc::new(config), name).unwrap();
                let mut connection = server.start().unwrap();
                advance_ring_server_flight(&mut connection, &mut client, streamed);
                let handshake = if retry {
                    HandshakeKind::FullWithHelloRetryRequest
                } else {
                    HandshakeKind::Full
                };
                ::core::assert_eq!(connection.native().handshake_kind(), Some(handshake));
                if retry {
                    ::core::assert_eq!(client.handshake_kind(), Some(handshake));
                    advance_ring_server_flight(&mut connection, &mut client, streamed);
                }
                let (mut client, mut native) =
                    finish_unbuffered_tls13(client, connection.into_native(), Vec::new()).unwrap();
                ::core::assert_eq!(client.handshake_kind(), Some(handshake));
                ::core::assert_eq!(native.negotiated_cipher_suite().unwrap().suite(), suite);
                ::core::assert_eq!(native.alpn_protocol(), Some(&b"gateway"[..]));
                ::core::assert_eq!(
                    native.core.data.sni.as_ref().map(AsRef::<str>::as_ref),
                    Some("localhost"),
                );
                native_encrypted_request_reply(&mut client, &mut native);
            }
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn typed_ring_client_hello_rejects_syntax_and_record_alignment_like_native() {
        use crate::server::RingTls13ServerProfile;
        use crate::unbuffered::{CLIENT_HELLO_EXTENSION_BITMAP_BYTES, TLS_RECORD_HEADER_BYTES};

        let profile = RingTls13ServerProfile::new(server_cert(), server_key(), Vec::new()).unwrap();
        let mut bad_signatures = minimal_client_hello();
        bad_signatures.signature_schemes = Some(Vec::new());
        let mut bad_compression = minimal_client_hello();
        bad_compression.compression_methods = Vec::from([Compression::from(1)]);

        let cases: [(ClientHelloPayload, &[u8], Error); 3] = [
            (
                bad_signatures,
                &[][..],
                crate::InvalidMessage::NoSignatureSchemes.into(),
            ),
            (
                bad_compression,
                &[][..],
                PeerIncompatible::NullCompressionRequired.into(),
            ),
            (
                minimal_client_hello(),
                &[1, 0, 0, 0][..],
                PeerMisbehaved::KeyEpochWithPendingFragment.into(),
            ),
        ];
        for (hello, remainder, expected) in cases {
            let mut wire = Message {
                version: ProtocolVersion::TLSv1_2,
                payload: MessagePayload::handshake(HandshakeMessagePayload(
                    HandshakePayload::ClientHello(hello),
                )),
            }
            .into_wire_bytes();
            let mut typed = profile.start().unwrap();
            let mut extensions = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
            let mut shares = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
            let (header, body) = wire[TLS_RECORD_HEADER_BYTES..].split_at(4);
            let mut input = typed
                .start_client_hello(header.try_into().unwrap(), &mut extensions, &mut shares)
                .unwrap();
            // The caller still drains the framed message after latching a syntax error.
            let _ = input.push(body);
            ::core::assert_eq!(
                input.prepare(remainder.is_empty()).accept(),
                Err(expected.clone())
            );
            wire.extend_from_slice(remainder);
            let length = u16::try_from(wire.len() - TLS_RECORD_HEADER_BYTES).unwrap();
            wire[3..5].copy_from_slice(&length.to_be_bytes());
            let mut native = profile.start().unwrap().into_native();
            ::core::assert_eq!(
                native.process_tls_records_borrowed(&mut wire).state.err(),
                Some(expected),
            );
        }
    }

    #[cfg(feature = "ring")]
    fn prepare_streamed_client_hello<'connection, 'profile>(
        connection: &'connection mut crate::server::RingTls13ServerConnection<'profile>,
        client: &mut crate::ClientConnection,
    ) -> crate::server::PreparedRingClientHello<'connection, 'profile> {
        use crate::unbuffered::{
            record_wire_len, ConnectionState, CLIENT_HELLO_EXTENSION_BITMAP_BYTES,
            TLS_RECORD_HEADER_BYTES,
        };
        use crate::ContentType;

        let mut wire = Vec::new();
        client.write_tls(&mut wire).unwrap();
        let mut wire = wire.as_mut_slice();
        while wire.first() == Some(&u8::from(ContentType::ChangeCipherSpec)) {
            let record_len = record_wire_len(wire).unwrap().unwrap();
            let (record, rest) = wire.split_at_mut(record_len);
            let status = connection.native().process_tls_records_borrowed(record);
            ::core::assert_eq!(status.discard, record_len);
            ::core::assert!(::core::matches!(
                status.state,
                Ok(ConnectionState::BlockedHandshake)
            ));
            wire = rest;
        }

        let first_len = record_wire_len(wire).unwrap().unwrap();
        let (first, mut wire) = wire.split_at(first_len);
        let (header, mut fragment) = first[TLS_RECORD_HEADER_BYTES..].split_at(4);
        let header: &[u8; 4] = header.try_into().unwrap();
        let prepared = {
            let mut extensions = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
            let mut groups = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
            let mut hello = connection
                .start_client_hello(header, &mut extensions, &mut groups)
                .unwrap();
            let mut remaining = usize::from(u16::from_be_bytes([header[2], header[3]]));
            loop {
                let count = fragment.len().min(remaining);
                let (body, remainder) = fragment.split_at(count);
                for part in body.chunks(37) {
                    hello.push(part).unwrap();
                }
                remaining -= count;
                if remaining == 0 {
                    break hello.prepare(remainder.is_empty());
                }
                let record_len = record_wire_len(wire).unwrap().unwrap();
                let (record, rest) = wire.split_at(record_len);
                ::core::assert_eq!(record[0], u8::from(ContentType::Handshake));
                fragment = &record[TLS_RECORD_HEADER_BYTES..];
                wire = rest;
            }
        };
        ::core::assert!(wire.is_empty());
        prepared
    }

    #[cfg(feature = "ring")]
    fn send_flight_to_client(
        hello: crate::server::PreparedRingClientHello<'_, '_>,
        client: &mut crate::ClientConnection,
    ) {
        send_flight_with_backing(hello, client, None).unwrap();
    }

    #[cfg(feature = "ring")]
    fn send_flight_with_backing(
        hello: crate::server::PreparedRingClientHello<'_, '_>,
        client: &mut crate::ClientConnection,
        storage: Option<Arc<dyn crate::server::RingServerAllocation>>,
    ) -> Result<(), crate::server::RingHandshakeAcceptError> {
        use std::io::{self, Write};

        use crate::server::RING_SERVER_FLIGHT_BUFFER_BYTES;

        struct ClientTransport<'a>(&'a mut crate::ClientConnection);
        impl Write for ClientTransport<'_> {
            fn write(&mut self, mut bytes: &[u8]) -> io::Result<usize> {
                let count = self.0.read_tls(&mut bytes)?;
                self.0.process_new_packets().map_err(io::Error::other)?;
                Ok(count)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut backing = [0; RING_SERVER_FLIGHT_BUFFER_BYTES];
        let mut transport = ClientTransport(client);
        match storage {
            Some(storage) => {
                hello.accept_streamed_with_record_backing(&mut backing, &mut transport, storage)
            }
            None => hello.accept_streamed(&mut backing, &mut transport),
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn ring_finished_reuses_only_authenticated_plaintext_across_records() {
        use crate::crypto::ring::default_provider;
        use crate::server::RingTls13ServerProfile;
        use crate::unbuffered::record_wire_len;
        use crate::{ClientConfig, ClientConnection};

        let mut config = ClientConfig::builder_with_provider(default_provider().into())
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_root_certificates(server_test_roots())
            .with_no_client_auth();
        config.max_fragment_size = Some(32);

        for corrupt in [false, true] {
            let profile =
                RingTls13ServerProfile::new(server_cert(), server_key(), Vec::new()).unwrap();
            let mut connection = profile.start().unwrap();
            let mut client =
                ClientConnection::new(Arc::new(config.clone()), "localhost".try_into().unwrap())
                    .unwrap();
            ::core::assert!(!connection.has_handshaking_keys());
            let hello = prepare_streamed_client_hello(&mut connection, &mut client);
            send_flight_to_client(hello, &mut client);
            ::core::assert!(connection.has_handshaking_keys());

            let mut inbound = Vec::new();
            client.write_tls(&mut inbound).unwrap();
            let mut wire = inbound.as_slice();
            let mut scratch = connection.client_finished().unwrap();
            let mut was_fragmented = false;
            while !wire.is_empty() {
                let length = record_wire_len(wire).unwrap().unwrap();
                let (record, next) = wire.split_at(length);
                wire = next;
                let mut paid = Vec::new();
                paid.resize(scratch.prefix_len(), 0);
                paid.extend_from_slice(record);
                if corrupt && was_fragmented {
                    *paid.last_mut().unwrap() ^= 1;
                    ::core::assert_eq!(scratch.process_record(&mut paid), Err(Error::DecryptError),);
                    ::core::assert_eq!(
                        scratch.process_record(&mut paid),
                        Err(Error::HandshakeNotComplete),
                    );
                    break;
                }
                let complete = scratch.process_record(&mut paid).unwrap();
                ::core::assert_eq!(complete, wire.is_empty());
                was_fragmented |= scratch.prefix_len() > 0;
            }
            ::core::assert!(was_fragmented);
            drop(scratch);
            ::core::assert!(::core::matches!(
                connection.client_finished(),
                Err(Error::HandshakeNotComplete)
            ));
            if !corrupt {
                ::core::assert!(!connection.native().is_handshaking());
                exercise_sealed_traffic(&mut client, connection.into_traffic().unwrap(), None);
            } else {
                ::core::assert!(::core::matches!(
                    connection.into_traffic(),
                    Err(Error::HandshakeNotComplete)
                ));
            }
        }
    }

    #[cfg(feature = "ring")]
    fn exercise_sealed_traffic(
        client: &mut crate::ClientConnection,
        mut traffic: crate::server::RingTls13Traffic,
        fatal: Option<crate::AlertDescription>,
    ) {
        use std::io::{Read, Write};

        use crate::server::RingApplicationRecord;
        use crate::{ContentType, HandshakeType};

        let key_update = [u8::from(HandshakeType::KeyUpdate), 0, 0, 1, 1];
        for (index, fragment) in [&key_update[..4], &key_update[4..]].into_iter().enumerate() {
            let mut wire = [0; 64];
            let header = crate::unbuffered::TLS_RECORD_HEADER_BYTES;
            wire[header..header + fragment.len()].copy_from_slice(fragment);
            let len = client
                .core
                .common_state
                .record_layer
                .encrypt_outgoing_in_place(ContentType::Handshake, fragment.len(), &mut wire)
                .unwrap();
            let mut record = Vec::new();
            record.resize(traffic.prefix_len(), 0);
            record.extend_from_slice(&wire[..len]);
            ::core::assert!(::core::matches!(
                traffic.receive(&mut record),
                Ok(RingApplicationRecord::Control)
            ));
            ::core::assert_eq!(traffic.prefix_len(), if index == 0 { 4 } else { 0 });
        }
        // Advance the actual stock client's write key, replacing the single
        // queued KeyUpdate record with the two previously sent records.
        client.refresh_traffic_keys().unwrap();
        client.write_tls(&mut Vec::new()).unwrap();
        client.writer().write_all(b"request").unwrap();
        let mut wire = Vec::new();
        client.write_tls(&mut wire).unwrap();
        let bounds = wire.as_ptr_range();
        let request = match traffic.receive(&mut wire).unwrap() {
            RingApplicationRecord::Plaintext(request) => Some(request),
            _ => None,
        }
        .expect("borrowed authenticated application data");
        ::core::assert_eq!(&wire[request.clone()], b"request");
        ::core::assert!(bounds.contains(&wire[request].as_ptr()));

        if let Some(fatal) = fatal {
            // Keep the authenticated KeyUpdate response queued. The peer must
            // process the update before the fatal alert, and a short output
            // must not change either record.
            wire.clear();
            if fatal == crate::AlertDescription::BadRecordMac {
                client.writer().write_all(b"rejected").unwrap();
                client.write_tls(&mut wire).unwrap();
                *wire.last_mut().unwrap() ^= 1;
                ::core::assert!(::core::matches!(
                    traffic.receive(&mut wire),
                    Err(Error::DecryptError)
                ));
            } else {
                // A complete handshake of the wrong type must be rejected
                // before attempting to parse that type's body.
                let mut record = [0; 64];
                let offset = crate::unbuffered::TLS_RECORD_HEADER_BYTES;
                record[offset] = u8::from(HandshakeType::ClientHello);
                let n = client
                    .core
                    .common_state
                    .record_layer
                    .encrypt_outgoing_in_place(ContentType::Handshake, 4, &mut record)
                    .unwrap();
                ::core::assert!(::core::matches!(
                    traffic.receive(&mut record[..n]),
                    Err(Error::InvalidMessage(
                        crate::InvalidMessage::UnexpectedMessage("sealed Ring handshake message")
                    )),
                ));
            }
            let mut short = [0xFF; 50];
            let required = match traffic.write_failure_alert(&mut short) {
                Err(crate::unbuffered::EncryptError::InsufficientSize(needed)) => {
                    needed.required_size
                }
                _ => 0,
            };
            ::core::assert_eq!(required, 51);
            ::core::assert_eq!(short, [0xFF; 50]);
            let mut output = [0; 51];
            ::core::assert_eq!(
                traffic.write_failure_alert(&mut output).unwrap(),
                output.len()
            );
            client.read_tls(&mut output.as_slice()).unwrap();
            ::core::assert_eq!(
                client.process_new_packets().err(),
                Some(Error::AlertReceived(fatal)),
            );
            ::core::assert_eq!(traffic.write_failure_alert(&mut output).unwrap(), 0);
            ::core::assert!(::core::matches!(
                traffic.receive(&mut []),
                Err(Error::HandshakeNotComplete),
            ));
            return;
        }

        let mut insufficient = [0xFF; 1];
        ::core::assert!(::core::matches!(
            traffic.write(b"reply", &mut insufficient),
            Err(crate::unbuffered::EncryptError::InsufficientSize(_))
        ));
        ::core::assert_eq!(insufficient, [0xFF]);
        let mut reply = [0; 64];
        let sent = traffic.write(b"reply", &mut reply).unwrap();
        client.read_tls(&mut &reply[..sent]).unwrap();
        client.process_new_packets().unwrap();
        let mut clear = [0; 5];
        client.reader().read_exact(&mut clear).unwrap();
        ::core::assert_eq!(&clear, b"reply");

        client.send_close_notify();
        wire.clear();
        client.write_tls(&mut wire).unwrap();
        ::core::assert!(::core::matches!(
            traffic.receive(&mut wire),
            Ok(RingApplicationRecord::PeerClosed)
        ));
        let mut short = [0xFF; 1];
        ::core::assert!(::core::matches!(
            traffic.close_notify(&mut short),
            Err(crate::unbuffered::EncryptError::InsufficientSize(_))
        ));
        ::core::assert_eq!(short, [0xFF]);
        let sent = traffic.close_notify(&mut reply).unwrap();
        client.read_tls(&mut &reply[..sent]).unwrap();
        ::core::assert!(client.process_new_packets().unwrap().peer_has_closed());
        ::core::assert!(traffic.write(b"closed", &mut reply).is_err());
        ::core::assert!(traffic.close_notify(&mut reply).is_err());
        ::core::assert!(::core::matches!(
            traffic.receive(&mut []),
            Ok(RingApplicationRecord::PeerClosed),
        ));
    }

    #[cfg(feature = "ring")]
    #[test]
    fn funded_ring_keys_use_exact_backing_through_handshake_and_updates() {
        use core::alloc::Layout;
        use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
        use std::sync::Mutex;

        use crate::client::{ClientSessionMemoryCache, ClientSessionStore, Resumption};
        use crate::crypto::ring::default_provider;
        use crate::crypto::ring::tls13::{Tls13MessageDecrypter, Tls13MessageEncrypter};
        use crate::server::tls13::native_tls13_state_layouts;
        use crate::server::{
            RingBackingError, RingHandshakeAcceptError, RingServerAllocation,
            RingTls13ServerProfile,
        };
        use crate::unbuffered::ConnectionState;
        use crate::{ClientConfig, ClientConnection, HandshakeKind, NamedGroup};

        struct ExactBacking {
            limit: usize,
            used: Mutex<[usize; 7]>,
            activity: Mutex<(usize, usize)>,
            unwind_on_denial: bool,
        }

        impl RingServerAllocation for ExactBacking {
            fn acquire(&self, layout: Layout) -> Result<usize, RingBackingError> {
                let mut used = self.used.lock().unwrap();
                let prior: usize = used.iter().sum();
                if prior + layout.size() > self.limit {
                    drop(used);
                    if self.unwind_on_denial {
                        resume_unwind(Box::new("deny the second native allocation"));
                    }
                    return Err(RingBackingError::Denied);
                }
                let slot = used.iter().position(|bytes| *bytes == 0).unwrap();
                used[slot] = layout.size();
                self.activity.lock().unwrap().0 += 1;
                Ok(slot)
            }

            fn release(&self, token: usize) {
                let mut used = self.used.lock().unwrap();
                ::core::assert_ne!(used[token], 0);
                used[token] = 0;
                self.activity.lock().unwrap().1 += 1;
            }
        }

        struct UnwindingTransport;

        impl std::io::Write for UnwindingTransport {
            fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
                resume_unwind(Box::new("transport failed during native output"))
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let write_bytes = Layout::new::<Tls13MessageEncrypter>().size();
        let read_bytes = Layout::new::<Tls13MessageDecrypter>().size();
        let [finished_bytes, traffic_bytes] =
            native_tls13_state_layouts().map(|layout| layout.size());
        let record_capacity = write_bytes + read_bytes;
        let accept_capacity = record_capacity + finished_bytes;
        let emit_capacity = accept_capacity + 2 * 32;
        let traffic_capacity = accept_capacity + traffic_bytes;
        let config = Arc::new(
            ClientConfig::builder_with_provider(default_provider().into())
                .with_protocol_versions(&[&version::TLS13])
                .unwrap()
                .with_root_certificates(server_test_roots())
                .with_no_client_auth(),
        );
        let profile = RingTls13ServerProfile::new(server_cert(), server_key(), Vec::new()).unwrap();

        for (limit, unwind_on_denial, kernel_handoff) in [
            (record_capacity - 1, false, false),
            (record_capacity - 1, true, false),
            (accept_capacity - 1, false, false),
            (emit_capacity - 1, false, false),
            (traffic_capacity - 1, false, false),
            (traffic_capacity, false, false),
            (traffic_capacity, false, true),
        ] {
            let allocator = Arc::new(ExactBacking {
                limit,
                used: Mutex::new([0; 7]),
                activity: Mutex::new((0, 0)),
                unwind_on_denial,
            });
            let mut server = profile.start().unwrap();
            let mut client =
                ClientConnection::new(config.clone(), "localhost".try_into().unwrap()).unwrap();
            let hello = prepare_streamed_client_hello(&mut server, &mut client);
            let result = catch_unwind(AssertUnwindSafe(|| {
                send_flight_with_backing(hello, &mut client, Some(allocator.clone()))
            }));

            if limit < emit_capacity {
                if unwind_on_denial {
                    ::core::assert!(result.is_err());
                } else {
                    ::core::assert!(::core::matches!(
                        result,
                        Ok(Err(RingHandshakeAcceptError::Backing(
                            RingBackingError::Denied
                        )))
                    ));
                }
                let grants = if limit < record_capacity {
                    1
                } else if limit < accept_capacity {
                    2
                } else {
                    4
                };
                ::core::assert_eq!(*allocator.activity.lock().unwrap(), (grants, grants));
                ::core::assert_eq!(*allocator.used.lock().unwrap(), [0; 7]);
                ::core::assert!(!server.native().core.common_state.wants_write());
                continue;
            }

            result.unwrap().unwrap();
            ::core::assert_eq!(
                *allocator.used.lock().unwrap(),
                [write_bytes, read_bytes, finished_bytes, 0, 0, 0, 0],
            );
            if limit < traffic_capacity {
                let mut inbound = Vec::new();
                client.write_tls(&mut inbound).unwrap();
                ::core::assert_eq!(
                    server
                        .native()
                        .process_tls_records_borrowed(&mut inbound)
                        .state
                        .err(),
                    Some(Error::EncryptError),
                );
                ::core::assert_eq!(*allocator.used.lock().unwrap(), [0; 7]);
                ::core::assert_eq!(*allocator.activity.lock().unwrap(), (5, 5));
                continue;
            }

            let (mut client, mut server) =
                finish_unbuffered_tls13(client, server.into_native(), Vec::new()).unwrap();
            if kernel_handoff {
                server.core.common_state.enable_secret_extraction = true;
                let (_, kernel) = server.dangerous_into_kernel_connection().unwrap();
                ::core::assert_eq!(*allocator.activity.lock().unwrap(), (6, 5));
                ::core::assert_eq!(
                    *allocator.used.lock().unwrap(),
                    [0, 0, 0, traffic_bytes, 0, 0, 0]
                );
                drop(kernel);
                ::core::assert_eq!(*allocator.activity.lock().unwrap(), (6, 6));
                ::core::assert_eq!(*allocator.used.lock().unwrap(), [0; 7]);
                continue;
            }
            client.refresh_traffic_keys().unwrap();
            let mut update = Vec::new();
            client.write_tls(&mut update).unwrap();
            let received = server.process_tls_records_borrowed(&mut update);
            ::core::assert!(::core::matches!(
                received.state,
                Ok(ConnectionState::WriteTraffic(_))
            ));
            ::core::assert_eq!(received.discard, update.len());
            native_encrypted_request_reply(&mut client, &mut server);
            ::core::assert_eq!(*allocator.activity.lock().unwrap(), (6, 3));
            ::core::assert_eq!(
                *allocator.used.lock().unwrap(),
                [write_bytes, read_bytes, 0, traffic_bytes, 0, 0, 0],
            );
            drop(server);
            ::core::assert_eq!(*allocator.activity.lock().unwrap(), (6, 6));
            ::core::assert_eq!(*allocator.used.lock().unwrap(), [0; 7]);
        }

        let start_bytes = Layout::new::<crate::server::hs::ExpectClientHello>().size();
        let deframer_bytes =
            crate::msgs::deframer::handshake::HandshakeDeframer::funded_layout().size();
        let capacity = deframer_bytes
            + (2 * start_bytes)
                .max(start_bytes + emit_capacity)
                .max(traffic_capacity);
        let backing = |limit| {
            Arc::new(ExactBacking {
                limit,
                used: Mutex::new([0; 7]),
                activity: Mutex::new((0, 0)),
                unwind_on_denial: false,
            })
        };
        let short = backing(start_bytes - 1);
        ::core::assert!(::core::matches!(
            profile.start_funded(short.clone()),
            Err(Error::EncryptError)
        ));
        ::core::assert_eq!(*short.activity.lock().unwrap(), (0, 0));
        let short_span_table = backing(start_bytes + deframer_bytes - 1);
        ::core::assert!(::core::matches!(
            profile.start_funded(short_span_table.clone()),
            Err(Error::EncryptError)
        ));
        ::core::assert_eq!(*short_span_table.activity.lock().unwrap(), (1, 1));
        ::core::assert_eq!(*short_span_table.used.lock().unwrap(), [0; 7]);
        let mut client =
            ClientConnection::new(config.clone(), "localhost".try_into().unwrap()).unwrap();
        let mut wire = Vec::new();
        client.write_tls(&mut wire).unwrap();
        // Both complete and partial ClientHello frames remain terminal on
        // repeated attempts through the ordinary deframer.
        let partial = [wire[0], wire[1], wire[2], 0, 1, wire[5]].to_vec();
        for mut input in [wire, partial] {
            let ordinary = backing(capacity);
            let mut server = profile.start_funded(ordinary.clone()).unwrap();
            for _ in 0..2 {
                let rejected = server.native().process_tls_records_borrowed(&mut input);
                ::core::assert_eq!(rejected.discard, 0);
                ::core::assert_eq!(rejected.state.err(), Some(Error::EncryptError));
                ::core::assert_eq!(
                    *ordinary.used.lock().unwrap(),
                    [0, deframer_bytes, 0, 0, 0, 0, 0]
                );
            }
            drop(server);
            ::core::assert_eq!(*ordinary.used.lock().unwrap(), [0; 7]);
        }

        let mut fragmented_config = (*config).clone();
        fragmented_config.max_fragment_size = Some(32);
        let application_profile = RingTls13ServerProfile::new(
            server_cert(),
            server_key(),
            Vec::from([b"h2".to_vec(), b"http/1.1".to_vec()]),
        )
        .unwrap();
        for (alpn, corrupt, fatal, refresh) in [
            (b"http/1.1".as_slice(), false, None, false),
            (b"h2", false, None, false),
            (
                b"h2",
                false,
                Some(crate::AlertDescription::BadRecordMac),
                false,
            ),
            (
                b"h2",
                false,
                Some(crate::AlertDescription::UnexpectedMessage),
                false,
            ),
            (b"h2", false, None, true),
            (b"h2", true, None, false),
        ] {
            let mut client_config = fragmented_config.clone();
            client_config.alpn_protocols = Vec::from([alpn.to_vec()]);
            let funded = backing(capacity);
            let mut server = application_profile.start_funded(funded.clone()).unwrap();
            let mut client =
                ClientConnection::new(Arc::new(client_config), "localhost".try_into().unwrap())
                    .unwrap();
            let hello = prepare_streamed_client_hello(&mut server, &mut client);
            send_flight_with_backing(hello, &mut client, None).unwrap();
            let mut inbound = Vec::new();
            client.write_tls(&mut inbound).unwrap();
            let mut wire = inbound.as_slice();
            let mut finished = server.client_finished().unwrap();
            let mut saw_prefix = false;
            let mut authenticated = false;
            while !wire.is_empty() {
                let len = crate::unbuffered::record_wire_len(wire).unwrap().unwrap();
                let (record, next) = wire.split_at(len);
                wire = next;
                let mut backing = Vec::new();
                backing.resize(finished.prefix_len(), 0);
                backing.extend_from_slice(record);
                if corrupt && saw_prefix {
                    *backing.last_mut().unwrap() ^= 1;
                    ::core::assert_eq!(
                        finished.process_record(&mut backing),
                        Err(Error::DecryptError)
                    );
                    ::core::assert_eq!(
                        finished.process_record(&mut backing),
                        Err(Error::HandshakeNotComplete),
                    );
                    break;
                }
                authenticated = finished.process_record(&mut backing).unwrap();
                ::core::assert_eq!(authenticated, wire.is_empty());
                saw_prefix |= finished.prefix_len() > 0;
            }
            ::core::assert!(saw_prefix);
            ::core::assert_eq!(authenticated, !corrupt);
            drop(finished);

            if corrupt {
                let active = *funded.used.lock().unwrap();
                ::core::assert_eq!(
                    active.iter().sum::<usize>(),
                    deframer_bytes + record_capacity
                );
                let alert = server.native().process_tls_records_borrowed(&mut []);
                ::core::assert_eq!(alert.discard, 0);
                let mut output = [0; 64];
                let alert_bytes = match alert.state {
                    Ok(ConnectionState::EncodeTlsData(mut alert)) => {
                        Some(alert.encode(&mut output).unwrap())
                    }
                    _ => None,
                }
                .unwrap();
                client.read_tls(&mut &output[..alert_bytes]).unwrap();
                ::core::assert_eq!(
                    client.process_new_packets().err(),
                    Some(Error::AlertReceived(crate::AlertDescription::BadRecordMac)),
                );
                let repeated = server.native().process_tls_records_borrowed(&mut inbound);
                ::core::assert_eq!(repeated.discard, 0);
                ::core::assert_eq!(repeated.state.err(), Some(Error::DecryptError));
                ::core::assert!(::core::matches!(
                    server.into_traffic(),
                    Err(Error::HandshakeNotComplete),
                ));
            } else {
                ::core::assert_eq!(client.alpn_protocol(), Some(alpn));
                ::core::assert_eq!(server.native().alpn_protocol(), Some(alpn));
                if refresh {
                    use std::io::Read;
                    // Trigger the real WriteTraffic refresh path without sending
                    // enough application records to exhaust the original epoch.
                    server
                        .native()
                        .core
                        .common_state
                        .refresh_traffic_keys_pending = true;
                    let mut traffic = server.into_traffic().unwrap();
                    let mut short = [0xFF; 53];
                    ::core::assert!(::core::matches!(
                        traffic.write(b"reply", &mut short),
                        Err(crate::unbuffered::EncryptError::InsufficientSize(_)),
                    ));
                    ::core::assert_eq!(short, [0xFF; 53]);
                    let mut output = [0; 54];
                    ::core::assert_eq!(traffic.write(b"reply", &mut output).unwrap(), output.len());
                    client.read_tls(&mut output.as_slice()).unwrap();
                    client.process_new_packets().unwrap();
                    let mut clear = [0; 5];
                    client.reader().read_exact(&mut clear).unwrap();
                    ::core::assert_eq!(&clear, b"reply");
                } else {
                    exercise_sealed_traffic(&mut client, server.into_traffic().unwrap(), fatal);
                }
            }
            ::core::assert_eq!(*funded.used.lock().unwrap(), [0; 7]);
            let (granted, returned) = *funded.activity.lock().unwrap();
            ::core::assert_eq!(granted, returned);
        }

        let native = backing(capacity);
        let foreign = backing(capacity);
        let mut server = profile.start_funded(native.clone()).unwrap();
        let mut client =
            ClientConnection::new(config.clone(), "localhost".try_into().unwrap()).unwrap();
        let hello = prepare_streamed_client_hello(&mut server, &mut client);
        ::core::assert!(::core::matches!(
            send_flight_with_backing(hello, &mut client, Some(foreign.clone())),
            Err(RingHandshakeAcceptError::Backing(
                RingBackingError::ForeignOwner
            ))
        ));
        ::core::assert_eq!(*native.activity.lock().unwrap(), (2, 0));
        ::core::assert_eq!(*foreign.activity.lock().unwrap(), (0, 0));

        let name = crate::pki_types::ServerName::try_from("localhost").unwrap();
        let sessions = Arc::new(ClientSessionMemoryCache::new(2));
        sessions.set_kx_hint(name.clone(), NamedGroup::secp384r1);
        let mut retry_config = (*config).clone();
        retry_config.resumption = Resumption::store(sessions);
        let mut client = ClientConnection::new(Arc::new(retry_config), name).unwrap();
        let first = prepare_streamed_client_hello(&mut server, &mut client);
        send_flight_with_backing(first, &mut client, None).unwrap();
        ::core::assert_eq!(
            client.handshake_kind(),
            Some(HandshakeKind::FullWithHelloRetryRequest)
        );
        ::core::assert_eq!(*native.activity.lock().unwrap(), (3, 1));
        let second = prepare_streamed_client_hello(&mut server, &mut client);
        send_flight_with_backing(second, &mut client, None).unwrap();
        let (mut client, mut server) =
            finish_unbuffered_tls13(client, server.into_native(), Vec::new()).unwrap();
        native_encrypted_request_reply(&mut client, &mut server);
        ::core::assert_eq!(*native.activity.lock().unwrap(), (9, 5));
        drop(server);
        ::core::assert_eq!(*native.activity.lock().unwrap(), (9, 9));
        ::core::assert_eq!(*native.used.lock().unwrap(), [0; 7]);

        use crate::crypto::ring::kx_group::{SECP256R1, SECP384R1};
        for (kx, public_bytes, secret_bytes) in [(SECP256R1, 65, 32), (SECP384R1, 97, 48)] {
            let mut provider = default_provider();
            provider.kx_groups = Vec::from([kx]);
            let config = Arc::new(
                ClientConfig::builder_with_provider(provider.into())
                    .with_protocol_versions(&[&version::TLS13])
                    .unwrap()
                    .with_root_certificates(server_test_roots())
                    .with_no_client_auth(),
            );
            let exact = accept_capacity + public_bytes + secret_bytes;
            for limit in [exact - 1, exact] {
                let allocator = backing(limit);
                let mut server = profile.start().unwrap();
                let mut client =
                    ClientConnection::new(config.clone(), "localhost".try_into().unwrap()).unwrap();
                let hello = prepare_streamed_client_hello(&mut server, &mut client);
                let result = send_flight_with_backing(hello, &mut client, Some(allocator.clone()));
                if limit == exact {
                    result.unwrap();
                    ::core::assert_eq!(*allocator.activity.lock().unwrap(), (5, 2));
                } else {
                    ::core::assert!(::core::matches!(
                        result,
                        Err(RingHandshakeAcceptError::Backing(RingBackingError::Denied))
                    ));
                    ::core::assert_eq!(*allocator.activity.lock().unwrap(), (4, 4));
                    ::core::assert!(!server.native().core.common_state.wants_write());
                }
                drop(server);
                ::core::assert_eq!(*allocator.used.lock().unwrap(), [0; 7]);
            }
        }

        let allocator = Arc::new(ExactBacking {
            limit: emit_capacity,
            used: Mutex::new([0; 7]),
            activity: Mutex::new((0, 0)),
            unwind_on_denial: false,
        });
        let mut server = profile.start().unwrap();
        let mut client = ClientConnection::new(config, "localhost".try_into().unwrap()).unwrap();
        let hello = prepare_streamed_client_hello(&mut server, &mut client);
        let caught = catch_unwind(AssertUnwindSafe(|| {
            hello.accept_streamed_with_record_backing(
                &mut [0; crate::server::RING_SERVER_FLIGHT_BUFFER_BYTES],
                &mut UnwindingTransport,
                allocator.clone(),
            )
        }));
        ::core::assert!(caught.is_err());
        ::core::assert_eq!(*allocator.activity.lock().unwrap(), (5, 5));
        ::core::assert_eq!(*allocator.used.lock().unwrap(), [0; 7]);
        ::core::assert!(!server.native().core.common_state.wants_write());
    }

    #[cfg(feature = "ring")]
    fn advance_ring_server_flight(
        connection: &mut crate::server::RingTls13ServerConnection<'_>,
        client: &mut crate::ClientConnection,
        streamed: bool,
    ) {
        let hello = prepare_streamed_client_hello(connection, client);
        if streamed {
            send_flight_to_client(hello, client);
        } else {
            hello.accept().unwrap();
            transfer_ring_server_flight(connection.native(), client);
        }
    }

    #[cfg(feature = "ring")]
    fn transfer_ring_server_flight(
        server: &mut crate::server::UnbufferedServerConnection,
        client: &mut crate::ClientConnection,
    ) {
        use crate::unbuffered::ConnectionState;
        let mut output = Vec::new();
        loop {
            match server.process_tls_records_borrowed(&mut []).state.unwrap() {
                ConnectionState::EncodeTlsData(mut record) => {
                    let offset = output.len();
                    output.resize(offset + 32 * 1024, 0);
                    let written = record.encode(&mut output[offset..]).unwrap();
                    output.truncate(offset + written);
                }
                ConnectionState::TransmitTlsData(status) => {
                    client.read_tls(&mut output.as_slice()).unwrap();
                    client.process_new_packets().unwrap();
                    status.done();
                    return;
                }
                _ => return,
            }
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn native_streamed_flight_preserves_large_valid_certificate_chains() {
        use crate::crypto::ring::default_provider;
        use crate::server::RingTls13ServerProfile;
        use crate::{ClientConfig, ClientConnection};

        let config = Arc::new(
            ClientConfig::builder_with_provider(default_provider().into())
                .with_protocol_versions(&[&version::TLS13])
                .unwrap()
                .with_root_certificates(server_test_roots())
                .with_no_client_auth(),
        );
        for count in [18, 74] {
            let mut certs = server_cert();
            certs.resize(count, certs[1].clone());
            let profile = RingTls13ServerProfile::new(certs, server_key(), Vec::new()).unwrap();
            let mut server = profile.start().unwrap();
            let mut client =
                ClientConnection::new(config.clone(), "localhost".try_into().unwrap()).unwrap();
            let hello = prepare_streamed_client_hello(&mut server, &mut client);
            send_flight_to_client(hello, &mut client);
            let (mut client, mut server) =
                finish_unbuffered_tls13(client, server.into_native(), Vec::new()).unwrap();
            ::core::assert_eq!(client.peer_certificates().unwrap().len(), count);
            native_encrypted_request_reply(&mut client, &mut server);
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_server_flight_aborts_native_output_after_partial_transport_failure() {
        use std::io::{self, Write};

        use crate::crypto::ring::default_provider;
        use crate::server::{
            RingHandshakeAcceptError, RingTls13ServerProfile, RING_SERVER_FLIGHT_BUFFER_BYTES,
        };
        use crate::{ClientConfig, ClientConnection};

        struct PartialWriter(bool);
        impl Write for PartialWriter {
            fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
                if self.0 {
                    Err(io::ErrorKind::BrokenPipe.into())
                } else {
                    self.0 = true;
                    Ok(1)
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let config = ClientConfig::builder_with_provider(default_provider().into())
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_root_certificates(server_test_roots())
            .with_no_client_auth();
        let mut client =
            ClientConnection::new(config.into(), "localhost".try_into().unwrap()).unwrap();
        let profile = RingTls13ServerProfile::new(server_cert(), server_key(), Vec::new()).unwrap();
        let mut server = profile.start().unwrap();
        let hello = prepare_streamed_client_hello(&mut server, &mut client);
        let result = hello.accept_streamed(
            &mut [0; RING_SERVER_FLIGHT_BUFFER_BYTES],
            &mut PartialWriter(false),
        );
        ::core::assert!(::core::matches!(
            result,
            Err(RingHandshakeAcceptError::Transport(err)) if err.kind() == io::ErrorKind::BrokenPipe,
        ));
        ::core::assert_eq!(
            server.native().core.state.as_ref().err(),
            Some(&Error::EncryptError),
        );
        ::core::assert!(!server.native().core.common_state.wants_write());
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_extension_facts_use_the_real_server_policy_order() {
        use crate::crypto::ring::default_provider;
        use crate::msgs::handshake::{ClientHelloCertificateTypes, ServerExtensionsInput};
        use crate::server::hs::{ClientHelloExtensionOffers, ExtensionProcessing};

        let mut config = ServerConfig::builder_with_provider(default_provider().into())
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();
        config.alpn_protocols.push(b"gateway".to_vec());
        let protocol = config.alpn_protocols[0].as_slice();

        for (alpn, cert_types, expected) in [
            (
                Some(None),
                ClientHelloCertificateTypes {
                    x509: false,
                    raw_public_key: true,
                },
                Err(Error::NoApplicationProtocol),
            ),
            (
                None,
                ClientHelloCertificateTypes {
                    x509: false,
                    raw_public_key: true,
                },
                Err(PeerIncompatible::IncorrectCertificateTypeExtension.into()),
            ),
            (
                Some(Some(protocol)),
                ClientHelloCertificateTypes {
                    x509: true,
                    raw_public_key: false,
                },
                Ok(()),
            ),
        ] {
            let mut common = CommonState::new(Side::Server);
            common.negotiated_version = Some(ProtocolVersion::TLSv1_3);
            let mut cx = Context {
                common: &mut common,
                data: &mut ServerConnectionData::default(),
                sendable_plaintext: None,
                borrowed_plaintext: None,
            };
            let mut reply = ExtensionProcessing::new(ServerExtensionsInput::default());
            let mut ocsp = Some(&b"ocsp"[..]);
            ::core::assert_eq!(
                reply.process_offers(
                    &config,
                    &mut cx,
                    &mut ocsp,
                    ClientHelloExtensionOffers {
                        alpn,
                        quic_parameters: None,
                        dns_name_offered: true,
                        certificate_status_requested: true,
                        server_certificate_types: cert_types,
                        client_certificate_types: ClientHelloCertificateTypes::default(),
                    },
                    false,
                ),
                expected,
            );
            if expected.is_ok() {
                ::core::assert_eq!(common.alpn_protocol(), Some(protocol));
                ::core::assert_eq!(reply.extensions.server_name_ack, Some(()));
                ::core::assert_eq!(
                    reply.extensions.server_certificate_type,
                    Some(CertificateType::X509),
                );
                ::core::assert_eq!(ocsp, Some(&b"ocsp"[..]));
            }
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn psk_offer_policy_follows_the_retry_and_checks_modes_before_counts() {
        let config = Arc::new(
            ServerConfig::builder_with_provider(crate::crypto::ring::default_provider().into())
                .with_protocol_versions(&[&version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(server_cert(), server_key())
                .unwrap(),
        );
        let encode = |hello| {
            Message {
                version: ProtocolVersion::TLSv1_3,
                payload: MessagePayload::handshake(HandshakeMessagePayload(
                    HandshakePayload::ClientHello(hello),
                )),
            }
            .into_wire_bytes()
        };

        for (modes, expected) in [
            (None, PeerMisbehaved::MissingPskModesExtension),
            (
                Some(PskKeyExchangeModes {
                    psk: false,
                    psk_dhe: true,
                }),
                PeerMisbehaved::PskExtensionWithMismatchedIdsAndBinders,
            ),
        ] {
            let mut first = minimal_client_hello();
            let mut psk = PresharedKeyOffer::new(
                PresharedKeyIdentity::new(Vec::from([0x42]), 0),
                Vec::from([0x45; 32]),
            );
            psk.identities
                .push(PresharedKeyIdentity::new(Vec::from([0x52]), 0));
            first.extensions.preshared_key_offer = Some(psk);
            first.extensions.preshared_key_modes = modes;
            let second = first.clone();
            first.extensions.key_shares = Some(Vec::new());

            let mut server = ServerConnection::new(config.clone()).unwrap();
            server.read_tls(&mut encode(first).as_slice()).unwrap();
            server.process_new_packets().unwrap();
            ::core::assert_eq!(
                server.handshake_kind(),
                Some(crate::HandshakeKind::FullWithHelloRetryRequest)
            );
            server.read_tls(&mut encode(second).as_slice()).unwrap();
            ::core::assert_eq!(server.process_new_packets().unwrap_err(), expected.into());
        }
    }

    #[test]
    fn unbuffered_tls13_reads_authenticated_bytes_from_the_input_record() -> Result<(), Error> {
        use std::io::Write;

        use crate::unbuffered::{record_wire_len, ConnectionState, TLS_RECORD_HEADER_BYTES};

        let (mut client, mut server) = unbuffered_tls13_pair()?;
        let mut inbound = Vec::new();
        let full_record = [0x5a; 16 * 1024];
        let valid_records = [full_record.as_slice(), b"next".as_slice()];
        for plaintext in valid_records.into_iter().chain([b"tampered".as_slice()]) {
            client.writer().write_all(plaintext).unwrap();
            client.write_tls(&mut inbound).unwrap();
        }
        let mut received = &mut inbound[..];
        for plaintext in valid_records {
            let record_size = record_wire_len(received).unwrap().unwrap();
            let plaintext_start = received[TLS_RECORD_HEADER_BYTES..].as_ptr();
            let status = server.process_tls_records_borrowed(received);
            ::core::assert_eq!(status.discard, record_size);
            let ConnectionState::BorrowedTraffic(record) = status.state.unwrap() else {
                return Err(Error::General("expected borrowed application data".into()));
            };
            ::core::assert_eq!(record.payload, plaintext);
            ::core::assert_eq!(record.payload.as_ptr(), plaintext_start);
            ::core::assert_eq!(record.discard, 0);
            received = &mut received[record_size..];
        }
        *received.last_mut().unwrap() ^= 1;
        ::core::assert_eq!(
            server
                .process_tls_records_borrowed(received)
                .state
                .unwrap_err(),
            Error::DecryptError,
        );
        Ok(())
    }

    #[test]
    fn unbuffered_tls13_direct_close_retries_and_drains_the_peer() -> Result<(), Error> {
        use crate::unbuffered::{record_wire_len, ConnectionState, EncryptError};

        let (mut client, mut server) = unbuffered_tls13_pair()?;
        let mut inbound = Vec::new();
        client.refresh_traffic_keys()?;
        client.write_tls(&mut inbound).unwrap();
        let update_bytes = inbound.len();

        let mut output = [0x5a; 64];
        let status = server.process_tls_records_borrowed(&mut inbound);
        ::core::assert_eq!(status.discard, update_bytes);
        let ConnectionState::WriteTraffic(mut traffic) = status.state? else {
            return Err(Error::General("expected an established TLS server".into()));
        };
        let Err(EncryptError::InsufficientSize(size)) =
            traffic.write_close_notify(&mut output[..1])
        else {
            return Err(Error::General(
                "expected an unchanged short-close retry".into(),
            ));
        };
        ::core::assert_eq!(output, [0x5a; 64]);
        ::core::assert!(!server.has_sent_close_notify);

        let ConnectionState::WriteTraffic(mut traffic) =
            server.process_tls_records_borrowed(&mut []).state?
        else {
            return Err(Error::General("short close queued an alert".into()));
        };
        let length = traffic.write_close_notify(&mut output).unwrap();
        ::core::assert_eq!(length, size.required_size);
        let update_len = record_wire_len(&output)?.unwrap();
        ::core::assert!(update_len < length);
        ::core::assert_eq!(
            record_wire_len(&output[update_len..])?,
            Some(length - update_len)
        );
        ::core::assert!(output[length..].iter().all(|&byte| byte == 0x5a));
        ::core::assert_eq!(traffic.write_close_notify(&mut output).unwrap(), 0);
        client.read_tls(&mut &output[..length]).unwrap();
        ::core::assert!(client.process_new_packets()?.peer_has_closed());

        inbound.clear();
        client.send_close_notify();
        client.write_tls(&mut inbound).unwrap();
        let peer_close_bytes = inbound.len();
        let status = server.process_tls_records_borrowed(&mut inbound);
        ::core::assert_eq!(status.discard, peer_close_bytes);
        ::core::assert!(::core::matches!(status.state?, ConnectionState::PeerClosed));
        ::core::assert!(::core::matches!(
            server.process_tls_records_borrowed(&mut []).state?,
            ConnectionState::Closed
        ));
        Ok(())
    }

    #[cfg(feature = "tls12")]
    #[test]
    fn test_server_rejects_no_extended_master_secret_extension_when_require_ems_or_fips() {
        let provider = super::provider::default_provider();
        let mut config = ServerConfig::builder_with_provider(provider.into())
            .with_protocol_versions(&[&version::TLS12])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();

        if config.provider.fips() {
            assert!(config.require_ems);
        } else {
            config.require_ems = true;
        }
        let mut conn = ServerConnection::new(config.into()).unwrap();

        let mut ch = minimal_client_hello();
        ch.extensions.extended_master_secret_request.take();
        let ch = Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::handshake(HandshakeMessagePayload(
                HandshakePayload::ClientHello(ch),
            )),
        };
        conn.read_tls(&mut ch.into_wire_bytes().as_slice()).unwrap();

        assert_eq!(
            conn.process_new_packets(),
            Err(Error::PeerIncompatible(
                PeerIncompatible::ExtendedMasterSecretExtensionRequired
            ))
        );
    }

    #[cfg(feature = "tls12")]
    #[test]
    fn server_picks_ffdhe_group_when_clienthello_has_no_ffdhe_group_in_groups_ext() {
        let config = ServerConfig::builder_with_provider(ffdhe_provider().into())
            .with_protocol_versions(&[&version::TLS12])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();

        let mut ch = minimal_client_hello();
        ch.cipher_suites
            .push(TLS_DHE_RSA_WITH_AES_128_GCM_SHA256.suite());

        server_chooses_ffdhe_group_for_client_hello(
            ServerConnection::new(config.into()).unwrap(),
            ch,
        );
    }

    #[cfg(feature = "tls12")]
    #[test]
    fn server_picks_ffdhe_group_when_clienthello_has_no_groups_ext() {
        let config = ServerConfig::builder_with_provider(ffdhe_provider().into())
            .with_protocol_versions(&[&version::TLS12])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();

        let mut ch = minimal_client_hello();
        ch.cipher_suites
            .push(TLS_DHE_RSA_WITH_AES_128_GCM_SHA256.suite());
        ch.extensions.named_groups.take();

        server_chooses_ffdhe_group_for_client_hello(
            ServerConnection::new(config.into()).unwrap(),
            ch,
        );
    }

    #[cfg(feature = "tls12")]
    #[test]
    fn server_accepts_client_with_no_ecpoints_extension_and_only_ffdhe_cipher_suites() {
        let config = ServerConfig::builder_with_provider(ffdhe_provider().into())
            .with_protocol_versions(&[&version::TLS12])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();

        let mut ch = minimal_client_hello();
        ch.cipher_suites
            .push(TLS_DHE_RSA_WITH_AES_128_GCM_SHA256.suite());
        ch.extensions.ec_point_formats.take();

        server_chooses_ffdhe_group_for_client_hello(
            ServerConnection::new(config.into()).unwrap(),
            ch,
        );
    }

    fn server_chooses_ffdhe_group_for_client_hello(
        mut conn: ServerConnection,
        client_hello: ClientHelloPayload,
    ) {
        let ch = Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::handshake(HandshakeMessagePayload(
                HandshakePayload::ClientHello(client_hello),
            )),
        };
        conn.read_tls(&mut ch.into_wire_bytes().as_slice()).unwrap();
        conn.process_new_packets().unwrap();

        let KxState::Start(skxg) = &conn.kx_state else {
            panic!("unexpected kx_state");
        };
        assert_eq!(skxg.name(), FAKE_FFDHE_GROUP.name());
    }

    #[test]
    fn test_server_requiring_rpk_client_rejects_x509_client() {
        let mut ch = minimal_client_hello();
        ch.extensions.client_certificate_types = Some(vec![CertificateType::X509]);
        let ch = Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::handshake(HandshakeMessagePayload(
                HandshakePayload::ClientHello(ch),
            )),
        };

        let mut conn = ServerConnection::new(server_config_for_rpk().into()).unwrap();
        conn.read_tls(&mut ch.into_wire_bytes().as_slice()).unwrap();
        assert_eq!(
            conn.process_new_packets().unwrap_err(),
            PeerIncompatible::IncorrectCertificateTypeExtension.into(),
        );
    }

    #[test]
    fn test_rpk_only_server_rejects_x509_only_client() {
        let mut ch = minimal_client_hello();
        ch.extensions.server_certificate_types = Some(vec![CertificateType::X509]);
        let ch = Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::handshake(HandshakeMessagePayload(
                HandshakePayload::ClientHello(ch),
            )),
        };

        let mut conn = ServerConnection::new(server_config_for_rpk().into()).unwrap();
        conn.read_tls(&mut ch.into_wire_bytes().as_slice()).unwrap();
        assert_eq!(
            conn.process_new_packets().unwrap_err(),
            PeerIncompatible::IncorrectCertificateTypeExtension.into(),
        );
    }

    #[test]
    fn second_client_hello_cannot_withdraw_psk_offer() {
        // Per RFC 9846 section 4.2.2, dropping a PreSharedKey offer is not one of the
        // changes a client may make after a HelloRetryRequest.
        let config =
            ServerConfig::builder_with_provider(super::provider::default_provider().into())
                .with_protocol_versions(&[&version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(server_cert(), server_key())
                .unwrap();
        let mut conn = ServerConnection::new(config.into()).unwrap();

        let encode = |hello| {
            Message {
                version: ProtocolVersion::TLSv1_3,
                payload: MessagePayload::handshake(HandshakeMessagePayload(
                    HandshakePayload::ClientHello(hello),
                )),
            }
            .into_wire_bytes()
        };

        // this hello offers a PSK, but no key share for a group we support, so
        // it draws a HelloRetryRequest.
        let mut first = minimal_client_hello();
        first.extensions.key_shares = Some(vec![]);
        first.extensions.preshared_key_modes = Some(PskKeyExchangeModes {
            psk_dhe: true,
            psk: false,
        });
        first.extensions.preshared_key_offer = Some(PresharedKeyOffer::new(
            PresharedKeyIdentity::new(vec![0u8; 16], 0),
            vec![0u8; 32],
        ));
        conn.read_tls(&mut encode(first).as_slice()).unwrap();
        conn.process_new_packets().unwrap();

        // the second hello follows the retry, but drops the PSK offer entirely.
        let mut second = minimal_client_hello();
        second.extensions.preshared_key_modes = Some(PskKeyExchangeModes {
            psk_dhe: true,
            psk: false,
        });
        conn.read_tls(&mut encode(second).as_slice()).unwrap();

        assert_eq!(
            conn.process_new_packets().unwrap_err(),
            PeerMisbehaved::MissingPskExtensionInSecondClientHello.into(),
        );
    }

    #[test]
    fn second_client_hello_preserves_the_lowercase_sni_and_trailing_dot() {
        let config = Arc::new(
            ServerConfig::builder_with_provider(super::provider::default_provider().into())
                .with_protocol_versions(&[&version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(server_cert(), server_key())
                .unwrap(),
        );
        let encode = |hello| {
            Message {
                version: ProtocolVersion::TLSv1_3,
                payload: MessagePayload::handshake(HandshakeMessagePayload(
                    HandshakePayload::ClientHello(hello),
                )),
            }
            .into_wire_bytes()
        };
        let name = |host| {
            ServerNamePayload::SingleDnsName(crate::pki_types::DnsName::try_from(host).unwrap())
        };
        for (second_name, expected) in [
            (Some("example.TEST."), None),
            (
                Some("example.test"),
                Some(PeerMisbehaved::ServerNameDifferedOnRetry.into()),
            ),
            (None, Some(PeerMisbehaved::ServerNameDifferedOnRetry.into())),
        ] {
            let mut conn = ServerConnection::new(config.clone()).unwrap();
            let mut first = minimal_client_hello();
            first.extensions.key_shares = Some(Vec::new());
            first.extensions.server_name = Some(name("ExAmPle.test."));
            conn.read_tls(&mut encode(first).as_slice()).unwrap();
            conn.process_new_packets().unwrap();
            ::core::assert_eq!(conn.server_name(), Some("example.test."));
            ::core::assert_eq!(
                conn.handshake_kind(),
                Some(crate::HandshakeKind::FullWithHelloRetryRequest)
            );

            let mut second = minimal_client_hello();
            second.extensions.server_name = second_name.map(name);
            conn.read_tls(&mut encode(second).as_slice()).unwrap();
            ::core::assert_eq!(conn.process_new_packets().err(), expected);
            ::core::assert_eq!(conn.server_name(), Some("example.test."));
        }
    }

    #[cfg(feature = "ring")]
    fn encoded_handshake<'a>(message: &'a Message<'_>) -> &'a [u8] {
        match &message.payload {
            MessagePayload::Handshake { encoded, .. } => Some(encoded.bytes()),
            _ => None,
        }
        .unwrap()
    }

    #[cfg(feature = "ring")]
    fn select_streamed_ring_offers(encoded: &[u8]) -> crate::server::RingTls13ServerSelection {
        use crate::unbuffered::{
            ClientHelloExtensionStep, ClientHelloExtensionStream, RingClientHelloGroups,
            RingClientHelloPrefix, CLIENT_HELLO_EXTENSION_BITMAP_BYTES,
        };
        let body = &encoded[4..];
        let mut prefix = RingClientHelloPrefix::new(body.len().try_into().unwrap());
        let mut extensions = &body[body.len()..];
        for (index, piece) in body.chunks(7).enumerate() {
            if let Some(rest) = prefix.push(piece).unwrap() {
                extensions = &body[index * 7 + piece.len() - rest.len()..];
                break;
            }
        }
        let prefix = prefix.finish().unwrap();
        let mut seen = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut scanner = ClientHelloExtensionStream::new(extensions.len(), &mut seen);
        let mut groups = None;
        let mut reducer = None;
        let mut complete = false;
        for mut piece in extensions.chunks(5).chain([&[][..]]) {
            loop {
                match scanner.push(piece).unwrap() {
                    ClientHelloExtensionStep::NeedMore => break,
                    ClientHelloExtensionStep::End => {
                        complete = true;
                        break;
                    }
                    ClientHelloExtensionStep::Body {
                        typ,
                        offset,
                        body_len,
                        bytes,
                        rest,
                        ..
                    } => {
                        if typ == 10 {
                            if offset == 0 {
                                reducer = Some(RingClientHelloGroups::decoder(body_len));
                            }
                            reducer.as_mut().unwrap().push(bytes).unwrap();
                            if offset + bytes.len() == body_len {
                                groups = Some(reducer.take().unwrap().finish().unwrap());
                            }
                        }
                        piece = rest;
                    }
                }
            }
        }
        ::core::assert!(complete && reducer.is_none());
        let algorithm = crate::SignatureAlgorithm::RSA;
        ::core::assert_eq!(
            crate::server::RingTls13ServerSelection::choose(&prefix, None, algorithm).err(),
            Some(PeerIncompatible::NoKxGroupsInCommon)
        );
        crate::server::RingTls13ServerSelection::choose(&prefix, groups.as_ref(), algorithm)
            .unwrap()
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_ring_selection_matches_the_real_server_and_retry_transcript() {
        use crate::crypto::ring::{default_provider, DEFAULT_KX_GROUPS};
        use crate::hash_hs::HandshakeHashBuffer;
        use crate::msgs::deframer::DeframerIter;

        let config = Arc::new(
            ServerConfig::builder_with_provider(default_provider().into())
                .with_protocol_versions(&[&version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(server_cert(), server_key())
                .unwrap(),
        );
        let group = DEFAULT_KX_GROUPS
            .iter()
            .find(|group| group.name() == NamedGroup::secp384r1)
            .unwrap();
        let hello_message = |hello| Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::handshake(HandshakeMessagePayload(
                HandshakePayload::ClientHello(hello),
            )),
        };
        for (preferred, alternative) in [
            (
                CipherSuite::TLS13_AES_256_GCM_SHA384,
                CipherSuite::TLS13_AES_128_GCM_SHA256,
            ),
            (
                CipherSuite::TLS13_AES_128_GCM_SHA256,
                CipherSuite::TLS13_AES_256_GCM_SHA384,
            ),
        ] {
            let mut server = ServerConnection::new(config.clone()).unwrap();
            let mut first = minimal_client_hello();
            first.cipher_suites = Vec::from([
                CipherSuite::Unknown(0xfafa),
                preferred,
                alternative,
                preferred,
            ]);
            first.extensions.named_groups = Some(Vec::from([
                NamedGroup::Unknown(0xfafa),
                group.name(),
                NamedGroup::X25519,
            ]));
            first.extensions.key_shares = Some(Vec::new());
            let mut second = first.clone();
            let exchange = group.start().unwrap();
            second.extensions.key_shares = Some(Vec::from([KeyShareEntry::new(
                group.name(),
                exchange.pub_key().to_vec(),
            )]));

            let first = hello_message(first);
            let selected = select_streamed_ring_offers(encoded_handshake(&first));
            ::core::assert_eq!(selected.cipher_suite(), preferred);
            ::core::assert_eq!(selected.key_exchange_group(), group.name());
            ::core::assert_eq!(
                selected.check_retry_suite(alternative),
                Err(PeerMisbehaved::CipherSuiteDifferedOnRetry)
            );
            let provider = selected.suite.common.hash_provider;
            let mut message_hash = HandshakeHashBuffer::new().start_hash(provider);
            let mut stream_hash = HandshakeHashBuffer::new().start_hash(provider);
            message_hash.add_message(&first);
            for bytes in encoded_handshake(&first).chunks(11) {
                stream_hash.add(bytes);
            }
            ::core::assert_eq!(
                message_hash.current_hash().as_ref(),
                stream_hash.current_hash().as_ref()
            );

            server
                .read_tls(&mut first.into_wire_bytes().as_slice())
                .unwrap();
            server.process_new_packets().unwrap();
            let mut server_wire = Vec::new();
            server.write_tls(&mut server_wire).unwrap();
            let retry = Message::try_from(
                DeframerIter::new(&mut server_wire)
                    .next()
                    .unwrap()
                    .unwrap()
                    .into_plain_message(),
            )
            .unwrap();
            let request = match &retry.payload {
                MessagePayload::Handshake {
                    parsed: HandshakeMessagePayload(HandshakePayload::HelloRetryRequest(request)),
                    ..
                } => Some(request),
                _ => None,
            }
            .unwrap();
            ::core::assert_eq!(request.cipher_suite, selected.cipher_suite());
            ::core::assert_eq!(
                request.extensions.key_share,
                Some(selected.key_exchange_group())
            );

            message_hash.rollup_for_hrr();
            stream_hash.rollup_for_hrr();
            message_hash.add_message(&retry);
            stream_hash.add(encoded_handshake(&retry));
            let second = hello_message(second);
            let retry_selection = select_streamed_ring_offers(encoded_handshake(&second));
            retry_selection
                .check_retry_suite(request.cipher_suite)
                .unwrap();
            message_hash.add_message(&second);
            for bytes in encoded_handshake(&second).chunks(3) {
                stream_hash.add(bytes);
            }
            ::core::assert_eq!(
                message_hash.current_hash().as_ref(),
                stream_hash.current_hash().as_ref()
            );
            server
                .read_tls(&mut second.into_wire_bytes().as_slice())
                .unwrap();
            server.process_new_packets().unwrap();
            ::core::assert_eq!(
                server.negotiated_cipher_suite().unwrap().suite(),
                retry_selection.cipher_suite()
            );
            ::core::assert_eq!(
                server.negotiated_key_exchange_group().unwrap().name(),
                retry_selection.key_exchange_group()
            );
        }
    }

    #[test]
    fn second_client_hello_cannot_change_cipher_suite() {
        // RFC 9846 section 4.2.4 requires the server to negotiate the same cipher suite it
        // named in its HelloRetryRequest, and section 4.2.2 does not let the client vary its
        // offer, so a second hello that withdraws the retried suite cannot be honoured.
        let provider = CryptoProvider {
            cipher_suites: vec![
                super::provider::cipher_suite::TLS13_AES_128_GCM_SHA256,
                TLS13_AES_128_GCM_SHA256_ALT,
            ],
            ..super::provider::default_provider()
        };
        let config = ServerConfig::builder_with_provider(provider.into())
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();
        let mut conn = ServerConnection::new(config.into()).unwrap();

        let encode = |hello| {
            Message {
                version: ProtocolVersion::TLSv1_3,
                payload: MessagePayload::handshake(HandshakeMessagePayload(
                    HandshakePayload::ClientHello(hello),
                )),
            }
            .into_wire_bytes()
        };

        // this hello has no key share for a group we support, so it draws a
        // HelloRetryRequest naming `TLS13_AES_128_GCM_SHA256`.
        let mut first = minimal_client_hello();
        first.cipher_suites = vec![CipherSuite::TLS13_AES_128_GCM_SHA256];
        first.extensions.key_shares = Some(vec![]);
        conn.read_tls(&mut encode(first).as_slice()).unwrap();
        conn.process_new_packets().unwrap();

        // the second hello follows the retry, but offers only a different suite. It shares
        // the retried suite's hash, so the transcript stays valid and nothing else objects.
        let mut second = minimal_client_hello();
        second.cipher_suites = vec![TLS13_AES_128_GCM_SHA256_ALT.suite()];
        conn.read_tls(&mut encode(second).as_slice()).unwrap();

        assert_eq!(
            conn.process_new_packets().unwrap_err(),
            PeerMisbehaved::CipherSuiteDifferedOnRetry.into(),
        );
    }

    #[test]
    fn early_data_accepted_for_first_psk_identity() {
        let (selected, early_data_accepted) = resume_with_early_data(0);
        assert_eq!(selected, Some(0));
        assert!(early_data_accepted);
    }

    #[test]
    fn early_data_rejected_for_later_psk_identity() {
        // RFC 9846 section 4.3.10: "In order to accept early data, the server MUST have
        // accepted a PSK cipher suite and selected the first key offered in the client's
        // "pre_shared_key" extension." The server may still resume with a later PSK.
        let (selected, early_data_accepted) = resume_with_early_data(1);
        assert_eq!(selected, Some(1));
        assert!(!early_data_accepted);
    }

    /// Offer a resumable PSK at `index` (preceded by unknown identities) along with an
    /// early data request, returning the selected PSK index and whether early data was accepted.
    fn resume_with_early_data(index: usize) -> (Option<u16>, bool) {
        // ensures X25519 is offered irrespective of cfg(feature = "fips"), to match
        // `minimal_client_hello()`
        let provider = CryptoProvider {
            kx_groups: vec![super::provider::kx_group::X25519],
            ..super::provider::default_provider()
        };
        let mut config = ServerConfig::builder_with_provider(provider.into())
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(server_cert(), server_key())
            .unwrap();
        config.max_early_data_size = 1024;

        let SupportedCipherSuite::Tls13(suite) =
            super::provider::cipher_suite::TLS13_AES_128_GCM_SHA256
        else {
            unreachable!();
        };

        let secret = [0x42u8; 32];
        let ticket = b"resumable ticket";
        let session = persist::ServerSessionValue::new(
            None,
            ProtocolVersion::TLSv1_3,
            suite.common.suite,
            &secret,
            None,
            None,
            vec![],
            config.current_time().unwrap(),
            0,
        );
        assert!(config
            .session_storage
            .put(ticket.to_vec(), session.get_encoding()));

        let binder_len = suite.common.hash_provider.output_len();
        let mut identities = vec![PresharedKeyIdentity::new(b"unknown ticket".to_vec(), 0); index];
        identities.push(PresharedKeyIdentity::new(ticket.to_vec(), 0));
        let binders = vec![PresharedKeyBinder::from(vec![0u8; binder_len]); identities.len()];

        let mut ch = minimal_client_hello();
        ch.cipher_suites = vec![suite.common.suite];
        ch.extensions.preshared_key_modes = Some(PskKeyExchangeModes {
            psk_dhe: true,
            psk: false,
        });
        ch.extensions.early_data_request = Some(());
        ch.extensions.preshared_key_offer = Some(PresharedKeyOffer {
            identities,
            binders,
        });
        let mut hmp = HandshakeMessagePayload(HandshakePayload::ClientHello(ch));

        // compute a genuine binder for the resumable PSK over the final ClientHello
        let key_schedule = KeyScheduleEarly::new(suite, &secret);
        let handshake_hash = suite
            .common
            .hash_provider
            .hash(&hmp.encoding_for_binder_signing());
        let binder = key_schedule.resumption_psk_binder_key_and_sign_verify_data(&handshake_hash);
        let HandshakePayload::ClientHello(ch) = &mut hmp.0 else {
            unreachable!();
        };
        ch.preshared_key_offer.as_mut().unwrap().binders[index] =
            PresharedKeyBinder::from(binder.as_ref().to_vec());

        let ch = Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::handshake(hmp),
        };
        let mut conn = ServerConnection::new(config.into()).unwrap();
        conn.read_tls(&mut ch.into_wire_bytes().as_slice()).unwrap();
        conn.process_new_packets().unwrap();

        let mut flight = vec![];
        conn.write_tls(&mut flight).unwrap();
        let mut r = Reader::init(&flight[HEADER_SIZE..]);
        let HandshakeMessagePayload(HandshakePayload::ServerHello(server_hello)) =
            HandshakeMessagePayload::read(&mut r).unwrap()
        else {
            panic!("expected ServerHello");
        };

        (
            server_hello.extensions.preshared_key,
            conn.early_data().is_some(),
        )
    }

    static TLS13_AES_128_GCM_SHA256_ALT: SupportedCipherSuite =
        SupportedCipherSuite::Tls13(&TLS13_AES_128_GCM_SHA256_ALT_INNER);

    /// Differs from `TLS13_AES_128_GCM_SHA256` only in its code point: same hash, same everything else.
    static TLS13_AES_128_GCM_SHA256_ALT_INNER: Tls13CipherSuite =
        match &super::provider::cipher_suite::TLS13_AES_128_GCM_SHA256 {
            SupportedCipherSuite::Tls13(provider) => Tls13CipherSuite {
                common: CipherSuiteCommon {
                    suite: CipherSuite::Unknown(0xff14),
                    ..provider.common
                },
                ..**provider
            },
            _ => unreachable!(),
        };

    fn server_config_for_rpk() -> ServerConfig {
        let x25519_provider = CryptoProvider {
            kx_groups: vec![super::provider::kx_group::X25519],
            ..super::provider::default_provider()
        };
        ServerConfig::builder_with_provider(x25519_provider.into())
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(Arc::new(
                server_certified_key(),
            ))))
    }

    fn server_certified_key() -> CertifiedKey {
        let key = super::provider::default_provider()
            .key_provider
            .load_private_key(server_key())
            .unwrap();
        let public_key_as_cert = vec![CertificateDer::from(
            key.public_key().unwrap().as_ref().to_vec(),
        )];
        CertifiedKey::new(public_key_as_cert, key)
    }

    fn server_key() -> PrivateKeyDer<'static> {
        PrivateKeyDer::from_pem_reader(
            &mut include_bytes!("../../../test-ca/rsa-2048/end.key").as_slice(),
        )
        .unwrap()
    }

    fn server_cert() -> Vec<CertificateDer<'static>> {
        vec![
            CertificateDer::from(&include_bytes!("../../../test-ca/rsa-2048/end.der")[..]),
            CertificateDer::from(&include_bytes!("../../../test-ca/rsa-2048/inter.der")[..]),
        ]
    }

    fn ffdhe_provider() -> CryptoProvider {
        CryptoProvider {
            kx_groups: vec![FAKE_FFDHE_GROUP],
            cipher_suites: vec![TLS_DHE_RSA_WITH_AES_128_GCM_SHA256],
            ..super::provider::default_provider()
        }
    }

    static FAKE_FFDHE_GROUP: &'static dyn SupportedKxGroup = &FakeFfdheGroup;

    #[derive(Debug)]
    struct FakeFfdheGroup;

    impl SupportedKxGroup for FakeFfdheGroup {
        fn name(&self) -> NamedGroup {
            NamedGroup::FFDHE2048
        }

        fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
            Ok(Box::new(ActiveFakeFfdhe))
        }
    }

    #[derive(Debug)]
    struct ActiveFakeFfdhe;

    impl ActiveKeyExchange for ActiveFakeFfdhe {
        #[cfg_attr(coverage_nightly, coverage(off))]
        fn complete(
            self: Box<Self>,
            _peer_pub_key: &[u8],
        ) -> Result<crate::crypto::SharedSecret, Error> {
            todo!()
        }

        fn pub_key(&self) -> &[u8] {
            b"ActiveFakeFfdhe pub key"
        }

        fn group(&self) -> NamedGroup {
            NamedGroup::FFDHE2048
        }
    }

    static TLS_DHE_RSA_WITH_AES_128_GCM_SHA256: SupportedCipherSuite =
        SupportedCipherSuite::Tls12(&TLS12_DHE_RSA_WITH_AES_128_GCM_SHA256);

    static TLS12_DHE_RSA_WITH_AES_128_GCM_SHA256: Tls12CipherSuite =
        match &super::provider::cipher_suite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256 {
            SupportedCipherSuite::Tls12(provider) => Tls12CipherSuite {
                common: CipherSuiteCommon {
                    suite: CipherSuite::TLS_DHE_RSA_WITH_AES_128_GCM_SHA256,
                    ..provider.common
                },
                kx: KeyExchangeAlgorithm::DHE,
                ..**provider
            },
            _ => unreachable!(),
        };
}

fn minimal_client_hello() -> ClientHelloPayload {
    ClientHelloPayload {
        client_version: ProtocolVersion::TLSv1_3,
        random: Random::from([0u8; 32]),
        session_id: SessionId::empty(),
        cipher_suites: vec![
            CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
            CipherSuite::TLS13_AES_128_GCM_SHA256,
        ],
        compression_methods: vec![Compression::Null],
        extensions: Box::new(ClientExtensions {
            signature_schemes: Some(vec![SignatureScheme::RSA_PSS_SHA256]),
            named_groups: Some(vec![NamedGroup::X25519, NamedGroup::secp256r1]),
            supported_versions: Some(SupportedProtocolVersions {
                tls12: true,
                tls13: true,
            }),
            key_shares: Some(vec![KeyShareEntry {
                group: NamedGroup::X25519,
                payload: PayloadU16::new(vec![0xab; 32]),
            }]),
            extended_master_secret_request: Some(()),
            ..ClientExtensions::default()
        }),
    }
}

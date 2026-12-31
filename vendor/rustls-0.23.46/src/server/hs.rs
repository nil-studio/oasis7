use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::vec::Vec;

use pki_types::DnsName;

use super::server_conn::ServerConnectionData;
#[cfg(feature = "tls12")]
use super::tls12;
use crate::common_state::{KxState, Protocol, State};
use crate::conn::ConnectionRandoms;
use crate::crypto::SupportedKxGroup;
use crate::enums::{
    AlertDescription, CertificateType, CipherSuite, HandshakeType, ProtocolVersion,
    SignatureAlgorithm, SignatureScheme,
};
use crate::error::{Error, PeerIncompatible, PeerMisbehaved};
use crate::hash_hs::{HandshakeHash, HandshakeHashBuffer};
use crate::log::{debug, trace};
use crate::msgs::enums::{Compression, ExtensionType, NamedGroup};
#[cfg(feature = "tls12")]
use crate::msgs::handshake::SessionId;
use crate::msgs::handshake::{
    ClientHelloCertificateTypes, ClientHelloPayload, HandshakePayload, KeyExchangeAlgorithm,
    ProtocolName, Random,
    ServerExtensions, ServerExtensionsInput, ServerNamePayload, SingleProtocolName,
    TransportParameters, check_client_hello_server_name_on_retry,
};
use crate::msgs::message::{Message, MessagePayload};
use crate::msgs::persist;
use crate::server::common::ActiveCertifiedKey;
use crate::server::{ClientHello, ServerConfig, tls13};
use crate::sync::Arc;
use crate::{SupportedCipherSuite, suites};

pub(super) type NextState<'a> = Box<dyn State<ServerConnectionData> + 'a>;
pub(super) type NextStateOrError<'a> = Result<NextState<'a>, Error>;
pub(super) type ServerContext<'a> = crate::common_state::Context<'a, ServerConnectionData>;

pub(super) fn can_resume(
    suite: SupportedCipherSuite,
    sni: &Option<DnsName<'_>>,
    using_ems: bool,
    resumedata: &persist::ServerSessionValue,
) -> bool {
    // The RFCs underspecify what happens if we try to resume to
    // an unoffered/varying suite.  We merely don't resume in weird cases.
    //
    // RFC 6066 says "A server that implements this extension MUST NOT accept
    // the request to resume the session if the server_name extension contains
    // a different name. Instead, it proceeds with a full handshake to
    // establish a new session."
    //
    // RFC 8446: "The server MUST ensure that it selects
    // a compatible PSK (if any) and cipher suite."
    resumedata.cipher_suite == suite.suite()
        && (resumedata.extended_ms == using_ems || (resumedata.extended_ms && !using_ems))
        && &resumedata.sni == sni
}

#[derive(Default)]
pub(super) struct ExtensionProcessing {
    // extensions to reply with
    pub(super) extensions: Box<ServerExtensions<'static>>,
    #[cfg(feature = "tls12")]
    pub(super) send_ticket: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ClientHelloExtensionOffers<'a> {
    // None means the client omitted ALPN; Some(None) means no mutual protocol.
    pub(super) alpn: Option<Option<&'a [u8]>>,
    pub(super) quic_parameters: Option<&'a [u8]>,
    pub(super) dns_name_offered: bool,
    pub(super) certificate_status_requested: bool,
    pub(super) server_certificate_types: ClientHelloCertificateTypes,
    pub(super) client_certificate_types: ClientHelloCertificateTypes,
}

impl<'a> ClientHelloExtensionOffers<'a> {
    pub(super) fn from_handshake(config: &ServerConfig, hello: &'a ClientHelloPayload) -> Self {
        let alpn = hello.protocols.as_ref().map(|peer_protocols| {
            config
                .alpn_protocols
                .iter()
                .find_map(|protocol| {
                    peer_protocols
                        .iter()
                        .find(|offered| offered.as_ref() == protocol.as_slice())
                        .map(AsRef::as_ref)
                })
        });
        let dns_name_offered = ::core::matches!(
            &hello.server_name,
            Some(ServerNamePayload::SingleDnsName(_))
        );
        Self {
            alpn,
            quic_parameters: hello
                .transport_parameters
                .as_ref()
                .or(hello.transport_parameters_draft.as_ref())
                .map(|payload| payload.bytes()),
            dns_name_offered,
            certificate_status_requested: hello.certificate_status_request.is_some(),
            server_certificate_types: hello
                .server_certificate_types
                .as_deref()
                .unwrap_or_default()
                .iter()
                .copied()
                .collect(),
            client_certificate_types: hello
                .client_certificate_types
                .as_deref()
                .unwrap_or_default()
                .iter()
                .copied()
                .collect(),
        }
    }
}

impl ExtensionProcessing {
    pub(super) fn new(extra_exts: ServerExtensionsInput<'static>) -> Self {
        let ServerExtensionsInput {
            transport_parameters,
        } = extra_exts;

        let mut extensions = Box::new(ServerExtensions::default());
        match transport_parameters {
            Some(TransportParameters::Quic(v)) => extensions.transport_parameters = Some(v),
            Some(TransportParameters::QuicDraft(v)) => {
                extensions.transport_parameters_draft = Some(v)
            }
            None => {}
        }

        Self {
            extensions,
            #[cfg(feature = "tls12")]
            send_ticket: false,
        }
    }

    /// Applies the peer's ALPN offer after preference selection.
    /// `None` means no offer; `Some(None)` means no mutual protocol.
    pub(super) fn process_alpn(
        &mut self,
        cx: &mut ServerContext<'_>,
        server_expects_alpn: bool,
        alpn: Option<Option<&[u8]>>,
    ) -> Result<(), Error> {
        if let Some(selected) = alpn {
            cx.common.alpn_protocol = selected.map(|bytes| ProtocolName::from(bytes.to_vec()));
            if let Some(selected_protocol) = &cx.common.alpn_protocol {
                debug!("Chosen ALPN protocol {selected_protocol:?}");

                self.extensions.selected_protocol =
                    Some(SingleProtocolName::new(selected_protocol.clone()));
            } else if server_expects_alpn {
                return Err(cx.common.send_fatal_alert(
                    AlertDescription::NoApplicationProtocol,
                    Error::NoApplicationProtocol,
                ));
            }
        }

        // QUIC has strict ALPN, unlike TLS's more backwards-compatible behavior. RFC 9001
        // says: "The server MUST treat the inability to select a compatible application
        // protocol as a connection error of type 0x0178". We judge that ALPN was desired
        // (rather than some out-of-band protocol negotiation mechanism) if and only if any ALPN
        // protocols were configured locally or offered by the client. This helps prevent
        // successful establishment of connections between peers that can't understand
        // each other.
        if cx.common.is_quic()
            && cx.common.alpn_protocol.is_none()
            && (server_expects_alpn || alpn.is_some())
        {
            return Err(cx.common.send_fatal_alert(
                AlertDescription::NoApplicationProtocol,
                Error::NoApplicationProtocol,
            ));
        }

        Ok(())
    }

    #[cfg(any(feature = "tls12", test))]
    pub(super) fn process_common(
        &mut self,
        config: &ServerConfig,
        cx: &mut ServerContext<'_>,
        ocsp_response: &mut Option<&[u8]>,
        hello: &ClientHelloPayload,
        resumedata: Option<&persist::ServerSessionValue>,
    ) -> Result<(), Error> {
        self.process_offers(
            config,
            cx,
            ocsp_response,
            ClientHelloExtensionOffers::from_handshake(config, hello),
            resumedata.is_some(),
        )
    }

    /// Apply the common server policy using the facts used by the handshake.
    pub(super) fn process_offers(
        &mut self,
        config: &ServerConfig,
        cx: &mut ServerContext<'_>,
        ocsp_response: &mut Option<&[u8]>,
        offers: ClientHelloExtensionOffers<'_>,
        for_resume: bool,
    ) -> Result<(), Error> {
        self.process_alpn(cx, !config.alpn_protocols.is_empty(), offers.alpn)?;

        if cx.common.is_quic() {
            match offers.quic_parameters {
                Some(params) => cx.common.quic.params = Some(params.to_vec()),
                None => {
                    return Err(cx
                        .common
                        .missing_extension(PeerMisbehaved::MissingQuicTransportParameters));
                }
            }
        }

        // SNI
        if !for_resume && offers.dns_name_offered {
            self.extensions.server_name_ack = Some(());
        }

        // Send status_request response if we have one.  This is not allowed
        // if we're resuming, and is only triggered if we have an OCSP response
        // to send.
        if !for_resume && offers.certificate_status_requested {
            if ocsp_response.is_some() && !cx.common.is_tls13() {
                // Only TLS1.2 sends confirmation in ServerHello
                self.extensions
                    .certificate_status_request_ack = Some(());
            }
        } else {
            // Throw away any OCSP response so we don't try to send it later.
            ocsp_response.take();
        }

        self.process_cert_type_extension(
            offers.server_certificate_types,
            config.cert_resolver.only_raw_public_keys(),
            ExtensionType::ServerCertificateType,
            cx,
        )?;
        self.process_cert_type_extension(
            offers.client_certificate_types,
            config.verifier.requires_raw_public_keys(),
            ExtensionType::ClientCertificateType,
            cx,
        )?;

        Ok(())
    }

    #[cfg(feature = "tls12")]
    pub(super) fn process_tls12(
        &mut self,
        config: &ServerConfig,
        hello: &ClientHelloPayload,
        using_ems: bool,
    ) {
        // Renegotiation.
        // (We don't do reneg at all, but would support the secure version if we did.)

        use crate::msgs::base::PayloadU8;
        let secure_reneg_offered = hello.renegotiation_info.is_some()
            || hello
                .cipher_suites
                .contains(&CipherSuite::TLS_EMPTY_RENEGOTIATION_INFO_SCSV);

        if secure_reneg_offered {
            self.extensions.renegotiation_info = Some(PayloadU8::new(Vec::new()));
        }

        // Tickets:
        // If we get any SessionTicket extension and have tickets enabled,
        // we send an ack.
        if hello.session_ticket.is_some() && config.ticketer.enabled() {
            self.send_ticket = true;
            self.extensions.session_ticket_ack = Some(());
        }

        // Confirm use of EMS if offered.
        if using_ems {
            self.extensions
                .extended_master_secret_ack = Some(());
        }
    }

    fn process_cert_type_extension(
        &mut self,
        client_supports: ClientHelloCertificateTypes,
        requires_raw_keys: bool,
        extension_type: ExtensionType,
        cx: &mut ServerContext<'_>,
    ) -> Result<(), Error> {
        debug_assert!(
            extension_type == ExtensionType::ClientCertificateType
                || extension_type == ExtensionType::ServerCertificateType
        );
        let raw_key_negotation_result = match (
            requires_raw_keys,
            client_supports.raw_public_key,
            client_supports.x509,
        ) {
            (true, true, _) => Ok((extension_type, CertificateType::RawPublicKey)),
            (false, _, true) => Ok((extension_type, CertificateType::X509)),
            (false, true, false) => Err(Error::PeerIncompatible(
                PeerIncompatible::IncorrectCertificateTypeExtension,
            )),
            (true, false, _) => Err(Error::PeerIncompatible(
                PeerIncompatible::IncorrectCertificateTypeExtension,
            )),
            (false, false, false) => return Ok(()),
        };

        match raw_key_negotation_result {
            Ok((ExtensionType::ClientCertificateType, cert_type)) => {
                self.extensions.client_certificate_type = Some(cert_type);
            }
            Ok((ExtensionType::ServerCertificateType, cert_type)) => {
                self.extensions.server_certificate_type = Some(cert_type);
            }
            Err(err) => {
                return Err(cx
                    .common
                    .send_fatal_alert(AlertDescription::HandshakeFailure, err));
            }
            Ok((_, _)) => unreachable!(),
        }
        Ok(())
    }
}

pub(super) struct ExpectClientHello {
    pub(super) native_generation: Option<u64>,
    pub(super) config: Arc<ServerConfig>,
    pub(super) extra_exts: ServerExtensionsInput<'static>,
    pub(super) transcript: HandshakeHashOrBuffer,
    #[cfg(feature = "tls12")]
    pub(super) session_id: SessionId,
    #[cfg(feature = "tls12")]
    pub(super) using_ems: bool,
    pub(super) previous_hello: Option<PreviousClientHello>,
    pub(super) send_tickets: usize,
}

impl ExpectClientHello {
    pub(super) fn new(
        config: Arc<ServerConfig>,
        extra_exts: ServerExtensionsInput<'static>,
    ) -> Self {
        let mut transcript_buffer = HandshakeHashBuffer::new();

        if config.verifier.offer_client_auth() {
            transcript_buffer.set_client_auth_enabled();
        }

        Self {
            native_generation: None,
            config,
            extra_exts,
            transcript: HandshakeHashOrBuffer::Buffer(transcript_buffer),
            #[cfg(feature = "tls12")]
            session_id: SessionId::empty(),
            #[cfg(feature = "tls12")]
            using_ems: false,
            previous_hello: None,
            send_tickets: 0,
        }
    }

    /// Continues handling of a `ClientHello` message once config and certificate are available.
    pub(super) fn with_certified_key(
        self,
        mut sig_schemes: Vec<SignatureScheme>,
        client_hello: &ClientHelloPayload,
        m: &Message<'_>,
        cx: &mut ServerContext<'_>,
    ) -> NextStateOrError<'static> {
        let tls13_enabled = self
            .config
            .supports_version(ProtocolVersion::TLSv1_3, cx.common.protocol);
        let tls12_enabled = self
            .config
            .supports_version(ProtocolVersion::TLSv1_2, cx.common.protocol)
            && !self.previous_hello.is_some();

        // Are we doing TLS1.3?
        let version = if let Some(versions) = &client_hello.supported_versions {
            if versions.tls13 && tls13_enabled {
                ProtocolVersion::TLSv1_3
            } else if !versions.tls12 || !tls12_enabled {
                return Err(cx.common.send_fatal_alert(
                    AlertDescription::ProtocolVersion,
                    PeerIncompatible::Tls12NotOfferedOrEnabled,
                ));
            } else if cx.common.is_quic() {
                return Err(cx.common.send_fatal_alert(
                    AlertDescription::ProtocolVersion,
                    PeerIncompatible::Tls13RequiredForQuic,
                ));
            } else {
                ProtocolVersion::TLSv1_2
            }
        } else if u16::from(client_hello.client_version) < u16::from(ProtocolVersion::TLSv1_2) {
            return Err(cx.common.send_fatal_alert(
                AlertDescription::ProtocolVersion,
                PeerIncompatible::Tls12NotOffered,
            ));
        } else if cx.common.is_quic() {
            return Err(cx.common.send_fatal_alert(
                AlertDescription::ProtocolVersion,
                PeerIncompatible::Tls13RequiredForQuic,
            ));
        } else if !tls12_enabled && tls13_enabled {
            return Err(cx.common.send_fatal_alert(
                AlertDescription::ProtocolVersion,
                PeerIncompatible::SupportedVersionsExtensionRequired,
            ));
        } else {
            ProtocolVersion::TLSv1_2
        };

        cx.common.negotiated_version = Some(version);

        // We communicate to the upper layer what kind of key they should choose
        // via the sigschemes value.  Clients tend to treat this extension
        // orthogonally to offered ciphersuites (even though, in TLS1.2 it is not).
        // So: reduce the offered sigschemes to those compatible with the
        // intersection of ciphersuites.
        let client_suites = self
            .config
            .provider
            .cipher_suites
            .iter()
            .copied()
            .filter(|scs| {
                client_hello
                    .cipher_suites
                    .contains(&scs.suite())
            })
            .collect::<Vec<_>>();

        sig_schemes
            .retain(|scheme| suites::compatible_sigscheme_for_suites(*scheme, &client_suites));

        // We adhere to the TLS 1.2 RFC by not exposing this to the cert resolver if TLS version is 1.2
        let certificate_authorities = match version {
            ProtocolVersion::TLSv1_2 => None,
            _ => client_hello
                .certificate_authority_names
                .as_deref(),
        };
        // Choose a certificate.
        let certkey = {
            let client_hello = ClientHello {
                server_name: &cx.data.sni,
                signature_schemes: &sig_schemes,
                alpn: client_hello.protocols.as_ref(),
                client_cert_types: client_hello
                    .client_certificate_types
                    .as_deref(),
                server_cert_types: client_hello
                    .server_certificate_types
                    .as_deref(),
                cipher_suites: &client_hello.cipher_suites,
                certificate_authorities,
                named_groups: client_hello.named_groups.as_deref(),
            };
            trace!("Resolving server certificate: {client_hello:#?}");

            let certkey = self
                .config
                .cert_resolver
                .resolve(client_hello);

            certkey.ok_or_else(|| {
                cx.common.send_fatal_alert(
                    AlertDescription::AccessDenied,
                    Error::General("no server certificate chain resolved".to_owned()),
                )
            })?
        };
        let certkey = ActiveCertifiedKey::from_certified_key(&certkey);

        let (suite, skxg) = self
            .choose_suite_and_kx_group(
                version,
                certkey.get_key().algorithm(),
                cx.common.protocol,
                client_hello
                    .named_groups
                    .as_deref()
                    .unwrap_or_default(),
                &client_hello.cipher_suites,
            )
            .map_err(|incompat| {
                cx.common
                    .send_fatal_alert(AlertDescription::HandshakeFailure, incompat)
            })?;

        // RFC 9846 section 4.2.4: the server must negotiate the same cipher suite it
        // named in its HelloRetryRequest
        check_retry_suite(
            suite.suite(),
            self.previous_hello.as_ref().map(|hello| hello.suite),
        )
        .map_err(|error| {
            cx.common
                .send_fatal_alert(AlertDescription::IllegalParameter, error)
        })?;

        debug!("decided upon suite {suite:?}");
        cx.common.suite = Some(suite);
        cx.common.kx_state = KxState::Start(skxg);

        // Start handshake hash.
        let starting_hash = suite.hash_provider();
        let transcript = match self.transcript {
            HandshakeHashOrBuffer::Buffer(inner) => inner.start_hash(starting_hash),
            HandshakeHashOrBuffer::Hash(inner)
                if inner.algorithm() == starting_hash.algorithm() =>
            {
                inner
            }
            _ => {
                return Err(cx.common.send_fatal_alert(
                    AlertDescription::IllegalParameter,
                    PeerMisbehaved::HandshakeHashVariedAfterRetry,
                ));
            }
        };

        // Save their Random.
        let randoms = ConnectionRandoms::new(
            client_hello.random,
            Random::new(self.config.provider.secure_random)?,
        );
        match suite {
            SupportedCipherSuite::Tls13(suite) => tls13::CompleteClientHelloHandling {
                config: self.config,
                transcript,
                suite,
                randoms,
                previous_hello: self.previous_hello,
                send_tickets: self.send_tickets,
                extra_exts: self.extra_exts,
            }
            .handle_client_hello(cx, certkey, m, client_hello, skxg, sig_schemes),
            #[cfg(feature = "tls12")]
            SupportedCipherSuite::Tls12(suite) => tls12::CompleteClientHelloHandling {
                config: self.config,
                transcript,
                session_id: self.session_id,
                suite,
                using_ems: self.using_ems,
                randoms,
                send_ticket: self.send_tickets > 0,
                extra_exts: self.extra_exts,
            }
            .handle_client_hello(
                cx,
                certkey,
                m,
                client_hello,
                skxg,
                sig_schemes,
                tls13_enabled,
            ),
        }
    }

    fn choose_suite_and_kx_group(
        &self,
        selected_version: ProtocolVersion,
        sig_key_algorithm: SignatureAlgorithm,
        protocol: Protocol,
        client_groups: &[NamedGroup],
        client_suites: &[CipherSuite],
    ) -> Result<(SupportedCipherSuite, &'static dyn SupportedKxGroup), PeerIncompatible> {
        ServerSuiteSelector {
            suites: &self.config.provider.cipher_suites,
            groups: &self.config.provider.kx_groups,
            ignore_client_order: self.config.ignore_client_order,
        }
        .choose(
            selected_version,
            sig_key_algorithm,
            protocol,
            client_groups.iter().copied().enumerate(),
            |suite| client_suites.iter().position(|offered| *offered == suite),
        )
    }
}

struct ServerSuiteSelector<'a> {
    suites: &'a [SupportedCipherSuite],
    groups: &'a [&'static dyn SupportedKxGroup],
    ignore_client_order: bool,
}

impl ServerSuiteSelector<'_> {
    fn choose(
        &self,
        selected_version: ProtocolVersion,
        sig_key_algorithm: SignatureAlgorithm,
        protocol: Protocol,
        offered_groups: impl Iterator<Item = (usize, NamedGroup)>,
        suite_position: impl Fn(CipherSuite) -> Option<usize>,
    ) -> Result<(SupportedCipherSuite, &'static dyn SupportedKxGroup), PeerIncompatible> {
        // A suite selects key exchange by algorithm. Keep only the first
        // supported group of each algorithm and its position in the offer.
        let mut first_ecdhe = None;
        let mut first_ffdhe = None;
        let mut ffdhe_offered = false;
        for (position, offered_group) in offered_groups {
            let supported = self
                .groups
                .iter()
                .find(|skxg| {
                    skxg.usable_for_version(selected_version) && skxg.name() == offered_group
                })
                .copied()
                .map(|group| (position, group));

            let first = match offered_group.key_exchange_algorithm() {
                KeyExchangeAlgorithm::DHE => {
                    ffdhe_offered = true;
                    &mut first_ffdhe
                }
                KeyExchangeAlgorithm::ECDHE => &mut first_ecdhe,
            };
            if let Some(group) =
                supported.filter(|_| first.map_or(true, |(previous, _)| position < previous))
            {
                *first = Some(group);
            }
        }

        let ecdhe_possible = first_ecdhe.is_some();
        let mut ffdhe_possible = first_ffdhe.is_some();
        let first_supported_dhe_kxg = if selected_version == ProtocolVersion::TLSv1_2 {
            // https://datatracker.ietf.org/doc/html/rfc7919#section-4 (paragraph 2)
            let first_supported_dhe_kxg = self
                .groups
                .iter()
                .find(|skxg| skxg.name().key_exchange_algorithm() == KeyExchangeAlgorithm::DHE);
            ffdhe_possible |= !ffdhe_offered && first_supported_dhe_kxg.is_some();
            first_supported_dhe_kxg
        } else {
            // In TLS1.3, the server may only directly negotiate a group.
            None
        };

        if !ecdhe_possible && !ffdhe_possible {
            return Err(PeerIncompatible::NoKxGroupsInCommon);
        }

        let mut suitable_suites_iter = self.suites.iter().filter(|suite| {
            // Reduce our supported ciphersuites by the certified key's algorithm.
            suite.usable_for_signature_algorithm(sig_key_algorithm)
                // And version
                && suite.version().version == selected_version
                // And protocol
                && suite.usable_for_protocol(protocol)
                // And support one of key exchange groups
                && (ecdhe_possible && suite.usable_for_kx_algorithm(KeyExchangeAlgorithm::ECDHE)
                || ffdhe_possible && suite.usable_for_kx_algorithm(KeyExchangeAlgorithm::DHE))
        });

        // RFC 7919 (https://datatracker.ietf.org/doc/html/rfc7919#section-4) requires us to send
        // the InsufficientSecurity alert in case we don't recognize client's FFDHE groups (i.e.,
        // `suitable_suites` becomes empty). But that does not make a lot of sense (e.g., client
        // proposes FFDHE4096 and we only support FFDHE2048), so we ignore that requirement here,
        // and continue to send HandshakeFailure.

        let suite = if self.ignore_client_order {
            suitable_suites_iter.find(|suite| suite_position(suite.suite()).is_some())
        } else {
            // Preserve the client's order, using provider order to break ties.
            suitable_suites_iter
                .filter_map(|suite| suite_position(suite.suite()).map(|position| (position, suite)))
                .min_by_key(|(position, _)| *position)
                .map(|(_, suite)| suite)
        }
        .ok_or(PeerIncompatible::NoCipherSuitesInCommon)?;

        // Finally, choose a key exchange group that is compatible with the selected cipher
        // suite.
        let maybe_skxg = [first_ecdhe, first_ffdhe]
            .into_iter()
            .flatten()
            .filter(|(_, group)| {
                suite.usable_for_kx_algorithm(group.name().key_exchange_algorithm())
            })
            .min_by_key(|(position, _)| *position)
            .map(|(_, group)| group);

        if selected_version == ProtocolVersion::TLSv1_3 {
            // This unwrap is structurally guaranteed by the early return for `!ffdhe_possible && !ecdhe_possible`
            return Ok((*suite, maybe_skxg.unwrap()));
        }

        // For TLS1.2, the server can unilaterally choose a DHE group if it has one and
        // there was no better option.
        match maybe_skxg {
            Some(skxg) => Ok((*suite, skxg)),
            None if suite.usable_for_kx_algorithm(KeyExchangeAlgorithm::DHE) => {
                // If kx for the selected cipher suite is DHE and no DHE groups are specified in the extension,
                // the server is free to choose DHE params, we choose the first DHE kx group of the provider.
                if let Some(server_selected_ffdhe_skxg) = first_supported_dhe_kxg {
                    Ok((*suite, *server_selected_ffdhe_skxg))
                } else {
                    Err(PeerIncompatible::NoKxGroupsInCommon)
                }
            }
            None => Err(PeerIncompatible::NoKxGroupsInCommon),
        }
    }
}

fn check_retry_suite(
    selected: CipherSuite,
    first: Option<CipherSuite>,
) -> Result<(), PeerMisbehaved> {
    if first.is_some_and(|suite| suite != selected) {
        return Err(PeerMisbehaved::CipherSuiteDifferedOnRetry);
    }
    Ok(())
}

/// Cipher suite and group selected from a validated ClientHello for stock Ring TLS 1.3.
#[cfg(feature = "ring")]
pub struct RingTls13ServerSelection {
    pub(crate) suite: &'static crate::Tls13CipherSuite,
    pub(crate) group: &'static dyn SupportedKxGroup,
}

#[cfg(feature = "ring")]
impl RingTls13ServerSelection {
    /// Applies the ordinary server selection to compact offers and the certified key's algorithm.
    ///
    /// This is the TLS 1.3 TCP checkpoint after version negotiation and certificate
    /// resolution, using Ring's default suites and groups and the client's suite order.
    /// The caller validates ClientHello syntax and applies any retry checks.
    pub fn choose(
        prefix: &crate::unbuffered::RingClientHelloPrefixFields,
        offered_groups: Option<&crate::unbuffered::RingClientHelloGroups>,
        certified_key_algorithm: SignatureAlgorithm,
    ) -> Result<Self, PeerIncompatible> {
        use crate::crypto::ring::{DEFAULT_CIPHER_SUITES, DEFAULT_KX_GROUPS};
        let groups = DEFAULT_KX_GROUPS.iter().filter_map(|group| {
            let name = group.name();
            offered_groups?
                .first_offer(name)
                .map(|position| (position, name))
        });
        let (suite, group) = ServerSuiteSelector {
            suites: DEFAULT_CIPHER_SUITES,
            groups: DEFAULT_KX_GROUPS,
            ignore_client_order: false,
        }
        .choose(
            ProtocolVersion::TLSv1_3,
            certified_key_algorithm,
            Protocol::Tcp,
            groups,
            |suite| prefix.first_suite_offer(suite),
        )?;
        match suite {
            SupportedCipherSuite::Tls13(suite) => Ok(Self { suite, group }),
            #[cfg(feature = "tls12")]
            SupportedCipherSuite::Tls12(_) => Err(PeerIncompatible::NoCipherSuitesInCommon),
        }
    }

    /// The negotiated cipher suite's wire identifier.
    pub fn cipher_suite(&self) -> CipherSuite {
        self.suite.common.suite
    }

    /// The group that a ServerHello or HelloRetryRequest uses at this checkpoint.
    pub fn key_exchange_group(&self) -> NamedGroup {
        self.group.name()
    }

    /// Checks that a second ClientHello selects the cipher suite sent in HelloRetryRequest.
    pub fn check_retry_suite(&self, first: CipherSuite) -> Result<(), PeerMisbehaved> {
        check_retry_suite(self.cipher_suite(), Some(first))
    }
}

pub(super) struct PreviousClientHello {
    pub(super) offered_psk: bool,
    pub(super) suite: CipherSuite,
}

impl State<ServerConnectionData> for ExpectClientHello {
    fn requires_streamed_client_hello(&self) -> bool {
        self.native_generation.is_some()
    }

    fn native_generation(&self) -> Option<u64> {
        self.native_generation
    }

    fn handle<'m>(
        self: Box<Self>,
        cx: &mut ServerContext<'_>,
        m: Message<'m>,
    ) -> NextStateOrError<'m>
    where
        Self: 'm,
    {
        let (client_hello, sig_schemes) =
            process_client_hello(&m, self.previous_hello.is_some(), cx)?;
        self.with_certified_key(sig_schemes, client_hello, &m, cx)
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    fn start_ring_client_hello(
        &self,
        header: &[u8; 4],
    ) -> Result<crate::hash_hs::RingClientHelloHashes, Error> {
        let retry = match &self.transcript {
            HandshakeHashOrBuffer::Hash(hash) => Some(hash),
            HandshakeHashOrBuffer::Buffer(_) => None,
        };
        crate::hash_hs::RingClientHelloHashes::begin(retry, header)
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    fn handle_ring_client_hello(
        self: Box<Self>,
        cx: &mut ServerContext<'_>,
        hello: crate::unbuffered::RingClientHello<'_>,
        hashes: crate::hash_hs::RingClientHelloHashes,
        key: &crate::sign::CertifiedKey,
        output: Option<&mut crate::server::RingHandshakeOutput<'_>>,
    ) -> NextStateOrError<'static> {
        if !hello.prefix().offers_null_compression() {
            return Err(cx.common.send_fatal_alert(
                AlertDescription::IllegalParameter,
                PeerIncompatible::NullCompressionRequired,
            ));
        }
        cx.common.check_aligned_handshake()?;

        let extensions = hello.extensions();
        let name = extensions
            .server_name
            .as_ref()
            .map(|name| name.session_dns_name())
            .transpose()
            .map(Option::flatten);
        let has_dns_name = check_client_hello_sni(name, self.previous_hello.is_some(), cx)?;
        let signatures = extensions.signatures.as_ref().ok_or_else(|| {
            cx.common.send_fatal_alert(
                AlertDescription::HandshakeFailure,
                PeerIncompatible::SignatureAlgorithmsExtensionRequired,
            )
        })?;

        match extensions.versions {
            Some((_, true)) => {}
            Some((_, false)) => {
                return Err(cx.common.send_fatal_alert(
                    AlertDescription::ProtocolVersion,
                    PeerIncompatible::Tls12NotOfferedOrEnabled,
                ));
            }
            None => {
                let error = if u16::from(hello.prefix().legacy_version())
                    < u16::from(ProtocolVersion::TLSv1_2)
                {
                    PeerIncompatible::Tls12NotOffered
                } else {
                    PeerIncompatible::SupportedVersionsExtensionRequired
                };
                return Err(cx.common.send_fatal_alert(AlertDescription::ProtocolVersion, error));
            }
        }
        cx.common.negotiated_version = Some(ProtocolVersion::TLSv1_3);
        let key = ActiveCertifiedKey::from_certified_key(key);
        let selected = RingTls13ServerSelection::choose(
            hello.prefix(),
            extensions.groups.as_ref(),
            key.get_key().algorithm(),
        )
        .map_err(|error| cx.common.send_fatal_alert(AlertDescription::HandshakeFailure, error))?;
        check_retry_suite(
            selected.cipher_suite(),
            self.previous_hello.as_ref().map(|hello| hello.suite),
        )
        .map_err(|error| cx.common.send_fatal_alert(AlertDescription::IllegalParameter, error))?;
        cx.common.suite = Some(selected.suite.into());
        cx.common.kx_state = KxState::Start(selected.group);

        let transcript = hashes.finish(selected.suite.common.hash_provider.algorithm())
            .map_err(|error| cx.common.send_fatal_alert(AlertDescription::IllegalParameter, error))?;
        let randoms = ConnectionRandoms::new(
            Random(*hello.prefix().random()),
            Random::new(self.config.provider.secure_random)?,
        );
        use crate::crypto::ring::sign::TLS13_SIGNING_SCHEMES;
        let mut schemes = TLS13_SIGNING_SCHEMES;
        let mut count = 0;
        for scheme in TLS13_SIGNING_SCHEMES {
            if signatures.offered(scheme) {
                schemes[count] = scheme;
                count += 1;
            }
        }

        tls13::CompleteClientHelloHandling {
            config: self.config,
            transcript,
            suite: selected.suite,
            randoms,
            previous_hello: self.previous_hello,
            send_tickets: self.send_tickets,
            extra_exts: self.extra_exts,
        }
        .handle_streamed_client_hello(
            cx,
            key,
            &hello,
            selected.group,
            &schemes[..count],
            has_dns_name,
            output,
        )
    }

    fn into_owned(self: Box<Self>) -> NextState<'static> {
        self
    }
}

/// Configuration-independent validation of a `ClientHello` message.
///
/// This represents the first part of the `ClientHello` handling, where we do all validation that
/// doesn't depend on a `ServerConfig` being available and extract everything needed to build a
/// [`ClientHello`] value for a [`ResolvesServerCert`].
///
/// Note that this will modify `data.sni` even if config or certificate resolution fail.
///
/// [`ResolvesServerCert`]: crate::server::ResolvesServerCert
pub(super) fn process_client_hello<'m>(
    m: &'m Message<'m>,
    done_retry: bool,
    cx: &mut ServerContext<'_>,
) -> Result<(&'m ClientHelloPayload, Vec<SignatureScheme>), Error> {
    let client_hello =
        require_handshake_msg!(m, HandshakeType::ClientHello, HandshakePayload::ClientHello)?;
    trace!("we got a clienthello {client_hello:?}");

    if !client_hello
        .compression_methods
        .contains(&Compression::Null)
    {
        return Err(cx.common.send_fatal_alert(
            AlertDescription::IllegalParameter,
            PeerIncompatible::NullCompressionRequired,
        ));
    }

    // No handshake messages should follow this one in this flight.
    cx.common.check_aligned_handshake()?;

    // Extract and validate the SNI DNS name, if any, before giving it to
    // the cert resolver. In particular, if it is invalid then we should
    // send an Illegal Parameter alert instead of the Internal Error alert
    // (or whatever) that we'd send if this were checked later or in a
    // different way.
    //
    // [RFC6066][] specifies that literal IP addresses are illegal in
    // `ServerName`s with a `name_type` of `host_name`.
    //
    // Some clients incorrectly send such extensions: we choose to
    // successfully parse these (into `ServerNamePayload::IpAddress`)
    // but then act like the client sent no `server_name` extension.
    //
    // [RFC6066]: https://datatracker.ietf.org/doc/html/rfc6066#section-3
    let name = client_hello
        .server_name
        .as_ref()
        .map(ServerNamePayload::client_hello_dns_name)
        .transpose()
        .map(Option::flatten);
    check_client_hello_sni(name, done_retry, cx)?;

    let sig_schemes = client_hello
        .signature_schemes
        .as_ref()
        .ok_or_else(|| {
            cx.common.send_fatal_alert(
                AlertDescription::HandshakeFailure,
                PeerIncompatible::SignatureAlgorithmsExtensionRequired,
            )
        })?;

    Ok((client_hello, sig_schemes.to_owned()))
}

/// Installs the first validated DNS name, or checks it against the original on retry.
pub(super) fn check_client_hello_sni(
    name: Result<Option<DnsName<'_>>, PeerMisbehaved>,
    done_retry: bool,
    cx: &mut ServerContext<'_>,
) -> Result<bool, Error> {
    let sni = name.map_err(|error| {
        cx.common
            .send_fatal_alert(AlertDescription::IllegalParameter, error)
    })?;

    if let (Some(sni), false) = (&sni, done_retry) {
        // Save the SNI into the session.
        // The SNI hostname is immutable once set.
        assert!(cx.data.sni.is_none());
        cx.data.sni = Some(sni.to_lowercase_owned());
    } else {
        check_client_hello_server_name_on_retry(sni.as_ref(), cx.data.sni.as_ref())?;
    }

    Ok(sni.is_some())
}

pub(crate) enum HandshakeHashOrBuffer {
    Buffer(HandshakeHashBuffer),
    Hash(HandshakeHash),
}

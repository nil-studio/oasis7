use alloc::boxed::Box;
use alloc::collections::BTreeSet;
#[cfg(feature = "logging")]
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::{Deref, DerefMut};
use core::{fmt, iter};

use pki_types::{CertificateDer, DnsName};

#[cfg(feature = "tls12")]
use crate::crypto::ActiveKeyExchange;
use crate::crypto::SecureRandom;
use crate::enums::{
    AlertDescription, CertificateCompressionAlgorithm, CertificateType, CipherSuite,
    EchClientHelloType, HandshakeType, ProtocolVersion, SignatureScheme,
};
use crate::error::{InvalidMessage, PeerMisbehaved};
#[cfg(feature = "tls12")]
use crate::ffdhe_groups::FfdheGroup;
use crate::log::warn;
use crate::msgs::base::{MaybeEmpty, NonEmpty, Payload, PayloadU8, PayloadU16, PayloadU24};
use crate::msgs::codec::{
    self, Codec, LengthPrefixedBuffer, ListLength, Reader, TlsListElement, TlsListIter,
};
use crate::msgs::enums::{
    CertificateStatusType, ClientCertificateType, Compression, ECCurveType, ECPointFormat,
    EchVersion, ExtensionType, HpkeAead, HpkeKdf, HpkeKem, KeyUpdateRequest, NamedGroup,
    PskKeyExchangeMode, ServerNameType,
};
use crate::rand;
use crate::sync::Arc;
use crate::verify::DigitallySignedStruct;
use crate::x509::wrap_in_sequence;

/// Create a newtype wrapper around a given type.
///
/// This is used to create newtypes for the various TLS message types which is used to wrap
/// the `PayloadU8` or `PayloadU16` types. This is typically used for types where we don't need
/// anything other than access to the underlying bytes.
macro_rules! wrapped_payload(
  ($(#[$comment:meta])* $vis:vis struct $name:ident, $inner:ident$(<$inner_ty:ty>)?,) => {
    $(#[$comment])*
    #[derive(Clone, Debug)]
    $vis struct $name($inner$(<$inner_ty>)?);

    impl From<Vec<u8>> for $name {
        fn from(v: Vec<u8>) -> Self {
            Self($inner::new(v))
        }
    }

    impl AsRef<[u8]> for $name {
        fn as_ref(&self) -> &[u8] {
            self.0.0.as_slice()
        }
    }

    impl Codec<'_> for $name {
        fn encode(&self, bytes: &mut Vec<u8>) {
            self.0.encode(bytes);
        }

        fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
            Ok(Self($inner::read(r)?))
        }
    }
  }
);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Random(pub(crate) [u8; 32]);

impl fmt::Debug for Random {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        super::base::hex(f, &self.0)
    }
}

static HELLO_RETRY_REQUEST_RANDOM: Random = Random([
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91,
    0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
]);

static ZERO_RANDOM: Random = Random([0u8; 32]);

impl Codec<'_> for Random {
    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&self.0);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let Some(bytes) = r.take(32) else {
            return Err(InvalidMessage::MissingData("Random"));
        };

        let mut opaque = [0; 32];
        opaque.clone_from_slice(bytes);
        Ok(Self(opaque))
    }
}

impl Random {
    pub(crate) fn new(secure_random: &dyn SecureRandom) -> Result<Self, rand::GetRandomFailed> {
        let mut data = [0u8; 32];
        secure_random.fill(&mut data)?;
        Ok(Self(data))
    }
}

impl From<[u8; 32]> for Random {
    #[inline]
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

#[derive(Copy, Clone)]
pub(crate) struct SessionId {
    len: usize,
    data: [u8; 32],
}

impl fmt::Debug for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        super::base::hex(f, &self.data[..self.len])
    }
}

impl PartialEq for SessionId {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }

        let mut diff = 0u8;
        for i in 0..self.len {
            diff |= self.data[i] ^ other.data[i];
        }

        diff == 0u8
    }
}

impl Codec<'_> for SessionId {
    fn encode(&self, bytes: &mut Vec<u8>) {
        debug_assert!(self.len <= 32);
        bytes.push(self.len as u8);
        bytes.extend_from_slice(self.as_ref());
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let len = u8::read(r)? as usize;
        Self::check_len(len)?;

        let Some(bytes) = r.take(len) else {
            return Err(InvalidMessage::MissingData("SessionID"));
        };

        let mut out = [0u8; 32];
        out[..len].clone_from_slice(&bytes[..len]);
        Ok(Self { data: out, len })
    }
}

impl SessionId {
    fn check_len(len: usize) -> Result<(), InvalidMessage> {
        if len > 32 {
            return Err(InvalidMessage::TrailingData("SessionID"));
        }
        Ok(())
    }

    pub(crate) fn random(secure_random: &dyn SecureRandom) -> Result<Self, rand::GetRandomFailed> {
        let mut data = [0u8; 32];
        secure_random.fill(&mut data)?;
        Ok(Self { data, len: 32 })
    }

    pub(crate) fn empty() -> Self {
        Self {
            data: [0u8; 32],
            len: 0,
        }
    }

    #[cfg(feature = "tls12")]
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl AsRef<[u8]> for SessionId {
    fn as_ref(&self) -> &[u8] {
        &self.data[..self.len]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnknownExtension {
    pub(crate) typ: ExtensionType,
    pub(crate) payload: Payload<'static>,
}

impl UnknownExtension {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.payload.encode(bytes);
    }

    fn read(typ: ExtensionType, r: &mut Reader<'_>) -> Self {
        let payload = Payload::read(r).into_owned();
        Self { typ, payload }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SupportedEcPointFormats {
    pub(crate) uncompressed: bool,
}

impl Codec<'_> for SupportedEcPointFormats {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let inner = LengthPrefixedBuffer::new(ECPointFormat::SIZE_LEN, bytes);

        if self.uncompressed {
            ECPointFormat::Uncompressed.encode(inner.buf);
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let mut uncompressed = false;

        for pf in TlsListIter::<ECPointFormat>::new(r)? {
            if let ECPointFormat::Uncompressed = pf? {
                uncompressed = true;
            }
        }

        Ok(Self { uncompressed })
    }
}

impl Default for SupportedEcPointFormats {
    fn default() -> Self {
        Self { uncompressed: true }
    }
}

/// RFC8422: `ECPointFormat ec_point_format_list<1..2^8-1>`
impl TlsListElement for ECPointFormat {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("ECPointFormats"),
    };
}

/// RFC8422: `NamedCurve named_curve_list<2..2^16-1>`
impl TlsListElement for NamedGroup {
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("NamedGroups"),
    };
}

/// RFC8446: `SignatureScheme supported_signature_algorithms<2..2^16-2>;`
impl TlsListElement for SignatureScheme {
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::NoSignatureSchemes,
    };
}

#[derive(Clone, Debug)]
pub(crate) enum ServerNamePayload<'a> {
    /// A successfully decoded value:
    SingleDnsName(DnsName<'a>),

    /// A DNS name which was actually an IP address
    IpAddress,

    /// A successfully decoded, but syntactically-invalid value.
    Invalid,
}

impl ServerNamePayload<'_> {
    fn into_owned(self) -> ServerNamePayload<'static> {
        match self {
            Self::SingleDnsName(d) => ServerNamePayload::SingleDnsName(d.to_owned()),
            Self::IpAddress => ServerNamePayload::IpAddress,
            Self::Invalid => ServerNamePayload::Invalid,
        }
    }

    pub(crate) fn client_hello_dns_name(&self) -> Result<Option<DnsName<'_>>, PeerMisbehaved> {
        let name = match self {
            Self::SingleDnsName(dns) => ServerNamePayload::SingleDnsName(dns.borrow()),
            Self::IpAddress => ServerNamePayload::IpAddress,
            Self::Invalid => ServerNamePayload::Invalid,
        };
        name.into_client_hello_dns_name()
    }

    /// RFC6066: `ServerName server_name_list<1..2^16-1>`
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("ServerNames"),
    };
}

impl<'a> ServerNamePayload<'a> {
    fn into_client_hello_dns_name(self) -> Result<Option<DnsName<'a>>, PeerMisbehaved> {
        match self {
            Self::SingleDnsName(dns) => Ok(Some(dns)),
            Self::IpAddress => Ok(None),
            Self::Invalid => Err(PeerMisbehaved::ServerNameMustContainOneHostName),
        }
    }
}

/// Compares ClientHello names for HelloRetryRequest using the server's DNS-name equality.
///
/// Pass `None` for an absent extension or a host name that decoded to an IP address.
pub fn check_client_hello_server_name_on_retry(
    current: Option<&DnsName<'_>>,
    initial: Option<&DnsName<'_>>,
) -> Result<(), PeerMisbehaved> {
    if current == initial {
        return Ok(());
    }
    Err(PeerMisbehaved::ServerNameDifferedOnRetry)
}

/// Simplified encoding/decoding for a `ServerName` extension payload to/from `DnsName`
///
/// This is possible because:
///
/// - the spec (RFC6066) disallows multiple names for a given name type
/// - name types other than ServerNameType::HostName are not defined, and they and
///   any data that follows them cannot be skipped over.
impl<'a> Codec<'a> for ServerNamePayload<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let server_name_list = LengthPrefixedBuffer::new(Self::SIZE_LEN, bytes);

        let ServerNamePayload::SingleDnsName(dns_name) = self else {
            return;
        };

        ServerNameType::HostName.encode(server_name_list.buf);
        let name_slice = dns_name.as_ref().as_bytes();
        (name_slice.len() as u16).encode(server_name_list.buf);
        server_name_list
            .buf
            .extend_from_slice(name_slice);
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        let mut found = None;

        let len = Self::SIZE_LEN.read(r)?;
        let mut sub = r.sub(len)?;

        while sub.any_left() {
            let typ = ServerNameType::read(&mut sub)?;

            let payload = match typ {
                ServerNameType::HostName => HostNamePayload::read(&mut sub)?,
                _ => {
                    // Consume remainder of extension bytes.  Since the length of the item
                    // is an unknown encoding, we cannot continue.
                    sub.rest();
                    break;
                }
            };

            // "The ServerNameList MUST NOT contain more than one name of
            // the same name_type." - RFC6066
            if found.is_some() {
                warn!("Illegal SNI extension: duplicate host_name received");
                return Err(InvalidMessage::InvalidServerName);
            }

            found = match payload {
                HostNamePayload::HostName(dns_name) => {
                    Some(Self::SingleDnsName(dns_name.to_owned()))
                }

                HostNamePayload::IpAddress(_invalid) => {
                    warn!(
                        "Illegal SNI extension: ignoring IP address presented as hostname ({_invalid:?})"
                    );
                    Some(Self::IpAddress)
                }

                HostNamePayload::Invalid(_invalid) => {
                    warn!(
                        "Illegal SNI hostname received {:?}",
                        String::from_utf8_lossy(&_invalid.0)
                    );
                    Some(Self::Invalid)
                }
            };
        }

        Ok(found.unwrap_or(Self::Invalid))
    }
}

impl<'a> From<&DnsName<'a>> for ServerNamePayload<'static> {
    fn from(value: &DnsName<'a>) -> Self {
        Self::SingleDnsName(trim_hostname_trailing_dot_for_sni(value))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum HostNamePayload {
    HostName(DnsName<'static>),
    IpAddress(PayloadU16<NonEmpty>),
    Invalid(PayloadU16<NonEmpty>),
}

impl HostNamePayload {
    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        use pki_types::ServerName;
        let raw = PayloadU16::<NonEmpty>::read(r)?;

        match classify_client_hello_hostname(&raw.0) {
            Some(ServerName::DnsName(d)) => Ok(Self::HostName(d.to_owned())),
            Some(ServerName::IpAddress(_)) => Ok(Self::IpAddress(raw)),
            _ => Ok(Self::Invalid(raw)),
        }
    }
}

fn classify_client_hello_hostname(raw: &[u8]) -> Option<pki_types::ServerName<'_>> {
    pki_types::ServerName::try_from(raw).ok()
}

wrapped_payload!(
    /// RFC7301: `opaque ProtocolName<1..2^8-1>;`
    pub(crate) struct ProtocolName, PayloadU8<NonEmpty>,
);

impl PartialEq for ProtocolName {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Deref for ProtocolName {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        self.as_ref()
    }
}

/// RFC7301: `ProtocolName protocol_name_list<2..2^16-1>`
impl TlsListElement for ProtocolName {
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("ProtocolNames"),
    };
}

/// RFC7301 encodes a single protocol name as `Vec<ProtocolName>`
#[derive(Clone, Debug)]
pub(crate) struct SingleProtocolName(ProtocolName);

impl SingleProtocolName {
    pub(crate) fn new(single: ProtocolName) -> Self {
        Self(single)
    }

    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("ProtocolNames"),
    };
}

impl Codec<'_> for SingleProtocolName {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let body = LengthPrefixedBuffer::new(Self::SIZE_LEN, bytes);
        self.0.encode(body.buf);
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let len = Self::SIZE_LEN.read(reader)?;
        let mut sub = reader.sub(len)?;

        let item = ProtocolName::read(&mut sub)?;

        if sub.any_left() {
            Err(InvalidMessage::TrailingData("SingleProtocolName"))
        } else {
            Ok(Self(item))
        }
    }
}

impl AsRef<ProtocolName> for SingleProtocolName {
    fn as_ref(&self) -> &ProtocolName {
        &self.0
    }
}

// --- TLS 1.3 Key shares ---
#[derive(Clone, Debug)]
pub(crate) struct KeyShareEntry {
    pub(crate) group: NamedGroup,
    /// RFC8446: `opaque key_exchange<1..2^16-1>;`
    pub(crate) payload: PayloadU16<NonEmpty>,
}

impl KeyShareEntry {
    pub(crate) fn new(group: NamedGroup, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            group,
            payload: PayloadU16::new(payload.into()),
        }
    }
}

impl Codec<'_> for KeyShareEntry {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.group.encode(bytes);
        self.payload.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let group = NamedGroup::read(r)?;
        let payload = PayloadU16::read(r)?;

        Ok(Self { group, payload })
    }
}

// --- TLS 1.3 PresharedKey offers ---
#[derive(Clone, Debug)]
pub(crate) struct PresharedKeyIdentity {
    /// RFC8446: `opaque identity<1..2^16-1>;`
    pub(crate) identity: PayloadU16<NonEmpty>,
    pub(crate) obfuscated_ticket_age: u32,
}

impl PresharedKeyIdentity {
    pub(crate) fn new(id: Vec<u8>, age: u32) -> Self {
        Self {
            identity: PayloadU16::new(id),
            obfuscated_ticket_age: age,
        }
    }
}

impl Codec<'_> for PresharedKeyIdentity {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.identity.encode(bytes);
        self.obfuscated_ticket_age.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            identity: PayloadU16::read(r)?,
            obfuscated_ticket_age: u32::read(r)?,
        })
    }
}

/// RFC8446: `PskIdentity identities<7..2^16-1>;`
impl TlsListElement for PresharedKeyIdentity {
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("PskIdentities"),
    };
}

wrapped_payload!(
    /// RFC8446: `opaque PskBinderEntry<32..255>;`
    pub(crate) struct PresharedKeyBinder, PayloadU8<NonEmpty>,
);

/// RFC8446: `PskBinderEntry binders<33..2^16-1>;`
impl TlsListElement for PresharedKeyBinder {
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("PskBinders"),
    };
}

#[derive(Clone, Debug)]
pub(crate) struct PresharedKeyOffer {
    pub(crate) identities: Vec<PresharedKeyIdentity>,
    pub(crate) binders: Vec<PresharedKeyBinder>,
}

impl PresharedKeyOffer {
    /// Make a new one with one entry.
    pub(crate) fn new(id: PresharedKeyIdentity, binder: Vec<u8>) -> Self {
        Self {
            identities: vec![id],
            binders: vec![PresharedKeyBinder::from(binder)],
        }
    }

    pub(crate) fn shape(&self) -> ClientHelloPskOfferShape {
        ClientHelloPskOfferShape {
            identities: self.identities.len(),
            binders: self.binders.len(),
        }
    }
}

/// Syntax-checked counts in a ClientHello pre-shared key offer.
///
/// Counts are sufficient for this offer's policy checks. Resumption also
/// requires the identity and binder bytes from the ordinary decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientHelloPskOfferShape {
    identities: usize,
    binders: usize,
}

impl ClientHelloPskOfferShape {
    /// Applies the TLS 1.3 offer checks after retry checks and finding a share for the selected group.
    pub fn check_tls13_policy(
        &self,
        modes_present: bool,
    ) -> Result<(), (AlertDescription, PeerMisbehaved)> {
        // A client offering a PSK must also send psk_key_exchange_modes.
        if !modes_present {
            return Err((
                AlertDescription::MissingExtension,
                PeerMisbehaved::MissingPskModesExtension,
            ));
        }
        if self.binders == 0 {
            return Err((
                AlertDescription::DecodeError,
                PeerMisbehaved::MissingBinderInPskExtension,
            ));
        }
        if self.binders != self.identities {
            return Err((
                AlertDescription::IllegalParameter,
                PeerMisbehaved::PskExtensionWithMismatchedIdsAndBinders,
            ));
        }
        Ok(())
    }
}

impl Codec<'_> for PresharedKeyOffer {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.identities.encode(bytes);
        self.binders.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            identities: Vec::read(r)?,
            binders: Vec::read(r)?,
        })
    }
}

// --- RFC6066 certificate status request ---
wrapped_payload!(pub(crate) struct ResponderId, PayloadU16,);

/// RFC6066: `ResponderID responder_id_list<0..2^16-1>;`
impl TlsListElement for ResponderId {
    const SIZE_LEN: ListLength = ListLength::U16;
}

#[derive(Clone, Debug)]
pub(crate) struct OcspCertificateStatusRequest {
    pub(crate) responder_ids: Vec<ResponderId>,
    pub(crate) extensions: PayloadU16,
}

impl Codec<'_> for OcspCertificateStatusRequest {
    fn encode(&self, bytes: &mut Vec<u8>) {
        CertificateStatusType::OCSP.encode(bytes);
        self.responder_ids.encode(bytes);
        self.extensions.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            responder_ids: Vec::read(r)?,
            extensions: PayloadU16::read(r)?,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) enum CertificateStatusRequest {
    Ocsp(OcspCertificateStatusRequest),
    Unknown((CertificateStatusType, Payload<'static>)),
}

impl Codec<'_> for CertificateStatusRequest {
    fn encode(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::Ocsp(r) => r.encode(bytes),
            Self::Unknown((typ, payload)) => {
                typ.encode(bytes);
                payload.encode(bytes);
            }
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let typ = CertificateStatusType::read(r)?;

        match typ {
            CertificateStatusType::OCSP => {
                let ocsp_req = OcspCertificateStatusRequest::read(r)?;
                Ok(Self::Ocsp(ocsp_req))
            }
            _ => {
                let data = Payload::read(r).into_owned();
                Ok(Self::Unknown((typ, data)))
            }
        }
    }
}

impl CertificateStatusRequest {
    pub(crate) fn build_ocsp() -> Self {
        let ocsp = OcspCertificateStatusRequest {
            responder_ids: Vec::new(),
            extensions: PayloadU16::empty(),
        };
        Self::Ocsp(ocsp)
    }
}

// ---

/// RFC8446: `PskKeyExchangeMode ke_modes<1..255>;`
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PskKeyExchangeModes {
    pub(crate) psk_dhe: bool,
    pub(crate) psk: bool,
}

impl Codec<'_> for PskKeyExchangeModes {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let inner = LengthPrefixedBuffer::new(PskKeyExchangeMode::SIZE_LEN, bytes);
        if self.psk_dhe {
            PskKeyExchangeMode::PSK_DHE_KE.encode(inner.buf);
        }
        if self.psk {
            PskKeyExchangeMode::PSK_KE.encode(inner.buf);
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let mut psk_dhe = false;
        let mut psk = false;

        for ke in TlsListIter::<PskKeyExchangeMode>::new(reader)? {
            match ke? {
                PskKeyExchangeMode::PSK_DHE_KE => psk_dhe = true,
                PskKeyExchangeMode::PSK_KE => psk = true,
                _ => continue,
            };
        }

        Ok(Self { psk_dhe, psk })
    }
}

impl TlsListElement for PskKeyExchangeMode {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("PskKeyExchangeModes"),
    };
}

/// RFC8446: `KeyShareEntry client_shares<0..2^16-1>;`
impl TlsListElement for KeyShareEntry {
    const SIZE_LEN: ListLength = ListLength::U16;
}

/// The body of the `SupportedVersions` extension when it appears in a
/// `ClientHello`
///
/// This is documented as a preference-order vector, but we (as a server)
/// ignore the preference of the client.
///
/// RFC8446: `ProtocolVersion versions<2..254>;`
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SupportedProtocolVersions {
    pub(crate) tls13: bool,
    pub(crate) tls12: bool,
}

impl SupportedProtocolVersions {
    /// Return true if `filter` returns true for any enabled version.
    pub(crate) fn any(&self, filter: impl Fn(ProtocolVersion) -> bool) -> bool {
        if self.tls13 && filter(ProtocolVersion::TLSv1_3) {
            return true;
        }
        if self.tls12 && filter(ProtocolVersion::TLSv1_2) {
            return true;
        }
        false
    }

    const LIST_LENGTH: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("ProtocolVersions"),
    };
}

impl Codec<'_> for SupportedProtocolVersions {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let inner = LengthPrefixedBuffer::new(Self::LIST_LENGTH, bytes);
        if self.tls13 {
            ProtocolVersion::TLSv1_3.encode(inner.buf);
        }
        if self.tls12 {
            ProtocolVersion::TLSv1_2.encode(inner.buf);
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let mut tls12 = false;
        let mut tls13 = false;

        for pv in TlsListIter::<ProtocolVersion>::new(reader)? {
            match pv? {
                ProtocolVersion::TLSv1_3 => tls13 = true,
                ProtocolVersion::TLSv1_2 => tls12 = true,
                _ => continue,
            };
        }

        Ok(Self { tls13, tls12 })
    }
}

impl TlsListElement for ProtocolVersion {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("ProtocolVersions"),
    };
}

/// RFC7250: `CertificateType client_certificate_types<1..2^8-1>;`
///
/// Ditto `CertificateType server_certificate_types<1..2^8-1>;`
impl TlsListElement for CertificateType {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("CertificateTypes"),
    };
}

/// RFC8879: `CertificateCompressionAlgorithm algorithms<2..2^8-2>;`
impl TlsListElement for CertificateCompressionAlgorithm {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("CertificateCompressionAlgorithms"),
    };
}

/// A precursor to `ClientExtensions`, allowing customisation.
///
/// This is smaller than `ClientExtensions`, as it only contains the extensions
/// we need to vary between different protocols (eg, TCP-TLS versus QUIC).
#[derive(Clone, Default)]
pub(crate) struct ClientExtensionsInput<'a> {
    /// QUIC transport parameters
    pub(crate) transport_parameters: Option<TransportParameters<'a>>,

    /// ALPN protocols
    pub(crate) protocols: Option<Vec<ProtocolName>>,
}

impl ClientExtensionsInput<'_> {
    pub(crate) fn from_alpn(alpn_protocols: Vec<Vec<u8>>) -> ClientExtensionsInput<'static> {
        let protocols = match alpn_protocols.is_empty() {
            true => None,
            false => Some(
                alpn_protocols
                    .into_iter()
                    .map(ProtocolName::from)
                    .collect::<Vec<_>>(),
            ),
        };

        ClientExtensionsInput {
            transport_parameters: None,
            protocols,
        }
    }

    pub(crate) fn into_owned(self) -> ClientExtensionsInput<'static> {
        let Self {
            transport_parameters,
            protocols,
        } = self;
        ClientExtensionsInput {
            transport_parameters: transport_parameters.map(|x| x.into_owned()),
            protocols,
        }
    }
}

#[derive(Clone)]
pub(crate) enum TransportParameters<'a> {
    /// QUIC transport parameters (RFC9001 prior to draft 33)
    QuicDraft(Payload<'a>),

    /// QUIC transport parameters (RFC9001)
    Quic(Payload<'a>),
}

impl TransportParameters<'_> {
    pub(crate) fn into_owned(self) -> TransportParameters<'static> {
        match self {
            Self::QuicDraft(v) => TransportParameters::QuicDraft(v.into_owned()),
            Self::Quic(v) => TransportParameters::Quic(v.into_owned()),
        }
    }
}

/// RFC 9149: ClientTicketRequest extension payload.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClientTicketRequest {
    /// Tickets desired when the server negotiates a new connection.
    pub new_session_count: u8,
    /// Tickets desired when the server resumes using a presented ticket.
    pub resumption_count: u8,
}

impl Codec<'_> for ClientTicketRequest {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.new_session_count.encode(bytes);
        self.resumption_count.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            new_session_count: u8::read(r)?,
            resumption_count: u8::read(r)?,
        })
    }
}

/// RFC 9149: ServerTicketRequestHint extension payload.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ServerTicketRequestHint {
    pub(crate) expected_count: u8,
}

impl Codec<'_> for ServerTicketRequestHint {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.expected_count.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            expected_count: u8::read(r)?,
        })
    }
}

extension_struct! {
    /// A representation of extensions present in a `ClientHello` message
    ///
    /// All extensions are optional (by definition) so are represented with `Option<T>`.
    ///
    /// Some extensions have an empty value and are represented with Option<()>.
    ///
    /// Unknown extensions are dropped during parsing.
    pub(crate) struct ClientExtensions<'a> {
        /// Requested server name indication (RFC6066)
        ExtensionType::ServerName =>
            pub(crate) server_name: Option<ServerNamePayload<'a>>,

        /// Certificate status is requested (RFC6066)
        ExtensionType::StatusRequest =>
            pub(crate) certificate_status_request: Option<CertificateStatusRequest>,

        /// Supported groups (RFC4492/RFC8446)
        ExtensionType::EllipticCurves =>
            pub(crate) named_groups: Option<Vec<NamedGroup>>,

        /// Supported EC point formats (RFC4492)
        ExtensionType::ECPointFormats =>
            pub(crate) ec_point_formats: Option<SupportedEcPointFormats>,

        /// Supported signature schemes (RFC5246/RFC8446)
        ExtensionType::SignatureAlgorithms =>
            pub(crate) signature_schemes: Option<Vec<SignatureScheme>>,

        /// Offered ALPN protocols (RFC6066)
        ExtensionType::ALProtocolNegotiation =>
            pub(crate) protocols: Option<Vec<ProtocolName>>,

        /// Available client certificate types (RFC7250)
        ExtensionType::ClientCertificateType =>
            pub(crate) client_certificate_types: Option<Vec<CertificateType>>,

        /// Acceptable server certificate types (RFC7250)
        ExtensionType::ServerCertificateType =>
            pub(crate) server_certificate_types: Option<Vec<CertificateType>>,

        /// Extended master secret is requested (RFC7627)
        ExtensionType::ExtendedMasterSecret =>
            pub(crate) extended_master_secret_request: Option<()>,

        /// Offered certificate compression methods (RFC8879)
        ExtensionType::CompressCertificate =>
            pub(crate) certificate_compression_algorithms: Option<Vec<CertificateCompressionAlgorithm>>,

        /// Session ticket offer or request (RFC5077/RFC8446)
        ExtensionType::SessionTicket =>
            pub(crate) session_ticket: Option<ClientSessionTicket>,

        /// Offered preshared keys (RFC8446)
        ExtensionType::PreSharedKey =>
            pub(crate) preshared_key_offer: Option<PresharedKeyOffer>,

        /// Early data is requested (RFC8446)
        ExtensionType::EarlyData =>
            pub(crate) early_data_request: Option<()>,

        /// Supported TLS versions (RFC8446)
        ExtensionType::SupportedVersions =>
            pub(crate) supported_versions: Option<SupportedProtocolVersions>,

        /// Stateless HelloRetryRequest cookie (RFC8446)
        ExtensionType::Cookie =>
            pub(crate) cookie: Option<PayloadU16<NonEmpty>>,

        /// Offered preshared key modes (RFC8446)
        ExtensionType::PSKKeyExchangeModes =>
            pub(crate) preshared_key_modes: Option<PskKeyExchangeModes>,

        /// Certificate authority names (RFC8446)
        ExtensionType::CertificateAuthorities =>
            pub(crate) certificate_authority_names: Option<Vec<DistinguishedName>>,

        /// Offered key exchange shares (RFC8446)
        ExtensionType::KeyShare =>
            pub(crate) key_shares: Option<Vec<KeyShareEntry>>,

        /// QUIC transport parameters (RFC9001)
        ExtensionType::TransportParameters =>
            pub(crate) transport_parameters: Option<Payload<'a>>,

        /// Ticket request (RFC9149)
        ExtensionType::TicketRequest =>
            pub(crate) ticket_request: Option<ClientTicketRequest>,

        /// Secure renegotiation (RFC5746)
        ExtensionType::RenegotiationInfo =>
            pub(crate) renegotiation_info: Option<PayloadU8>,

        /// QUIC transport parameters (RFC9001 prior to draft 33)
        ExtensionType::TransportParametersDraft =>
            pub(crate) transport_parameters_draft: Option<Payload<'a>>,

        /// Encrypted inner client hello (draft-ietf-tls-esni)
        ExtensionType::EncryptedClientHello =>
            pub(crate) encrypted_client_hello: Option<EncryptedClientHello>,

        /// Encrypted client hello outer extensions (draft-ietf-tls-esni)
        ExtensionType::EncryptedClientHelloOuterExtensions =>
            pub(crate) encrypted_client_hello_outer: Option<Vec<ExtensionType>>,
    } + {
        /// Order randomization seed.
        pub(crate) order_seed: u16,

        /// Extensions that must appear contiguously.
        pub(crate) contiguous_extensions: Vec<ExtensionType>,
    }
}

impl ClientExtensions<'_> {
    pub(crate) fn into_owned(self) -> ClientExtensions<'static> {
        let Self {
            server_name,
            certificate_status_request,
            named_groups,
            ec_point_formats,
            signature_schemes,
            protocols,
            client_certificate_types,
            server_certificate_types,
            extended_master_secret_request,
            certificate_compression_algorithms,
            session_ticket,
            preshared_key_offer,
            early_data_request,
            supported_versions,
            cookie,
            preshared_key_modes,
            certificate_authority_names,
            key_shares,
            transport_parameters,
            ticket_request,
            renegotiation_info,
            transport_parameters_draft,
            encrypted_client_hello,
            encrypted_client_hello_outer,
            order_seed,
            contiguous_extensions,
        } = self;
        ClientExtensions {
            server_name: server_name.map(|x| x.into_owned()),
            certificate_status_request,
            named_groups,
            ec_point_formats,
            signature_schemes,
            protocols,
            client_certificate_types,
            server_certificate_types,
            extended_master_secret_request,
            certificate_compression_algorithms,
            session_ticket,
            preshared_key_offer,
            early_data_request,
            supported_versions,
            cookie,
            preshared_key_modes,
            certificate_authority_names,
            key_shares,
            transport_parameters: transport_parameters.map(|x| x.into_owned()),
            ticket_request,
            renegotiation_info,
            transport_parameters_draft: transport_parameters_draft.map(|x| x.into_owned()),
            encrypted_client_hello,
            encrypted_client_hello_outer,
            order_seed,
            contiguous_extensions,
        }
    }

    pub(crate) fn used_extensions_in_encoding_order(&self) -> Vec<ExtensionType> {
        let mut exts = self.order_insensitive_extensions_in_random_order();
        exts.extend(&self.contiguous_extensions);

        if self
            .encrypted_client_hello_outer
            .is_some()
        {
            exts.push(ExtensionType::EncryptedClientHelloOuterExtensions);
        }
        if self.encrypted_client_hello.is_some() {
            exts.push(ExtensionType::EncryptedClientHello);
        }
        if self.preshared_key_offer.is_some() {
            exts.push(ExtensionType::PreSharedKey);
        }
        exts
    }

    /// Returns extensions which don't need a specific order, in randomized order.
    ///
    /// Extensions are encoded in three portions:
    ///
    /// - First, extensions not otherwise dealt with by other cases.
    ///   These are encoded in random order, controlled by `self.order_seed`,
    ///   and this is the set of extensions returned by this function.
    ///
    /// - Second, extensions named in `self.contiguous_extensions`, in the order
    ///   given by that field.
    ///
    /// - Lastly, any ECH and PSK extensions (in that order).  These
    ///   are required to be last by the standard.
    fn order_insensitive_extensions_in_random_order(&self) -> Vec<ExtensionType> {
        let mut order = self.collect_used();

        // Remove extensions which have specific order requirements.
        order.retain(|ext| {
            !(matches!(
                ext,
                ExtensionType::PreSharedKey
                    | ExtensionType::EncryptedClientHello
                    | ExtensionType::EncryptedClientHelloOuterExtensions
            ) || self.contiguous_extensions.contains(ext))
        });

        order.sort_by_cached_key(|new_ext| {
            let seed = ((self.order_seed as u32) << 16) | (u16::from(*new_ext) as u32);
            low_quality_integer_hash(seed)
        });

        order
    }
}

impl<'a> Codec<'a> for ClientExtensions<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let order = self.used_extensions_in_encoding_order();

        if order.is_empty() {
            return;
        }

        let body = LengthPrefixedBuffer::new(ListLength::U16, bytes);
        for item in order {
            self.encode_one(item, body.buf);
        }
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        let mut out = Self::default();

        // extensions length can be absent if no extensions
        if !r.any_left() {
            return Ok(out);
        }

        let mut checker = DuplicateExtensionChecker::new();

        let len = read_client_hello_extension_list_len(r)?;
        let mut sub = r.sub(len)?;

        while sub.any_left() {
            let typ = out.read_one(&mut sub, |unknown| checker.check(unknown))?;
            check_client_hello_psk_last(typ, sub.left())?;
        }

        Ok(out)
    }
}

fn read_client_hello_extension_list_len(r: &mut Reader<'_>) -> Result<usize, InvalidMessage> {
    Ok(usize::from(u16::read(r)?))
}

fn read_client_hello_extension_header(
    r: &mut Reader<'_>,
) -> Result<(ExtensionType, usize), InvalidMessage> {
    let typ = ExtensionType::read(r)?;
    Ok((typ, usize::from(u16::read(r)?)))
}

fn check_client_hello_psk_last(typ: ExtensionType, remaining: usize) -> Result<(), InvalidMessage> {
    if typ == ExtensionType::PreSharedKey && remaining != 0 {
        return Err(InvalidMessage::PreSharedKeyIsNotFinalExtension);
    }
    Ok(())
}

/// Number of bytes required for an exact bitmap over the extension type wire domain.
pub const CLIENT_HELLO_EXTENSION_BITMAP_BYTES: usize = 8192;

/// An incremental ClientHello extension list reader using caller-owned duplicate-check storage.
///
/// The caller supplies sequential fragments of the framed handshake body after the prefix.
/// The caller validates every recognized extension body before asking for another extension.
pub struct ClientHelloExtensionStream<'storage> {
    seen: &'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES],
    wire_len: usize,
    list_remaining: usize,
    state: ExtensionStreamState,
    header: [u8; 4],
    header_bytes: usize,
}

enum ExtensionStreamState {
    ListLength,
    Header,
    Body {
        typ: ExtensionType,
        len: usize,
        emitted: usize,
    },
    AfterBody(ExtensionType),
    End,
    Failed(InvalidMessage),
}

/// A single result of reading the ClientHello extension stream.
pub enum ClientHelloExtensionStep<'a> {
    /// All supplied bytes were consumed; the field needs more bytes.
    NeedMore,
    /// One portion of a length-delimited extension body.
    Body {
        /// Extension type as encoded on the wire.
        typ: u16,
        /// The ordinary Rustls ClientHello parser recognizes the extension.
        recognized: bool,
        /// Declared length of the entire body.
        body_len: usize,
        /// Offset in the body of the yielded bytes.
        offset: usize,
        /// Borrowed body bytes from this fragment.
        bytes: &'a [u8],
        /// Available bytes for the next call, after processing this event.
        rest: &'a [u8],
    },
    /// The entire list was read, including the check after its final extension.
    End,
}

impl<'storage> ClientHelloExtensionStream<'storage> {
    /// Starts a list with the exact number of handshake-body bytes remaining after its prefix.
    ///
    /// Clears the supplied bitmap. A body with no extension-list length is accepted as empty.
    pub fn new(
        wire_len: usize,
        seen: &'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES],
    ) -> Self {
        seen.fill(0);
        Self {
            seen,
            wire_len,
            list_remaining: 0,
            state: if wire_len == 0 {
                ExtensionStreamState::End
            } else {
                ExtensionStreamState::ListLength
            },
            header: [0; 4],
            header_bytes: 0,
        }
    }

    /// Advances to a body fragment or the end of the list.
    ///
    /// A body event may end exactly at a fragment boundary. Pass its `rest` in the
    /// next call after validating those body bytes, including an empty `rest` at
    /// the end of the handshake. The caller validates receipt of the complete
    /// framed handshake before reporting its first parsing error to the peer.
    /// A framing error is terminal and remains the result of later calls.
    pub fn push<'a>(
        &mut self,
        input: &'a [u8],
    ) -> Result<ClientHelloExtensionStep<'a>, InvalidMessage> {
        if let ExtensionStreamState::Failed(error) = self.state {
            return Err(error);
        }
        let result = self.advance(input);
        if let Err(error) = result {
            self.state = ExtensionStreamState::Failed(error);
        }
        result
    }

    fn advance<'a>(
        &mut self,
        mut input: &'a [u8],
    ) -> Result<ClientHelloExtensionStep<'a>, InvalidMessage> {
        use ExtensionStreamState::*;
        if input.len() > self.wire_len {
            return Err(InvalidMessage::TrailingData("ClientHelloPayload"));
        }

        loop {
            match self.state {
                ListLength => {
                    if !self.fill_header(&mut input, 2) {
                        if self.wire_len == 0 {
                            return Err(InvalidMessage::MissingData("u16"));
                        }
                        return Ok(ClientHelloExtensionStep::NeedMore);
                    }
                    let len =
                        read_client_hello_extension_list_len(&mut Reader::init(&self.header[..2]))?;
                    self.list_remaining = checked_hello_list_len(len, self.wire_len)?;
                    self.state = Header;
                }
                Header if self.list_remaining == 0 => self.state = End,
                Header => {
                    let width = self.list_remaining.min(self.header.len());
                    if !self.fill_header(&mut input, width) {
                        return Ok(ClientHelloExtensionStep::NeedMore);
                    }
                    let (typ, len) = read_client_hello_extension_header(&mut Reader::init(
                        &self.header[..width],
                    ))?;
                    self.list_remaining -= width;
                    checked_hello_list_len(len, self.list_remaining)?;
                    self.check_duplicate(typ)?;
                    self.state = Body {
                        typ,
                        len,
                        emitted: 0,
                    };
                }
                Body { typ, len, emitted } => {
                    let count = (len - emitted).min(input.len());
                    if count == 0 && emitted < len {
                        return Ok(ClientHelloExtensionStep::NeedMore);
                    }
                    let (bytes, rest) = input.split_at(count);
                    self.list_remaining -= count;
                    self.wire_len -= count;
                    let end = emitted + count;
                    self.state = if end == len {
                        AfterBody(typ)
                    } else {
                        Body {
                            typ,
                            len,
                            emitted: end,
                        }
                    };
                    return Ok(ClientHelloExtensionStep::Body {
                        typ: u16::from(typ),
                        recognized: ClientExtensions::ALL_EXTENSIONS.contains(&typ),
                        body_len: len,
                        offset: emitted,
                        bytes,
                        rest,
                    });
                }
                AfterBody(typ) => {
                    // A body-specific error precedes PSK-last, just as in the ordinary codec.
                    check_client_hello_psk_last(typ, self.list_remaining)?;
                    self.state = Header;
                }
                End => {
                    if self.wire_len != 0 {
                        return Err(InvalidMessage::TrailingData("ClientHelloPayload"));
                    }
                    return Ok(ClientHelloExtensionStep::End);
                }
                Failed(error) => return Err(error),
            }
        }
    }

    fn fill_header(&mut self, input: &mut &[u8], width: usize) -> bool {
        let count = copy_hello_prefix(&mut self.header[self.header_bytes..width], input);
        self.wire_len -= count;
        self.header_bytes += count;
        if self.header_bytes == width {
            self.header_bytes = 0;
            true
        } else {
            false
        }
    }

    fn check_duplicate(&mut self, typ: ExtensionType) -> Result<(), InvalidMessage> {
        let id = u16::from(typ);
        if !insert_hello_codepoint(self.seen, id) {
            return Err(InvalidMessage::DuplicateExtension(id));
        }
        Ok(())
    }
}

fn insert_hello_codepoint(seen: &mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES], id: u16) -> bool {
    let byte = &mut seen[usize::from(id / 8)];
    let bit = 1 << (id % 8);
    let inserted = *byte & bit == 0;
    *byte |= bit;
    inserted
}

/// Streaming validator for ClientHello extensions whose values reduce to flags.
pub struct ClientHelloFlagExtension {
    typ: ExtensionType,
    declared: usize,
    received: Option<usize>,
    // Variable-length fields supported here have one-byte length prefixes.
    encoded: [u8; 256],
}

/// Certificate types needed by the server's certificate negotiation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientHelloCertificateTypes {
    /// The peer listed X.509.
    pub x509: bool,
    /// The peer listed raw public keys.
    pub raw_public_key: bool,
}

impl ClientHelloCertificateTypes {
    pub(crate) fn add(&mut self, ty: CertificateType) {
        self.x509 |= ty == CertificateType::X509;
        self.raw_public_key |= ty == CertificateType::RawPublicKey;
    }
}

impl FromIterator<CertificateType> for ClientHelloCertificateTypes {
    fn from_iter<T: IntoIterator<Item = CertificateType>>(iter: T) -> Self {
        let mut offers = Self::default();
        for ty in iter {
            offers.add(ty);
        }
        offers
    }
}

/// Decoded values of the supported flag extensions.
#[derive(Debug, PartialEq, Eq)]
pub enum ClientHelloExtensionFlags {
    /// Versions relevant to this Rustls server.
    SupportedVersions {
        /// The client offered TLS 1.2.
        tls12: bool,
        /// The client offered TLS 1.3.
        tls13: bool,
    },
    /// Proposed pre-shared key exchange modes.
    PskKeyExchangeModes {
        /// The client offered PSK without an ephemeral key exchange.
        psk: bool,
        /// The client offered PSK with an ephemeral key exchange.
        psk_dhe: bool,
    },
    /// The client offered early data.
    EarlyData,
    /// Certificate types the client can provide for authentication.
    ClientCertificateTypes(ClientHelloCertificateTypes),
    /// Certificate types the client can accept from a server.
    ServerCertificateTypes(ClientHelloCertificateTypes),
    /// A valid legacy extension with no effect on the sealed TLS 1.3 profile.
    ValidatedCompatibility,
    /// A valid ticket request.
    TicketRequest,
    /// Certificate compression offers, including their deferred duplicate check.
    CertificateCompression {
        /// A wire algorithm identifier appeared twice, even if unsupported.
        has_duplicates: bool,
    },
}

impl ClientHelloFlagExtension {
    /// Starts validating a supported flag extension from an extension-stream body event.
    /// An unhandled extension still requires its own body validator when recognized by Rustls.
    pub fn new(typ: u16, body_len: usize) -> Option<Self> {
        let typ = ExtensionType::from(typ);
        match typ {
            ExtensionType::SupportedVersions
            | ExtensionType::PSKKeyExchangeModes
            | ExtensionType::EarlyData
            | ExtensionType::ClientCertificateType
            | ExtensionType::ServerCertificateType
            | ExtensionType::ECPointFormats
            | ExtensionType::ExtendedMasterSecret
            | ExtensionType::RenegotiationInfo
            | ExtensionType::TicketRequest
            | ExtensionType::CompressCertificate
            | ExtensionType::EncryptedClientHelloOuterExtensions
            | ExtensionType::SessionTicket
            | ExtensionType::TransportParameters
            | ExtensionType::TransportParametersDraft => Some(Self {
                typ,
                declared: body_len,
                received: Some(0),
                encoded: [0; 256],
            }),
            _ => None,
        }
    }

    /// Accepts the next bytes of this extension body, retaining only its codec's maximum prefix.
    /// Any rejected length is terminal.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), InvalidMessage> {
        let invalid = InvalidMessage::TrailingData("ClientExtensions");
        let received = self.received.ok_or(invalid)?;
        if bytes.len() > self.declared - received {
            self.received = None;
            return Err(invalid);
        }
        match self.typ {
            ExtensionType::SessionTicket
            | ExtensionType::TransportParameters
            | ExtensionType::TransportParametersDraft => {}
            _ => {
                let start = received.min(self.encoded.len());
                let count = (self.encoded.len() - start).min(bytes.len());
                self.encoded[start..start + count].copy_from_slice(&bytes[..count]);
            }
        }
        self.received = Some(received + bytes.len());
        Ok(())
    }

    /// Validates the complete body with the ordinary Rustls field codec.
    pub fn finish(self) -> Result<ClientHelloExtensionFlags, InvalidMessage> {
        let received = self
            .received
            .ok_or(InvalidMessage::TrailingData("ClientExtensions"))?;
        if received != self.declared {
            return Err(InvalidMessage::MessageTooShort);
        }
        let mut reader = Reader::init(&self.encoded[..received.min(self.encoded.len())]);
        let value = match self.typ {
            ExtensionType::SupportedVersions => {
                let versions = SupportedProtocolVersions::read(&mut reader)?;
                ClientHelloExtensionFlags::SupportedVersions {
                    tls12: versions.tls12,
                    tls13: versions.tls13,
                }
            }
            ExtensionType::PSKKeyExchangeModes => {
                let modes = PskKeyExchangeModes::read(&mut reader)?;
                ClientHelloExtensionFlags::PskKeyExchangeModes {
                    psk: modes.psk,
                    psk_dhe: modes.psk_dhe,
                }
            }
            ExtensionType::EarlyData => {
                <()>::read(&mut reader)?;
                ClientHelloExtensionFlags::EarlyData
            }
            ExtensionType::ClientCertificateType | ExtensionType::ServerCertificateType => {
                let mut offers = ClientHelloCertificateTypes::default();
                for ty in TlsListIter::<CertificateType>::new(&mut reader)? {
                    offers.add(ty?);
                }
                if self.typ == ExtensionType::ServerCertificateType {
                    ClientHelloExtensionFlags::ServerCertificateTypes(offers)
                } else {
                    ClientHelloExtensionFlags::ClientCertificateTypes(offers)
                }
            }
            ExtensionType::ECPointFormats => {
                SupportedEcPointFormats::read(&mut reader)?;
                ClientHelloExtensionFlags::ValidatedCompatibility
            }
            ExtensionType::ExtendedMasterSecret => {
                <()>::read(&mut reader)?;
                ClientHelloExtensionFlags::ValidatedCompatibility
            }
            ExtensionType::RenegotiationInfo => {
                let len = PayloadU8::<MaybeEmpty>::read_length(&mut reader)?;
                reader.sub(len)?;
                ClientHelloExtensionFlags::ValidatedCompatibility
            }
            ExtensionType::TicketRequest => {
                ClientTicketRequest::read(&mut reader)?;
                ClientHelloExtensionFlags::TicketRequest
            }
            ExtensionType::CompressCertificate => {
                let mut has_duplicates = false;
                for (index, algorithm) in
                    TlsListIter::<CertificateCompressionAlgorithm>::new(&mut reader)?.enumerate()
                {
                    let algorithm = u16::from(algorithm?).to_be_bytes();
                    has_duplicates |= self.encoded[1..1 + index * 2]
                        .chunks_exact(2)
                        .any(|earlier| earlier == algorithm);
                }
                ClientHelloExtensionFlags::CertificateCompression { has_duplicates }
            }
            ExtensionType::EncryptedClientHelloOuterExtensions => {
                let names = TlsListIter::<ExtensionType>::new(&mut reader)?;
                for name in names {
                    name?;
                }
                ClientHelloExtensionFlags::ValidatedCompatibility
            }
            ExtensionType::SessionTicket
            | ExtensionType::TransportParameters
            | ExtensionType::TransportParametersDraft => {
                // ClientSessionTicket and both transport parameter codecs accept
                // the entire declared body as opaque bytes on a TCP server.
                return Ok(ClientHelloExtensionFlags::ValidatedCompatibility);
            }
            _ => return Err(InvalidMessage::UnexpectedMessage("ClientHelloFlagExtension")),
        };
        reader.expect_empty("ClientExtensions")?;
        if received > self.encoded.len() {
            return Err(InvalidMessage::TrailingData("ClientExtensions"));
        }
        Ok(value)
    }
}

/// Validates length-delimited ClientHello fields whose payloads a sealed TCP
/// server does not need to retain.
pub struct ClientHelloOpaqueExtension {
    stage: OpaqueExtensionStage,
    body: usize,
    // Both nested lengths come from the original u16 wire codecs.
    list: u16,
    skip: u16,
    header: [u8; 5],
    received: u8,
    failure: Option<InvalidMessage>,
}

#[derive(Clone, Copy)]
enum OpaqueExtensionStage {
    Cookie,
    AuthorityList,
    AuthorityName,
    StatusType,
    ResponderList,
    ResponderName,
    OcspExtensions,
    EchType,
    EchSuite,
    EchEncapsulatedKey,
    EchPayload,
    OpaqueRest,
    End,
}

impl ClientHelloOpaqueExtension {
    /// Starts a supported extension from its wire type and declared length.
    pub fn new(typ: u16, body_len: usize) -> Option<Self> {
        use OpaqueExtensionStage::*;
        let stage = match ExtensionType::from(typ) {
            ExtensionType::Cookie => Cookie,
            ExtensionType::CertificateAuthorities => AuthorityList,
            ExtensionType::StatusRequest => StatusType,
            ExtensionType::EncryptedClientHello => EchType,
            _ => return None,
        };
        Some(Self {
            stage,
            body: body_len,
            list: 0,
            skip: 0,
            header: [0; 5],
            received: 0,
            failure: None,
        })
    }

    /// Consumes one fragment, validating every length before discarding the payload.
    /// The first syntax or framing failure is terminal.
    pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let result = self.push_inner(input);
        if let Err(error) = result {
            self.failure = Some(error);
        }
        result
    }

    fn push_inner(&mut self, mut input: &[u8]) -> Result<(), InvalidMessage> {
        use OpaqueExtensionStage::*;
        if input.len() > self.body {
            return Err(InvalidMessage::TrailingData("ClientExtensions"));
        }

        loop {
            let in_name_list = ::core::matches!(self.stage, AuthorityName | ResponderName);
            if self.skip != 0 {
                let count = input.len().min(usize::from(self.skip));
                input = &input[count..];
                self.body -= count;
                self.skip -= count as u16;
                if in_name_list {
                    self.list -= count as u16;
                }
                if self.skip != 0 {
                    return Ok(());
                }
            }

            let (width, available) = match self.stage {
                AuthorityName if self.list == 0 && self.received == 0 => {
                    self.stage = End;
                    continue;
                }
                ResponderName if self.list == 0 && self.received == 0 => {
                    self.stage = OcspExtensions;
                    continue;
                }
                AuthorityName | ResponderName => (2, usize::from(self.list)),
                StatusType | EchType => (1, self.body),
                EchSuite => (5, self.body),
                OpaqueRest => {
                    self.body -= input.len();
                    return Ok(());
                }
                End => {
                    if self.body != 0 {
                        return Err(InvalidMessage::TrailingData("ClientExtensions"));
                    }
                    return Ok(());
                }
                _ => (2, self.body),
            };

            let start = usize::from(self.received);
            let capacity = (width - start).min(available);
            let count = copy_hello_prefix(&mut self.header[start..start + capacity], &mut input);
            self.body -= count;
            if in_name_list {
                self.list -= count as u16;
            }
            let received = start + count;
            self.received = received as u8;
            if received < width && count < available {
                return Ok(());
            }
            let mut reader = Reader::init(&self.header[..received]);
            let next = match self.stage {
                StatusType => match CertificateStatusType::read(&mut reader)? {
                    CertificateStatusType::OCSP => ResponderList,
                    _ => OpaqueRest,
                },
                EchType => match EchClientHelloType::read(&mut reader)? {
                    EchClientHelloType::ClientHelloOuter => EchSuite,
                    EchClientHelloType::ClientHelloInner => End,
                    _ => return Err(InvalidMessage::InvalidContentType),
                },
                EchSuite => {
                    HpkeSymmetricCipherSuite::read(&mut reader)?;
                    u8::read(&mut reader)?;
                    EchEncapsulatedKey
                }
                AuthorityList | ResponderList => {
                    let len = ListLength::U16.read(&mut reader)?;
                    self.list = checked_hello_list_len(len, self.body)? as u16;
                    let is_authority_list = ::core::matches!(self.stage, AuthorityList);
                    if is_authority_list {
                        AuthorityName
                    } else {
                        ResponderName
                    }
                }
                AuthorityName | ResponderName => {
                    let is_authority_name = ::core::matches!(self.stage, AuthorityName);
                    let len = if is_authority_name {
                        PayloadU16::<NonEmpty>::read_length(&mut reader)?
                    } else {
                        PayloadU16::<MaybeEmpty>::read_length(&mut reader)?
                    };
                    self.skip = checked_hello_list_len(len, usize::from(self.list))? as u16;
                    self.stage
                }
                Cookie | EchPayload => {
                    let len = PayloadU16::<NonEmpty>::read_length(&mut reader)?;
                    self.skip = checked_hello_list_len(len, self.body)? as u16;
                    End
                }
                EchEncapsulatedKey | OcspExtensions => {
                    let len = PayloadU16::<MaybeEmpty>::read_length(&mut reader)?;
                    self.skip = checked_hello_list_len(len, self.body)? as u16;
                    let is_encapsulated_key = ::core::matches!(self.stage, EchEncapsulatedKey);
                    if is_encapsulated_key {
                        EchPayload
                    } else {
                        End
                    }
                }
                OpaqueRest | End => {
                    return Err(InvalidMessage::UnexpectedMessage("ClientHelloExtension"));
                }
            };
            self.stage = next;
            self.received = 0;
        }
    }

    /// Requires the complete extension body and its final syntax check.
    pub fn finish(mut self) -> Result<(), InvalidMessage> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if self.body != 0 {
            return Err(InvalidMessage::MessageTooShort);
        }
        self.push(&[])
    }
}

#[cfg(feature = "ring")]
pub use bounded_ring_hello_lists::{
    ClientHelloAlpnDecoder, ClientHelloPskOfferDecoder, ClientHelloServerName,
    ClientHelloServerNameDecoder, RingClientHelloGroups, RingClientHelloKeyShare,
    RingClientHelloKeyShares, RingClientHelloSignatures, RingGroupDecoder, RingKeyShareDecoder,
    RingSignatureDecoder,
};

#[cfg(feature = "ring")]
mod bounded_ring_hello_lists {
    use super::*;
    use crate::crypto::ring::{sign::TLS13_SIGNING_SCHEMES, DEFAULT_KX_GROUPS};

    const GROUPS: usize = DEFAULT_KX_GROUPS.len();
    // The largest public key encoding among stock Ring TLS 1.3 groups is secp384r1.
    // Shorter shapes still go through the regular selected group's validation.
    const MAX_KEY_SHARE: usize = 97;

    fn group_slot(group: NamedGroup) -> Option<usize> {
        DEFAULT_KX_GROUPS.iter().position(|candidate| {
            candidate.name() == group && candidate.usable_for_version(ProtocolVersion::TLSv1_3)
        })
    }

    struct U16List {
        remaining_body: usize,
        length: [u8; 2],
        length_bytes: usize,
        remaining_items: Option<usize>,
        failure: Option<InvalidMessage>,
    }

    impl U16List {
        fn new(body_len: usize) -> Self {
            Self {
                remaining_body: body_len,
                length: [0; 2],
                length_bytes: 0,
                remaining_items: None,
                failure: None,
            }
        }

        fn begin(&mut self, input: &mut &[u8], codec: ListLength) -> Result<bool, InvalidMessage> {
            if let Some(error) = self.failure {
                return Err(error);
            }
            if input.len() > self.remaining_body {
                return Err(InvalidMessage::TrailingData("ClientExtensions"));
            }
            if self.remaining_items.is_some() {
                return Ok(true);
            }
            let count = copy_hello_prefix(&mut self.length[self.length_bytes..], input);
            self.length_bytes += count;
            self.remaining_body -= count;
            if self.length_bytes < self.length.len() && self.remaining_body != 0 {
                return Ok(false);
            }
            let len = codec.read(&mut Reader::init(&self.length[..self.length_bytes]))?;
            self.remaining_items = Some(checked_hello_list_len(len, self.remaining_body)?);
            Ok(true)
        }

        fn remaining(&self) -> usize {
            self.remaining_items.unwrap_or(0)
        }

        fn take<'a>(&mut self, input: &mut &'a [u8], max: usize) -> &'a [u8] {
            let count = self.remaining().min(max).min(input.len());
            let (bytes, rest) = input.split_at(count);
            *input = rest;
            self.remaining_items = Some(self.remaining() - count);
            self.remaining_body -= count;
            bytes
        }

        fn remember(
            &mut self,
            result: Result<(), InvalidMessage>,
        ) -> Result<(), InvalidMessage> {
            if let Err(error) = result {
                self.failure = Some(error);
            }
            result
        }

        fn finish(&self) -> Result<(), InvalidMessage> {
            if let Some(error) = self.failure {
                return Err(error);
            }
            match self.remaining_items {
                None if self.remaining_body == 0 => Err(InvalidMessage::MissingData("u16")),
                None => Err(InvalidMessage::MessageTooShort),
                Some(0) if self.remaining_body == 0 => Ok(()),
                Some(0) => Err(InvalidMessage::TrailingData("ClientExtensions")),
                Some(_) => Err(InvalidMessage::MessageTooShort),
            }
        }
    }

    /// Decodes an offered ALPN list with one protocol of scratch storage.
    ///
    /// The result borrows the earliest matching entry from the server's
    /// preference list. Every client entry is validated, even after a match.
    pub struct ClientHelloAlpnDecoder<'config> {
        list: U16List,
        protocols: &'config [Vec<u8>],
        selected: usize,
        name: [u8; u8::MAX as usize],
        length: usize,
        received: usize,
    }

    impl<'config> ClientHelloAlpnDecoder<'config> {
        /// Starts an ALPN extension with its declared body length and server order.
        pub fn new(body_len: usize, protocols: &'config [Vec<u8>]) -> Self {
            Self {
                list: U16List::new(body_len),
                protocols,
                selected: protocols.len(),
                name: [0; u8::MAX as usize],
                length: 0,
                received: 0,
            }
        }

        /// Consumes bytes within the declared extension body.
        pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
            let result = self.advance(input);
            self.list.remember(result)
        }

        fn advance(&mut self, mut input: &[u8]) -> Result<(), InvalidMessage> {
            if !self.list.begin(&mut input, ProtocolName::SIZE_LEN)? {
                return Ok(());
            }
            while !input.is_empty() && self.list.remaining() > 0 {
                if self.length == 0 {
                    self.length = PayloadU8::<NonEmpty>::read_length(&mut Reader::init(
                        self.list.take(&mut input, 1),
                    ))?;
                    checked_hello_list_len(self.length, self.list.remaining())?;
                }
                let bytes = self.list.take(&mut input, self.length - self.received);
                let end = self.received + bytes.len();
                self.name[self.received..end].copy_from_slice(bytes);
                self.received = end;
                if self.received == self.length {
                    if let Some(index) = self.protocols[..self.selected]
                        .iter()
                        .position(|protocol| protocol.as_slice() == &self.name[..self.length])
                    {
                        self.selected = index;
                    }
                    self.length = 0;
                    self.received = 0;
                }
            }
            Ok(())
        }

        /// Returns the matching server entry after validating the complete list.
        ///
        /// `None` means the lists have no common protocol. The caller applies the
        /// transport and server configuration rules for that outcome.
        pub fn finish(self) -> Result<Option<&'config [u8]>, InvalidMessage> {
            self.list.finish()?;
            Ok(self.protocols.get(self.selected).map(Vec::as_slice))
        }
    }

    /// Incremental pre-shared key grammar decoder for a server with resumption disabled.
    ///
    /// Identity, ticket age and binder bytes are consumed without being retained.
    pub struct ClientHelloPskOfferDecoder {
        list: U16List,
        current: PskList,
        shape: ClientHelloPskOfferShape,
        length: [u8; 2],
        length_bytes: usize,
        entry_remaining: usize,
    }

    #[derive(Clone, Copy)]
    enum PskList {
        Identities,
        Binders,
    }

    impl ClientHelloPskOfferDecoder {
        /// Starts a PSK extension with its declared body length.
        pub fn new(body_len: usize) -> Self {
            Self {
                list: U16List::new(body_len),
                current: PskList::Identities,
                shape: ClientHelloPskOfferShape {
                    identities: 0,
                    binders: 0,
                },
                length: [0; 2],
                length_bytes: 0,
                entry_remaining: 0,
            }
        }

        /// Consumes a fragment of the offer, in wire order.
        /// Any encoding error is terminal.
        pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
            let result = self.advance(input);
            self.list.remember(result)
        }

        fn advance(&mut self, mut input: &[u8]) -> Result<(), InvalidMessage> {
            loop {
                let codec = match self.current {
                    PskList::Identities => PresharedKeyIdentity::SIZE_LEN,
                    PskList::Binders => PresharedKeyBinder::SIZE_LEN,
                };
                if !self.list.begin(&mut input, codec)? {
                    return Ok(());
                }
                if self.list.remaining() == 0 {
                    match self.current {
                        PskList::Identities => {
                            self.current = PskList::Binders;
                            self.list = U16List::new(self.list.remaining_body);
                        }
                        PskList::Binders => return self.list.finish(),
                    }
                    continue;
                }
                if input.is_empty() {
                    return Ok(());
                }
                if self.entry_remaining == 0 {
                    self.read_entry_length(&mut input)?;
                } else {
                    let body = self.list.take(&mut input, self.entry_remaining);
                    self.entry_remaining -= body.len();
                    if self.entry_remaining == 0 {
                        match self.current {
                            PskList::Identities => self.shape.identities += 1,
                            PskList::Binders => self.shape.binders += 1,
                        }
                    }
                }
            }
        }

        fn read_entry_length(&mut self, input: &mut &[u8]) -> Result<(), InvalidMessage> {
            let width = match self.current {
                PskList::Identities => 2,
                PskList::Binders => 1,
            };
            let prefix = self.list.take(input, width - self.length_bytes);
            let end = self.length_bytes + prefix.len();
            self.length[self.length_bytes..end].copy_from_slice(prefix);
            self.length_bytes = end;
            if end < width && self.list.remaining() != 0 {
                return Ok(());
            }

            let mut length = Reader::init(&self.length[..end]);
            self.entry_remaining = match self.current {
                PskList::Identities => {
                    const TICKET_AGE_BYTES: usize = 4;
                    let identity_len = PayloadU16::<NonEmpty>::read_length(&mut length)?;
                    let remaining = self.list.remaining();
                    checked_hello_list_len(identity_len, remaining)?;
                    if remaining - identity_len < TICKET_AGE_BYTES {
                        return Err(InvalidMessage::MissingData("u32"));
                    }
                    identity_len + TICKET_AGE_BYTES
                }
                PskList::Binders => {
                    let binder_len = PayloadU8::<NonEmpty>::read_length(&mut length)?;
                    checked_hello_list_len(binder_len, self.list.remaining())?
                }
            };
            self.length_bytes = 0;
            Ok(())
        }

        /// Returns the offer counts after validation of both lists and the extension boundary.
        pub fn finish(self) -> Result<ClientHelloPskOfferShape, InvalidMessage> {
            self.list.finish()?;
            Ok(self.shape)
        }
    }

    // The locked pki-types validator's DNS limit. IPv6 with an embedded
    // IPv4 address also fits (at most 45 bytes of text).
    const MAX_SERVER_NAME_BYTES: usize = 253;

    enum ServerNameKind {
        Dns(u8),
        IpAddress,
        Invalid,
    }

    /// Parsed ClientHello SNI, retaining lowercase bytes only for a valid DNS name.
    pub struct ClientHelloServerName {
        kind: ServerNameKind,
        bytes: [u8; MAX_SERVER_NAME_BYTES],
    }

    impl ClientHelloServerName {
        /// Returns the name used by Rustls for the session or its deferred SNI error.
        /// An IP literal has the same session meaning as an absent extension.
        pub fn session_dns_name(&self) -> Result<Option<DnsName<'_>>, PeerMisbehaved> {
            let payload = match self.kind {
                ServerNameKind::Dns(len) => ServerNamePayload::SingleDnsName(
                    DnsName::try_from(&self.bytes[..usize::from(len)])
                        .expect("validated and normalized ClientHello DNS name"),
                ),
                ServerNameKind::IpAddress => ServerNamePayload::IpAddress,
                ServerNameKind::Invalid => ServerNamePayload::Invalid,
            };
            payload.into_client_hello_dns_name()
        }
    }

    enum ServerNameState {
        NameType,
        HostLength { bytes: [u8; 2], filled: usize },
        HostBody { len: usize, received: usize },
        UnknownSuffix,
    }

    /// Incremental decoder for the framed server-name extension.
    pub struct ClientHelloServerNameDecoder {
        list: U16List,
        state: ServerNameState,
        name: Option<ServerNameKind>,
        bytes: [u8; MAX_SERVER_NAME_BYTES],
    }

    impl ClientHelloServerNameDecoder {
        /// Prepares decoding for the exact extension body length.
        pub fn new(body_len: usize) -> Self {
            Self {
                list: U16List::new(body_len),
                state: ServerNameState::NameType,
                name: None,
                bytes: [0; MAX_SERVER_NAME_BYTES],
            }
        }

        /// Consumes one fragment, validating name-list and host-name lengths.
        /// Any encoding error is terminal.
        pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
            let result = self.advance(input);
            self.list.remember(result)
        }

        fn advance(&mut self, mut input: &[u8]) -> Result<(), InvalidMessage> {
            use ServerNameState::*;
            if !self.list.begin(&mut input, ServerNamePayload::SIZE_LEN)? {
                return Ok(());
            }
            while self.list.remaining() != 0 && !input.is_empty() {
                match self.state {
                    NameType => {
                        let typ = ServerNameType::read_bytes(self.list.take(&mut input, 1))?;
                        self.state = if typ == ServerNameType::HostName {
                            HostLength {
                                bytes: [0; 2],
                                filled: 0,
                            }
                        } else {
                            // The unknown type has no known body width. Match Rustls and
                            // consume the whole remaining list after seeing it.
                            UnknownSuffix
                        };
                    }
                    HostLength { mut bytes, filled } => {
                        let head = self.list.take(&mut input, bytes.len() - filled);
                        let end = filled + head.len();
                        bytes[filled..end].copy_from_slice(head);
                        if end == bytes.len() {
                            let len =
                                PayloadU16::<NonEmpty>::read_length(&mut Reader::init(&bytes))?;
                            checked_hello_list_len(len, self.list.remaining())?;
                            self.state = HostBody { len, received: 0 };
                        } else {
                            self.state = HostLength { bytes, filled: end };
                        }
                    }
                    HostBody { len, received } => {
                        let chunk = self.list.take(&mut input, len - received);
                        let end = received + chunk.len();
                        if self.name.is_none() && len <= self.bytes.len() {
                            self.bytes[received..end].copy_from_slice(chunk);
                        }
                        if end == len {
                            if self.name.is_some() {
                                return Err(InvalidMessage::InvalidServerName);
                            }
                            self.name = Some(self.classify(len));
                            self.state = NameType;
                        } else {
                            self.state = HostBody { len, received: end };
                        }
                    }
                    UnknownSuffix => {
                        self.list.take(&mut input, usize::MAX);
                    }
                }
            }
            if self.list.remaining() == 0 {
                if let HostLength { .. } = self.state {
                    return Err(InvalidMessage::MissingData("u16"));
                }
                return self.list.finish();
            }
            Ok(())
        }

        fn classify(&mut self, len: usize) -> ServerNameKind {
            let Some(bytes) = self.bytes.get_mut(..len) else {
                return ServerNameKind::Invalid;
            };
            match classify_client_hello_hostname(bytes) {
                Some(pki_types::ServerName::DnsName(_)) => {
                    bytes.make_ascii_lowercase();
                    ServerNameKind::Dns(len as u8)
                }
                Some(pki_types::ServerName::IpAddress(_)) => ServerNameKind::IpAddress,
                _ => ServerNameKind::Invalid,
            }
        }

        /// Returns the name status after decoding the complete extension.
        pub fn finish(self) -> Result<ClientHelloServerName, InvalidMessage> {
            self.list.finish()?;
            let kind = self.name.unwrap_or(ServerNameKind::Invalid);
            let bytes = match kind {
                ServerNameKind::Dns(_) => self.bytes,
                _ => [0; MAX_SERVER_NAME_BYTES],
            };
            Ok(ClientHelloServerName { kind, bytes })
        }
    }

    struct EnumOffers {
        list: U16List,
        first: Option<u8>,
        ordinal: u16,
    }

    impl EnumOffers {
        fn new(body_len: usize) -> Self {
            Self {
                list: U16List::new(body_len),
                first: None,
                ordinal: 0,
            }
        }

        fn push<T: TlsListElement + for<'a> Codec<'a>>(
            &mut self,
            input: &[u8],
            record: impl FnMut(T, u16),
        ) -> Result<(), InvalidMessage> {
            let result = self.advance::<T>(input, record);
            self.list.remember(result)
        }

        fn advance<T: TlsListElement + for<'a> Codec<'a>>(
            &mut self,
            mut input: &[u8],
            mut record: impl FnMut(T, u16),
        ) -> Result<(), InvalidMessage> {
            if !self.list.begin(&mut input, T::SIZE_LEN)? {
                return Ok(());
            }
            for &octet in self.list.take(&mut input, usize::MAX) {
                if let Some(first) = self.first.take() {
                    let offered = T::read_bytes(&[first, octet])?;
                    self.ordinal += 1;
                    record(offered, self.ordinal);
                } else {
                    self.first = Some(octet);
                }
            }
            if self.list.remaining() == 0 {
                if let Some(first) = self.first {
                    T::read_bytes(&[first])?;
                }
                return self.list.finish();
            }
            Ok(())
        }
    }

    /// The first client offer of each stock Ring TLS 1.3 exchange group.
    pub struct RingClientHelloGroups {
        first: [u16; GROUPS],
    }

    impl RingClientHelloGroups {
        /// Constructs the incremental supported-groups decoder for the extension's body.
        pub fn decoder(body_len: usize) -> RingGroupDecoder {
            RingGroupDecoder {
                offers: EnumOffers::new(body_len),
                groups: Self { first: [0; GROUPS] },
            }
        }

        /// Returns the original zero-based position of a stock Ring group.
        pub fn first_offer(&self, group: NamedGroup) -> Option<usize> {
            self.first[group_slot(group)?]
                .checked_sub(1)
                .map(usize::from)
        }
    }

    /// Incremental decoder for the ClientHello supported-groups list.
    pub struct RingGroupDecoder {
        offers: EnumOffers,
        groups: RingClientHelloGroups,
    }

    impl RingGroupDecoder {
        /// Consumes a fragment of the supported-groups extension body.
        /// Any encoding error is terminal.
        pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
            let groups = &mut self.groups;
            self.offers.push::<NamedGroup>(input, |group, ordinal| {
                if let Some(slot) = group_slot(group).filter(|slot| groups.first[*slot] == 0) {
                    groups.first[slot] = ordinal;
                }
            })
        }

        /// Returns the supported-group positions after consuming the entire body.
        pub fn finish(self) -> Result<RingClientHelloGroups, InvalidMessage> {
            self.offers.list.finish()?;
            Ok(self.groups)
        }
    }

    /// Client membership facts for stock Ring TLS 1.3 signing schemes.
    pub struct RingClientHelloSignatures {
        offered: [bool; TLS13_SIGNING_SCHEMES.len()],
    }

    impl RingClientHelloSignatures {
        /// Constructs the incremental signature-schemes decoder for the extension's body.
        pub fn decoder(body_len: usize) -> RingSignatureDecoder {
            RingSignatureDecoder {
                offers: EnumOffers::new(body_len),
                signatures: Self {
                    offered: [false; TLS13_SIGNING_SCHEMES.len()],
                },
            }
        }

        /// Whether the client offered this stock Ring TLS 1.3 signing scheme.
        pub fn offered(&self, scheme: SignatureScheme) -> bool {
            TLS13_SIGNING_SCHEMES
                .iter()
                .zip(self.offered)
                .any(|(candidate, offered)| *candidate == scheme && offered)
        }
    }

    /// Incremental decoder for the ClientHello signature-schemes list.
    pub struct RingSignatureDecoder {
        offers: EnumOffers,
        signatures: RingClientHelloSignatures,
    }

    impl RingSignatureDecoder {
        /// Consumes a fragment of the signature-schemes extension body.
        /// Any encoding error is terminal.
        pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
            let signatures = &mut self.signatures;
            self.offers.push::<SignatureScheme>(input, |scheme, _| {
                if let Some(slot) = TLS13_SIGNING_SCHEMES
                    .iter()
                    .position(|candidate| *candidate == scheme)
                {
                    signatures.offered[slot] = true;
                }
            })
        }

        /// Returns signing-scheme membership after consuming the entire body.
        pub fn finish(self) -> Result<RingClientHelloSignatures, InvalidMessage> {
            self.offers.list.finish()?;
            Ok(self.signatures)
        }
    }

    /// The first share provided by the client for a stock Ring exchange group.
    pub enum RingClientHelloKeyShare<'a> {
        /// The client did not provide a share for the group.
        Absent,
        /// The original key bytes, still subject to ordinary selected-group validation.
        Bytes(&'a [u8]),
        /// An encoding larger than any stock Ring group can use.
        Oversized(usize),
    }

    /// First shares for the stock Ring groups and the deferred duplicate check.
    pub struct RingClientHelloKeyShares {
        lengths: [u16; GROUPS],
        bytes: [[u8; MAX_KEY_SHARE]; GROUPS],
        duplicate: bool,
    }

    impl RingClientHelloKeyShares {
        /// Returns the first share for the group, distinguishing absence from an invalid large encoding.
        pub fn share(&self, group: NamedGroup) -> RingClientHelloKeyShare<'_> {
            let Some(slot) = group_slot(group) else {
                return RingClientHelloKeyShare::Absent;
            };
            match usize::from(self.lengths[slot]) {
                0 => RingClientHelloKeyShare::Absent,
                len if len > MAX_KEY_SHARE => RingClientHelloKeyShare::Oversized(len),
                len => RingClientHelloKeyShare::Bytes(&self.bytes[slot][..len]),
            }
        }

        /// Whether any group was repeated, including groups unsupported by this provider.
        pub fn has_duplicate_groups(&self) -> bool {
            self.duplicate
        }
    }

    /// Incremental ClientHello KeyShare decoder using a distinct caller-owned group bitmap.
    pub struct RingKeyShareDecoder<'storage> {
        list: U16List,
        seen: &'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES],
        shares: RingClientHelloKeyShares,
        header: [u8; 4],
        header_bytes: usize,
        body: Option<ShareBody>,
    }

    struct ShareBody {
        len: usize,
        received: usize,
        retained_slot: Option<usize>,
    }

    impl<'storage> RingKeyShareDecoder<'storage> {
        /// Starts decoding a KeyShare extension with its exact declared length and a reset group bitmap.
        pub fn new(
            body_len: usize,
            seen: &'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES],
        ) -> Self {
            seen.fill(0);
            Self {
                list: U16List::new(body_len),
                seen,
                shares: RingClientHelloKeyShares {
                    lengths: [0; GROUPS],
                    bytes: [[0; MAX_KEY_SHARE]; GROUPS],
                    duplicate: false,
                },
                header: [0; 4],
                header_bytes: 0,
                body: None,
            }
        }

        /// Consumes a KeyShare fragment. Any encoding error is terminal.
        pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
            let result = self.advance(input);
            self.list.remember(result)
        }

        fn advance(&mut self, mut input: &[u8]) -> Result<(), InvalidMessage> {
            if !self.list.begin(&mut input, KeyShareEntry::SIZE_LEN)? {
                return Ok(());
            }
            while self.list.remaining() != 0 && !input.is_empty() {
                if let Some(body) = &mut self.body {
                    let bytes = self.list.take(&mut input, body.len - body.received);
                    let end = body.received + bytes.len();
                    if let Some(slot) = body.retained_slot {
                        self.shares.bytes[slot][body.received..end].copy_from_slice(bytes);
                    }
                    body.received = end;
                    if end == body.len {
                        self.body = None;
                    }
                } else {
                    self.read_share_header(&mut input)?;
                }
            }
            if self.list.remaining() == 0 {
                return self.list.finish();
            }
            Ok(())
        }

        fn read_share_header(&mut self, input: &mut &[u8]) -> Result<(), InvalidMessage> {
            let bytes = self.list.take(input, self.header.len() - self.header_bytes);
            let end = self.header_bytes + bytes.len();
            self.header[self.header_bytes..end].copy_from_slice(bytes);
            self.header_bytes = end;
            if end < self.header.len() && self.list.remaining() != 0 {
                return Ok(());
            }

            let mut reader = Reader::init(&self.header[..end]);
            let group = NamedGroup::read(&mut reader)?;
            let len = PayloadU16::<NonEmpty>::read_length(&mut reader)?;
            checked_hello_list_len(len, self.list.remaining())?;
            let first = insert_hello_codepoint(self.seen, u16::from(group));
            self.shares.duplicate |= !first;
            let slot = group_slot(group).filter(|_| first);
            if let Some(slot) = slot {
                self.shares.lengths[slot] = len as u16;
            }
            self.header_bytes = 0;
            self.body = Some(ShareBody {
                len,
                received: 0,
                retained_slot: slot.filter(|_| len <= MAX_KEY_SHARE),
            });
            Ok(())
        }

        /// Returns retained shares only after syntax validation. Duplicate-group policy remains deferred.
        pub fn finish(self) -> Result<RingClientHelloKeyShares, InvalidMessage> {
            self.list.finish()?;
            Ok(self.shares)
        }
    }
}

fn trim_hostname_trailing_dot_for_sni(dns_name: &DnsName<'_>) -> DnsName<'static> {
    let dns_name_str = dns_name.as_ref();

    // RFC6066: "The hostname is represented as a byte string using
    // ASCII encoding without a trailing dot"
    if dns_name_str.ends_with('.') {
        let trimmed = &dns_name_str[0..dns_name_str.len() - 1];
        DnsName::try_from(trimmed)
            .unwrap()
            .to_owned()
    } else {
        dns_name.to_owned()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ClientSessionTicket {
    Request,
    Offer(Payload<'static>),
}

impl<'a> Codec<'a> for ClientSessionTicket {
    fn encode(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::Request => (),
            Self::Offer(p) => p.encode(bytes),
        }
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        Ok(match r.left() {
            0 => Self::Request,
            _ => Self::Offer(Payload::read(r).into_owned()),
        })
    }
}

#[derive(Default)]
pub(crate) struct ServerExtensionsInput<'a> {
    /// QUIC transport parameters
    pub(crate) transport_parameters: Option<TransportParameters<'a>>,
}

extension_struct! {
    pub(crate) struct ServerExtensions<'a> {
        /// Supported EC point formats (RFC4492)
        ExtensionType::ECPointFormats =>
            pub(crate) ec_point_formats: Option<SupportedEcPointFormats>,

        /// Server name indication acknowledgement (RFC6066)
        ExtensionType::ServerName =>
            pub(crate) server_name_ack: Option<()>,

        /// Session ticket acknowledgement (RFC5077)
        ExtensionType::SessionTicket =>
            pub(crate) session_ticket_ack: Option<()>,

        ExtensionType::RenegotiationInfo =>
            pub(crate) renegotiation_info: Option<PayloadU8>,

        /// Selected ALPN protocol (RFC7301)
        ExtensionType::ALProtocolNegotiation =>
            pub(crate) selected_protocol: Option<SingleProtocolName>,

        /// Key exchange server share (RFC8446)
        ExtensionType::KeyShare =>
            pub(crate) key_share: Option<KeyShareEntry>,

        /// Selected preshared key index (RFC8446)
        ExtensionType::PreSharedKey =>
            pub(crate) preshared_key: Option<u16>,

        /// Required client certificate type (RFC7250)
        ExtensionType::ClientCertificateType =>
            pub(crate) client_certificate_type: Option<CertificateType>,

        /// Selected server certificate type (RFC7250)
        ExtensionType::ServerCertificateType =>
            pub(crate) server_certificate_type: Option<CertificateType>,

        /// Extended master secret is in use (RFC7627)
        ExtensionType::ExtendedMasterSecret =>
            pub(crate) extended_master_secret_ack: Option<()>,

        /// Certificate status acknowledgement (RFC6066)
        ExtensionType::StatusRequest =>
            pub(crate) certificate_status_request_ack: Option<()>,

        /// Selected TLS version (RFC8446)
        ExtensionType::SupportedVersions =>
            pub(crate) selected_version: Option<ProtocolVersion>,

        /// QUIC transport parameters (RFC9001)
        ExtensionType::TransportParameters =>
            pub(crate) transport_parameters: Option<Payload<'a>>,

        /// QUIC transport parameters (RFC9001 prior to draft 33)
        ExtensionType::TransportParametersDraft =>
            pub(crate) transport_parameters_draft: Option<Payload<'a>>,

        /// Early data is accepted (RFC8446)
        ExtensionType::EarlyData =>
            pub(crate) early_data_ack: Option<()>,

        /// Ticket request hint (RFC9149)
        ExtensionType::TicketRequest =>
            pub(crate) ticket_request: Option<ServerTicketRequestHint>,

        /// Encrypted inner client hello response (draft-ietf-tls-esni)
        ExtensionType::EncryptedClientHello =>
            pub(crate) encrypted_client_hello_ack: Option<ServerEncryptedClientHello>,
    } + {
        pub(crate) unknown_extensions: BTreeSet<u16>,
    }
}

impl ServerExtensions<'_> {
    fn into_owned(self) -> ServerExtensions<'static> {
        let Self {
            ec_point_formats,
            server_name_ack,
            session_ticket_ack,
            renegotiation_info,
            selected_protocol,
            key_share,
            preshared_key,
            client_certificate_type,
            server_certificate_type,
            extended_master_secret_ack,
            certificate_status_request_ack,
            selected_version,
            transport_parameters,
            transport_parameters_draft,
            early_data_ack,
            ticket_request,
            encrypted_client_hello_ack,
            unknown_extensions,
        } = self;
        ServerExtensions {
            ec_point_formats,
            server_name_ack,
            session_ticket_ack,
            renegotiation_info,
            selected_protocol,
            key_share,
            preshared_key,
            client_certificate_type,
            server_certificate_type,
            extended_master_secret_ack,
            certificate_status_request_ack,
            selected_version,
            transport_parameters: transport_parameters.map(|x| x.into_owned()),
            transport_parameters_draft: transport_parameters_draft.map(|x| x.into_owned()),
            early_data_ack,
            ticket_request,
            encrypted_client_hello_ack,
            unknown_extensions,
        }
    }
}

impl<'a> Codec<'a> for ServerExtensions<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let extensions = LengthPrefixedBuffer::new(ListLength::U16, bytes);

        for ext in Self::ALL_EXTENSIONS {
            self.encode_one(*ext, extensions.buf);
        }
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        let mut out = Self::default();
        let mut checker = DuplicateExtensionChecker::new();

        let len = usize::from(u16::read(r)?);
        let mut sub = r.sub(len)?;

        while sub.any_left() {
            out.read_one(&mut sub, |unknown| checker.check(unknown))?;
        }

        out.unknown_extensions = checker.0;
        Ok(out)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ClientHelloPayload {
    pub(crate) client_version: ProtocolVersion,
    pub(crate) random: Random,
    pub(crate) session_id: SessionId,
    pub(crate) cipher_suites: Vec<CipherSuite>,
    pub(crate) compression_methods: Vec<Compression>,
    pub(crate) extensions: Box<ClientExtensions<'static>>,
}

impl ClientHelloPayload {
    pub(crate) fn ech_inner_encoding(&self, to_compress: Vec<ExtensionType>) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.payload_encode(&mut bytes, Encoding::EchInnerHello { to_compress });
        bytes
    }

    pub(crate) fn payload_encode(&self, bytes: &mut Vec<u8>, purpose: Encoding) {
        self.client_version.encode(bytes);
        self.random.encode(bytes);

        match purpose {
            // SessionID is required to be empty in the encoded inner client hello.
            Encoding::EchInnerHello { .. } => SessionId::empty().encode(bytes),
            _ => self.session_id.encode(bytes),
        }

        self.cipher_suites.encode(bytes);
        self.compression_methods.encode(bytes);

        let to_compress = match purpose {
            Encoding::EchInnerHello { to_compress } if !to_compress.is_empty() => to_compress,
            _ => {
                self.extensions.encode(bytes);
                return;
            }
        };

        let mut compressed = self.extensions.clone();

        // First, eliminate the full-fat versions of the extensions
        for e in &to_compress {
            compressed.clear(*e);
        }

        // Replace with the marker noting which extensions were elided.
        compressed.encrypted_client_hello_outer = Some(to_compress);

        // And encode as normal.
        compressed.encode(bytes);
    }

    pub(crate) fn has_keyshare_extension_with_duplicates(&self) -> bool {
        self.key_shares
            .as_ref()
            .map(|entries| {
                has_duplicates::<_, _, u16>(
                    entries
                        .iter()
                        .map(|kse| u16::from(kse.group)),
                )
            })
            .unwrap_or_default()
    }

    pub(crate) fn has_certificate_compression_extension_with_duplicates(&self) -> bool {
        if let Some(algs) = &self.certificate_compression_algorithms {
            has_duplicates::<_, _, u16>(algs.iter().cloned())
        } else {
            false
        }
    }
}

impl Codec<'_> for ClientHelloPayload {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.payload_encode(bytes, Encoding::Standard)
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let mut prefix = ClientHelloPrefixDecoder::new(r.left());
        let mut offers = AllClientHelloOffers::default();
        let remaining = prefix
            .push(r.rest(), &mut offers)?
            .ok_or_else(|| prefix.incomplete_error())?;
        let legacy = prefix.legacy_fields()?;
        let mut r = Reader::init(remaining);
        let ret = Self {
            client_version: legacy.version,
            random: legacy.random,
            session_id: legacy.session_id,
            cipher_suites: offers.ciphers,
            compression_methods: offers.compressions,
            extensions: Box::new(ClientExtensions::read(&mut r)?.into_owned()),
        };

        match r.any_left() {
            true => Err(InvalidMessage::TrailingData("ClientHelloPayload")),
            false => Ok(ret),
        }
    }
}

impl Deref for ClientHelloPayload {
    type Target = ClientExtensions<'static>;
    fn deref(&self) -> &Self::Target {
        &self.extensions
    }
}

impl DerefMut for ClientHelloPayload {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.extensions
    }
}

/// RFC8446: `CipherSuite cipher_suites<2..2^16-2>;`
impl TlsListElement for CipherSuite {
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("CipherSuites"),
    };
}

/// RFC5246: `CompressionMethod compression_methods<1..2^8-1>;`
impl TlsListElement for Compression {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("Compressions"),
    };
}

/// Offsets of the session id length and the bytes preceding the offer lists.
const CLIENT_HELLO_SESSION_ID_LEN_OFFSET: usize = 2 + 32;
const CLIENT_HELLO_LEGACY_START_BYTES: usize = CLIENT_HELLO_SESSION_ID_LEN_OFFSET + 1;

struct ClientHelloLegacyFields {
    version: ProtocolVersion,
    random: Random,
    session_id: SessionId,
}

impl ClientHelloLegacyFields {
    fn read(encoded: &[u8]) -> Result<Self, InvalidMessage> {
        let mut reader = Reader::init(encoded);
        Ok(Self {
            version: ProtocolVersion::read(&mut reader)?,
            random: Random::read(&mut reader)?,
            session_id: SessionId::read(&mut reader)?,
        })
    }
}

trait ClientHelloOfferSink {
    fn cipher(&mut self, suite: CipherSuite);
    fn compression(&mut self, compression: Compression);
}

#[derive(Default)]
struct AllClientHelloOffers {
    ciphers: Vec<CipherSuite>,
    compressions: Vec<Compression>,
}

impl ClientHelloOfferSink for AllClientHelloOffers {
    fn cipher(&mut self, suite: CipherSuite) {
        self.ciphers.push(suite);
    }

    fn compression(&mut self, compression: Compression) {
        self.compressions.push(compression);
    }
}

struct ClientHelloPrefixDecoder {
    state: ClientHelloPrefixState,
    remaining_body: usize,
    legacy: [u8; CLIENT_HELLO_LEGACY_START_BYTES + 32],
}

enum ClientHelloPrefixState {
    Legacy(usize),
    CipherLength(Option<u8>),
    Ciphers { remaining: usize, first: Option<u8> },
    CompressionLength,
    Compressions(usize),
    Extensions,
}

impl ClientHelloPrefixDecoder {
    fn new(body_len: usize) -> Self {
        Self {
            state: ClientHelloPrefixState::Legacy(0),
            remaining_body: body_len,
            legacy: [0; CLIENT_HELLO_LEGACY_START_BYTES + 32],
        }
    }

    fn push<'a>(
        &mut self,
        mut input: &'a [u8],
        offers: &mut impl ClientHelloOfferSink,
    ) -> Result<Option<&'a [u8]>, InvalidMessage> {
        use ClientHelloPrefixState::*;
        let outside_chunk = self
            .remaining_body
            .checked_sub(input.len())
            .ok_or(InvalidMessage::TrailingData("ClientHelloPayload"))?;

        loop {
            match self.state {
                Legacy(mut filled) => {
                    if filled < CLIENT_HELLO_LEGACY_START_BYTES {
                        filled += copy_hello_prefix(
                            &mut self.legacy[filled..CLIENT_HELLO_LEGACY_START_BYTES],
                            &mut input,
                        );
                        if filled < CLIENT_HELLO_LEGACY_START_BYTES {
                            self.state = Legacy(filled);
                            break;
                        }
                    }
                    let session_len = usize::from(self.legacy[CLIENT_HELLO_SESSION_ID_LEN_OFFSET]);
                    SessionId::check_len(session_len)?;
                    let end = CLIENT_HELLO_LEGACY_START_BYTES + session_len;
                    filled += copy_hello_prefix(&mut self.legacy[filled..end], &mut input);
                    if filled < end {
                        self.state = Legacy(filled);
                        break;
                    }
                    self.state = CipherLength(None);
                }
                CipherLength(first) => {
                    let first = match first.or_else(|| take_hello_octet(&mut input)) {
                        Some(first) => first,
                        None => break,
                    };
                    let Some(second) = take_hello_octet(&mut input) else {
                        self.state = CipherLength(Some(first));
                        break;
                    };
                    let length = CipherSuite::SIZE_LEN.read(&mut Reader::init(&[first, second]))?;
                    self.state = Ciphers {
                        remaining: checked_hello_list_len(length, outside_chunk + input.len())?,
                        first: None,
                    };
                }
                Ciphers {
                    remaining,
                    mut first,
                } => {
                    let (chunk, rest) = input.split_at(remaining.min(input.len()));
                    input = rest;
                    for &octet in chunk {
                        if let Some(first) = first.take() {
                            offers.cipher(CipherSuite::from(u16::from_be_bytes([first, octet])));
                        } else {
                            first = Some(octet);
                        }
                    }
                    let remaining = remaining - chunk.len();
                    if remaining != 0 {
                        self.state = Ciphers { remaining, first };
                        break;
                    }
                    if let Some(octet) = first {
                        CipherSuite::read_bytes(&[octet])?;
                    }
                    self.state = CompressionLength;
                }
                CompressionLength => {
                    let Some(length) = take_hello_octet(&mut input) else {
                        break;
                    };
                    let length = Compression::SIZE_LEN.read(&mut Reader::init(&[length]))?;
                    self.state =
                        Compressions(checked_hello_list_len(length, outside_chunk + input.len())?);
                }
                Compressions(remaining) => {
                    let (chunk, rest) = input.split_at(remaining.min(input.len()));
                    input = rest;
                    for &octet in chunk {
                        offers.compression(Compression::from(octet));
                    }
                    let remaining = remaining - chunk.len();
                    if remaining != 0 {
                        self.state = Compressions(remaining);
                        break;
                    }
                    self.state = Extensions;
                }
                Extensions => {
                    self.remaining_body = outside_chunk;
                    return Ok(Some(input));
                }
            }
        }
        self.remaining_body = outside_chunk;
        Ok(None)
    }

    fn legacy_fields(&self) -> Result<ClientHelloLegacyFields, InvalidMessage> {
        ClientHelloLegacyFields::read(&self.legacy)
    }

    fn incomplete_error(&self) -> InvalidMessage {
        use ClientHelloPrefixState::*;
        match self.state {
            Legacy(filled) => ClientHelloLegacyFields::read(&self.legacy[..filled])
                .err()
                .unwrap_or(InvalidMessage::MessageTooShort),
            CipherLength(_) => InvalidMessage::MissingData("u16"),
            CompressionLength => InvalidMessage::MissingData("u8"),
            Ciphers { .. } | Compressions(_) | Extensions => InvalidMessage::MessageTooShort,
        }
    }
}

fn copy_hello_prefix(destination: &mut [u8], input: &mut &[u8]) -> usize {
    let count = destination.len().min(input.len());
    let (prefix, rest) = input.split_at(count);
    destination[..count].copy_from_slice(prefix);
    *input = rest;
    count
}

fn take_hello_octet(input: &mut &[u8]) -> Option<u8> {
    let (&octet, rest) = input.split_first()?;
    *input = rest;
    Some(octet)
}

fn checked_hello_list_len(length: usize, available_body: usize) -> Result<usize, InvalidMessage> {
    if length > available_body {
        return Err(InvalidMessage::MessageTooShort);
    }
    Ok(length)
}

#[cfg(feature = "ring")]
#[derive(Default)]
struct RingClientHelloOffers {
    first_suite_offers: [u16; crate::crypto::ring::ALL_CIPHER_SUITES.len()],
    cipher_count: u16,
    compression_count: u8,
    has_null_compression: bool,
}

#[cfg(feature = "ring")]
impl ClientHelloOfferSink for RingClientHelloOffers {
    fn cipher(&mut self, suite: CipherSuite) {
        self.cipher_count += 1;
        if let Some(position) = ring_tls13_suite_position(suite)
            .filter(|position| self.first_suite_offers[*position] == 0)
        {
            self.first_suite_offers[position] = self.cipher_count;
        }
    }

    fn compression(&mut self, compression: Compression) {
        self.compression_count += 1;
        self.has_null_compression |= compression == Compression::Null;
    }
}

#[cfg(feature = "ring")]
fn ring_tls13_suite_position(offered: CipherSuite) -> Option<usize> {
    crate::crypto::ring::ALL_CIPHER_SUITES
        .iter()
        .position(|suite| {
            suite.version().version == ProtocolVersion::TLSv1_3 && suite.suite() == offered
        })
}

/// Incrementally decodes the prefix of a framed ClientHello for the stock Ring TLS 1.3 profile.
///
/// The decoder retains the fixed legacy fields and the first position of each supported
/// Ring TLS 1.3 offer. The extensions and handshake policy are handled by the caller.
#[cfg(feature = "ring")]
pub struct RingClientHelloPrefix {
    decoder: Result<ClientHelloPrefixDecoder, InvalidMessage>,
    offers: RingClientHelloOffers,
}

#[cfg(feature = "ring")]
impl RingClientHelloPrefix {
    /// Creates a decoder for the body length declared by the handshake framer.
    pub fn new(body_len: u16) -> Self {
        Self {
            decoder: Ok(ClientHelloPrefixDecoder::new(usize::from(body_len))),
            offers: RingClientHelloOffers::default(),
        }
    }

    /// Consumes the next body fragment and returns the bytes starting at the extensions.
    ///
    /// A result of `None` means the prefix needs more fragments. A result of `Some` ends
    /// prefix decoding; call [`Self::finish`] and pass the returned slice to the extension parser.
    /// A decoding error is terminal and is returned by later calls.
    pub fn push<'a>(&mut self, input: &'a [u8]) -> Result<Option<&'a [u8]>, InvalidMessage> {
        let result = self
            .decoder
            .as_mut()
            .map_err(|error| *error)?
            .push(input, &mut self.offers);
        if let Err(error) = result {
            self.decoder = Err(error);
        }
        result
    }

    /// Returns the prefix fields or the error from an invalid or incomplete prefix.
    pub fn finish(self) -> Result<RingClientHelloPrefixFields, InvalidMessage> {
        let decoder = self.decoder?;
        match decoder.state {
            ClientHelloPrefixState::Extensions => Ok(RingClientHelloPrefixFields {
                legacy: decoder.legacy_fields()?,
                offers: self.offers,
            }),
            _ => Err(decoder.incomplete_error()),
        }
    }
}

/// Legacy fields and compact offers from a ClientHello for the stock Ring TLS 1.3 profile.
#[cfg(feature = "ring")]
pub struct RingClientHelloPrefixFields {
    legacy: ClientHelloLegacyFields,
    offers: RingClientHelloOffers,
}

#[cfg(feature = "ring")]
impl RingClientHelloPrefixFields {
    /// The legacy version field from the handshake body.
    pub fn legacy_version(&self) -> ProtocolVersion {
        self.legacy.version
    }

    /// The 32-byte ClientHello random from the wire.
    pub fn random(&self) -> &[u8; 32] {
        &self.legacy.random.0
    }

    #[cfg(feature = "std")]
    pub(crate) fn session_id(&self) -> SessionId {
        self.legacy.session_id
    }

    /// The full legacy session ID, including the valid empty case.
    pub fn legacy_session_id(&self) -> &[u8] {
        self.legacy.session_id.as_ref()
    }

    /// The zero-based position of a supported suite's first offer in the original list.
    pub fn first_suite_offer(&self, suite: CipherSuite) -> Option<usize> {
        let position = ring_tls13_suite_position(suite)?;
        self.offers.first_suite_offers[position]
            .checked_sub(1)
            .map(usize::from)
    }

    /// The advertised number of compression methods, including unknown values.
    pub fn compression_count(&self) -> u8 {
        self.offers.compression_count
    }

    /// Whether the client offered the null compression method.
    pub fn offers_null_compression(&self) -> bool {
        self.offers.has_null_compression
    }
}

#[cfg(feature = "ring")]
pub use ring_client_hello_stream::{
    RingClientHello, RingClientHelloExtensions, RingClientHelloStream,
};

#[cfg(feature = "ring")]
mod ring_client_hello_stream {
    use super::*;

    /// A complete ClientHello decoded for the stock Ring TLS 1.3 profile.
    ///
    /// Negotiation errors such as missing offers, invalid DNS names and repeat
    /// key-share groups are deferred until their normal server policy checks.
    pub struct RingClientHello<'config> {
        prefix: RingClientHelloPrefixFields,
        extensions: RingClientHelloExtensions<'config>,
    }

    impl<'config> RingClientHello<'config> {
        /// The fixed prefix and original preference of supported ciphers.
        pub fn prefix(&self) -> &RingClientHelloPrefixFields {
            &self.prefix
        }

        /// The decoded facts, with the selected ALPN borrowing server configuration.
        pub fn extensions(&self) -> &RingClientHelloExtensions<'config> {
            &self.extensions
        }
    }

    /// Extension facts required by the stock Ring TCP TLS 1.3 server.
    #[derive(Default)]
    pub struct RingClientHelloExtensions<'config> {
        /// Requested server DNS name, ignored IP literal or deferred invalid name.
        pub server_name: Option<ClientHelloServerName>,
        /// Earliest positions of stock groups in a present supported-groups list.
        pub groups: Option<RingClientHelloGroups>,
        /// Stock TLS 1.3 signature support, if the extension was present.
        pub signatures: Option<RingClientHelloSignatures>,
        /// Presence of ALPN and the matching entry in server preference order.
        pub alpn: Option<Option<&'config [u8]>>,
        /// Stock key shares and the deferred duplicate check for every group.
        pub key_shares: Option<RingClientHelloKeyShares>,
        /// Version offer flags for a present supported-versions extension.
        pub versions: Option<(bool, bool)>,
        /// Whether the client requested OCSP, including other parsed status request types.
        pub certificate_status_requested: bool,
        /// The certificate types the peer can present.
        pub client_certificate_types: ClientHelloCertificateTypes,
        /// The certificate types the peer can accept.
        pub server_certificate_types: ClientHelloCertificateTypes,
        /// Whether the client repeated any compression algorithm ID.
        pub duplicate_certificate_compressions: bool,
        /// Whether the client requested early data.
        pub early_data: bool,
        /// Whether and how many PSK identities and binders the client offered.
        pub preshared_key: Option<ClientHelloPskOfferShape>,
        /// PSK mode flags for a present key-exchange modes extension.
        pub psk_modes: Option<(bool, bool)>,
    }

    /// Incrementally decodes a framed ClientHello body without keeping prior fragments.
    ///
    /// The caller supplies separate exact extension and key-share duplicate bitmaps.
    /// No input backing or attacker-length allocation is retained by the decoder.
    pub struct RingClientHelloStream<'storage, 'config> {
        prefix: Option<RingClientHelloPrefix>,
        decoded_prefix: Option<RingClientHelloPrefixFields>,
        remaining: usize,
        extension_types: Option<&'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES]>,
        key_share_groups: Option<&'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES]>,
        list: Option<ClientHelloExtensionStream<'storage>>,
        extension: Option<ExtensionDecoder<'storage, 'config>>,
        facts: RingClientHelloExtensions<'config>,
        alpn: &'config [Vec<u8>],
        ended: bool,
        failure: Option<InvalidMessage>,
    }

    enum ExtensionDecoder<'storage, 'config> {
        Flags(ClientHelloFlagExtension),
        Opaque(ClientHelloOpaqueExtension, bool),
        Sni(ClientHelloServerNameDecoder),
        Groups(RingGroupDecoder),
        Signatures(RingSignatureDecoder),
        Alpn(ClientHelloAlpnDecoder<'config>),
        KeyShares(RingKeyShareDecoder<'storage>),
        Psk(ClientHelloPskOfferDecoder),
        Unknown,
    }

    impl<'storage, 'config> RingClientHelloStream<'storage, 'config> {
        /// Creates a decoder using the handshake header's declared body length.
        pub fn new(
            body_len: u16,
            extension_types: &'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES],
            key_share_groups: &'storage mut [u8; CLIENT_HELLO_EXTENSION_BITMAP_BYTES],
            alpn: &'config [Vec<u8>],
        ) -> Self {
            Self {
                prefix: Some(RingClientHelloPrefix::new(body_len)),
                decoded_prefix: None,
                remaining: usize::from(body_len),
                extension_types: Some(extension_types),
                key_share_groups: Some(key_share_groups),
                list: None,
                extension: None,
                facts: RingClientHelloExtensions::default(),
                alpn,
                ended: false,
                failure: None,
            }
        }

        /// Consumes a sequential fragment of the ClientHello body.
        /// The transport framer owns the size limit and must verify the full
        /// declared handshake before reporting an early parse error to the peer.
        pub fn push(&mut self, input: &[u8]) -> Result<(), InvalidMessage> {
            if let Some(error) = self.failure {
                return Err(error);
            }
            let result = self.push_body(input);
            if let Err(error) = result {
                self.failure = Some(error);
            }
            result
        }

        fn push_body(&mut self, mut input: &[u8]) -> Result<(), InvalidMessage> {
            self.remaining = self
                .remaining
                .checked_sub(input.len())
                .ok_or(InvalidMessage::TrailingData("ClientHelloPayload"))?;
            if let Some(prefix) = &mut self.prefix {
                let Some(rest) = prefix.push(input)? else {
                    return Ok(());
                };
                let prefix = self.prefix.take().unwrap().finish()?;
                let seen = self.extension_types.take().unwrap();
                self.list = Some(ClientHelloExtensionStream::new(self.remaining + rest.len(), seen));
                self.decoded_prefix = Some(prefix);
                input = rest;
            }

            loop {
                let step = self.list.as_mut().unwrap().push(input)?;
                match step {
                    ClientHelloExtensionStep::End => {
                        self.ended = true;
                        return Ok(());
                    }
                    ClientHelloExtensionStep::NeedMore => return Ok(()),
                    ClientHelloExtensionStep::Body {
                        typ,
                        recognized,
                        body_len,
                        offset,
                        bytes,
                        rest,
                    } => {
                        if offset == 0 {
                            self.extension = Some(self.start_extension(typ, body_len, recognized)?);
                        }
                        self.extension.as_mut().unwrap().push(bytes)?;
                        if offset + bytes.len() == body_len {
                            self.extension.take().unwrap().finish(&mut self.facts)?;
                        }
                        input = rest;
                    }
                }
            }
        }

        /// Returns a typed ClientHello only after all of the declared bytes are consumed.
        pub fn finish(mut self) -> Result<RingClientHello<'config>, InvalidMessage> {
            if let Some(error) = self.failure.take() {
                return Err(error);
            }
            if self.remaining != 0 {
                return Err(InvalidMessage::MessageTooShort);
            }
            self.push(&[])?;
            if let Some(prefix) = self.prefix {
                prefix.finish()?;
            }
            if !self.ended {
                return Err(InvalidMessage::MessageTooShort);
            }
            Ok(RingClientHello {
                prefix: self.decoded_prefix.unwrap(),
                extensions: self.facts,
            })
        }

        fn start_extension(
            &mut self,
            typ: u16,
            body_len: usize,
            recognized: bool,
        ) -> Result<ExtensionDecoder<'storage, 'config>, InvalidMessage> {
            use ExtensionDecoder::*;
            Ok(match ExtensionType::from(typ) {
                ExtensionType::ServerName => Sni(ClientHelloServerNameDecoder::new(body_len)),
                ExtensionType::EllipticCurves => Groups(RingClientHelloGroups::decoder(body_len)),
                ExtensionType::SignatureAlgorithms => {
                    Signatures(RingClientHelloSignatures::decoder(body_len))
                }
                ExtensionType::ALProtocolNegotiation => {
                    Alpn(ClientHelloAlpnDecoder::new(body_len, self.alpn))
                }
                ExtensionType::KeyShare => KeyShares(RingKeyShareDecoder::new(
                    body_len,
                    self.key_share_groups.take().unwrap(),
                )),
                ExtensionType::PreSharedKey => Psk(ClientHelloPskOfferDecoder::new(body_len)),
                _ if !recognized => Unknown,
                other => {
                    if let Some(flags) = ClientHelloFlagExtension::new(typ, body_len) {
                        Flags(flags)
                    } else if let Some(decoder) = ClientHelloOpaqueExtension::new(typ, body_len) {
                        Opaque(decoder, other == ExtensionType::StatusRequest)
                    } else {
                        return Err(InvalidMessage::UnexpectedMessage("ClientHelloExtension"));
                    }
                }
            })
        }
    }

    impl<'config> ExtensionDecoder<'_, 'config> {
        fn push(&mut self, bytes: &[u8]) -> Result<(), InvalidMessage> {
            match self {
                Self::Flags(decoder) => decoder.push(bytes),
                Self::Opaque(decoder, _) => decoder.push(bytes),
                Self::Sni(decoder) => decoder.push(bytes),
                Self::Groups(decoder) => decoder.push(bytes),
                Self::Signatures(decoder) => decoder.push(bytes),
                Self::Alpn(decoder) => decoder.push(bytes),
                Self::KeyShares(decoder) => decoder.push(bytes),
                Self::Psk(decoder) => decoder.push(bytes),
                Self::Unknown => Ok(()),
            }
        }

        fn finish(self, facts: &mut RingClientHelloExtensions<'config>) -> Result<(), InvalidMessage> {
            use ClientHelloExtensionFlags::*;
            match self {
                Self::Flags(decoder) => match decoder.finish()? {
                    SupportedVersions { tls12, tls13 } => facts.versions = Some((tls12, tls13)),
                    PskKeyExchangeModes { psk, psk_dhe } => facts.psk_modes = Some((psk, psk_dhe)),
                    EarlyData => facts.early_data = true,
                    ClientCertificateTypes(offers) => facts.client_certificate_types = offers,
                    ServerCertificateTypes(offers) => facts.server_certificate_types = offers,
                    CertificateCompression { has_duplicates } => {
                        facts.duplicate_certificate_compressions = has_duplicates;
                    }
                    TicketRequest | ValidatedCompatibility => {}
                },
                Self::Opaque(decoder, is_status_request) => {
                    decoder.finish()?;
                    facts.certificate_status_requested |= is_status_request;
                }
                Self::Sni(decoder) => facts.server_name = Some(decoder.finish()?),
                Self::Groups(decoder) => facts.groups = Some(decoder.finish()?),
                Self::Signatures(decoder) => facts.signatures = Some(decoder.finish()?),
                Self::Alpn(decoder) => facts.alpn = Some(decoder.finish()?),
                Self::KeyShares(decoder) => facts.key_shares = Some(decoder.finish()?),
                Self::Psk(decoder) => facts.preshared_key = Some(decoder.finish()?),
                Self::Unknown => {}
            }
            Ok(())
        }
    }
}

/// draft-ietf-tls-esni-17: `ExtensionType OuterExtensions<2..254>;`
impl TlsListElement for ExtensionType {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("ExtensionTypes"),
    };
}

extension_struct! {
    /// A representation of extensions present in a `HelloRetryRequest` message
    pub(crate) struct HelloRetryRequestExtensions<'a> {
        ExtensionType::KeyShare =>
            pub(crate) key_share: Option<NamedGroup>,

        ExtensionType::Cookie =>
            pub(crate) cookie: Option<PayloadU16<NonEmpty>>,

        ExtensionType::SupportedVersions =>
            pub(crate) supported_versions: Option<ProtocolVersion>,

        ExtensionType::EncryptedClientHello =>
            pub(crate) encrypted_client_hello: Option<Payload<'a>>,
    } + {
        /// Records decoding order of records, and controls encoding order.
        pub(crate) order: Option<Vec<ExtensionType>>,
    }
}

impl HelloRetryRequestExtensions<'_> {
    fn into_owned(self) -> HelloRetryRequestExtensions<'static> {
        let Self {
            key_share,
            cookie,
            supported_versions,
            encrypted_client_hello,
            order,
        } = self;
        HelloRetryRequestExtensions {
            key_share,
            cookie,
            supported_versions,
            encrypted_client_hello: encrypted_client_hello.map(|x| x.into_owned()),
            order,
        }
    }
}

impl<'a> Codec<'a> for HelloRetryRequestExtensions<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let extensions = LengthPrefixedBuffer::new(ListLength::U16, bytes);

        for ext in self
            .order
            .as_deref()
            .unwrap_or(Self::ALL_EXTENSIONS)
        {
            self.encode_one(*ext, extensions.buf);
        }
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        let mut out = Self::default();

        // we must record order, so re-encoding round trips.  this is needed,
        // unfortunately, for ECH HRR confirmation
        let mut order = vec![];

        let len = usize::from(u16::read(r)?);
        let mut sub = r.sub(len)?;

        while sub.any_left() {
            let typ = out.read_one(&mut sub, |_unk| {
                Err(InvalidMessage::UnknownHelloRetryRequestExtension)
            })?;

            order.push(typ);
        }

        out.order = Some(order);
        Ok(out)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct HelloRetryRequest {
    pub(crate) legacy_version: ProtocolVersion,
    pub(crate) session_id: SessionId,
    pub(crate) cipher_suite: CipherSuite,
    pub(crate) extensions: HelloRetryRequestExtensions<'static>,
}

impl Codec<'_> for HelloRetryRequest {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.payload_encode(bytes, Encoding::Standard)
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let session_id = SessionId::read(r)?;
        let cipher_suite = CipherSuite::read(r)?;
        let compression = Compression::read(r)?;

        if compression != Compression::Null {
            return Err(InvalidMessage::UnsupportedCompression);
        }

        Ok(Self {
            legacy_version: ProtocolVersion::Unknown(0),
            session_id,
            cipher_suite,
            extensions: HelloRetryRequestExtensions::read(r)?.into_owned(),
        })
    }
}

impl HelloRetryRequest {
    fn payload_encode(&self, bytes: &mut Vec<u8>, purpose: Encoding) {
        self.legacy_version.encode(bytes);
        HELLO_RETRY_REQUEST_RANDOM.encode(bytes);
        self.session_id.encode(bytes);
        self.cipher_suite.encode(bytes);
        Compression::Null.encode(bytes);

        match purpose {
            // For the purpose of ECH confirmation, the Encrypted Client Hello extension
            // must have its payload replaced by 8 zero bytes.
            //
            // See draft-ietf-tls-esni-18 7.2.1:
            // <https://datatracker.ietf.org/doc/html/draft-ietf-tls-esni-18#name-sending-helloretryrequest-2>
            Encoding::EchConfirmation
                if self
                    .extensions
                    .encrypted_client_hello
                    .is_some() =>
            {
                let hrr_confirmation = [0u8; 8];
                HelloRetryRequestExtensions {
                    encrypted_client_hello: Some(Payload::Borrowed(&hrr_confirmation)),
                    ..self.extensions.clone()
                }
                .encode(bytes);
            }
            _ => self.extensions.encode(bytes),
        }
    }
}

impl Deref for HelloRetryRequest {
    type Target = HelloRetryRequestExtensions<'static>;
    fn deref(&self) -> &Self::Target {
        &self.extensions
    }
}

impl DerefMut for HelloRetryRequest {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.extensions
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ServerHelloPayload {
    pub(crate) legacy_version: ProtocolVersion,
    pub(crate) random: Random,
    pub(crate) session_id: SessionId,
    pub(crate) cipher_suite: CipherSuite,
    pub(crate) compression_method: Compression,
    pub(crate) extensions: Box<ServerExtensions<'static>>,
}

impl Codec<'_> for ServerHelloPayload {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.payload_encode(bytes, Encoding::Standard)
    }

    // minus version and random, which have already been read.
    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let session_id = SessionId::read(r)?;
        let suite = CipherSuite::read(r)?;
        let compression = Compression::read(r)?;

        // RFC5246:
        // "The presence of extensions can be detected by determining whether
        //  there are bytes following the compression_method field at the end of
        //  the ServerHello."
        let extensions = Box::new(
            if r.any_left() {
                ServerExtensions::read(r)?
            } else {
                ServerExtensions::default()
            }
            .into_owned(),
        );

        let ret = Self {
            legacy_version: ProtocolVersion::Unknown(0),
            random: ZERO_RANDOM,
            session_id,
            cipher_suite: suite,
            compression_method: compression,
            extensions,
        };

        r.expect_empty("ServerHelloPayload")
            .map(|_| ret)
    }
}

impl ServerHelloPayload {
    fn payload_encode(&self, bytes: &mut Vec<u8>, encoding: Encoding) {
        debug_assert!(
            !matches!(encoding, Encoding::EchConfirmation),
            "we cannot compute an ECH confirmation on a received ServerHello"
        );

        self.legacy_version.encode(bytes);
        self.random.encode(bytes);
        self.session_id.encode(bytes);
        self.cipher_suite.encode(bytes);
        self.compression_method.encode(bytes);
        self.extensions.encode(bytes);
    }
}

impl Deref for ServerHelloPayload {
    type Target = ServerExtensions<'static>;
    fn deref(&self) -> &Self::Target {
        &self.extensions
    }
}

impl DerefMut for ServerHelloPayload {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.extensions
    }
}

#[derive(Clone, Default, Debug)]
pub(crate) struct CertificateChain<'a>(pub(crate) Vec<CertificateDer<'a>>);

impl CertificateChain<'_> {
    pub(crate) fn into_owned(self) -> CertificateChain<'static> {
        CertificateChain(
            self.0
                .into_iter()
                .map(|c| c.into_owned())
                .collect(),
        )
    }
}

impl<'a> Codec<'a> for CertificateChain<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        Vec::encode(&self.0, bytes)
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        Vec::read(r).map(Self)
    }
}

impl<'a> Deref for CertificateChain<'a> {
    type Target = [CertificateDer<'a>];

    fn deref(&self) -> &[CertificateDer<'a>] {
        &self.0
    }
}

impl TlsListElement for CertificateDer<'_> {
    const SIZE_LEN: ListLength = ListLength::U24 {
        max: CERTIFICATE_MAX_SIZE_LIMIT,
        error: InvalidMessage::CertificatePayloadTooLarge,
    };
}

/// TLS has a 16MB size limit on any handshake message,
/// plus a 16MB limit on any given certificate.
///
/// We contract that to 64KB to limit the amount of memory allocation
/// that is directly controllable by the peer.
pub(crate) const CERTIFICATE_MAX_SIZE_LIMIT: usize = 0x1_0000;

extension_struct! {
    pub(crate) struct CertificateExtensions<'a> {
        ExtensionType::StatusRequest =>
            pub(crate) status: Option<CertificateStatus<'a>>,
    }
}

impl CertificateExtensions<'_> {
    fn into_owned(self) -> CertificateExtensions<'static> {
        CertificateExtensions {
            status: self.status.map(|s| s.into_owned()),
        }
    }
}

impl<'a> Codec<'a> for CertificateExtensions<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let extensions = LengthPrefixedBuffer::new(ListLength::U16, bytes);

        for ext in Self::ALL_EXTENSIONS {
            self.encode_one(*ext, extensions.buf);
        }
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        let mut out = Self::default();

        let len = usize::from(u16::read(r)?);
        let mut sub = r.sub(len)?;

        while sub.any_left() {
            out.read_one(&mut sub, |_unk| {
                Err(InvalidMessage::UnknownCertificateExtension)
            })?;
        }

        Ok(out)
    }
}

#[derive(Debug)]
pub(crate) struct CertificateEntry<'a> {
    pub(crate) cert: CertificateDer<'a>,
    pub(crate) extensions: CertificateExtensions<'a>,
}

impl<'a> Codec<'a> for CertificateEntry<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.cert.encode(bytes);
        self.extensions.encode(bytes);
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            cert: CertificateDer::read(r)?,
            extensions: CertificateExtensions::read(r)?.into_owned(),
        })
    }
}

impl<'a> CertificateEntry<'a> {
    pub(crate) fn new(cert: CertificateDer<'a>) -> Self {
        Self {
            cert,
            extensions: CertificateExtensions::default(),
        }
    }

    pub(crate) fn into_owned(self) -> CertificateEntry<'static> {
        CertificateEntry {
            cert: self.cert.into_owned(),
            extensions: self.extensions.into_owned(),
        }
    }
}

impl TlsListElement for CertificateEntry<'_> {
    const SIZE_LEN: ListLength = ListLength::U24 {
        max: CERTIFICATE_MAX_SIZE_LIMIT,
        error: InvalidMessage::CertificatePayloadTooLarge,
    };
}

#[derive(Debug)]
pub(crate) struct CertificatePayloadTls13<'a> {
    pub(crate) context: PayloadU8,
    pub(crate) entries: Vec<CertificateEntry<'a>>,
}

impl<'a> Codec<'a> for CertificatePayloadTls13<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.context.encode(bytes);
        self.entries.encode(bytes);
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            context: PayloadU8::read(r)?,
            entries: Vec::read(r)?,
        })
    }
}

impl<'a> CertificatePayloadTls13<'a> {
    pub(crate) fn new(
        certs: impl Iterator<Item = &'a CertificateDer<'a>>,
        ocsp_response: Option<&'a [u8]>,
    ) -> Self {
        Self {
            context: PayloadU8::empty(),
            entries: certs
                // zip certificate iterator with `ocsp_response` followed by
                // an infinite-length iterator of `None`.
                .zip(
                    ocsp_response
                        .into_iter()
                        .map(Some)
                        .chain(iter::repeat(None)),
                )
                .map(|(cert, ocsp)| {
                    let mut e = CertificateEntry::new(CertificateDer::from_slice(cert.as_ref()));
                    if let Some(ocsp) = ocsp {
                        e.extensions.status = Some(CertificateStatus::new(ocsp));
                    }
                    e
                })
                .collect(),
        }
    }

    /// Encodes the server's empty-context certificate message without retaining
    /// its chain in a flight buffer. This profile does not staple OCSP.
    pub(crate) fn stream_server_chain(
        certs: &[CertificateDer<'_>],
        mut part: impl FnMut(&[u8]) -> Result<(), crate::Error>,
    ) -> Result<(), crate::Error> {
        let list_len = certs
            .iter()
            .try_fold(0usize, |len, cert| len.checked_add(cert.len())?.checked_add(5))
            .filter(|len| *len <= 0xff_ffff - 4)
            .ok_or(crate::Error::EncryptError)?;
        let mut header = [0; 8];
        header[0] = HandshakeType::Certificate.into();
        header[1..4].copy_from_slice(&((list_len + 4) as u32).to_be_bytes()[1..]);
        header[5..8].copy_from_slice(&(list_len as u32).to_be_bytes()[1..]);
        part(&header)?;
        for cert in certs {
            part(&(cert.len() as u32).to_be_bytes()[1..])?;
            part(cert.as_ref())?;
            part(&[0, 0])?;
        }
        Ok(())
    }

    pub(crate) fn into_owned(self) -> CertificatePayloadTls13<'static> {
        CertificatePayloadTls13 {
            context: self.context,
            entries: self
                .entries
                .into_iter()
                .map(CertificateEntry::into_owned)
                .collect(),
        }
    }

    pub(crate) fn end_entity_ocsp(&self) -> Vec<u8> {
        let Some(entry) = self.entries.first() else {
            return vec![];
        };
        entry
            .extensions
            .status
            .as_ref()
            .map(|status| {
                status
                    .ocsp_response
                    .0
                    .clone()
                    .into_vec()
            })
            .unwrap_or_default()
    }

    pub(crate) fn into_certificate_chain(self) -> CertificateChain<'a> {
        CertificateChain(
            self.entries
                .into_iter()
                .map(|e| e.cert)
                .collect(),
        )
    }
}

/// Describes supported key exchange mechanisms.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum KeyExchangeAlgorithm {
    /// Diffie-Hellman Key exchange (with only known parameters as defined in [RFC 7919]).
    ///
    /// [RFC 7919]: https://datatracker.ietf.org/doc/html/rfc7919
    DHE,
    /// Key exchange performed via elliptic curve Diffie-Hellman.
    ECDHE,
}

pub(crate) static ALL_KEY_EXCHANGE_ALGORITHMS: &[KeyExchangeAlgorithm] =
    &[KeyExchangeAlgorithm::ECDHE, KeyExchangeAlgorithm::DHE];

// We don't support arbitrary curves.  It's a terrible
// idea and unnecessary attack surface.  Please,
// get a grip.
#[derive(Debug)]
pub(crate) struct EcParameters {
    pub(crate) curve_type: ECCurveType,
    pub(crate) named_group: NamedGroup,
}

impl Codec<'_> for EcParameters {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.curve_type.encode(bytes);
        self.named_group.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let ct = ECCurveType::read(r)?;
        if ct != ECCurveType::NamedCurve {
            return Err(InvalidMessage::UnsupportedCurveType);
        }

        let grp = NamedGroup::read(r)?;

        Ok(Self {
            curve_type: ct,
            named_group: grp,
        })
    }
}

#[cfg(feature = "tls12")]
pub(crate) trait KxDecode<'a>: fmt::Debug + Sized {
    /// Decode a key exchange message given the key_exchange `algo`
    fn decode(r: &mut Reader<'a>, algo: KeyExchangeAlgorithm) -> Result<Self, InvalidMessage>;
}

#[cfg(feature = "tls12")]
#[derive(Debug)]
pub(crate) enum ClientKeyExchangeParams {
    Ecdh(ClientEcdhParams),
    Dh(ClientDhParams),
}

#[cfg(feature = "tls12")]
impl ClientKeyExchangeParams {
    pub(crate) fn pub_key(&self) -> &[u8] {
        match self {
            Self::Ecdh(ecdh) => &ecdh.public.0,
            Self::Dh(dh) => &dh.public.0,
        }
    }

    pub(crate) fn encode(&self, buf: &mut Vec<u8>) {
        match self {
            Self::Ecdh(ecdh) => ecdh.encode(buf),
            Self::Dh(dh) => dh.encode(buf),
        }
    }
}

#[cfg(feature = "tls12")]
impl KxDecode<'_> for ClientKeyExchangeParams {
    fn decode(r: &mut Reader<'_>, algo: KeyExchangeAlgorithm) -> Result<Self, InvalidMessage> {
        use KeyExchangeAlgorithm::*;
        Ok(match algo {
            ECDHE => Self::Ecdh(ClientEcdhParams::read(r)?),
            DHE => Self::Dh(ClientDhParams::read(r)?),
        })
    }
}

#[cfg(feature = "tls12")]
#[derive(Debug)]
pub(crate) struct ClientEcdhParams {
    /// RFC4492: `opaque point <1..2^8-1>;`
    pub(crate) public: PayloadU8<NonEmpty>,
}

#[cfg(feature = "tls12")]
impl Codec<'_> for ClientEcdhParams {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.public.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let pb = PayloadU8::read(r)?;
        Ok(Self { public: pb })
    }
}

#[cfg(feature = "tls12")]
#[derive(Debug)]
pub(crate) struct ClientDhParams {
    /// RFC5246: `opaque dh_Yc<1..2^16-1>;`
    pub(crate) public: PayloadU16<NonEmpty>,
}

#[cfg(feature = "tls12")]
impl Codec<'_> for ClientDhParams {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.public.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            public: PayloadU16::read(r)?,
        })
    }
}

#[derive(Debug)]
pub(crate) struct ServerEcdhParams {
    pub(crate) curve_params: EcParameters,
    /// RFC4492: `opaque point <1..2^8-1>;`
    pub(crate) public: PayloadU8<NonEmpty>,
}

impl ServerEcdhParams {
    #[cfg(feature = "tls12")]
    pub(crate) fn new(kx: &dyn ActiveKeyExchange) -> Self {
        Self {
            curve_params: EcParameters {
                curve_type: ECCurveType::NamedCurve,
                named_group: kx.group(),
            },
            public: PayloadU8::new(kx.pub_key().to_vec()),
        }
    }
}

impl Codec<'_> for ServerEcdhParams {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.curve_params.encode(bytes);
        self.public.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let cp = EcParameters::read(r)?;
        let pb = PayloadU8::read(r)?;

        Ok(Self {
            curve_params: cp,
            public: pb,
        })
    }
}

#[derive(Debug)]
#[allow(non_snake_case)]
pub(crate) struct ServerDhParams {
    /// RFC5246: `opaque dh_p<1..2^16-1>;`
    pub(crate) dh_p: PayloadU16<NonEmpty>,
    /// RFC5246: `opaque dh_g<1..2^16-1>;`
    pub(crate) dh_g: PayloadU16<NonEmpty>,
    /// RFC5246: `opaque dh_Ys<1..2^16-1>;`
    pub(crate) dh_Ys: PayloadU16<NonEmpty>,
}

impl ServerDhParams {
    #[cfg(feature = "tls12")]
    pub(crate) fn new(kx: &dyn ActiveKeyExchange) -> Self {
        let Some(params) = kx.ffdhe_group() else {
            panic!("invalid NamedGroup for DHE key exchange: {:?}", kx.group());
        };

        Self {
            dh_p: PayloadU16::new(params.p.to_vec()),
            dh_g: PayloadU16::new(params.g.to_vec()),
            dh_Ys: PayloadU16::new(kx.pub_key().to_vec()),
        }
    }

    #[cfg(feature = "tls12")]
    pub(crate) fn as_ffdhe_group(&self) -> FfdheGroup<'_> {
        FfdheGroup::from_params_trimming_leading_zeros(&self.dh_p.0, &self.dh_g.0)
    }
}

impl Codec<'_> for ServerDhParams {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.dh_p.encode(bytes);
        self.dh_g.encode(bytes);
        self.dh_Ys.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            dh_p: PayloadU16::read(r)?,
            dh_g: PayloadU16::read(r)?,
            dh_Ys: PayloadU16::read(r)?,
        })
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub(crate) enum ServerKeyExchangeParams {
    Ecdh(ServerEcdhParams),
    Dh(ServerDhParams),
}

impl ServerKeyExchangeParams {
    #[cfg(feature = "tls12")]
    pub(crate) fn new(kx: &dyn ActiveKeyExchange) -> Self {
        match kx.group().key_exchange_algorithm() {
            KeyExchangeAlgorithm::DHE => Self::Dh(ServerDhParams::new(kx)),
            KeyExchangeAlgorithm::ECDHE => Self::Ecdh(ServerEcdhParams::new(kx)),
        }
    }

    #[cfg(feature = "tls12")]
    pub(crate) fn pub_key(&self) -> &[u8] {
        match self {
            Self::Ecdh(ecdh) => &ecdh.public.0,
            Self::Dh(dh) => &dh.dh_Ys.0,
        }
    }

    pub(crate) fn encode(&self, buf: &mut Vec<u8>) {
        match self {
            Self::Ecdh(ecdh) => ecdh.encode(buf),
            Self::Dh(dh) => dh.encode(buf),
        }
    }
}

#[cfg(feature = "tls12")]
impl KxDecode<'_> for ServerKeyExchangeParams {
    fn decode(r: &mut Reader<'_>, algo: KeyExchangeAlgorithm) -> Result<Self, InvalidMessage> {
        use KeyExchangeAlgorithm::*;
        Ok(match algo {
            ECDHE => Self::Ecdh(ServerEcdhParams::read(r)?),
            DHE => Self::Dh(ServerDhParams::read(r)?),
        })
    }
}

#[derive(Debug)]
pub(crate) struct ServerKeyExchange {
    pub(crate) params: ServerKeyExchangeParams,
    pub(crate) dss: DigitallySignedStruct,
}

impl ServerKeyExchange {
    pub(crate) fn encode(&self, buf: &mut Vec<u8>) {
        self.params.encode(buf);
        self.dss.encode(buf);
    }
}

#[derive(Debug)]
pub(crate) enum ServerKeyExchangePayload {
    Known(ServerKeyExchange),
    Unknown(Payload<'static>),
}

impl From<ServerKeyExchange> for ServerKeyExchangePayload {
    fn from(value: ServerKeyExchange) -> Self {
        Self::Known(value)
    }
}

impl Codec<'_> for ServerKeyExchangePayload {
    fn encode(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::Known(x) => x.encode(bytes),
            Self::Unknown(x) => x.encode(bytes),
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        // read as Unknown, fully parse when we know the
        // KeyExchangeAlgorithm
        Ok(Self::Unknown(Payload::read(r).into_owned()))
    }
}

impl ServerKeyExchangePayload {
    #[cfg(feature = "tls12")]
    pub(crate) fn unwrap_given_kxa(&self, kxa: KeyExchangeAlgorithm) -> Option<ServerKeyExchange> {
        if let Self::Unknown(unk) = self {
            let mut rd = Reader::init(unk.bytes());

            let result = ServerKeyExchange {
                params: ServerKeyExchangeParams::decode(&mut rd, kxa).ok()?,
                dss: DigitallySignedStruct::read(&mut rd).ok()?,
            };

            if !rd.any_left() {
                return Some(result);
            };
        }

        None
    }
}

/// RFC5246: `ClientCertificateType certificate_types<1..2^8-1>;`
impl TlsListElement for ClientCertificateType {
    const SIZE_LEN: ListLength = ListLength::NonZeroU8 {
        empty_error: InvalidMessage::IllegalEmptyList("ClientCertificateTypes"),
    };
}

wrapped_payload!(
    /// A `DistinguishedName` is a `Vec<u8>` wrapped in internal types.
    ///
    /// It contains the DER or BER encoded [`Subject` field from RFC 5280](https://datatracker.ietf.org/doc/html/rfc5280#section-4.1.2.6)
    /// for a single certificate. The Subject field is [encoded as an RFC 5280 `Name`](https://datatracker.ietf.org/doc/html/rfc5280#page-116).
    /// It can be decoded using [x509-parser's FromDer trait](https://docs.rs/x509-parser/latest/x509_parser/prelude/trait.FromDer.html).
    ///
    /// ```ignore
    /// for name in distinguished_names {
    ///     use x509_parser::prelude::FromDer;
    ///     println!("{}", x509_parser::x509::X509Name::from_der(&name.0)?.1);
    /// }
    /// ```
    ///
    /// The TLS encoding is defined in RFC5246: `opaque DistinguishedName<1..2^16-1>;`
    pub struct DistinguishedName,
    PayloadU16<NonEmpty>,
);

impl DistinguishedName {
    /// Create a [`DistinguishedName`] after prepending its outer SEQUENCE encoding.
    ///
    /// This can be decoded using [x509-parser's FromDer trait](https://docs.rs/x509-parser/latest/x509_parser/prelude/trait.FromDer.html).
    ///
    /// ```ignore
    /// use x509_parser::prelude::FromDer;
    /// println!("{}", x509_parser::x509::X509Name::from_der(dn.as_ref())?.1);
    /// ```
    pub fn in_sequence(bytes: &[u8]) -> Self {
        Self(PayloadU16::new(wrap_in_sequence(bytes)))
    }
}

/// RFC8446: `DistinguishedName authorities<3..2^16-1>;` however,
/// RFC5246: `DistinguishedName certificate_authorities<0..2^16-1>;`
impl TlsListElement for DistinguishedName {
    const SIZE_LEN: ListLength = ListLength::U16;
}

#[derive(Debug)]
pub(crate) struct CertificateRequestPayload {
    pub(crate) certtypes: Vec<ClientCertificateType>,
    pub(crate) sigschemes: Vec<SignatureScheme>,
    pub(crate) canames: Vec<DistinguishedName>,
}

impl Codec<'_> for CertificateRequestPayload {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.certtypes.encode(bytes);
        self.sigschemes.encode(bytes);
        self.canames.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let certtypes = Vec::read(r)?;
        let sigschemes = Vec::read(r)?;
        let canames = Vec::read(r)?;

        if sigschemes.is_empty() {
            warn!("meaningless CertificateRequest message");
            Err(InvalidMessage::NoSignatureSchemes)
        } else {
            Ok(Self {
                certtypes,
                sigschemes,
                canames,
            })
        }
    }
}

extension_struct! {
    pub(crate) struct CertificateRequestExtensions {
        ExtensionType::SignatureAlgorithms =>
            pub(crate) signature_algorithms: Option<Vec<SignatureScheme>>,

        ExtensionType::CertificateAuthorities =>
            pub(crate) authority_names: Option<Vec<DistinguishedName>>,

        ExtensionType::CompressCertificate =>
            pub(crate) certificate_compression_algorithms: Option<Vec<CertificateCompressionAlgorithm>>,
    }
}

impl Codec<'_> for CertificateRequestExtensions {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let extensions = LengthPrefixedBuffer::new(ListLength::U16, bytes);

        for ext in Self::ALL_EXTENSIONS {
            self.encode_one(*ext, extensions.buf);
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let mut out = Self::default();

        let mut checker = DuplicateExtensionChecker::new();

        let len = usize::from(u16::read(r)?);
        let mut sub = r.sub(len)?;

        while sub.any_left() {
            out.read_one(&mut sub, |unknown| checker.check(unknown))?;
        }

        if out
            .signature_algorithms
            .as_ref()
            .map(|algs| algs.is_empty())
            .unwrap_or_default()
        {
            return Err(InvalidMessage::NoSignatureSchemes);
        }

        Ok(out)
    }
}

#[derive(Debug)]
pub(crate) struct CertificateRequestPayloadTls13 {
    pub(crate) context: PayloadU8,
    pub(crate) extensions: CertificateRequestExtensions,
}

impl Codec<'_> for CertificateRequestPayloadTls13 {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.context.encode(bytes);
        self.extensions.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let context = PayloadU8::read(r)?;
        let extensions = CertificateRequestExtensions::read(r)?;

        Ok(Self {
            context,
            extensions,
        })
    }
}

// -- NewSessionTicket --
#[derive(Debug)]
pub(crate) struct NewSessionTicketPayload {
    pub(crate) lifetime_hint: u32,
    // Tickets can be large (KB), so we deserialise this straight
    // into an Arc, so it can be passed directly into the client's
    // session object without copying.
    pub(crate) ticket: Arc<PayloadU16>,
}

impl NewSessionTicketPayload {
    #[cfg(feature = "tls12")]
    pub(crate) fn new(lifetime_hint: u32, ticket: Vec<u8>) -> Self {
        Self {
            lifetime_hint,
            ticket: Arc::new(PayloadU16::new(ticket)),
        }
    }
}

impl Codec<'_> for NewSessionTicketPayload {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.lifetime_hint.encode(bytes);
        self.ticket.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let lifetime = u32::read(r)?;
        let ticket = Arc::new(PayloadU16::read(r)?);

        Ok(Self {
            lifetime_hint: lifetime,
            ticket,
        })
    }
}

// -- NewSessionTicket electric boogaloo --
extension_struct! {
    pub(crate) struct NewSessionTicketExtensions {
        ExtensionType::EarlyData =>
            pub(crate) max_early_data_size: Option<u32>,
    }
}

impl Codec<'_> for NewSessionTicketExtensions {
    fn encode(&self, bytes: &mut Vec<u8>) {
        let extensions = LengthPrefixedBuffer::new(ListLength::U16, bytes);

        for ext in Self::ALL_EXTENSIONS {
            self.encode_one(*ext, extensions.buf);
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let mut out = Self::default();

        let mut checker = DuplicateExtensionChecker::new();

        let len = usize::from(u16::read(r)?);
        let mut sub = r.sub(len)?;

        while sub.any_left() {
            out.read_one(&mut sub, |unknown| checker.check(unknown))?;
        }

        Ok(out)
    }
}

#[derive(Debug)]
pub(crate) struct NewSessionTicketPayloadTls13 {
    pub(crate) lifetime: u32,
    pub(crate) age_add: u32,
    pub(crate) nonce: PayloadU8,
    pub(crate) ticket: Arc<PayloadU16>,
    pub(crate) extensions: NewSessionTicketExtensions,
}

impl NewSessionTicketPayloadTls13 {
    pub(crate) fn new(lifetime: u32, age_add: u32, nonce: Vec<u8>, ticket: Vec<u8>) -> Self {
        Self {
            lifetime,
            age_add,
            nonce: PayloadU8::new(nonce),
            ticket: Arc::new(PayloadU16::new(ticket)),
            extensions: NewSessionTicketExtensions::default(),
        }
    }
}

impl Codec<'_> for NewSessionTicketPayloadTls13 {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.lifetime.encode(bytes);
        self.age_add.encode(bytes);
        self.nonce.encode(bytes);
        self.ticket.encode(bytes);
        self.extensions.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let lifetime = u32::read(r)?;
        let age_add = u32::read(r)?;
        let nonce = PayloadU8::read(r)?;
        // nb. RFC8446: `opaque ticket<1..2^16-1>;`
        let ticket = Arc::new(match PayloadU16::<NonEmpty>::read(r) {
            Err(InvalidMessage::IllegalEmptyValue) => Err(InvalidMessage::EmptyTicketValue),
            Err(err) => Err(err),
            Ok(pl) => Ok(PayloadU16::new(pl.0)),
        }?);
        let extensions = NewSessionTicketExtensions::read(r)?;

        Ok(Self {
            lifetime,
            age_add,
            nonce,
            ticket,
            extensions,
        })
    }
}

// -- RFC6066 certificate status types

/// Only supports OCSP
#[derive(Clone, Debug)]
pub(crate) struct CertificateStatus<'a> {
    /// `opaque OCSPResponse<1..2^24-1>;`
    pub(crate) ocsp_response: PayloadU24<'a, NonEmpty>,
}

impl<'a> Codec<'a> for CertificateStatus<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        CertificateStatusType::OCSP.encode(bytes);
        self.ocsp_response.encode(bytes);
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        let typ = CertificateStatusType::read(r)?;

        match typ {
            CertificateStatusType::OCSP => Ok(Self {
                ocsp_response: PayloadU24::read(r)?,
            }),
            _ => Err(InvalidMessage::InvalidCertificateStatusType),
        }
    }
}

impl<'a> CertificateStatus<'a> {
    pub(crate) fn new(ocsp: &'a [u8]) -> Self {
        CertificateStatus {
            ocsp_response: PayloadU24::from(Payload::Borrowed(ocsp)),
        }
    }

    #[cfg(feature = "tls12")]
    pub(crate) fn into_inner(self) -> Vec<u8> {
        self.ocsp_response.0.into_vec()
    }

    pub(crate) fn into_owned(self) -> CertificateStatus<'static> {
        CertificateStatus {
            ocsp_response: self.ocsp_response.into_owned(),
        }
    }
}

// -- RFC8879 compressed certificates

#[derive(Debug)]
pub(crate) struct CompressedCertificatePayload<'a> {
    pub(crate) alg: CertificateCompressionAlgorithm,
    pub(crate) uncompressed_len: u32,
    pub(crate) compressed: PayloadU24<'a>,
}

impl<'a> Codec<'a> for CompressedCertificatePayload<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.alg.encode(bytes);
        codec::u24(self.uncompressed_len).encode(bytes);
        self.compressed.encode(bytes);
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            alg: CertificateCompressionAlgorithm::read(r)?,
            uncompressed_len: codec::u24::read(r)?.0,
            compressed: PayloadU24::read(r)?,
        })
    }
}

impl CompressedCertificatePayload<'_> {
    fn into_owned(self) -> CompressedCertificatePayload<'static> {
        CompressedCertificatePayload {
            compressed: self.compressed.into_owned(),
            ..self
        }
    }

    pub(crate) fn as_borrowed(&self) -> CompressedCertificatePayload<'_> {
        CompressedCertificatePayload {
            alg: self.alg,
            uncompressed_len: self.uncompressed_len,
            compressed: PayloadU24::from(Payload::Borrowed(self.compressed.0.bytes())),
        }
    }
}

#[derive(Debug)]
pub(crate) enum HandshakePayload<'a> {
    HelloRequest,
    ClientHello(ClientHelloPayload),
    ServerHello(ServerHelloPayload),
    HelloRetryRequest(HelloRetryRequest),
    Certificate(CertificateChain<'a>),
    CertificateTls13(CertificatePayloadTls13<'a>),
    CompressedCertificate(CompressedCertificatePayload<'a>),
    ServerKeyExchange(ServerKeyExchangePayload),
    CertificateRequest(CertificateRequestPayload),
    CertificateRequestTls13(CertificateRequestPayloadTls13),
    CertificateVerify(DigitallySignedStruct),
    ServerHelloDone,
    EndOfEarlyData,
    ClientKeyExchange(Payload<'a>),
    NewSessionTicket(NewSessionTicketPayload),
    NewSessionTicketTls13(NewSessionTicketPayloadTls13),
    EncryptedExtensions(Box<ServerExtensions<'a>>),
    KeyUpdate(KeyUpdateRequest),
    Finished(Payload<'a>),
    CertificateStatus(CertificateStatus<'a>),
    MessageHash(Payload<'a>),
    Unknown((HandshakeType, Payload<'a>)),
}

impl HandshakePayload<'_> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        use self::HandshakePayload::*;
        match self {
            HelloRequest | ServerHelloDone | EndOfEarlyData => {}
            ClientHello(x) => x.encode(bytes),
            ServerHello(x) => x.encode(bytes),
            HelloRetryRequest(x) => x.encode(bytes),
            Certificate(x) => x.encode(bytes),
            CertificateTls13(x) => x.encode(bytes),
            CompressedCertificate(x) => x.encode(bytes),
            ServerKeyExchange(x) => x.encode(bytes),
            ClientKeyExchange(x) => x.encode(bytes),
            CertificateRequest(x) => x.encode(bytes),
            CertificateRequestTls13(x) => x.encode(bytes),
            CertificateVerify(x) => x.encode(bytes),
            NewSessionTicket(x) => x.encode(bytes),
            NewSessionTicketTls13(x) => x.encode(bytes),
            EncryptedExtensions(x) => x.encode(bytes),
            KeyUpdate(x) => x.encode(bytes),
            Finished(x) => x.encode(bytes),
            CertificateStatus(x) => x.encode(bytes),
            MessageHash(x) => x.encode(bytes),
            Unknown((_, x)) => x.encode(bytes),
        }
    }

    pub(crate) fn handshake_type(&self) -> HandshakeType {
        use self::HandshakePayload::*;
        match self {
            HelloRequest => HandshakeType::HelloRequest,
            ClientHello(_) => HandshakeType::ClientHello,
            ServerHello(_) => HandshakeType::ServerHello,
            HelloRetryRequest(_) => HandshakeType::HelloRetryRequest,
            Certificate(_) | CertificateTls13(_) => HandshakeType::Certificate,
            CompressedCertificate(_) => HandshakeType::CompressedCertificate,
            ServerKeyExchange(_) => HandshakeType::ServerKeyExchange,
            CertificateRequest(_) | CertificateRequestTls13(_) => HandshakeType::CertificateRequest,
            CertificateVerify(_) => HandshakeType::CertificateVerify,
            ServerHelloDone => HandshakeType::ServerHelloDone,
            EndOfEarlyData => HandshakeType::EndOfEarlyData,
            ClientKeyExchange(_) => HandshakeType::ClientKeyExchange,
            NewSessionTicket(_) | NewSessionTicketTls13(_) => HandshakeType::NewSessionTicket,
            EncryptedExtensions(_) => HandshakeType::EncryptedExtensions,
            KeyUpdate(_) => HandshakeType::KeyUpdate,
            Finished(_) => HandshakeType::Finished,
            CertificateStatus(_) => HandshakeType::CertificateStatus,
            MessageHash(_) => HandshakeType::MessageHash,
            Unknown((t, _)) => *t,
        }
    }

    fn wire_handshake_type(&self) -> HandshakeType {
        match self.handshake_type() {
            // A `HelloRetryRequest` appears on the wire as a `ServerHello` with a magic `random` value.
            HandshakeType::HelloRetryRequest => HandshakeType::ServerHello,
            other => other,
        }
    }

    fn into_owned(self) -> HandshakePayload<'static> {
        use HandshakePayload::*;

        match self {
            HelloRequest => HelloRequest,
            ClientHello(x) => ClientHello(x),
            ServerHello(x) => ServerHello(x),
            HelloRetryRequest(x) => HelloRetryRequest(x),
            Certificate(x) => Certificate(x.into_owned()),
            CertificateTls13(x) => CertificateTls13(x.into_owned()),
            CompressedCertificate(x) => CompressedCertificate(x.into_owned()),
            ServerKeyExchange(x) => ServerKeyExchange(x),
            CertificateRequest(x) => CertificateRequest(x),
            CertificateRequestTls13(x) => CertificateRequestTls13(x),
            CertificateVerify(x) => CertificateVerify(x),
            ServerHelloDone => ServerHelloDone,
            EndOfEarlyData => EndOfEarlyData,
            ClientKeyExchange(x) => ClientKeyExchange(x.into_owned()),
            NewSessionTicket(x) => NewSessionTicket(x),
            NewSessionTicketTls13(x) => NewSessionTicketTls13(x),
            EncryptedExtensions(x) => EncryptedExtensions(Box::new(x.into_owned())),
            KeyUpdate(x) => KeyUpdate(x),
            Finished(x) => Finished(x.into_owned()),
            CertificateStatus(x) => CertificateStatus(x.into_owned()),
            MessageHash(x) => MessageHash(x.into_owned()),
            Unknown((t, x)) => Unknown((t, x.into_owned())),
        }
    }
}

#[derive(Debug)]
pub struct HandshakeMessagePayload<'a>(pub(crate) HandshakePayload<'a>);

impl<'a> Codec<'a> for HandshakeMessagePayload<'a> {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.payload_encode(bytes, Encoding::Standard);
    }

    fn read(r: &mut Reader<'a>) -> Result<Self, InvalidMessage> {
        Self::read_version(r, ProtocolVersion::TLSv1_2)
    }
}

impl<'a> HandshakeMessagePayload<'a> {
    pub(crate) fn read_version(
        r: &mut Reader<'a>,
        vers: ProtocolVersion,
    ) -> Result<Self, InvalidMessage> {
        let typ = HandshakeType::read(r)?;
        let len = codec::u24::read(r)?.0 as usize;
        let mut sub = r.sub(len)?;

        let payload = match typ {
            HandshakeType::HelloRequest if sub.left() == 0 => HandshakePayload::HelloRequest,
            HandshakeType::ClientHello => {
                HandshakePayload::ClientHello(ClientHelloPayload::read(&mut sub)?)
            }
            HandshakeType::ServerHello => {
                let version = ProtocolVersion::read(&mut sub)?;
                let random = Random::read(&mut sub)?;

                if random == HELLO_RETRY_REQUEST_RANDOM {
                    let mut hrr = HelloRetryRequest::read(&mut sub)?;
                    hrr.legacy_version = version;
                    HandshakePayload::HelloRetryRequest(hrr)
                } else {
                    let mut shp = ServerHelloPayload::read(&mut sub)?;
                    shp.legacy_version = version;
                    shp.random = random;
                    HandshakePayload::ServerHello(shp)
                }
            }
            HandshakeType::Certificate if vers == ProtocolVersion::TLSv1_3 => {
                let p = CertificatePayloadTls13::read(&mut sub)?;
                HandshakePayload::CertificateTls13(p)
            }
            HandshakeType::Certificate => {
                HandshakePayload::Certificate(CertificateChain::read(&mut sub)?)
            }
            HandshakeType::ServerKeyExchange => {
                let p = ServerKeyExchangePayload::read(&mut sub)?;
                HandshakePayload::ServerKeyExchange(p)
            }
            HandshakeType::ServerHelloDone => {
                sub.expect_empty("ServerHelloDone")?;
                HandshakePayload::ServerHelloDone
            }
            HandshakeType::ClientKeyExchange => {
                HandshakePayload::ClientKeyExchange(Payload::read(&mut sub))
            }
            HandshakeType::CertificateRequest if vers == ProtocolVersion::TLSv1_3 => {
                let p = CertificateRequestPayloadTls13::read(&mut sub)?;
                HandshakePayload::CertificateRequestTls13(p)
            }
            HandshakeType::CertificateRequest => {
                let p = CertificateRequestPayload::read(&mut sub)?;
                HandshakePayload::CertificateRequest(p)
            }
            HandshakeType::CompressedCertificate => HandshakePayload::CompressedCertificate(
                CompressedCertificatePayload::read(&mut sub)?,
            ),
            HandshakeType::CertificateVerify => {
                HandshakePayload::CertificateVerify(DigitallySignedStruct::read(&mut sub)?)
            }
            HandshakeType::NewSessionTicket if vers == ProtocolVersion::TLSv1_3 => {
                let p = NewSessionTicketPayloadTls13::read(&mut sub)?;
                HandshakePayload::NewSessionTicketTls13(p)
            }
            HandshakeType::NewSessionTicket => {
                let p = NewSessionTicketPayload::read(&mut sub)?;
                HandshakePayload::NewSessionTicket(p)
            }
            HandshakeType::EncryptedExtensions => {
                HandshakePayload::EncryptedExtensions(Box::new(ServerExtensions::read(&mut sub)?))
            }
            HandshakeType::KeyUpdate => {
                HandshakePayload::KeyUpdate(KeyUpdateRequest::read(&mut sub)?)
            }
            HandshakeType::EndOfEarlyData => {
                sub.expect_empty("EndOfEarlyData")?;
                HandshakePayload::EndOfEarlyData
            }
            HandshakeType::Finished => HandshakePayload::Finished(Payload::read(&mut sub)),
            HandshakeType::CertificateStatus => {
                HandshakePayload::CertificateStatus(CertificateStatus::read(&mut sub)?)
            }
            HandshakeType::MessageHash => {
                // does not appear on the wire
                return Err(InvalidMessage::UnexpectedMessage("MessageHash"));
            }
            HandshakeType::HelloRetryRequest => {
                // not legal on wire
                return Err(InvalidMessage::UnexpectedMessage("HelloRetryRequest"));
            }
            _ => HandshakePayload::Unknown((typ, Payload::read(&mut sub))),
        };

        sub.expect_empty("HandshakeMessagePayload")
            .map(|_| Self(payload))
    }

    pub(crate) fn encoding_for_binder_signing(&self) -> Vec<u8> {
        let mut ret = self.get_encoding();
        let ret_len = ret
            .len()
            .saturating_sub(self.total_binder_length());
        ret.truncate(ret_len);
        ret
    }

    pub(crate) fn total_binder_length(&self) -> usize {
        match &self.0 {
            HandshakePayload::ClientHello(ch) => match &ch.preshared_key_offer {
                Some(offer) => {
                    let mut binders_encoding = Vec::new();
                    offer
                        .binders
                        .encode(&mut binders_encoding);
                    binders_encoding.len()
                }
                _ => 0,
            },
            _ => 0,
        }
    }

    pub(crate) fn payload_encode(&self, bytes: &mut Vec<u8>, encoding: Encoding) {
        // output type, length, and encoded payload
        self.0
            .wire_handshake_type()
            .encode(bytes);

        let nested = LengthPrefixedBuffer::new(
            ListLength::U24 {
                max: usize::MAX,
                error: InvalidMessage::MessageTooLarge,
            },
            bytes,
        );

        match &self.0 {
            // for Server Hello and HelloRetryRequest payloads we need to encode the payload
            // differently based on the purpose of the encoding.
            HandshakePayload::ServerHello(payload) => payload.payload_encode(nested.buf, encoding),
            HandshakePayload::HelloRetryRequest(payload) => {
                payload.payload_encode(nested.buf, encoding)
            }

            // All other payload types are encoded the same regardless of purpose.
            _ => self.0.encode(nested.buf),
        }
    }

    pub(crate) fn build_handshake_hash(hash: &[u8]) -> Self {
        Self(HandshakePayload::MessageHash(Payload::new(hash.to_vec())))
    }

    pub(crate) fn into_owned(self) -> HandshakeMessagePayload<'static> {
        HandshakeMessagePayload(self.0.into_owned())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HpkeSymmetricCipherSuite {
    pub kdf_id: HpkeKdf,
    pub aead_id: HpkeAead,
}

impl Codec<'_> for HpkeSymmetricCipherSuite {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.kdf_id.encode(bytes);
        self.aead_id.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            kdf_id: HpkeKdf::read(r)?,
            aead_id: HpkeAead::read(r)?,
        })
    }
}

/// draft-ietf-tls-esni-24: `HpkeSymmetricCipherSuite cipher_suites<4..2^16-4>;`
impl TlsListElement for HpkeSymmetricCipherSuite {
    const SIZE_LEN: ListLength = ListLength::NonZeroU16 {
        empty_error: InvalidMessage::IllegalEmptyList("HpkeSymmetricCipherSuites"),
    };
}

#[derive(Clone, Debug, PartialEq)]
pub struct HpkeKeyConfig {
    pub config_id: u8,
    pub kem_id: HpkeKem,
    /// draft-ietf-tls-esni-24: `opaque HpkePublicKey<1..2^16-1>;`
    pub public_key: PayloadU16<NonEmpty>,
    pub symmetric_cipher_suites: Vec<HpkeSymmetricCipherSuite>,
}

impl Codec<'_> for HpkeKeyConfig {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.config_id.encode(bytes);
        self.kem_id.encode(bytes);
        self.public_key.encode(bytes);
        self.symmetric_cipher_suites
            .encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            config_id: u8::read(r)?,
            kem_id: HpkeKem::read(r)?,
            public_key: PayloadU16::read(r)?,
            symmetric_cipher_suites: Vec::<HpkeSymmetricCipherSuite>::read(r)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EchConfigContents {
    pub key_config: HpkeKeyConfig,
    pub maximum_name_length: u8,
    pub public_name: DnsName<'static>,
    pub extensions: Vec<EchConfigExtension>,
}

impl EchConfigContents {
    /// Returns true if there is more than one extension of a given
    /// type.
    pub(crate) fn has_duplicate_extension(&self) -> bool {
        has_duplicates::<_, _, u16>(
            self.extensions
                .iter()
                .map(|ext| ext.ext_type()),
        )
    }

    /// Returns true if there is at least one mandatory unsupported extension.
    pub(crate) fn has_unknown_mandatory_extension(&self) -> bool {
        self.extensions
            .iter()
            // An extension is considered mandatory if the high bit of its type is set.
            .any(|ext| {
                matches!(ext.ext_type(), ExtensionType::Unknown(_))
                    && u16::from(ext.ext_type()) & 0x8000 != 0
            })
    }
}

impl Codec<'_> for EchConfigContents {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.key_config.encode(bytes);
        self.maximum_name_length.encode(bytes);
        let dns_name = &self.public_name.borrow();
        PayloadU8::<MaybeEmpty>::encode_slice(dns_name.as_ref().as_ref(), bytes);
        self.extensions.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            key_config: HpkeKeyConfig::read(r)?,
            maximum_name_length: u8::read(r)?,
            public_name: {
                DnsName::try_from(
                    PayloadU8::<MaybeEmpty>::read(r)?
                        .0
                        .as_slice(),
                )
                .map_err(|_| InvalidMessage::InvalidServerName)?
                .to_owned()
            },
            extensions: Vec::read(r)?,
        })
    }
}

/// An encrypted client hello (ECH) config.
#[derive(Clone, Debug, PartialEq)]
pub enum EchConfigPayload {
    /// A recognized V18 ECH configuration.
    V18(EchConfigContents),
    /// An unknown version ECH configuration.
    Unknown {
        version: EchVersion,
        contents: PayloadU16,
    },
}

impl TlsListElement for EchConfigPayload {
    const SIZE_LEN: ListLength = ListLength::U16;
}

impl Codec<'_> for EchConfigPayload {
    fn encode(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::V18(c) => {
                // Write the version, the length, and the contents.
                EchVersion::V18.encode(bytes);
                let inner = LengthPrefixedBuffer::new(ListLength::U16, bytes);
                c.encode(inner.buf);
            }
            Self::Unknown { version, contents } => {
                // Unknown configuration versions are opaque.
                version.encode(bytes);
                contents.encode(bytes);
            }
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let version = EchVersion::read(r)?;
        let length = u16::read(r)?;
        let mut contents = r.sub(length as usize)?;

        Ok(match version {
            EchVersion::V18 => Self::V18(EchConfigContents::read(&mut contents)?),
            _ => {
                // Note: we don't PayloadU16::read() here because we've already read the length prefix.
                let data = PayloadU16::new(contents.rest().into());
                Self::Unknown {
                    version,
                    contents: data,
                }
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EchConfigExtension {
    Unknown(UnknownExtension),
}

impl EchConfigExtension {
    pub(crate) fn ext_type(&self) -> ExtensionType {
        match self {
            Self::Unknown(r) => r.typ,
        }
    }
}

impl Codec<'_> for EchConfigExtension {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.ext_type().encode(bytes);

        let nested = LengthPrefixedBuffer::new(ListLength::U16, bytes);
        match self {
            Self::Unknown(r) => r.encode(nested.buf),
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        let typ = ExtensionType::read(r)?;
        let len = u16::read(r)? as usize;
        let mut sub = r.sub(len)?;

        #[allow(clippy::match_single_binding)] // Future-proofing.
        let ext = match typ {
            _ => Self::Unknown(UnknownExtension::read(typ, &mut sub)),
        };

        sub.expect_empty("EchConfigExtension")
            .map(|_| ext)
    }
}

impl TlsListElement for EchConfigExtension {
    const SIZE_LEN: ListLength = ListLength::U16;
}

/// Representation of the `ECHClientHello` client extension specified in
/// [draft-ietf-tls-esni Section 5].
///
/// [draft-ietf-tls-esni Section 5]: <https://www.ietf.org/archive/id/draft-ietf-tls-esni-18.html#section-5>
#[derive(Clone, Debug)]
pub(crate) enum EncryptedClientHello {
    /// A `ECHClientHello` with type [EchClientHelloType::ClientHelloOuter].
    Outer(EncryptedClientHelloOuter),
    /// An empty `ECHClientHello` with type [EchClientHelloType::ClientHelloInner].
    ///
    /// This variant has no payload.
    Inner,
}

impl Codec<'_> for EncryptedClientHello {
    fn encode(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::Outer(payload) => {
                EchClientHelloType::ClientHelloOuter.encode(bytes);
                payload.encode(bytes);
            }
            Self::Inner => {
                EchClientHelloType::ClientHelloInner.encode(bytes);
                // Empty payload.
            }
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        match EchClientHelloType::read(r)? {
            EchClientHelloType::ClientHelloOuter => {
                Ok(Self::Outer(EncryptedClientHelloOuter::read(r)?))
            }
            EchClientHelloType::ClientHelloInner => Ok(Self::Inner),
            _ => Err(InvalidMessage::InvalidContentType),
        }
    }
}

/// Representation of the ECHClientHello extension with type outer specified in
/// [draft-ietf-tls-esni Section 5].
///
/// [draft-ietf-tls-esni Section 5]: <https://www.ietf.org/archive/id/draft-ietf-tls-esni-18.html#section-5>
#[derive(Clone, Debug)]
pub(crate) struct EncryptedClientHelloOuter {
    /// The cipher suite used to encrypt ClientHelloInner. Must match a value from
    /// ECHConfigContents.cipher_suites list.
    pub cipher_suite: HpkeSymmetricCipherSuite,
    /// The ECHConfigContents.key_config.config_id for the chosen ECHConfig.
    pub config_id: u8,
    /// The HPKE encapsulated key, used by servers to decrypt the corresponding payload field.
    /// This field is empty in a ClientHelloOuter sent in response to a HelloRetryRequest.
    pub enc: PayloadU16,
    /// The serialized and encrypted ClientHelloInner structure, encrypted using HPKE.
    pub payload: PayloadU16<NonEmpty>,
}

impl Codec<'_> for EncryptedClientHelloOuter {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.cipher_suite.encode(bytes);
        self.config_id.encode(bytes);
        self.enc.encode(bytes);
        self.payload.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            cipher_suite: HpkeSymmetricCipherSuite::read(r)?,
            config_id: u8::read(r)?,
            enc: PayloadU16::read(r)?,
            payload: PayloadU16::read(r)?,
        })
    }
}

/// Representation of the ECHEncryptedExtensions extension specified in
/// [draft-ietf-tls-esni Section 5].
///
/// [draft-ietf-tls-esni Section 5]: <https://www.ietf.org/archive/id/draft-ietf-tls-esni-18.html#section-5>
#[derive(Clone, Debug)]
pub(crate) struct ServerEncryptedClientHello {
    pub(crate) retry_configs: Vec<EchConfigPayload>,
}

impl Codec<'_> for ServerEncryptedClientHello {
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.retry_configs.encode(bytes);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, InvalidMessage> {
        Ok(Self {
            retry_configs: Vec::<EchConfigPayload>::read(r)?,
        })
    }
}

/// The method of encoding to use for a handshake message.
///
/// In some cases a handshake message may be encoded differently depending on the purpose
/// the encoded message is being used for.
pub(crate) enum Encoding {
    /// Standard RFC 8446 encoding.
    Standard,
    /// Encoding for ECH confirmation for HRR.
    EchConfirmation,
    /// Encoding for ECH inner client hello.
    EchInnerHello { to_compress: Vec<ExtensionType> },
}

fn has_duplicates<I: IntoIterator<Item = E>, E: Into<T>, T: Eq + Ord>(iter: I) -> bool {
    let mut seen = BTreeSet::new();

    for x in iter {
        if !seen.insert(x.into()) {
            return true;
        }
    }

    false
}

struct DuplicateExtensionChecker(BTreeSet<u16>);

impl DuplicateExtensionChecker {
    fn new() -> Self {
        Self(BTreeSet::new())
    }

    fn check(&mut self, typ: ExtensionType) -> Result<(), InvalidMessage> {
        let u = u16::from(typ);
        match self.0.insert(u) {
            true => Ok(()),
            false => Err(InvalidMessage::DuplicateExtension(u)),
        }
    }
}

fn low_quality_integer_hash(mut x: u32) -> u32 {
    x = x
        .wrapping_add(0x7ed55d16)
        .wrapping_add(x << 12);
    x = (x ^ 0xc761c23c) ^ (x >> 19);
    x = x
        .wrapping_add(0x165667b1)
        .wrapping_add(x << 5);
    x = x.wrapping_add(0xd3a2646c) ^ (x << 9);
    x = x
        .wrapping_add(0xfd7046c5)
        .wrapping_add(x << 3);
    x = (x ^ 0xb55a4f09) ^ (x >> 16);
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_alpn_matches_codec_and_prefers_server_order() {
        let protocols = [
            [0xff; 256].to_vec(),
            b"h2".to_vec(),
            b"http/1.1".to_vec(),
            [0xff; 255].to_vec(),
        ];
        let only_maximum = [ProtocolName::from([0xff; 255].to_vec())]
            .to_vec()
            .get_encoding();
        let valid = [
            ProtocolName::from(b"http/1.1".to_vec()),
            ProtocolName::from([0xff; 255].to_vec()),
            ProtocolName::from(b"h2".to_vec()),
        ]
        .to_vec()
        .get_encoding();
        let mut bad_after_match = valid.clone();
        let body_len = u16::try_from(valid.len() - 1).unwrap();
        bad_after_match[..2].copy_from_slice(&body_len.to_be_bytes());
        bad_after_match.push(0);
        for wire in [
            &[][..],
            &[0],
            &[0, 0],
            &[0, 1],
            &[0, 1, 0],
            &[0, 2, 2, b'h'],
            &[0, 2, 1, b'x'],
            &[0, 2, 1, b'x', 0],
            &valid,
            &only_maximum,
            &bad_after_match,
        ] {
            let mut reader = Reader::init(wire);
            let expected = Vec::<ProtocolName>::read(&mut reader).and_then(|offered| {
                reader.expect_empty("ClientExtensions")?;
                Ok(protocols
                    .iter()
                    .find(|protocol| {
                        offered.iter().any(|name| name.as_ref() == protocol.as_slice())
                    })
                    .map(Vec::as_slice))
            });
            for width in 1..=wire.len() + 1 {
                let mut stream = ClientHelloAlpnDecoder::new(wire.len(), &protocols);
                let decoded = wire
                    .chunks(width)
                    .try_for_each(|chunk| stream.push(chunk))
                    .and_then(|()| stream.finish());
                ::core::assert_eq!(decoded, expected, "ALPN width {width}");
                if let (Ok(Some(selected)), Ok(Some(native))) = (decoded, expected) {
                    ::core::assert!(core::ptr::eq(selected, native));
                }
            }
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_alpn_preserves_first_error_after_a_match() {
        let protocols = [b"h".to_vec()];
        let wire = [0, 3, 1, b'h', 0];
        let error = Vec::<ProtocolName>::read_bytes(&wire).err().unwrap();
        let mut decoder = ClientHelloAlpnDecoder::new(wire.len(), &protocols);
        ::core::assert_eq!(decoder.push(&wire[..4]), Ok(()));
        ::core::assert_eq!(decoder.push(&wire[4..]), Err(error));
        ::core::assert_eq!(decoder.push(&[]), Err(error));
        ::core::assert_eq!(decoder.push(&[1, b'h']), Err(error));
        ::core::assert_eq!(decoder.finish(), Err(error));
    }

    #[cfg(feature = "ring")]
    fn decode_streamed_psk(
        wire: &[u8],
        width: usize,
    ) -> Result<ClientHelloPskOfferShape, InvalidMessage> {
        let mut decoder = ClientHelloPskOfferDecoder::new(wire.len());
        for part in wire.chunks(width) {
            decoder.push(part)?;
        }
        decoder.finish()
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_psk_keeps_the_first_error_after_switching_lists() {
        let wire = [0, 7, 0, 1, 0x42, 0, 0, 0, 0, 0, 1, 0];
        let error = PresharedKeyOffer::read_bytes(&wire).err().unwrap();
        let mut decoder = ClientHelloPskOfferDecoder::new(wire.len());
        ::core::assert_eq!(decoder.push(&wire[..9]), Ok(()));
        ::core::assert_eq!(decoder.push(&wire[9..]), Err(error));
        ::core::assert_eq!(decoder.push(&[1, 0x42]), Err(error));
        ::core::assert_eq!(decoder.push(&[]), Err(error));
        ::core::assert_eq!(decoder.finish().err(), Some(error));
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_psk_offer_grammar_matches_the_original_codec() {
        let variants: &[&[u8]] = &[
            &[],
            &[0],
            &[0, 0],
            &[0, 4, 0, 0, 0],
            &[0, 1, 0],
            &[0, 2, 0, 0],
            &[0, 3, 0, 2, 0x42],
            &[0, 3, 0, 1, 0x42],
            &[0, 7, 0, 1, 0x42, 0, 0, 0, 0],
            &[0, 7, 0, 1, 0x42, 0, 0, 0, 0, 0],
            &[0, 7, 0, 1, 0x42, 0, 0, 0, 0, 0, 0],
            &[0, 7, 0, 1, 0x42, 0, 0, 0, 0, 0, 1, 0],
            &[0, 7, 0, 1, 0x42, 0, 0, 0, 0, 0, 2, 2, 0x44],
            &[0, 7, 0, 1, 0x42, 0, 0, 0, 0, 0, 2, 1, 0x44],
            &[0, 7, 0, 1, 0x42, 0, 0, 0, 0, 0, 2, 1, 0x44, 0],
        ];
        for wire in variants {
            let mut original = Reader::init(wire);
            let expected = PresharedKeyOffer::read(&mut original).and_then(|offer| {
                original.expect_empty("ClientExtensions")?;
                Ok(offer.shape())
            });
            for width in 1..=wire.len() + 1 {
                ::core::assert_eq!(decode_streamed_psk(wire, width), expected);
            }
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_psk_keeps_large_offers_and_deferred_count_policy() {
        let offer = PresharedKeyOffer {
            identities: Vec::from([
                PresharedKeyIdentity::new(Vec::from([0x44; 60_000]), u32::MAX),
                PresharedKeyIdentity::new(Vec::from([0x45]), 0),
            ]),
            binders: Vec::from([PresharedKeyBinder::from(Vec::from([0x46; 255]))]),
        };
        let wire = offer.get_encoding();
        let bounded = decode_streamed_psk(&wire, 39).unwrap();
        ::core::assert_eq!(bounded, offer.shape());
        ::core::assert_eq!(
            bounded.check_tls13_policy(false),
            Err((
                AlertDescription::MissingExtension,
                PeerMisbehaved::MissingPskModesExtension,
            ))
        );
        ::core::assert_eq!(
            bounded.check_tls13_policy(true),
            Err((
                AlertDescription::IllegalParameter,
                PeerMisbehaved::PskExtensionWithMismatchedIdsAndBinders,
            ))
        );
        let manually_assembled = ClientHelloPskOfferShape {
            identities: 1,
            binders: 0,
        };
        ::core::assert_eq!(
            manually_assembled.check_tls13_policy(true),
            Err((
                AlertDescription::DecodeError,
                PeerMisbehaved::MissingBinderInPskExtension,
            ))
        );
    }

    #[cfg(feature = "ring")]
    fn sni_list(payload: &[u8]) -> Vec<u8> {
        let mut wire = Vec::new();
        u16::try_from(payload.len()).unwrap().encode(&mut wire);
        wire.extend_from_slice(payload);
        wire
    }

    #[cfg(feature = "ring")]
    fn sni_hostname(host: &[u8]) -> Vec<u8> {
        let mut wire = Vec::from([0]);
        u16::try_from(host.len()).unwrap().encode(&mut wire);
        wire.extend_from_slice(host);
        wire
    }

    #[cfg(feature = "ring")]
    fn stream_sni(wire: &[u8], width: usize) -> Result<ClientHelloServerName, InvalidMessage> {
        let mut reducer = ClientHelloServerNameDecoder::new(wire.len());
        for chunk in wire.chunks(width) {
            reducer.push(chunk)?;
        }
        reducer.finish()
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_sni_keeps_the_first_encoding_error() {
        let wire = sni_list(&[0]);
        let error = ServerNamePayload::read_bytes(&wire).err().unwrap();
        let mut reducer = ClientHelloServerNameDecoder::new(wire.len());
        ::core::assert_eq!(reducer.push(&wire[..2]), Ok(()));
        ::core::assert_eq!(reducer.push(&wire[2..]), Err(error));
        ::core::assert_eq!(reducer.push(&[]), Err(error));
        ::core::assert_eq!(reducer.push(&wire), Err(error));
        ::core::assert_eq!(reducer.finish().err(), Some(error));
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_sni_keeps_original_name_classification_and_normalization() {
        for (wire, expected) in [
            (
                sni_list(&sni_hostname(b"ExAmPle.test")),
                Ok(Some("example.test")),
            ),
            (
                sni_list(&sni_hostname(b"ExAmPle.test.")),
                Ok(Some("example.test.")),
            ),
            (
                sni_list(&sni_hostname(b"_ExAmPle.test")),
                Ok(Some("_example.test")),
            ),
            (sni_list(&sni_hostname(b"127.0.0.1")), Ok(None)),
            (
                sni_list(&sni_hostname(
                    b"1111:2222:3333:4444:5555:6666:192.168.0.123",
                )),
                Ok(None),
            ),
            (
                sni_list(&sni_hostname(b"127.0.0.1.")),
                Err(PeerMisbehaved::ServerNameMustContainOneHostName),
            ),
            (
                sni_list(&sni_hostname(b"bad\xff.test")),
                Err(PeerMisbehaved::ServerNameMustContainOneHostName),
            ),
            (
                sni_list(&[0x42, 0, 0, 0]),
                Err(PeerMisbehaved::ServerNameMustContainOneHostName),
            ),
        ] {
            let mut original = Reader::init(&wire);
            let original = ServerNamePayload::read(&mut original).unwrap();
            let original = original
                .client_hello_dns_name()
                .map(|dns| dns.map(|dns| dns.to_lowercase_owned()));
            for width in 1..=wire.len() + 1 {
                let name = stream_sni(&wire, width).unwrap();
                let session_name = name.session_dns_name();
                ::core::assert_eq!(
                    session_name
                        .as_ref()
                        .map(|dns| dns.as_ref().map(|dns| dns.as_ref())),
                    expected.as_ref().map(|dns| *dns)
                );
                ::core::assert_eq!(
                    session_name,
                    original
                        .as_ref()
                        .map(|dns| dns.as_ref().map(|dns| dns.borrow()))
                        .map_err(Clone::clone)
                );
            }
        }

        let mut host = Vec::new();
        for _ in 0..3 {
            host.extend_from_slice(&[b'A'; 63]);
            host.push(b'.');
        }
        host.extend_from_slice(&[b'B'; 61]);
        let max_name = stream_sni(&sni_list(&sni_hostname(&host)), 1).unwrap();
        ::core::assert_eq!(
            max_name.session_dns_name().unwrap().unwrap().as_ref().len(),
            253
        );
        host.push(b'.');
        let too_long = stream_sni(&sni_list(&sni_hostname(&host)), 13).unwrap();
        ::core::assert_eq!(
            too_long.session_dns_name().err(),
            Some(PeerMisbehaved::ServerNameMustContainOneHostName)
        );
        host.resize(60_000, b'a');
        let oversized = sni_list(&sni_hostname(&host));
        let name = stream_sni(&oversized, 79).unwrap();
        ::core::assert_eq!(
            name.session_dns_name().err(),
            Some(PeerMisbehaved::ServerNameMustContainOneHostName)
        );
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_sni_preserves_original_wire_errors_and_unknown_suffix() {
        let first = sni_hostname(b"Good.test.");
        let mut duplicate = first.clone();
        duplicate.extend(sni_hostname(b"bad\xff.test"));
        let mut empty_duplicate = first.clone();
        empty_duplicate.extend_from_slice(&[0, 0, 0]);
        let mut truncated_duplicate = first.clone();
        truncated_duplicate.extend_from_slice(&[0, 0, 3, b'a']);
        let mut opaque_suffix = first;
        opaque_suffix.extend_from_slice(&[0xf1, 0, 0, 0xff]);
        let encoded_suffix = sni_list(&opaque_suffix);
        let name = stream_sni(&encoded_suffix, 1).unwrap();
        ::core::assert_eq!(
            name.session_dns_name().unwrap().unwrap().as_ref(),
            "good.test."
        );

        for wire in [
            Vec::new(),
            Vec::from([0]),
            Vec::from([0, 0]),
            Vec::from([0, 2, 0]),
            sni_list(&[0]),
            sni_list(&[0, 0]),
            sni_list(&duplicate),
            sni_list(&empty_duplicate),
            sni_list(&truncated_duplicate),
            encoded_suffix,
            Vec::from([0, 1, 0xff, 0]),
        ] {
            let mut original = Reader::init(&wire);
            let expected = ServerNamePayload::read(&mut original)
                .and_then(|_| original.expect_empty("ClientExtensions"))
                .err();
            for width in 1..=wire.len() + 1 {
                ::core::assert_eq!(stream_sni(&wire, width).err(), expected);
            }
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_ring_offer_lists_keep_the_first_encoding_error() {
        let malformed_group = [0, 1, 0];
        let expected = Vec::<NamedGroup>::read_bytes(&malformed_group).err().unwrap();
        let mut groups = RingClientHelloGroups::decoder(malformed_group.len());
        ::core::assert_eq!(groups.push(&malformed_group), Err(expected));
        ::core::assert_eq!(groups.push(&[]), Err(expected));
        ::core::assert_eq!(groups.finish().err(), Some(expected));

        let malformed_share = [0, 2, 0, 0];
        let expected = Vec::<KeyShareEntry>::read_bytes(&malformed_share).err().unwrap();
        let mut seen = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut shares = RingKeyShareDecoder::new(malformed_share.len(), &mut seen);
        ::core::assert_eq!(shares.push(&malformed_share), Err(expected));
        ::core::assert_eq!(shares.push(&[]), Err(expected));
        ::core::assert_eq!(shares.finish().err(), Some(expected));
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_group_and_signer_offers_keep_real_ring_choices() {
        let mut groups = Vec::from([NamedGroup::Unknown(0xfafa); 32_490]);
        groups.extend([
            NamedGroup::secp384r1,
            NamedGroup::X25519,
            NamedGroup::secp384r1,
        ]);
        let groups_wire = groups.get_encoding();
        let mut signatures = Vec::from([SignatureScheme::Unknown(0xfafa); 32_490]);
        signatures.extend([
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::ED25519,
        ]);
        let signatures_wire = signatures.get_encoding();
        for width in [1, 2, 3, 7, 129, groups_wire.len()] {
            let mut supported = RingClientHelloGroups::decoder(groups_wire.len());
            for chunk in groups_wire.chunks(width) {
                supported.push(chunk).unwrap();
            }
            let supported = supported.finish().unwrap();
            for group in crate::crypto::ring::DEFAULT_KX_GROUPS {
                ::core::assert_eq!(
                    supported.first_offer(group.name()),
                    groups.iter().position(|g| *g == group.name())
                );
            }
            ::core::assert_eq!(supported.first_offer(NamedGroup::Unknown(0xfafa)), None);

            let mut reducer = RingClientHelloSignatures::decoder(signatures_wire.len());
            for chunk in signatures_wire.chunks(width) {
                reducer.push(chunk).unwrap();
            }
            let retained = reducer.finish().unwrap();
            for scheme in crate::crypto::ring::sign::TLS13_SIGNING_SCHEMES {
                ::core::assert_eq!(retained.offered(scheme), signatures.contains(&scheme));
            }
            ::core::assert!(!retained.offered(SignatureScheme::RSA_PKCS1_SHA256));
            ::core::assert!(!retained.offered(SignatureScheme::Unknown(0xfafa)));
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_group_and_signature_malformed_widths_match_original_codecs() {
        let inputs: &[&[u8]] = &[
            &[],
            &[0],
            &[0, 0],
            &[0, 2, 0xff],
            &[0, 1, 0xff, 0xff],
            &[0, 2, 0xff, 0xff, 0],
            &[0, 3, 0xff, 0xff, 0xff],
            &[0, 2, 0xff, 0xff],
        ];
        for input in inputs {
            let mut original = Reader::init(input);
            let groups_error = Vec::<NamedGroup>::read(&mut original)
                .and_then(|_| original.expect_empty("ClientExtensions"))
                .err();
            let mut original = Reader::init(input);
            let sig_error = Vec::<SignatureScheme>::read(&mut original)
                .and_then(|_| original.expect_empty("ClientExtensions"))
                .err();
            for width in 1..=input.len() + 1 {
                let mut groups = RingClientHelloGroups::decoder(input.len());
                let group_result = input
                    .chunks(width)
                    .try_for_each(|chunk| groups.push(chunk))
                    .and_then(|_| groups.finish())
                    .err();
                ::core::assert_eq!(group_result, groups_error);
                let mut sig = RingClientHelloSignatures::decoder(input.len());
                let signature_result = input
                    .chunks(width)
                    .try_for_each(|chunk| sig.push(chunk))
                    .and_then(|_| sig.finish())
                    .err();
                ::core::assert_eq!(signature_result, sig_error);
            }
        }
    }

    #[cfg(feature = "ring")]
    fn decode_ring_key_shares(
        input: &[u8],
        width: usize,
    ) -> Result<RingClientHelloKeyShares, InvalidMessage> {
        let mut bitmap = [0xff; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut reader = RingKeyShareDecoder::new(input.len(), &mut bitmap);
        for chunk in input.chunks(width) {
            reader.push(chunk)?;
        }
        reader.finish()
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_key_shares_keep_stock_wires_and_defer_duplicates_for_all_groups() {
        let mut entries = Vec::new();
        for group in crate::crypto::ring::DEFAULT_KX_GROUPS {
            let exchange = group.start().unwrap();
            entries.push(KeyShareEntry::new(
                group.name(),
                exchange.pub_key().to_vec(),
            ));
            let mut oversized = exchange.pub_key().to_vec();
            oversized.resize(98, 0);
            ::core::assert!(::core::matches!(
                exchange.complete(&oversized),
                Err(crate::Error::PeerMisbehaved(crate::PeerMisbehaved::InvalidKeyShare))
            ));
        }
        let mut wire = entries.get_encoding();
        for width in 1..=wire.len() + 1 {
            let shares = decode_ring_key_shares(&wire, width).unwrap();
            ::core::assert!(!shares.has_duplicate_groups());
            for entry in &entries {
                ::core::assert!(
                    ::core::matches!(shares.share(entry.group), RingClientHelloKeyShare::Bytes(bytes)
                    if bytes == entry.payload.0.as_slice())
                );
            }
        }

        entries = Vec::from([
            KeyShareEntry::new(NamedGroup::Unknown(0xffff), Vec::from([0xff; 60_000])),
            KeyShareEntry::new(NamedGroup::X25519, Vec::from([0x42; 1_028])),
            KeyShareEntry::new(NamedGroup::secp256r1, Vec::from([0x12, 0x34])),
            KeyShareEntry::new(NamedGroup::Unknown(0xffff), Vec::from([0x42])),
            KeyShareEntry::new(NamedGroup::secp256r1, Vec::from([0x84])),
        ]);
        wire = entries.get_encoding();
        let shares = decode_ring_key_shares(&wire, 23).unwrap();
        ::core::assert!(shares.has_duplicate_groups());
        ::core::assert!(::core::matches!(
            shares.share(NamedGroup::secp384r1),
            RingClientHelloKeyShare::Absent
        ));
        ::core::assert!(::core::matches!(
            shares.share(NamedGroup::X25519),
            RingClientHelloKeyShare::Oversized(1_028)
        ));
        ::core::assert!(::core::matches!(
            shares.share(NamedGroup::secp256r1),
            RingClientHelloKeyShare::Bytes(&[0x12, 0x34])
        ));
        ::core::assert!(::core::matches!(
            shares.share(NamedGroup::Unknown(0xffff)),
            RingClientHelloKeyShare::Absent
        ));
    }

    #[cfg(feature = "ring")]
    #[test]
    fn streamed_key_share_syntax_errors_match_original_before_deferred_duplicates() {
        let inputs: &[&[u8]] = &[
            &[],
            &[0],
            &[0, 0],
            &[0, 0, 0xff],
            &[0, 2, 0xff],
            &[0, 1, 0xff],
            &[0, 2, 0, 0x1d],
            &[0, 3, 0, 0x1d, 0],
            &[0, 4, 0, 0x1d, 0, 0],
            &[0, 5, 0, 0x1d, 0, 2, 0x42],
            &[
                0, 14, 0xff, 0xff, 0, 1, 0, 0xff, 0xff, 0, 1, 0, 0, 0x1d, 0, 0,
            ],
        ];
        for input in inputs {
            let mut reader = Reader::init(input);
            let expected = Vec::<KeyShareEntry>::read(&mut reader)
                .and_then(|_| reader.expect_empty("ClientExtensions"))
                .err();
            for width in 1..=input.len() + 1 {
                ::core::assert_eq!(decode_ring_key_shares(input, width).err(), expected);
            }
        }
    }

    fn extension_wire(fields: &[(u16, &[u8])]) -> Vec<u8> {
        let mut wire = Vec::from([0, 0]);
        for (typ, bytes) in fields {
            typ.encode(&mut wire);
            u16::try_from(bytes.len()).unwrap().encode(&mut wire);
            wire.extend_from_slice(bytes);
        }
        let length = u16::try_from(wire.len() - 2).unwrap();
        wire[..2].copy_from_slice(&length.to_be_bytes());
        wire
    }

    fn collect_streamed_extension_flags(
        wire: &[u8],
        width: usize,
    ) -> Result<Vec<ClientHelloExtensionFlags>, InvalidMessage> {
        let mut bitmap = [0xff; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut stream = ClientHelloExtensionStream::new(wire.len(), &mut bitmap);
        let mut flag = None;
        let mut other_body = Vec::new();
        let mut results = Vec::new();
        for mut chunk in wire.chunks(width).chain([&[][..]]) {
            loop {
                match stream.push(chunk)? {
                    ClientHelloExtensionStep::NeedMore => break,
                    ClientHelloExtensionStep::End => return Ok(results),
                    ClientHelloExtensionStep::Body {
                        typ,
                        recognized,
                        body_len,
                        offset,
                        bytes,
                        rest,
                    } => {
                        if offset == 0 {
                            flag = ClientHelloFlagExtension::new(typ, body_len);
                            other_body.clear();
                        }
                        if let Some(flag) = &mut flag {
                            flag.push(bytes)?;
                        } else if recognized {
                            // This collector is the ordinary decoder oracle. Other field reducers
                            // will have to validate their own syntax before advancing the stream.
                            other_body.extend_from_slice(bytes);
                        }
                        if offset + bytes.len() == body_len {
                            if let Some(flag) = flag.take() {
                                results.push(flag.finish()?);
                            } else if recognized {
                                let mut reader = Reader::init(&other_body);
                                ClientExtensions::default()
                                    .read_extension_body(ExtensionType::from(typ), &mut reader)?;
                                reader.expect_empty("ClientExtensions")?;
                            }
                        }
                        chunk = rest;
                    }
                }
            }
        }
        Err(InvalidMessage::MessageTooShort)
    }

    #[test]
    fn streamed_client_hello_extension_errors_are_terminal() {
        let ty = 12345;
        let wire = extension_wire(&[(ty, &[]), (ty, &[])]);
        let mut seen = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut stream = ClientHelloExtensionStream::new(wire.len(), &mut seen);
        let remainder = match stream.push(&wire).unwrap() {
            ClientHelloExtensionStep::Body { rest, .. } => rest,
            _ => &[],
        };
        ::core::assert!(!remainder.is_empty());
        let duplicate = Some(InvalidMessage::DuplicateExtension(ty));
        ::core::assert_eq!(stream.push(remainder).err(), duplicate);
        ::core::assert_eq!(stream.push(&[]).err(), duplicate);
        ::core::assert_eq!(stream.push(&wire).err(), duplicate);

        let early_data = u16::from(ExtensionType::EarlyData);
        let mut flag = ClientHelloFlagExtension::new(early_data, 0).unwrap();
        let invalid = InvalidMessage::TrailingData("ClientExtensions");
        ::core::assert_eq!(flag.push(&[0]), Err(invalid));
        ::core::assert_eq!(flag.push(&[]), Err(invalid));
        ::core::assert_eq!(flag.finish().err(), Some(invalid));

        let mut opaque = ClientHelloOpaqueExtension::new(u16::from(ExtensionType::Cookie), 2)
            .unwrap();
        let error = opaque.push(&[0, 0]).unwrap_err();
        ::core::assert_eq!(opaque.push(&[]), Err(error));
        ::core::assert_eq!(opaque.push(&[0, 1, 7]), Err(error));
        ::core::assert_eq!(opaque.finish(), Err(error));
    }

    #[test]
    fn streamed_client_hello_extensions_keep_duplicate_and_codec_error_order() {
        const SUPPORTED_VERSIONS: u16 = 43;
        const EARLY_DATA: u16 = 42;
        const PSK: u16 = 41;
        let mut trailing = extension_wire(&[(0xffff, &[1, 2, 3])]);
        trailing.push(0);
        let mut bad_duplicate_len = extension_wire(&[(0xffff, &[]), (0xffff, &[])]);
        *bad_duplicate_len.last_mut().unwrap() = 1;
        let cases = [
            Vec::new(),
            Vec::from([0]),
            Vec::from([0, 1, 0xff]),
            Vec::from([0, 3, 0xff, 0xff, 0]),
            Vec::from([0, 4, 0xff, 0xff, 0]),
            extension_wire(&[(0xffff, &[1]), (0xfffe, &[]), (0x8000, &[]), (0xffff, &[])]),
            extension_wire(&[(EARLY_DATA, &[]), (EARLY_DATA, &[0])]),
            extension_wire(&[(SUPPORTED_VERSIONS, &[0]), (SUPPORTED_VERSIONS, &[2, 3, 4])]),
            extension_wire(&[(PSK, &[]), (EARLY_DATA, &[])]),
            extension_wire(&[(PSK, &[0, 0, 0, 0]), (EARLY_DATA, &[])]),
            trailing,
            bad_duplicate_len,
        ];

        for wire in cases {
            let mut reader = Reader::init(&wire);
            let expected = ClientExtensions::read(&mut reader)
                .and_then(|_| reader.expect_empty("ClientHelloPayload"))
                .err();
            for width in 1..=wire.len() + 1 {
                ::core::assert_eq!(
                    collect_streamed_extension_flags(&wire, width).err(),
                    expected
                );
            }
        }
    }

    #[test]
    fn streamed_opaque_client_extensions_match_ordinary_nested_codecs() {
        use core::mem;

        let shapes: &[(ExtensionType, &[&[u8]])] = &[
            (
                ExtensionType::Cookie,
                &[&[], &[0], &[0, 0], &[0, 1], &[0, 1, 8], &[0, 1, 8, 9]],
            ),
            (
                ExtensionType::CertificateAuthorities,
                &[
                    &[],
                    &[0, 0],
                    &[0, 0, 9],
                    &[0, 1, 0],
                    &[0, 2, 0, 0],
                    &[0, 2, 0, 1],
                    &[0, 3, 0, 1, 9],
                ],
            ),
            (
                ExtensionType::StatusRequest,
                &[
                    &[],
                    &[0xff, 8, 9],
                    &[1],
                    &[1, 0, 0],
                    &[1, 0, 0, 0, 0],
                    &[1, 0, 1, 0, 0, 0],
                    &[1, 0, 2, 0, 0, 0, 0],
                    &[1, 0, 3, 0, 1, 9, 0, 1, 8],
                ],
            ),
            (
                ExtensionType::EncryptedClientHello,
                &[
                    &[],
                    &[1],
                    &[1, 0],
                    &[0xff],
                    &[0, 0, 1],
                    &[0, 0, 1, 0, 1, 0],
                    &[0, 0, 1, 0, 1, 0, 0, 0, 0, 0],
                    &[0, 0, 1, 0, 1, 0, 0, 0, 0, 1, 0xff],
                    &[0, 0, 1, 0, 1, 0, 0, 1, 0xff, 0, 1, 0xff],
                ],
            ),
        ];
        for (typ, bodies) in shapes {
            let typ = u16::from(*typ);
            for body in *bodies {
                let wire = extension_wire(&[(typ, body)]);
                let expected = ClientExtensions::read_bytes(&wire).map(|_| ());
                for width in 1..=body.len() + 1 {
                    let mut stream = ClientHelloOpaqueExtension::new(typ, body.len()).unwrap();
                    let actual = body
                        .chunks(width)
                        .try_for_each(|part| stream.push(part))
                        .and_then(|()| stream.finish());
                    ::core::assert_eq!(actual, expected, "extension {typ}, width {width}");
                }
            }
        }

        let payload_len = 60_000u16;
        let payload = [0xff; 73];
        let mut cookie = ClientHelloOpaqueExtension::new(
            u16::from(ExtensionType::Cookie),
            2 + usize::from(payload_len),
        )
        .unwrap();
        cookie.push(&payload_len.to_be_bytes()).unwrap();
        let mut remaining = usize::from(payload_len);
        while remaining != 0 {
            let count = remaining.min(payload.len());
            cookie.push(&payload[..count]).unwrap();
            remaining -= count;
        }
        cookie.finish().unwrap();
        ::core::assert!(mem::size_of::<ClientHelloOpaqueExtension>() <= 48);
    }

    #[test]
    fn streamed_certificate_compression_checks_syntax_then_exact_duplicate_ids() {
        let typ = u16::from(ExtensionType::CompressCertificate);
        for body in [
            &[][..],
            &[0],
            &[1, 3],
            &[1, 3, 3],
            &[2, 0, 1],
            &[4, 0xff, 0, 0xff, 0],
            &[4, 0, 1, 0, 2],
            &[5, 0xff, 0, 0xff, 0, 1],
        ] {
            let wire = extension_wire(&[(typ, body)]);
            let expected = ClientExtensions::read_bytes(&wire).map(|extensions| {
                let entries = extensions.certificate_compression_algorithms.unwrap();
                ClientHelloExtensionFlags::CertificateCompression {
                    has_duplicates: has_duplicates::<_, _, u16>(entries),
                }
            });
            for width in 1..=wire.len() + 1 {
                ::core::assert_eq!(
                    collect_streamed_extension_flags(&wire, width)
                        .map(|mut flags| flags.remove(0)),
                    expected,
                );
            }
        }
    }

    #[test]
    fn streamed_compatibility_extension_checks_match_original_with_large_opaque_data() {
        let outer = u16::from(ExtensionType::EncryptedClientHelloOuterExtensions);
        for body in [&[][..], &[0], &[1, 3], &[2, 255, 255], &[2, 0, 42, 0]] {
            let wire = extension_wire(&[(outer, body)]);
            let expected = ClientExtensions::read_bytes(&wire).err();
            for width in 1..=wire.len() + 1 {
                ::core::assert_eq!(collect_streamed_extension_flags(&wire, width).err(), expected);
            }
        }
        let big = Vec::from([0xff; 60_000]);
        for typ in [
            ExtensionType::SessionTicket,
            ExtensionType::TransportParameters,
            ExtensionType::TransportParametersDraft,
        ] {
            let wire = extension_wire(&[(u16::from(typ), &big)]);
            ClientExtensions::read_bytes(&wire).unwrap();
            ::core::assert_eq!(
                collect_streamed_extension_flags(&wire, 37).unwrap(),
                [ClientHelloExtensionFlags::ValidatedCompatibility],
            );
        }
    }

    #[test]
    fn streamed_shallow_extensions_use_original_cert_types_and_error_order() {
        let offers = ClientHelloCertificateTypes {
            x509: true,
            raw_public_key: true,
        };
        let valid = extension_wire(&[
            (19, &[3, 0, 0xff, 2]),
            (20, &[2, 2, 0]),
            (11, &[2, 0, 0xff]),
            (23, &[]),
            (0xff01, &[2, 0, 0xff]),
        ]);
        for width in 1..=valid.len() + 1 {
            ::core::assert_eq!(
                collect_streamed_extension_flags(&valid, width).unwrap(),
                [
                    ClientHelloExtensionFlags::ClientCertificateTypes(offers),
                    ClientHelloExtensionFlags::ServerCertificateTypes(offers),
                    ClientHelloExtensionFlags::ValidatedCompatibility,
                    ClientHelloExtensionFlags::ValidatedCompatibility,
                    ClientHelloExtensionFlags::ValidatedCompatibility,
                ],
            );
        }
        let mut long = Vec::from([u8::MAX; 4096]);
        long[1] = 2;
        for typ in [
            ExtensionType::ClientCertificateType,
            ExtensionType::ServerCertificateType,
            ExtensionType::ECPointFormats,
            ExtensionType::ExtendedMasterSecret,
            ExtensionType::RenegotiationInfo,
            ExtensionType::TicketRequest,
        ] {
            for body in [
                &[][..],
                &[0],
                &[1, 0],
                &[2, 2],
                &[1, 0, 0],
                &long[..256],
                &long,
            ] {
                let wire = extension_wire(&[(u16::from(typ), body)]);
                let expected = ClientExtensions::read_bytes(&wire).err();
                for width in [1, 2, 5, 257, wire.len()] {
                    ::core::assert_eq!(
                        collect_streamed_extension_flags(&wire, width).err(),
                        expected,
                        "extension {typ:?}, body length {}, width {width}",
                        body.len(),
                    );
                }
            }
        }
    }

    #[test]
    fn streamed_client_hello_extension_flags_reuse_ordinary_codecs() {
        let mut modes = Vec::from([255, 0, 1]);
        modes.resize(256, 0xff);
        let wire = extension_wire(&[
            (43, &[4, 3, 4, 3, 3]),
            (0xffff, &[9]),
            (45, &modes),
            (42, &[]),
        ]);
        for width in 1..=wire.len() + 1 {
            ::core::assert_eq!(
                collect_streamed_extension_flags(&wire, width).unwrap(),
                [
                    ClientHelloExtensionFlags::SupportedVersions {
                        tls12: true,
                        tls13: true
                    },
                    ClientHelloExtensionFlags::PskKeyExchangeModes {
                        psk: true,
                        psk_dhe: true
                    },
                    ClientHelloExtensionFlags::EarlyData,
                ]
            );
        }

        let mut long = Vec::from([255]);
        long.resize(1_025, 0xff);
        for (typ, leading, expected) in [
            (43, 255, InvalidMessage::MissingData("ProtocolVersion")),
            (45, 255, InvalidMessage::TrailingData("ClientExtensions")),
            (42, 255, InvalidMessage::TrailingData("Empty")),
            (43, 0, InvalidMessage::IllegalEmptyList("ProtocolVersions")),
        ] {
            long[0] = leading;
            let wire = extension_wire(&[(typ, &long)]);
            ::core::assert_eq!(ClientExtensions::read_bytes(&wire).err(), Some(expected));
            ::core::assert_eq!(
                collect_streamed_extension_flags(&wire, 23).err(),
                Some(expected)
            );
        }
    }

    #[cfg(feature = "ring")]
    fn bounded_client_hello_prefix(
        body: &[u8],
        chunk_size: usize,
    ) -> Result<(RingClientHelloPrefixFields, &[u8]), InvalidMessage> {
        let mut decoder = RingClientHelloPrefix::new(body.len().try_into().unwrap());
        for (offset, chunk) in body.chunks(chunk_size).enumerate() {
            if let Some(rest) = decoder.push(chunk)? {
                let extension_start = offset * chunk_size + chunk.len() - rest.len();
                return Ok((decoder.finish()?, &body[extension_start..]));
            }
        }
        decoder.finish().map(|fields| (fields, &body[body.len()..]))
    }

    #[cfg(feature = "ring")]
    fn original_client_hello_prefix(
        r: &mut Reader<'_>,
    ) -> Result<(ClientHelloLegacyFields, Vec<CipherSuite>, Vec<Compression>), InvalidMessage> {
        Ok((
            ClientHelloLegacyFields {
                version: ProtocolVersion::read(r)?,
                random: Random::read(r)?,
                session_id: SessionId::read(r)?,
            },
            Vec::read(r)?,
            Vec::read(r)?,
        ))
    }

    #[cfg(feature = "ring")]
    #[test]
    fn malformed_fragment_keeps_its_original_prefix_error() {
        let mut body = [0; CLIENT_HELLO_LEGACY_START_BYTES + 5];
        body[CLIENT_HELLO_LEGACY_START_BYTES..].copy_from_slice(&[0, 3, 0x13, 1, 0xff]);
        let (prefix, offers) = body.split_at(CLIENT_HELLO_LEGACY_START_BYTES + 2);
        let mut decoder = RingClientHelloPrefix::new(body.len().try_into().unwrap());
        ::core::assert_eq!(decoder.push(prefix), Ok(None));
        let error = decoder.push(offers).unwrap_err();
        ::core::assert_eq!(error, InvalidMessage::MissingData("CipherSuite"));
        ::core::assert_eq!(decoder.push(offers), Err(error));
        ::core::assert_eq!(decoder.push(&[]), Err(error));
        ::core::assert_eq!(decoder.finish().err(), Some(error));
    }

    #[cfg(feature = "ring")]
    fn read_ring_client_hello<'config>(
        body: &[u8],
        width: usize,
        alpn: &'config [Vec<u8>],
    ) -> Result<RingClientHello<'config>, InvalidMessage> {
        let mut extensions = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut groups = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut hello = RingClientHelloStream::new(
            body.len().try_into().unwrap(),
            &mut extensions,
            &mut groups,
            alpn,
        );
        for part in body.chunks(width) {
            hello.push(part)?;
        }
        hello.finish()
    }

    #[cfg(feature = "ring")]
    #[test]
    fn assembled_client_hello_validates_every_known_extension_without_retaining_wire() {
        let mut legacy = Vec::from([3, 3]);
        legacy.extend_from_slice(&[0; 32]);
        legacy.extend_from_slice(&[0, 0, 2, 19, 1, 1, 0]);
        for typ in ClientExtensions::ALL_EXTENSIONS {
            let mut body = legacy.clone();
            body.extend_from_slice(&extension_wire(&[(u16::from(*typ), &[])]));
            let expected = ClientHelloPayload::read_bytes(&body).err();
            for width in [1, 3, body.len()] {
                ::core::assert_eq!(
                    read_ring_client_hello(&body, width, &[]).err(),
                    expected,
                    "extension {typ:?}, fragment {width}",
                );
            }
        }

        let mut extensions = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut groups = [0; CLIENT_HELLO_EXTENSION_BITMAP_BYTES];
        let mut hello = RingClientHelloStream::new(0, &mut extensions, &mut groups, &[]);
        let first = hello.push(&[0]).unwrap_err();
        ::core::assert_eq!(hello.push(&[]), Err(first));
        ::core::assert_eq!(hello.finish().err(), Some(first));
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    #[test]
    fn client_hello_prefix_matches_the_original_codec_on_a_real_ring_client() {
        let mut config = crate::ClientConfig::builder_with_provider(Arc::new(
            crate::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&crate::version::TLS13])
        .unwrap()
        .with_root_certificates(crate::RootCertStore::empty())
        .with_no_client_auth();
        config.alpn_protocols = Vec::from([b"http/1.1".to_vec(), b"h2".to_vec()]);
        let server_order = [b"h2".to_vec(), b"http/1.1".to_vec()];
        let mut client =
            crate::ClientConnection::new(Arc::new(config), "localhost".try_into().unwrap())
                .unwrap();
        let mut wire = Vec::new();
        client.write_tls(&mut wire).unwrap();
        let wire_len = crate::unbuffered::record_wire_len(&wire).unwrap().unwrap();
        ::core::assert_eq!(wire_len, wire.len());
        let body = &wire[crate::unbuffered::TLS_RECORD_HEADER_BYTES + 4..];
        let mut original = Reader::init(body);
        let (legacy, ciphers, compressions) = original_client_hello_prefix(&mut original).unwrap();
        let prefix_len = original.used();
        let extensions = original.rest();
        let full = ClientHelloPayload::read_bytes(body).unwrap();
        ::core::assert_eq!(full.cipher_suites, ciphers);
        ::core::assert_eq!(full.compression_methods, compressions);

        for size in 1..=prefix_len + 1 {
            let (bounded, rest) = bounded_client_hello_prefix(body, size).unwrap();
            ::core::assert!(core::ptr::eq(rest, extensions));
            ::core::assert_eq!(bounded.legacy_version(), legacy.version);
            ::core::assert_eq!(bounded.random(), &legacy.random.0);
            ::core::assert_eq!(bounded.legacy_session_id(), legacy.session_id.as_ref());
            ::core::assert_eq!(usize::from(bounded.compression_count()), compressions.len());
            ::core::assert_eq!(
                bounded.offers_null_compression(),
                compressions.contains(&Compression::Null)
            );
            for suite in crate::crypto::ring::ALL_CIPHER_SUITES {
                let expected = (suite.version().version == ProtocolVersion::TLSv1_3)
                    .then(|| ciphers.iter().position(|value| *value == suite.suite()))
                    .flatten();
                ::core::assert_eq!(bounded.first_suite_offer(suite.suite()), expected);
            }
        }
        for width in [1, 2, 3, 5, 17, body.len()] {
            let streamed = read_ring_client_hello(body, width, &server_order).unwrap();
            let ext = streamed.extensions();
            ::core::assert_eq!(streamed.prefix().random(), &legacy.random.0);
            ::core::assert_eq!(ext.versions, Some((false, true)));
            ::core::assert_eq!(ext.alpn, Some(Some(&b"h2"[..])));
            ::core::assert_eq!(
                ext.server_name
                    .as_ref()
                    .unwrap()
                    .session_dns_name()
                    .unwrap()
                    .as_ref()
                    .map(AsRef::<str>::as_ref),
                Some("localhost"),
            );
            let groups = ext.groups.as_ref().unwrap();
            let signatures = ext.signatures.as_ref().unwrap();
            let key_shares = ext.key_shares.as_ref().unwrap();
            for group in crate::crypto::ring::DEFAULT_KX_GROUPS {
                let name = group.name();
                let expected = full.named_groups.as_ref().unwrap().iter().position(|g| *g == name);
                ::core::assert_eq!(groups.first_offer(name), expected);
            }
            for scheme in crate::crypto::ring::sign::TLS13_SIGNING_SCHEMES {
                ::core::assert_eq!(
                    signatures.offered(scheme),
                    full.signature_schemes.as_ref().unwrap().contains(&scheme),
                );
            }
            for share in full.key_shares.as_ref().unwrap() {
                let value = match key_shares.share(share.group) {
                    RingClientHelloKeyShare::Bytes(bytes) => Some(bytes),
                    _ => None,
                };
                ::core::assert_eq!(value, Some(share.payload.0.as_slice()));
            }
        }
        for length in prefix_len..body.len() {
            let prefix = &body[..length];
            ::core::assert_eq!(
                read_ring_client_hello(prefix, 3, &server_order).err(),
                ClientHelloPayload::read_bytes(prefix).err(),
                "truncation at {length}",
            );
        }
        for length in 0..prefix_len {
            let expected = original_client_hello_prefix(&mut Reader::init(&body[..length])).err();
            ::core::assert!(expected.is_some());
            ::core::assert_eq!(
                bounded_client_hello_prefix(&body[..length], 1).err(),
                expected
            );
            ::core::assert_eq!(
                ClientHelloPayload::read_bytes(&body[..length]).err(),
                expected
            );
        }
    }

    #[cfg(feature = "ring")]
    #[test]
    fn client_hello_prefix_preserves_frame_errors_and_large_offer_sets() {
        let mut body = Vec::from([0x03, 0x03]);
        body.extend_from_slice(&[0x37; 32]);
        body.push(0);
        let legacy = body.clone();
        for (malformed, expected) in [
            (
                &[0, 0][..],
                InvalidMessage::IllegalEmptyList("CipherSuites"),
            ),
            (&[0, 3, 0x13, 0x02][..], InvalidMessage::MessageTooShort),
            (
                &[0, 3, 0x13, 0x02, 0xff][..],
                InvalidMessage::MissingData("CipherSuite"),
            ),
            (
                &[0, 2, 0x13, 0x02, 0][..],
                InvalidMessage::IllegalEmptyList("Compressions"),
            ),
            (
                &[0, 2, 0x13, 0x02, 2, 1][..],
                InvalidMessage::MessageTooShort,
            ),
        ] {
            let mut input = legacy.clone();
            input.extend_from_slice(malformed);
            ::core::assert_eq!(
                original_client_hello_prefix(&mut Reader::init(&input)).err(),
                Some(expected)
            );
            ::core::assert_eq!(bounded_client_hello_prefix(&input, 1).err(), Some(expected));
        }
        let mut overlong_session_id = legacy;
        overlong_session_id[CLIENT_HELLO_SESSION_ID_LEN_OFFSET] = 33;
        ::core::assert_eq!(
            bounded_client_hello_prefix(&overlong_session_id, 3).err(),
            Some(InvalidMessage::TrailingData("SessionID"))
        );

        body.extend_from_slice(&65_000u16.to_be_bytes());
        for offer in 0..32_496 {
            body.extend_from_slice(&[0xfe, (offer % 256) as u8]);
        }
        body.extend_from_slice(&[0x13, 0x02, 0x13, 0x01, 0x13, 0x02, 0xfe, 0xee]);
        body.push(255);
        body.extend_from_slice(&[0xff; 254]);
        body.push(0);
        body.extend_from_slice(&[0, 0]);
        let (fields, extensions) = bounded_client_hello_prefix(&body, 37).unwrap();
        ::core::assert!(fields.legacy_session_id().is_empty());
        ::core::assert_eq!(
            fields.first_suite_offer(CipherSuite::TLS13_AES_256_GCM_SHA384),
            Some(32_496)
        );
        ::core::assert_eq!(
            fields.first_suite_offer(CipherSuite::TLS13_AES_128_GCM_SHA256),
            Some(32_497)
        );
        ::core::assert_eq!(
            fields.first_suite_offer(CipherSuite::TLS13_CHACHA20_POLY1305_SHA256),
            None
        );
        ::core::assert_eq!(fields.compression_count(), 255);
        ::core::assert!(fields.offers_null_compression());
        ::core::assert_eq!(extensions, &[0, 0]);
    }

    #[test]
    fn test_ech_config_dupe_exts() {
        let unknown_ext = EchConfigExtension::Unknown(UnknownExtension {
            typ: ExtensionType::Unknown(0x42),
            payload: Payload::new(vec![0x42]),
        });
        let mut config = config_template();
        config
            .extensions
            .push(unknown_ext.clone());
        config.extensions.push(unknown_ext);

        assert!(config.has_duplicate_extension());
        assert!(!config.has_unknown_mandatory_extension());
    }

    #[test]
    fn test_ech_config_mandatory_exts() {
        let mandatory_unknown_ext = EchConfigExtension::Unknown(UnknownExtension {
            typ: ExtensionType::Unknown(0x42 | 0x8000), // Note: high bit set.
            payload: Payload::new(vec![0x42]),
        });
        let mut config = config_template();
        config
            .extensions
            .push(mandatory_unknown_ext);

        assert!(!config.has_duplicate_extension());
        assert!(config.has_unknown_mandatory_extension());
    }

    fn config_template() -> EchConfigContents {
        EchConfigContents {
            key_config: HpkeKeyConfig {
                config_id: 0,
                kem_id: HpkeKem::DHKEM_P256_HKDF_SHA256,
                public_key: PayloadU16::new(b"xxx".into()),
                symmetric_cipher_suites: vec![HpkeSymmetricCipherSuite {
                    kdf_id: HpkeKdf::HKDF_SHA256,
                    aead_id: HpkeAead::AES_128_GCM,
                }],
            },
            maximum_name_length: 0,
            public_name: DnsName::try_from("example.com").unwrap(),
            extensions: vec![],
        }
    }
}

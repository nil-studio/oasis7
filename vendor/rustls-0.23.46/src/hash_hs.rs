use alloc::boxed::Box;
use alloc::vec::Vec;
use core::mem;

use crate::crypto::hash;
use crate::enums::HandshakeType;
use crate::msgs::codec::Codec;
use crate::msgs::enums::HashAlgorithm;
use crate::msgs::handshake::HandshakeMessagePayload;
use crate::msgs::message::{Message, MessagePayload};

enum TranscriptContext {
    #[cfg(feature = "ring")]
    Ring(::ring::digest::Context),
    Provider(Box<dyn hash::Context>),
}

impl TranscriptContext {
    fn start(provider: &'static dyn hash::Hash) -> Self {
        #[cfg(feature = "ring")]
        if let Some(context) = crate::crypto::ring::inline_transcript_hash(provider) {
            return Self::Ring(context);
        }
        Self::Provider(provider.start())
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            #[cfg(feature = "ring")]
            Self::Ring(context) => context.update(bytes),
            Self::Provider(context) => context.update(bytes),
        }
    }

    fn finish(self) -> hash::Output {
        match self {
            #[cfg(feature = "ring")]
            Self::Ring(context) => hash::Output::new(context.finish().as_ref()),
            Self::Provider(context) => context.finish(),
        }
    }

    fn fork_finish(&self) -> hash::Output {
        match self {
            #[cfg(feature = "ring")]
            Self::Ring(context) => hash::Output::new(context.clone().finish().as_ref()),
            Self::Provider(context) => context.fork_finish(),
        }
    }

    fn fork(&self) -> Self {
        match self {
            #[cfg(feature = "ring")]
            Self::Ring(context) => Self::Ring(context.clone()),
            Self::Provider(context) => Self::Provider(context.fork()),
        }
    }
}

/// Early stage buffering of handshake payloads.
///
/// Before we know the hash algorithm to use to verify the handshake, we just buffer the messages.
/// During the handshake, we may restart the transcript due to a HelloRetryRequest, reverting
/// from the `HandshakeHash` to a `HandshakeHashBuffer` again.
#[derive(Clone)]
pub(crate) struct HandshakeHashBuffer {
    buffer: Vec<u8>,
    client_auth_enabled: bool,
}

impl HandshakeHashBuffer {
    pub(crate) fn new() -> Self {
        Self {
            buffer: Vec::new(),
            client_auth_enabled: false,
        }
    }

    /// We might be doing client auth, so need to keep a full
    /// log of the handshake.
    pub(crate) fn set_client_auth_enabled(&mut self) {
        self.client_auth_enabled = true;
    }

    /// Hash/buffer a handshake message.
    pub(crate) fn add_message(&mut self, m: &Message<'_>) {
        match &m.payload {
            MessagePayload::Handshake { encoded, .. } => self.add_raw(encoded.bytes()),
            MessagePayload::HandshakeFlight(payload) => self.add_raw(payload.bytes()),
            _ => {}
        };
    }

    /// Hash or buffer a byte slice.
    fn add_raw(&mut self, buf: &[u8]) {
        self.buffer.extend_from_slice(buf);
    }

    /// Get the hash value if we were to hash `extra` too.
    pub(crate) fn hash_given(
        &self,
        provider: &'static dyn hash::Hash,
        extra: &[u8],
    ) -> hash::Output {
        let mut ctx = TranscriptContext::start(provider);
        ctx.update(&self.buffer);
        ctx.update(extra);
        ctx.finish()
    }

    /// We now know what hash function the verify_data will use.
    pub(crate) fn start_hash(self, provider: &'static dyn hash::Hash) -> HandshakeHash {
        let mut ctx = TranscriptContext::start(provider);
        ctx.update(&self.buffer);
        HandshakeHash {
            provider,
            ctx,
            client_auth: match self.client_auth_enabled {
                true => Some(self.buffer),
                false => None,
            },
        }
    }
}

/// This deals with keeping a running hash of the handshake
/// payloads.  This is computed by buffering initially.  Once
/// we know what hash function we need to use we switch to
/// incremental hashing.
///
/// For client auth, we also need to buffer all the messages.
/// This is disabled in cases where client auth is not possible.
pub(crate) struct HandshakeHash {
    provider: &'static dyn hash::Hash,
    ctx: TranscriptContext,

    /// buffer for client-auth.
    client_auth: Option<Vec<u8>>,
}

impl HandshakeHash {
    /// We decided not to do client auth after all, so discard
    /// the transcript.
    pub(crate) fn abandon_client_auth(&mut self) {
        self.client_auth = None;
    }

    /// Hash/buffer a handshake message.
    pub(crate) fn add_message(&mut self, m: &Message<'_>) -> &mut Self {
        match &m.payload {
            MessagePayload::Handshake { encoded, .. } => self.add_raw(encoded.bytes()),
            MessagePayload::HandshakeFlight(payload) => self.add_raw(payload.bytes()),
            _ => self,
        }
    }

    /// Hash/buffer an encoded handshake message.
    pub(crate) fn add(&mut self, bytes: &[u8]) {
        self.add_raw(bytes);
    }

    /// Hash or buffer a byte slice.
    fn add_raw(&mut self, buf: &[u8]) -> &mut Self {
        self.ctx.update(buf);

        if let Some(buffer) = &mut self.client_auth {
            buffer.extend_from_slice(buf);
        }

        self
    }

    /// Get the hash value if we were to hash `extra` too,
    /// using hash function `hash`.
    pub(crate) fn hash_given(&self, extra: &[u8]) -> hash::Output {
        let mut ctx = self.ctx.fork();
        ctx.update(extra);
        ctx.finish()
    }

    pub(crate) fn into_hrr_buffer(self) -> HandshakeHashBuffer {
        let old_hash = self.ctx.finish();
        let old_handshake_hash_msg =
            HandshakeMessagePayload::build_handshake_hash(old_hash.as_ref());

        HandshakeHashBuffer {
            client_auth_enabled: self.client_auth.is_some(),
            buffer: old_handshake_hash_msg.get_encoding(),
        }
    }

    /// Take the current hash value, and encapsulate it in a
    /// 'handshake_hash' handshake message.  Start this hash
    /// again, with that message at the front.
    pub(crate) fn rollup_for_hrr(&mut self) {
        let ctx = &mut self.ctx;

        let old_ctx = mem::replace(ctx, TranscriptContext::start(self.provider));
        let old_hash = old_ctx.finish();
        let digest = old_hash.as_ref();
        let mut message = [0; 4 + hash::Output::MAX_LEN];
        message[0] = HandshakeType::MessageHash.into();
        // Hash outputs are at most 64 bytes, so only the low byte of the
        // three-byte handshake payload length is nonzero.
        message[3] = digest.len() as u8;
        let used = 4 + digest.len();
        message[4..used].copy_from_slice(digest);
        self.add_raw(&message[..used]);
    }

    /// Get the current hash value.
    pub(crate) fn current_hash(&self) -> hash::Output {
        self.ctx.fork_finish()
    }

    /// Takes this object's buffer containing all handshake messages
    /// so far.  This method only works once; it resets the buffer
    /// to empty.
    #[cfg(feature = "tls12")]
    pub(crate) fn take_handshake_buf(&mut self) -> Option<Vec<u8>> {
        self.client_auth.take()
    }

    /// The hashing algorithm
    pub(crate) fn algorithm(&self) -> HashAlgorithm {
        self.provider.algorithm()
    }
}

/// Live selected Ring context covering exactly one encoded ClientHello.
///
/// The base is either empty or the state's synthetic MessageHash plus HRR.
#[cfg(all(feature = "ring", feature = "std"))]
struct RingClientHelloDigest {
    transcript: HandshakeHash,
    remaining: usize,
}

#[cfg(all(feature = "ring", feature = "std"))]
impl RingClientHelloDigest {
    fn begin(base: &HandshakeHash, header: &[u8; 4]) -> Result<Option<Self>, crate::InvalidMessage> {
        let TranscriptContext::Ring(context) = &base.ctx else {
            return Ok(None);
        };
        if base.client_auth.is_some() {
            return Ok(None);
        }
        if HandshakeType::from(header[0]) != HandshakeType::ClientHello {
            return Err(crate::InvalidMessage::UnexpectedMessage("ClientHello"));
        }
        if header[1] != 0 {
            return Err(crate::InvalidMessage::HandshakePayloadTooLarge);
        }
        let mut transcript = HandshakeHash {
            provider: base.provider,
            ctx: TranscriptContext::Ring(context.clone()),
            client_auth: None,
        };
        transcript.add_raw(header);
        Ok(Some(Self {
            transcript,
            remaining: usize::from(u16::from_be_bytes([header[2], header[3]])),
        }))
    }

    fn push(&mut self, fragment: &[u8]) -> Result<(), crate::InvalidMessage> {
        self.remaining = self
            .remaining
            .checked_sub(fragment.len())
            .ok_or(crate::InvalidMessage::TrailingData("ClientHelloPayload"))?;
        self.transcript.add_raw(fragment);
        Ok(())
    }

    fn finish(self) -> Result<HandshakeHash, crate::InvalidMessage> {
        if self.remaining != 0 {
            return Err(crate::InvalidMessage::MessageTooShort);
        }
        Ok(self.transcript)
    }
}

#[cfg(all(feature = "ring", feature = "std"))]
pub(crate) struct RingClientHelloHashes {
    first: RingClientHelloDigest,
    second: Option<RingClientHelloDigest>,
}

#[cfg(all(feature = "ring", feature = "std"))]
impl RingClientHelloHashes {
    pub(crate) fn begin(
        retry: Option<&HandshakeHash>,
        header: &[u8; 4],
    ) -> Result<Self, crate::Error> {
        use crate::crypto::ring::hash::{SHA256, SHA384};

        let capture = |base: &HandshakeHash| {
            RingClientHelloDigest::begin(base, header)?.ok_or(crate::Error::HandshakeNotComplete)
        };
        if let Some(base) = retry {
            return Ok(Self {
                first: capture(base)?,
                second: None,
            });
        }
        let initial = |provider| HandshakeHashBuffer::new().start_hash(provider);
        Ok(Self {
            first: capture(&initial(&SHA256))?,
            second: Some(capture(&initial(&SHA384))?),
        })
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<(), crate::InvalidMessage> {
        self.first.push(bytes)?;
        if let Some(second) = &mut self.second {
            second.push(bytes)?;
        }
        Ok(())
    }

    pub(crate) fn finish(self, algorithm: HashAlgorithm) -> Result<HandshakeHash, crate::Error> {
        if self.first.transcript.algorithm() == algorithm {
            return Ok(self.first.finish()?);
        }
        if let Some(second) = self.second {
            if second.transcript.algorithm() == algorithm {
                return Ok(second.finish()?);
            }
        }
        Err(crate::PeerMisbehaved::HandshakeHashVariedAfterRetry.into())
    }
}

impl Clone for HandshakeHash {
    fn clone(&self) -> Self {
        Self {
            provider: self.provider,
            ctx: self.ctx.fork(),
            client_auth: self.client_auth.clone(),
        }
    }
}

#[cfg(all(test, feature = "ring"))]
#[test]
fn rolling_up_the_retry_transcript_matches_the_message_hash_codec() {
    use crate::crypto::hash::Hash;
    use crate::crypto::ring::hash::{SHA256, SHA384};

    for algorithm in [&SHA256, &SHA384] {
        let first_hello = b"first ClientHello";
        let old_hash = algorithm.hash(first_hello);
        let expected =
            HandshakeMessagePayload::build_handshake_hash(old_hash.as_ref()).get_encoding();

        let mut buffer = HandshakeHashBuffer::new();
        buffer.set_client_auth_enabled();
        let mut transcript = buffer.start_hash(algorithm);
        transcript.add(first_hello);
        transcript.rollup_for_hrr();

        ::core::assert_eq!(
            transcript.current_hash().as_ref(),
            algorithm.hash(&expected).as_ref()
        );
        let retained = transcript.client_auth.unwrap();
        ::core::assert_eq!(&retained[..first_hello.len()], first_hello);
        ::core::assert_eq!(&retained[first_hello.len()..], &expected);
    }
}

#[cfg(all(test, feature = "ring"))]
#[test]
fn inline_ring_transcripts_preserve_provider_identity_and_independent_forks() {
    use crate::crypto::hash::Hash;
    use crate::crypto::ring::hash::{SHA256, SHA384};

    struct CustomHash(u8);

    impl Hash for CustomHash {
        fn start(&self) -> Box<dyn hash::Context> {
            let mut context = SHA256.start();
            context.update(&[self.0]);
            context
        }

        fn hash(&self, bytes: &[u8]) -> hash::Output {
            let mut context = self.start();
            context.update(bytes);
            context.finish()
        }

        fn output_len(&self) -> usize {
            SHA256.output_len()
        }

        fn algorithm(&self) -> HashAlgorithm {
            SHA256.algorithm()
        }
    }

    for provider in [&SHA256, &SHA384] {
        let mut transcript = HandshakeHashBuffer::new().start_hash(provider);
        ::core::assert!(::core::matches!(transcript.ctx, TranscriptContext::Ring(_)));
        transcript.add(b"first");
        ::core::assert_eq!(
            transcript
                .hash_given(b"second")
                .as_ref(),
            provider.hash(b"firstsecond").as_ref()
        );
        ::core::assert_eq!(
            transcript.current_hash().as_ref(),
            provider.hash(b"first").as_ref()
        );
    }

    static CUSTOM: CustomHash = CustomHash(7);
    const PROMOTED_CUSTOM: &CustomHash = &CustomHash(8);
    for provider in [&CUSTOM, PROMOTED_CUSTOM] {
        let mut transcript = HandshakeHashBuffer::new().start_hash(provider);
        ::core::assert!(::core::matches!(transcript.ctx, TranscriptContext::Provider(_)));
        transcript.add(b"first");
        ::core::assert_eq!(
            transcript
                .hash_given(b"second")
                .as_ref(),
            provider.hash(b"firstsecond").as_ref()
        );
    }
}

#[cfg(test)]
#[macro_rules_attribute::apply(test_for_each_provider)]
mod tests {
    use super::provider::hash::SHA256;
    use super::*;
    use crate::crypto::hash::Hash;
    use crate::enums::ProtocolVersion;
    use crate::msgs::base::Payload;
    use crate::msgs::handshake::{HandshakeMessagePayload, HandshakePayload};

    #[test]
    fn hashes_correctly() {
        let mut hhb = HandshakeHashBuffer::new();
        hhb.add_raw(b"hello");
        assert_eq!(hhb.buffer.len(), 5);
        let mut hh = hhb.start_hash(&SHA256);
        assert!(hh.client_auth.is_none());
        hh.add_raw(b"world");
        let h = hh.current_hash();
        let h = h.as_ref();
        assert_eq!(h[0], 0x93);
        assert_eq!(h[1], 0x6a);
        assert_eq!(h[2], 0x18);
        assert_eq!(h[3], 0x5c);
    }

    #[test]
    fn hashes_message_types() {
        // handshake protocol encoding of 0x0e 00 00 00
        let server_hello_done_message = Message {
            version: ProtocolVersion::TLSv1_2,
            payload: MessagePayload::handshake(HandshakeMessagePayload(
                HandshakePayload::ServerHelloDone,
            )),
        };

        let app_data_ignored = Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::ApplicationData(Payload::Borrowed(b"hello")),
        };

        let end_of_early_data_flight = Message {
            version: ProtocolVersion::TLSv1_3,
            payload: MessagePayload::HandshakeFlight(Payload::Borrowed(b"\x05\x00\x00\x00")),
        };

        // buffered mode
        let mut hhb = HandshakeHashBuffer::new();
        hhb.add_message(&server_hello_done_message);
        hhb.add_message(&app_data_ignored);
        hhb.add_message(&end_of_early_data_flight);
        assert_eq!(
            hhb.start_hash(&SHA256)
                .current_hash()
                .as_ref(),
            SHA256
                .hash(b"\x0e\x00\x00\x00\x05\x00\x00\x00")
                .as_ref()
        );

        // non-buffered mode
        let mut hh = HandshakeHashBuffer::new().start_hash(&SHA256);
        hh.add_message(&server_hello_done_message);
        hh.add_message(&app_data_ignored);
        hh.add_message(&end_of_early_data_flight);
        assert_eq!(
            hh.current_hash().as_ref(),
            SHA256
                .hash(b"\x0e\x00\x00\x00\x05\x00\x00\x00")
                .as_ref()
        );
    }

    #[cfg(feature = "tls12")]
    #[test]
    fn buffers_correctly() {
        let mut hhb = HandshakeHashBuffer::new();
        hhb.set_client_auth_enabled();
        hhb.add_raw(b"hello");
        assert_eq!(hhb.buffer.len(), 5);
        let mut hh = hhb.start_hash(&SHA256);
        assert_eq!(
            hh.client_auth
                .as_ref()
                .map(|buf| buf.len()),
            Some(5)
        );
        hh.add_raw(b"world");
        assert_eq!(
            hh.client_auth
                .as_ref()
                .map(|buf| buf.len()),
            Some(10)
        );
        let h = hh.current_hash();
        let h = h.as_ref();
        assert_eq!(h[0], 0x93);
        assert_eq!(h[1], 0x6a);
        assert_eq!(h[2], 0x18);
        assert_eq!(h[3], 0x5c);
        let buf = hh.take_handshake_buf();
        assert_eq!(Some(b"helloworld".to_vec()), buf);
    }

    #[test]
    fn abandon() {
        let mut hhb = HandshakeHashBuffer::new();
        hhb.set_client_auth_enabled();
        hhb.add_raw(b"hello");
        assert_eq!(hhb.buffer.len(), 5);
        let mut hh = hhb.start_hash(&SHA256);
        assert_eq!(
            hh.client_auth
                .as_ref()
                .map(|buf| buf.len()),
            Some(5)
        );
        hh.abandon_client_auth();
        assert_eq!(hh.client_auth, None);
        hh.add_raw(b"world");
        assert_eq!(hh.client_auth, None);
        let h = hh.current_hash();
        let h = h.as_ref();
        assert_eq!(h[0], 0x93);
        assert_eq!(h[1], 0x6a);
        assert_eq!(h[2], 0x18);
        assert_eq!(h[3], 0x5c);
    }

    #[test]
    fn clones_correctly() {
        let mut hhb = HandshakeHashBuffer::new();
        hhb.set_client_auth_enabled();
        hhb.add_raw(b"hello");
        assert_eq!(hhb.buffer.len(), 5);

        // Cloning the HHB should result in the same buffer and client auth state.
        let mut hhb_prime = hhb.clone();
        assert_eq!(hhb_prime.buffer, hhb.buffer);
        assert!(hhb_prime.client_auth_enabled);

        // Updating the HHB clone shouldn't affect the original.
        hhb_prime.add_raw(b"world");
        assert_eq!(hhb_prime.buffer.len(), 10);
        assert_ne!(hhb.buffer, hhb_prime.buffer);

        let hh = hhb.start_hash(&SHA256);
        let hh_hash = hh.current_hash();
        let hh_hash = hh_hash.as_ref();

        // Cloning the HH should result in the same current hash.
        let mut hh_prime = hh.clone();
        let hh_prime_hash = hh_prime.current_hash();
        let hh_prime_hash = hh_prime_hash.as_ref();
        assert_eq!(hh_hash, hh_prime_hash);

        // Updating the HH clone shouldn't affect the original.
        hh_prime.add_raw(b"goodbye");
        assert_eq!(hh.current_hash().as_ref(), hh_hash);
        assert_ne!(hh_prime.current_hash().as_ref(), hh_hash);
    }
}

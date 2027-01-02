use alloc::boxed::Box;

use super::ring_like::hkdf::KeyType;
use super::ring_like::{aead, hkdf, hmac};
use crate::crypto;
use crate::crypto::cipher::{
    make_tls13_aad, AeadKey, InboundOpaqueMessage, Iv, MessageDecrypter, MessageEncrypter, Nonce,
    Tls13AeadAlgorithm, UnsupportedOperationError,
};
use crate::crypto::tls13::{Hkdf, HkdfExpander, OkmBlock, OutputLengthError};
use crate::enums::{CipherSuite, ContentType, ProtocolVersion};
use crate::error::Error;
use crate::msgs::message::{
    InboundPlainMessage, OutboundOpaqueMessage, OutboundPlainMessage, PrefixedPayload, HEADER_SIZE,
};
use crate::suites::{CipherSuiteCommon, ConnectionTrafficSecrets, SupportedCipherSuite};
use crate::tls13::Tls13CipherSuite;

/// The TLS1.3 ciphersuite TLS_CHACHA20_POLY1305_SHA256
pub static TLS13_CHACHA20_POLY1305_SHA256: SupportedCipherSuite =
    SupportedCipherSuite::Tls13(TLS13_CHACHA20_POLY1305_SHA256_INTERNAL);

pub(crate) static TLS13_CHACHA20_POLY1305_SHA256_INTERNAL: &Tls13CipherSuite = &Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
        hash_provider: &super::hash::SHA256,
        // ref: <https://www.ietf.org/archive/id/draft-irtf-cfrg-aead-limits-08.html#section-5.2.1>
        confidentiality_limit: u64::MAX,
    },
    hkdf_provider: &RingHkdf(hkdf::HKDF_SHA256, hmac::HMAC_SHA256),
    aead_alg: &Chacha20Poly1305Aead(AeadAlgorithm(&aead::CHACHA20_POLY1305)),
    quic: Some(&super::quic::KeyBuilder {
        packet_alg: &aead::CHACHA20_POLY1305,
        header_alg: &aead::quic::CHACHA20,
        // ref: <https://datatracker.ietf.org/doc/html/rfc9001#section-6.6>
        confidentiality_limit: u64::MAX,
        // ref: <https://datatracker.ietf.org/doc/html/rfc9001#section-6.6>
        integrity_limit: 1 << 36,
    }),
};

/// The TLS1.3 ciphersuite TLS_AES_256_GCM_SHA384
pub static TLS13_AES_256_GCM_SHA384: SupportedCipherSuite =
    SupportedCipherSuite::Tls13(&Tls13CipherSuite {
        common: CipherSuiteCommon {
            suite: CipherSuite::TLS13_AES_256_GCM_SHA384,
            hash_provider: &super::hash::SHA384,
            confidentiality_limit: 1 << 24,
        },
        hkdf_provider: &RingHkdf(hkdf::HKDF_SHA384, hmac::HMAC_SHA384),
        aead_alg: &Aes256GcmAead(AeadAlgorithm(&aead::AES_256_GCM)),
        quic: Some(&super::quic::KeyBuilder {
            packet_alg: &aead::AES_256_GCM,
            header_alg: &aead::quic::AES_256,
            // ref: <https://datatracker.ietf.org/doc/html/rfc9001#section-b.1.1>
            confidentiality_limit: 1 << 23,
            // ref: <https://datatracker.ietf.org/doc/html/rfc9001#section-b.1.2>
            integrity_limit: 1 << 52,
        }),
    });

/// The TLS1.3 ciphersuite TLS_AES_128_GCM_SHA256
pub static TLS13_AES_128_GCM_SHA256: SupportedCipherSuite =
    SupportedCipherSuite::Tls13(TLS13_AES_128_GCM_SHA256_INTERNAL);

pub(crate) static TLS13_AES_128_GCM_SHA256_INTERNAL: &Tls13CipherSuite = &Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_128_GCM_SHA256,
        hash_provider: &super::hash::SHA256,
        confidentiality_limit: 1 << 24,
    },
    hkdf_provider: &RingHkdf(hkdf::HKDF_SHA256, hmac::HMAC_SHA256),
    aead_alg: &Aes128GcmAead(AeadAlgorithm(&aead::AES_128_GCM)),
    quic: Some(&super::quic::KeyBuilder {
        packet_alg: &aead::AES_128_GCM,
        header_alg: &aead::quic::AES_128,
        // ref: <https://datatracker.ietf.org/doc/html/rfc9001#section-b.1.1>
        confidentiality_limit: 1 << 23,
        // ref: <https://datatracker.ietf.org/doc/html/rfc9001#section-b.1.2>
        integrity_limit: 1 << 52,
    }),
};

struct Chacha20Poly1305Aead(AeadAlgorithm);

impl Tls13AeadAlgorithm for Chacha20Poly1305Aead {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        self.0.encrypter(key, iv)
    }

    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        self.0.decrypter(key, iv)
    }

    fn key_len(&self) -> usize {
        self.0.key_len()
    }

    fn extract_keys(
        &self,
        key: AeadKey,
        iv: Iv,
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(ConnectionTrafficSecrets::Chacha20Poly1305 { key, iv })
    }

    fn fips(&self) -> bool {
        false // chacha20poly1305 not FIPS approved
    }
}

struct Aes256GcmAead(AeadAlgorithm);

impl Tls13AeadAlgorithm for Aes256GcmAead {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        self.0.encrypter(key, iv)
    }

    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        self.0.decrypter(key, iv)
    }

    fn key_len(&self) -> usize {
        self.0.key_len()
    }

    fn extract_keys(
        &self,
        key: AeadKey,
        iv: Iv,
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(ConnectionTrafficSecrets::Aes256Gcm { key, iv })
    }

    fn fips(&self) -> bool {
        super::fips()
    }
}

struct Aes128GcmAead(AeadAlgorithm);

impl Tls13AeadAlgorithm for Aes128GcmAead {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        self.0.encrypter(key, iv)
    }

    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        self.0.decrypter(key, iv)
    }

    fn key_len(&self) -> usize {
        self.0.key_len()
    }

    fn extract_keys(
        &self,
        key: AeadKey,
        iv: Iv,
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(ConnectionTrafficSecrets::Aes128Gcm { key, iv })
    }

    fn fips(&self) -> bool {
        super::fips()
    }
}

// common encrypter/decrypter/key_len items for above Tls13AeadAlgorithm impls
struct AeadAlgorithm(&'static aead::Algorithm);

impl AeadAlgorithm {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        Box::new(self.encrypter_value(key, iv))
    }

    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        Box::new(self.decrypter_value(key, iv))
    }

    fn encrypter_value(&self, key: AeadKey, iv: Iv) -> Tls13MessageEncrypter {
        Tls13MessageEncrypter {
            enc_key: aead::LessSafeKey::new(aead::UnboundKey::new(self.0, key.as_ref()).unwrap()),
            iv,
        }
    }

    fn decrypter_value(&self, key: AeadKey, iv: Iv) -> Tls13MessageDecrypter {
        Tls13MessageDecrypter {
            dec_key: aead::LessSafeKey::new(aead::UnboundKey::new(self.0, key.as_ref()).unwrap()),
            iv,
        }
    }

    fn key_len(&self) -> usize {
        self.0.key_len()
    }
}

pub(crate) struct Tls13MessageEncrypter {
    enc_key: aead::LessSafeKey,
    iv: Iv,
}

pub(crate) struct Tls13MessageDecrypter {
    dec_key: aead::LessSafeKey,
    iv: Iv,
}

#[cfg(all(feature = "ring", feature = "std"))]
fn native_algorithm(suite: CipherSuite) -> AeadAlgorithm {
    let algorithm = match suite {
        CipherSuite::TLS13_AES_128_GCM_SHA256 => Some(&aead::AES_128_GCM),
        CipherSuite::TLS13_AES_256_GCM_SHA384 => Some(&aead::AES_256_GCM),
        CipherSuite::TLS13_CHACHA20_POLY1305_SHA256 => Some(&aead::CHACHA20_POLY1305),
        _ => None,
    };
    AeadAlgorithm(algorithm.expect("sealed Ring TLS 1.3 cipher suite"))
}

#[cfg(all(feature = "ring", feature = "std"))]
pub(crate) fn native_encrypter(suite: CipherSuite, key: AeadKey, iv: Iv) -> Tls13MessageEncrypter {
    native_algorithm(suite).encrypter_value(key, iv)
}

#[cfg(all(feature = "ring", feature = "std"))]
pub(crate) fn native_decrypter(suite: CipherSuite, key: AeadKey, iv: Iv) -> Tls13MessageDecrypter {
    native_algorithm(suite).decrypter_value(key, iv)
}

impl MessageEncrypter for Tls13MessageEncrypter {
    fn encrypt(
        &mut self,
        msg: OutboundPlainMessage<'_>,
        seq: u64,
    ) -> Result<OutboundOpaqueMessage, Error> {
        let total_len = self.encrypted_payload_len(msg.payload.len());
        let mut payload = PrefixedPayload::with_capacity(total_len);

        let nonce = aead::Nonce::assume_unique_for_key(Nonce::new(&self.iv, seq).0);
        let aad = aead::Aad::from(make_tls13_aad(total_len));
        payload.extend_from_chunks(&msg.payload);
        payload.extend_from_slice(&msg.typ.to_array());

        self.enc_key
            .seal_in_place_append_tag(nonce, aad, &mut payload)
            .map_err(|_| Error::EncryptError)?;

        Ok(OutboundOpaqueMessage::new(
            ContentType::ApplicationData,
            // Note: all TLS 1.3 application data records use TLSv1_2 (0x0303) as the legacy record
            // protocol version, see https://www.rfc-editor.org/rfc/rfc8446#section-5.1
            ProtocolVersion::TLSv1_2,
            payload,
        ))
    }

    fn encrypt_to(
        &mut self,
        msg: OutboundPlainMessage<'_>,
        seq: u64,
        output: &mut [u8],
    ) -> Result<usize, Error> {
        let plain_len = crypto::cipher::checked_plaintext_len(&msg)?;
        let record_len = HEADER_SIZE + self.encrypted_payload_len(plain_len);
        let record = output.get_mut(..record_len).ok_or(Error::EncryptError)?;
        msg.payload
            .copy_to_slice(&mut record[HEADER_SIZE..HEADER_SIZE + plain_len]);
        self.seal_record(msg.typ, plain_len, seq, record)
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    fn encrypt_in_place(
        &mut self,
        typ: ContentType,
        plain_len: usize,
        seq: u64,
        record: &mut [u8],
    ) -> Result<usize, Error> {
        if plain_len > crate::msgs::fragmenter::MAX_FRAGMENT_LEN {
            return Err(Error::EncryptError);
        }
        self.seal_record(typ, plain_len, seq, record)
    }

    fn encrypted_payload_len(&self, payload_len: usize) -> usize {
        payload_len + 1 + self.enc_key.algorithm().tag_len()
    }
}

impl Tls13MessageEncrypter {
    fn seal_record(
        &self,
        typ: ContentType,
        plain_len: usize,
        seq: u64,
        output: &mut [u8],
    ) -> Result<usize, Error> {
        let encrypted_len = self.encrypted_payload_len(plain_len);
        let record_len = HEADER_SIZE + encrypted_len;
        let record = output.get_mut(..record_len).ok_or(Error::EncryptError)?;
        let (header, encrypted) = record.split_at_mut(HEADER_SIZE);
        let (message, tag) = encrypted.split_at_mut(plain_len + 1);
        message[plain_len] = typ.into();

        let record_header = make_tls13_aad(encrypted_len);
        let nonce = aead::Nonce::assume_unique_for_key(Nonce::new(&self.iv, seq).0);
        let auth_tag = self
            .enc_key
            .seal_in_place_separate_tag(nonce, aead::Aad::from(record_header), message)
            .map_err(|_| {
                message.fill(0);
                Error::EncryptError
            })?;
        tag.copy_from_slice(auth_tag.as_ref());
        header.copy_from_slice(&record_header);
        Ok(record_len)
    }
}

impl MessageDecrypter for Tls13MessageDecrypter {
    fn decrypt<'a>(
        &mut self,
        mut msg: InboundOpaqueMessage<'a>,
        seq: u64,
    ) -> Result<InboundPlainMessage<'a>, Error> {
        let payload = &mut msg.payload;
        if payload.len() < self.dec_key.algorithm().tag_len() {
            return Err(Error::DecryptError);
        }

        let nonce = aead::Nonce::assume_unique_for_key(Nonce::new(&self.iv, seq).0);
        let aad = aead::Aad::from(make_tls13_aad(payload.len()));
        let plain_len = self
            .dec_key
            .open_in_place(nonce, aad, payload)
            .map_err(|_| Error::DecryptError)?
            .len();

        payload.truncate(plain_len);
        msg.into_tls13_unpadded_message()
    }
}

struct RingHkdf(hkdf::Algorithm, hmac::Algorithm);

impl Hkdf for RingHkdf {
    fn extract_from_zero_ikm(&self, salt: Option<&[u8]>) -> Box<dyn HkdfExpander> {
        let zeroes = [0u8; OkmBlock::MAX_LEN];
        let salt = match salt {
            Some(salt) => salt,
            None => &zeroes[..self.0.len()],
        };
        Box::new(RingHkdfExpander {
            alg: self.0,
            prk: hkdf::Salt::new(self.0, salt).extract(&zeroes[..self.0.len()]),
        })
    }

    fn extract_from_secret(&self, salt: Option<&[u8]>, secret: &[u8]) -> Box<dyn HkdfExpander> {
        let zeroes = [0u8; OkmBlock::MAX_LEN];
        let salt = match salt {
            Some(salt) => salt,
            None => &zeroes[..self.0.len()],
        };
        Box::new(RingHkdfExpander {
            alg: self.0,
            prk: hkdf::Salt::new(self.0, salt).extract(secret),
        })
    }

    fn expander_for_okm(&self, okm: &OkmBlock) -> Box<dyn HkdfExpander> {
        Box::new(RingHkdfExpander {
            alg: self.0,
            prk: hkdf::Prk::new_less_safe(self.0, okm.as_ref()),
        })
    }

    fn hmac_sign(&self, key: &OkmBlock, message: &[u8]) -> crypto::hmac::Tag {
        crypto::hmac::Tag::new(hmac::sign(&hmac::Key::new(self.1, key.as_ref()), message).as_ref())
    }

    fn fips(&self) -> bool {
        super::fips()
    }
}

struct RingHkdfExpander {
    alg: hkdf::Algorithm,
    prk: hkdf::Prk,
}

impl HkdfExpander for RingHkdfExpander {
    fn expand_slice(&self, info: &[&[u8]], output: &mut [u8]) -> Result<(), OutputLengthError> {
        self.prk
            .expand(info, Len(output.len()))
            .and_then(|okm| okm.fill(output))
            .map_err(|_| OutputLengthError)
    }

    fn expand_block(&self, info: &[&[u8]]) -> OkmBlock {
        let mut buf = [0u8; OkmBlock::MAX_LEN];
        let output = &mut buf[..self.hash_len()];
        self.prk
            .expand(info, Len(output.len()))
            .and_then(|okm| okm.fill(output))
            .unwrap();
        OkmBlock::new(output)
    }

    fn hash_len(&self) -> usize {
        self.alg.len()
    }
}

struct Len(usize);

impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

#[test]
fn direct_tls13_record_matches_owned_encoding() {
    use crate::msgs::message::OutboundChunks;

    let fragments: &[&[u8]] = &[b"alpha", b"", b"beta", b"gamma"];
    let (_, fragments) = OutboundChunks::new(fragments).split_at(2);
    let (fragments, _) = fragments.split_at(9);
    ::core::assert_eq!(fragments.to_vec(), b"phabetaga");
    let message = || OutboundPlainMessage {
        typ: ContentType::ApplicationData,
        version: ProtocolVersion::TLSv1_2,
        payload: fragments.clone(),
    };

    for algorithm in [
        &aead::AES_128_GCM,
        &aead::AES_256_GCM,
        &aead::CHACHA20_POLY1305,
    ] {
        let key = [0x86; 32];
        let make_encrypter = || Tls13MessageEncrypter {
            enc_key: aead::LessSafeKey::new(
                aead::UnboundKey::new(algorithm, &key[..algorithm.key_len()]).unwrap(),
            ),
            iv: Iv::default(),
        };
        let mut encrypter = make_encrypter();
        let expected = make_encrypter().encrypt(message(), 5).unwrap().encode();
        let mut output = [0xdc; 64];
        let length = expected.len();
        for payload in [
            OutboundChunks::Multiple {
                chunks: &[b"x"],
                start: 0,
                end: 2,
            },
            OutboundChunks::Multiple {
                chunks: &[b"x"],
                start: 2,
                end: 2,
            },
            OutboundChunks::Multiple {
                chunks: &[b"x"],
                start: 1,
                end: 0,
            },
            OutboundChunks::Multiple {
                chunks: &[b"x"],
                start: usize::MAX - 1,
                end: usize::MAX,
            },
        ] {
            ::core::assert_eq!(
                encrypter.encrypt_to(
                    OutboundPlainMessage {
                        payload,
                        ..message()
                    },
                    5,
                    &mut output
                ),
                Err(Error::EncryptError),
            );
            ::core::assert_eq!(output, [0xdc; 64]);
        }
        // Capacity is deliberately sufficient, so the plaintext limit alone
        // must reject this call before touching the destination.
        let too_long = [0_u8; crate::msgs::fragmenter::MAX_FRAGMENT_LEN + 1];
        let mut large_destination = [0xdc; crate::msgs::fragmenter::MAX_FRAGMENT_LEN + 32];
        let oversized = OutboundPlainMessage {
            payload: OutboundChunks::Single(&too_long),
            ..message()
        };
        ::core::assert_eq!(
            encrypter.encrypt_to(oversized, 5, &mut large_destination),
            Err(Error::EncryptError),
        );
        ::core::assert!(large_destination.iter().all(|&byte| byte == 0xdc));
        ::core::assert_eq!(
            encrypter.encrypt_to(message(), 5, &mut output[..length - 1]),
            Err(Error::EncryptError),
        );
        ::core::assert_eq!(output, [0xdc; 64]);
        ::core::assert_eq!(encrypter.encrypt_to(message(), 5, &mut output), Ok(length));
        ::core::assert_eq!(&output[..length], expected);
        ::core::assert!(output[length..].iter().all(|&byte| byte == 0xdc));

        #[cfg(feature = "std")]
        {
            let mut staged = [0xdc; 64];
            let plain_len = fragments.len();
            fragments.copy_to_slice(&mut staged[HEADER_SIZE..HEADER_SIZE + plain_len]);
            let untouched = staged;
            ::core::assert_eq!(
                encrypter.encrypt_in_place(
                    ContentType::ApplicationData,
                    plain_len,
                    5,
                    &mut staged[..length - 1],
                ),
                Err(Error::EncryptError),
            );
            ::core::assert_eq!(staged, untouched);
            ::core::assert_eq!(
                encrypter.encrypt_in_place(ContentType::ApplicationData, plain_len, 5, &mut staged),
                Ok(length),
            );
            ::core::assert_eq!(&staged[..length], &expected[..]);
        }
    }
}

//! Authenticated provisional download metadata, never a completion receipt.
use crate::{
    orthogonal_control::blob_read_path,
    orthogonal_response::DecimalU64,
    world_service::{
        SignedServiceResponse, WorldIdentity, private_goal::verify_owner_signature_strict,
        request_digest, sign_service_response, sign_service_response_with_key,
    },
};
use ed25519_dalek::SigningKey;
use oasis7_proto::orthogonal_intent::world_wire_id;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, io, ops::DerefMut};

pub const MAX_METADATA_BYTES: usize = 4096;
type Result<T> = std::result::Result<T, String>;
fn closed_world<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<WorldIdentity, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Identity {
        world_id: String,
        genesis_digest: String,
    }
    let value = Identity::deserialize(input)?;
    Ok(WorldIdentity {
        world_id: value.world_id,
        genesis_digest: value.genesis_digest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_preserves_strict_trust_raw_binding_and_closed_wire_shape() {
        let world = WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        };
        let secret = hex::encode([7; 32]);
        let key = hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes());
        let other = hex::encode(SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes());
        let new = |key: &str, raw: &[u8]| ExpectedReadMetadata::new(&world, key, raw, [1; 32], 32);
        let make = || new(&key, b"original").unwrap();
        let expected = make();
        let signed = expected.sign(u64::MAX, &secret).unwrap();
        let typed = SigningKey::from_bytes(&[7; 32]);
        assert_eq!(expected.sign_with_key(u64::MAX, &typed).unwrap(), signed);
        let paid = expected
            .sign_with_backing(u64::MAX, &typed, |length| {
                assert_eq!(length, signed.len());
                Ok(vec![0; length])
            })
            .unwrap();
        assert_eq!(paid, signed);
        assert!(
            expected
                .sign_with_backing(u64::MAX, &typed, |length| { Ok(vec![0; length - 1]) })
                .is_err()
        );
        assert!(
            expected
                .sign_with_key(1, &SigningKey::from_bytes(&[8; 32]))
                .is_err()
        );
        assert_eq!(
            expected.verify(&signed).unwrap().current_tick.get(),
            u64::MAX
        );
        for field in 0..5 {
            let mut different = make();
            match field {
                0 => different.world.world_id.push('x'),
                1 => different.world.genesis_digest.push('x'),
                2 => different.key = other.clone(),
                3 => different.cid = [2; 32],
                _ => different.length += 1,
            }
            assert!(different.verify(&signed).is_err(), "binding {field}");
        }
        assert!(new(&key, b"original ").unwrap().verify(&signed).is_err());
        assert!(expected.sign(1, &hex::encode([8; 32])).is_err());
        let mut weak = [0; 32];
        weak[0] = 1;
        assert!(new(&hex::encode(weak), b"original").is_err());
        assert!(new(&key, b"").is_err());
        assert!(new(&key, &vec![0; 4097]).is_err());
        assert!(
            expected
                .verify(&vec![b' '; MAX_METADATA_BYTES + 1])
                .is_err()
        );
        let original: serde_json::Value = serde_json::from_slice(&signed).unwrap();
        for field in 0..3 {
            let mut wire = original.clone();
            match field {
                0 => wire["extra"] = true.into(),
                1 => wire["payload"]["world"]["extra"] = true.into(),
                _ => wire["payload"]["current_tick"] = "0".into(),
            }
            assert!(
                expected
                    .verify(&serde_json::to_vec(&wire).unwrap())
                    .is_err(),
                "closed/tampered wire {field}"
            );
        }
    }

    #[test]
    fn server_digest_signs_the_exact_raw_request_binding() {
        let world = WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        };
        let secret = hex::encode([7; 32]);
        let key = hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes());
        let raw = br#"{ "request": 1 }"#;
        let equivalent = br#"{"request":1}   "#;
        assert_eq!(equivalent.len(), raw.len());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(raw).unwrap(),
            serde_json::from_slice::<serde_json::Value>(equivalent).unwrap(),
        );
        let client = ExpectedReadMetadata::new(&world, &key, raw, [1; 32], 32).unwrap();
        let from_digest = |raw_len, digest| {
            ExpectedReadMetadata::from_raw_digest(&world, &key, raw_len, digest, [1; 32], 32)
        };
        let mut hash = blake3::Hasher::new();
        for chunk in raw.chunks(3) {
            hash.update(chunk);
        }
        let digest = *hash.finalize().as_bytes();
        let server = from_digest(raw.len(), digest).unwrap();
        let signed = server.sign(12, &secret).unwrap();
        assert_eq!(signed, client.sign(12, &secret).unwrap());
        assert_eq!(
            server.verify(&signed).unwrap(),
            client.verify(&signed).unwrap()
        );
        let wrong = from_digest(raw.len(), *blake3::hash(equivalent).as_bytes()).unwrap();
        assert!(client.verify(&wrong.sign(12, &secret).unwrap()).is_err());
        assert!(from_digest(0, digest).is_err());
        assert!(from_digest(4097, digest).is_err());
    }

    #[test]
    fn native_move_and_borrow_preserve_the_original_signed_wire() {
        #[derive(Serialize)]
        #[serde(rename = "ReadMetadata")]
        struct OriginalOwned {
            schema_revision: u32,
            world: WorldIdentity,
            world_wire_id: [u8; 16],
            service_public_key: String,
            current_tick: DecimalU64,
            cid: [u8; 32],
            byte_len: u32,
        }

        let world = WorldIdentity {
            world_id: "世界 \"north\" \\ tab\t".into(),
            genesis_digest: "g".repeat(512),
        };
        let world_address = world.world_id.as_ptr();
        let key = SigningKey::from_bytes(&[31; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let cid = [0xff; 32];
        let raw = b"\n{\"body\": 1}";
        let owned = OriginalOwned {
            schema_revision: 1,
            world_wire_id: world_wire_id(&world.world_id, &world.genesis_digest),
            world: world.clone(),
            service_public_key: public.clone(),
            current_tick: u64::MAX.into(),
            cid,
            byte_len: 17,
        };
        let expected = ExpectedReadMetadata::from_owned_raw_digest(
            world,
            &public,
            raw.len(),
            *blake3::hash(raw).as_bytes(),
            cid,
            17,
        )
        .unwrap();
        assert_eq!(expected.world.world_id.as_ptr(), world_address);
        assert!(std::ptr::eq(
            expected.payload(u64::MAX).world,
            &expected.world
        ));
        let original =
            sign_service_response_with_key(&expected.path, expected.digest.clone(), owned, &key)
                .unwrap();
        let original = serde_json::to_vec(&original).unwrap();
        let borrowed = expected
            .sign_with_backing(u64::MAX, &key, |size| Ok(vec![0; size]))
            .unwrap();
        assert_eq!(borrowed, original);
        let checked = expected.verify(&borrowed).unwrap();
        assert_eq!(checked.world, expected.world);
        assert_eq!(checked.current_tick.get(), u64::MAX);
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadMetadata {
    pub schema_revision: u32,
    #[serde(deserialize_with = "closed_world")]
    pub world: WorldIdentity,
    pub world_wire_id: [u8; 16],
    pub service_public_key: String,
    pub current_tick: DecimalU64,
    pub cid: [u8; 32],
    pub byte_len: u32,
}

#[derive(Serialize)]
#[serde(rename = "ReadMetadata")]
struct ReadMetadataRef<'a> {
    schema_revision: u32,
    world: &'a WorldIdentity,
    world_wire_id: [u8; 16],
    service_public_key: &'a str,
    current_tick: DecimalU64,
    cid: [u8; 32],
    byte_len: u32,
}

impl Serialize for ReadMetadata {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        ReadMetadataRef {
            schema_revision: self.schema_revision,
            world: &self.world,
            world_wire_id: self.world_wire_id,
            service_public_key: &self.service_public_key,
            current_tick: self.current_tick,
            cid: self.cid,
            byte_len: self.byte_len,
        }
        .serialize(serializer)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireMetadata {
    request_digest: String,
    payload: ReadMetadata,
    signature_hex: String,
}
/// Configured trust and exact sent bytes are captured before a response arrives.
pub struct ExpectedReadMetadata {
    world: WorldIdentity,
    key: String,
    path: String,
    digest: String,
    cid: [u8; 32],
    length: u32,
}
impl ExpectedReadMetadata {
    pub fn new(
        world: &WorldIdentity,
        key: &str,
        raw: &[u8],
        cid: [u8; 32],
        length: u32,
    ) -> Result<Self> {
        Self::bind_raw_request(Cow::Borrowed(world), key, raw.len(), cid, length, || {
            *blake3::hash(raw).as_bytes()
        })
    }

    /// Build the server's reply binding from a streamed BLAKE3 digest.
    /// The digest and length cover the exact raw authorized request bytes.
    pub fn from_raw_digest(
        world: &WorldIdentity,
        key: &str,
        raw_len: usize,
        raw_digest: [u8; 32],
        cid: [u8; 32],
        length: u32,
    ) -> Result<Self> {
        Self::bind_raw_request(Cow::Borrowed(world), key, raw_len, cid, length, || {
            raw_digest
        })
    }

    /// Retain a current World identity snapshot that the server already owns.
    /// The digest and length cover the exact raw authorized request bytes.
    pub fn from_owned_raw_digest(
        world: WorldIdentity,
        key: &str,
        raw_len: usize,
        raw_digest: [u8; 32],
        cid: [u8; 32],
        length: u32,
    ) -> Result<Self> {
        Self::bind_raw_request(Cow::Owned(world), key, raw_len, cid, length, || raw_digest)
    }

    fn bind_raw_request(
        world: Cow<'_, WorldIdentity>,
        key: &str,
        raw_len: usize,
        cid: [u8; 32],
        length: u32,
        raw_digest: impl FnOnce() -> [u8; 32],
    ) -> Result<Self> {
        if key.len() != 64
            || !(1..=4096).contains(&raw_len)
            || world.world_id.len() > 512
            || world.genesis_digest.len() > 512
            || length == 0
        {
            return Err("download metadata binding bounds".into());
        }
        world.validate().map_err(|e| e.to_string())?;
        let public: [u8; 32] = hex::decode(key)
            .map_err(|_| "service key")?
            .try_into()
            .map_err(|_| "service key")?;
        let verifying =
            ed25519_dalek::VerifyingKey::from_bytes(&public).map_err(|_| "service key")?;
        if hex::encode(public) != key || verifying.is_weak() {
            return Err("download metadata binding bounds".into());
        }
        let path = blob_read_path(&cid);
        let digest = request_digest(&path, &("oasis7.blob-http.v1", &raw_digest()))?;
        Ok(Self {
            world: world.into_owned(),
            key: key.to_owned(),
            path,
            digest,
            cid,
            length,
        })
    }
    fn check(&self, value: &ReadMetadata) -> Result<()> {
        if value.schema_revision != 1
            || value.world != self.world
            || value.service_public_key != self.key
            || value.world_wire_id
                != world_wire_id(&self.world.world_id, &self.world.genesis_digest)
            || value.cid != self.cid
            || value.byte_len != self.length
        {
            return Err("download metadata identity differs".into());
        }
        Ok(())
    }
    pub fn sign(&self, tick: u64, secret: &str) -> Result<Vec<u8>> {
        let signed =
            sign_service_response(&self.path, self.digest.clone(), self.payload(tick), secret)?;
        self.serialize_and_verify(&signed)
    }

    /// Sign the same read metadata with the server's existing Ed25519 key.
    pub fn sign_with_key(&self, tick: u64, key: &SigningKey) -> Result<Vec<u8>> {
        self.serialize_and_verify(&self.sign_payload(tick, key)?)
    }

    /// Write the verified signed metadata to caller-owned initialized backing.
    /// The callback receives its exact serialized byte length.
    pub fn sign_with_backing<B: DerefMut<Target = [u8]>>(
        &self,
        tick: u64,
        key: &SigningKey,
        allocate: impl FnOnce(usize) -> Result<B>,
    ) -> Result<B> {
        let signed = self.sign_payload(tick, key)?;
        let mut count = MetadataLength(0);
        serde_json::to_writer(&mut count, &signed).map_err(|_| "download metadata size")?;
        let mut backing = allocate(count.0)?;
        if backing.len() != count.0 {
            return Err("download metadata backing length".into());
        }
        let mut remaining = &mut *backing;
        serde_json::to_writer(&mut remaining, &signed).map_err(|e| e.to_string())?;
        if !remaining.is_empty() {
            return Err("download metadata length changed".into());
        }
        drop(signed);
        self.verify(&backing)?;
        Ok(backing)
    }

    fn sign_payload(
        &self,
        tick: u64,
        key: &SigningKey,
    ) -> Result<SignedServiceResponse<ReadMetadataRef<'_>>> {
        sign_service_response_with_key(&self.path, self.digest.clone(), self.payload(tick), key)
    }

    fn payload(&self, tick: u64) -> ReadMetadataRef<'_> {
        ReadMetadataRef {
            schema_revision: 1,
            world: &self.world,
            world_wire_id: world_wire_id(&self.world.world_id, &self.world.genesis_digest),
            service_public_key: &self.key,
            current_tick: tick.into(),
            cid: self.cid,
            byte_len: self.length,
        }
    }

    fn serialize_and_verify(&self, signed: &impl Serialize) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(signed).map_err(|e| e.to_string())?;
        self.verify(&bytes)?;
        Ok(bytes)
    }
    pub fn verify(&self, bytes: &[u8]) -> Result<ReadMetadata> {
        if bytes.len() > MAX_METADATA_BYTES {
            return Err("download metadata size".into());
        }
        // Deserialize closed typed records directly, without a proportional Value tree.
        let signed: WireMetadata = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if signed.request_digest != self.digest {
            return Err("download request differs".into());
        }
        self.check(&signed.payload)?;
        verify_owner_signature_strict(
            &self.path,
            &(&signed.request_digest, &signed.payload),
            &self.key,
            &signed.signature_hex,
        )?;
        Ok(signed.payload)
    }
}

struct MetadataLength(usize);

impl io::Write for MetadataLength {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .filter(|&size| size <= MAX_METADATA_BYTES)
            .ok_or(io::ErrorKind::WriteZero)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

use super::*;
use ed25519_dalek::{Signature, VerifyingKey};
use oasis7_consensus::tendermint_v3::BftPeerContextV3;
use serde::de::{self, Visitor};
use std::io::{self, Read};
pub(super) const PROTOCOL: &str = "/oasis7/bft/private-candidate/2.0.0";
pub(super) const DOMAIN: &str = "oasis7.bft.private-candidate.exchange.v2";
pub(super) const MAX_FRAME: usize = 64 * 1024;
pub(super) const CHUNK: u32 = 16 * 1024;
// An explicit schema-3 package request returns three consecutive original
// chunks as a bounded CBOR byte string within the unchanged 64KiB frame.
pub(super) const BATCH_CHUNKS: u32 = 3;
const MAX_BATCH_BYTES: usize = (CHUNK * BATCH_CHUNKS) as usize;
pub(super) const MAX_PACKAGE: usize = 66 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    pub context: BftPeerContextV3,
    pub height: u64,
    pub header_id: String,
    pub execution_commitment_hash: String,
    pub kind: NodeBftPrivateFetchKindV3,
    pub requester_peer_id: String,
    pub serving_peer_id: String,
    pub nonce: String,
    pub operation: BftCandidateReadOperationV3,
}
impl Target {
    pub fn validate(&self) -> Result<(), String> {
        self.context.scope.validate()?;
        if self.height == 0 {
            return Err("private target height is zero".into());
        }
        for id in [
            &self.context.activation_digest,
            &self.context.target_digest,
            &self.nonce,
            &self.header_id,
            &self.execution_commitment_hash,
        ] {
            hash(id)?;
        }
        self.requester_peer_id
            .parse::<libp2p::PeerId>()
            .map_err(|_| "private requester peer identity")?;
        self.serving_peer_id
            .parse::<libp2p::PeerId>()
            .map_err(|_| "private serving peer identity")?;
        self.operation.validate()
    }
    pub fn base_digest(&self) -> Result<String, String> {
        let mut base = self.clone();
        base.operation = BftCandidateReadOperationV3::Manifest;
        Ok(digest(b"oasis7.bft.private-target.v2", &encode(&base)?))
    }
    pub fn validate_value(&self, value: &BftHeaderValueV3) -> Result<(), String> {
        value.validate_binding()?;
        if self.context.scope != value.execution_commitment.scope
            || self.context.activation_digest != value.execution_commitment.activation_digest
            || self.height != value.execution_commitment.height
            || self.header_id != value.block_id()?
            || self.execution_commitment_hash != value.header.execution_commitment_hash
        {
            return Err("private compact target differs from original public value".into());
        }
        Ok(())
    }
    pub fn pending_body(
        &self,
        value: &BftHeaderValueV3,
        validator_id: String,
        public_key: String,
        policy: String,
        generation: u64,
    ) -> Result<BftCandidateReadBodyV3, String> {
        self.validate_value(value)?;
        let c = &value.execution_commitment;
        Ok(BftCandidateReadBodyV3 {
            schema_version: 3,
            activation_digest: self.context.activation_digest.clone(),
            target_digest: self.context.target_digest.clone(),
            scope: self.context.scope.clone(),
            validator_id,
            validator_public_key_hex: public_key,
            candidate_policy_digest: policy,
            candidate_grant_generation: generation,
            authority_epoch: c.authority_epoch,
            active_validator_set_hash: c.active_validator_set_hash.clone(),
            schedule_policy_hash: c.schedule_policy_hash.clone(),
            candidate_height: c.height,
            parent_height: c.parent_tick,
            parent_commit_ref: c.parent_commit_ref.clone(),
            parent_state_root: c.parent_semantic_state_root.clone(),
            parent_manifest_hash: c.manifest_hash.clone(),
            header_id: self.header_id.clone(),
            execution_commitment_hash: self.execution_commitment_hash.clone(),
            requester_peer_id: self.requester_peer_id.clone(),
            serving_peer_id: self.serving_peer_id.clone(),
            nonce: self.nonce.clone(),
            operation: self.operation.clone(),
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub domain: String,
    pub schema_version: u32,
    pub target: Target,
    pub authorization: NodeBftPrivateReadAuthorizationV3,
    pub chunk_index: Option<u32>,
}
impl Request {
    pub fn validate(&self) -> Result<(), String> {
        if self.domain != DOMAIN {
            return Err("private request domain/schema".into());
        }
        self.target.validate()?;
        match (
            self.schema_version,
            &self.target.operation,
            self.chunk_index,
        ) {
            (2, BftCandidateReadOperationV3::Manifest, None) => Ok(()),
            (2, op @ BftCandidateReadOperationV3::Package { .. }, Some(index)) => {
                op.chunk_range(index).map(|_| ())
            }
            (3, BftCandidateReadOperationV3::Package { .. }, Some(_)) => {
                self.batch_range().map(|_| ())
            }
            _ => Err("private manifest/package operation/schema mismatch".into()),
        }
    }

    /// Exact half-open range for schema-3 batches. Chunk index continues to
    /// mean the *first original 16KiB chunk*. Nonaligned indexes cannot
    /// overlap or replay an adjacent batch.
    pub fn batch_range(&self) -> Result<(usize, usize), String> {
        let (BftCandidateReadOperationV3::Package { total_bytes, .. }, Some(index)) =
            (&self.target.operation, self.chunk_index)
        else {
            return Err("private batch requires package and first chunk".into());
        };
        if self.schema_version != 3 || index % BATCH_CHUNKS != 0 {
            return Err("private batch schema/start chunk alignment".into());
        }
        let (start, _) = self.target.operation.chunk_range(index)?;
        let span = total_bytes
            .checked_sub(start)
            .ok_or("private batch start overflow")?
            .min(u64::from(CHUNK * BATCH_CHUNKS));
        let end = start
            .checked_add(span)
            .ok_or("private batch end overflow")?;
        Ok((
            usize::try_from(start).map_err(|_| "private batch byte offset")?,
            usize::try_from(end).map_err(|_| "private batch byte end")?,
        ))
    }
    pub fn request_digest(&self) -> Result<String, String> {
        let domain = if self.schema_version == 3 {
            b"oasis7.bft.private-request.v3".as_slice()
        } else {
            b"oasis7.bft.private-request.v2".as_slice()
        };
        Ok(digest(domain, &encode(self)?))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub package_digest: String,
    pub total_bytes: u64,
    pub chunk_size: u32,
    pub total_chunks: u32,
}
impl Manifest {
    pub fn operation(&self) -> BftCandidateReadOperationV3 {
        BftCandidateReadOperationV3::Package {
            package_digest: self.package_digest.clone(),
            total_bytes: self.total_bytes,
            chunk_size: self.chunk_size,
            total_chunks: self.total_chunks,
        }
    }
}
/// Encode as CBOR binary, not a numeric array or unbounded hex string.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct BatchBytes(Vec<u8>);
impl std::fmt::Debug for BatchBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateCandidateBatch")
            .field("len", &self.0.len())
            .finish()
    }
}
impl BatchBytes {
    pub fn new(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > MAX_BATCH_BYTES {
            return Err("private binary batch byte capacity".into());
        }
        Ok(Self(bytes))
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
}
impl Serialize for BatchBytes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}
impl<'de> Deserialize<'de> for BatchBytes {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Bounded;
        impl<'de> Visitor<'de> for Bounded {
            type Value = BatchBytes;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a nonempty bounded private binary batch")
            }
            fn visit_bytes<E: de::Error>(self, raw: &[u8]) -> Result<Self::Value, E> {
                if raw.is_empty() || raw.len() > MAX_BATCH_BYTES {
                    return Err(E::custom("private binary batch byte capacity"));
                }
                Ok(BatchBytes(raw.to_vec()))
            }
            fn visit_byte_buf<E: de::Error>(self, raw: Vec<u8>) -> Result<Self::Value, E> {
                BatchBytes::new(raw).map_err(E::custom)
            }
        }
        deserializer.deserialize_bytes(Bounded)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Response {
    pub domain: String,
    pub request_digest: String,
    pub manifest: Manifest,
    pub chunk_index: Option<u32>,
    pub chunk_hex: Option<String>,
    // Missing on every original v2 response, preserving original canonical
    // signed wire bytes exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_bytes: Option<BatchBytes>,
}
pub(super) fn encode<T: Serialize>(v: &T) -> Result<Vec<u8>, String> {
    serde_cbor::to_vec(v).map_err(|_| "private typed encode".into())
}
pub(super) fn encode_frame<T: Serialize>(v: &T) -> Result<Vec<u8>, String> {
    let b = encode(v)?;
    if b.len() > MAX_FRAME {
        return Err("private frame exceeds 64KiB".into());
    }
    Ok(b)
}
pub(super) fn decode_frame<T: for<'a> Deserialize<'a> + Serialize>(
    bytes: &[u8],
) -> Result<T, String> {
    if bytes.len() > MAX_FRAME {
        return Err("private frame exceeds 64KiB".into());
    }
    scan(bytes, false)?;
    let v: T = serde_cbor::from_slice(bytes).map_err(|_| "private typed frame decode")?;
    if encode(&v)? != bytes {
        return Err("noncanonical private typed frame".into());
    }
    Ok(v)
}
pub(super) fn digest(domain: &[u8], bytes: &[u8]) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&(domain.len() as u64).to_be_bytes());
    h.update(domain);
    h.update(&(bytes.len() as u64).to_be_bytes());
    h.update(bytes);
    h.finalize().to_hex().to_string()
}
pub(super) fn hash(v: &str) -> Result<(), String> {
    if v.len() != 64
        || !v
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("private digest identity".into());
    }
    Ok(())
}
pub(super) fn committed_payload(
    target: &Target,
    grant: &FormalNodeReadGrantV1,
    subject: &str,
) -> Result<Vec<u8>, String> {
    let bytes = encode(&(target, grant, subject))?;
    let mut payload = b"oasis7.bft.committed-private-read.v2.sign\0".to_vec();
    payload.extend(bytes);
    if payload.len() > MAX_FRAME {
        return Err("committed read preimage capacity".into());
    }
    Ok(payload)
}
pub(super) fn verify_signature(key: &str, payload: &[u8], signature: &str) -> Result<(), String> {
    hash(key)?;
    if signature.len() != 128
        || !signature
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("private request signature encoding".into());
    }
    let k: [u8; 32] = hex::decode(key)
        .map_err(|_| "private reader key")?
        .try_into()
        .map_err(|_| "private reader key size")?;
    let s = Signature::from_slice(&hex::decode(signature).map_err(|_| "private reader signature")?)
        .map_err(|_| "private reader signature size")?;
    let verifying_key = VerifyingKey::from_bytes(&k).map_err(|_| "private reader key encoding")?;
    if verifying_key.is_weak() {
        return Err("private reader key is weak".into());
    }
    verifying_key
        .verify_strict(payload, &s)
        .map_err(|_| "private reader signature mismatch".into())
}
// No attacker-declared collection or string length reaches serde allocation
// before these frame/package structural and remaining-byte checks.
pub(super) fn scan(bytes: &[u8], package: bool) -> Result<(), String> {
    scan_reader(io::Cursor::new(bytes), bytes.len(), package)
}
pub(super) fn scan_reader<R: Read>(reader: R, length: usize, package: bool) -> Result<(), String> {
    fn item<R: Read>(b: &mut io::Take<R>, d: usize, package: bool) -> Result<(), String> {
        if d > 48 {
            return Err("private CBOR nesting".into());
        }
        let mut header = [0];
        b.read_exact(&mut header)
            .map_err(|_| "private CBOR truncated")?;
        let h = header[0];
        let major = h >> 5;
        let low = h & 31;
        let n = match low {
            0..=23 => u64::from(low),
            24..=27 => {
                let width = 1usize << (low - 24);
                let mut bytes = [0; 8];
                b.read_exact(&mut bytes[..width])
                    .map_err(|_| "private CBOR length")?;
                bytes[..width]
                    .iter()
                    .fold(0u64, |v, x| (v << 8) | u64::from(*x))
            }
            _ => return Err("private CBOR indefinite".into()),
        };
        match major {
            0 | 1 => {}
            2 | 3 => {
                let max = if major == 2 {
                    if package {
                        4 * 1024 * 1024 + 128
                    } else {
                        // The schema-3 response's raw binary triple chunk is
                        // still bounded by the old 64KiB frame. Typed BatchBytes
                        // checks its own size before any owned allocation.
                        u64::from(CHUNK * BATCH_CHUNKS)
                    }
                } else {
                    // Do not widen text fields, identities or hex payloads.
                    32768
                };
                if n > max {
                    return Err("private CBOR string capacity".into());
                }
                // Actually read opaque bytes: seeking could hide truncation.
                if n > b.limit()
                    || io::copy(&mut b.by_ref().take(n), &mut io::sink())
                        .map_err(|_| "private CBOR string read")?
                        != n
                {
                    return Err("private CBOR string length".into());
                }
            }
            4 | 5 => {
                let limit = if major == 5 {
                    64
                } else if package {
                    4096
                } else {
                    256
                };
                if n > limit {
                    return Err("private CBOR collection capacity".into());
                }
                let count = if major == 5 { n * 2 } else { n };
                if count > b.limit() {
                    return Err("private CBOR declared collection".into());
                }
                for _ in 0..count {
                    item(b, d + 1, package)?;
                }
            }
            7 if matches!(low, 20..=22) => {}
            _ => return Err("private CBOR type".into()),
        }
        Ok(())
    }
    let mut bounded = reader.take(length as u64);
    item(&mut bounded, 0, package)?;
    if bounded.limit() != 0
        || bounded
            .into_inner()
            .read(&mut [0])
            .map_err(|_| "private CBOR EOF")?
            != 0
    {
        return Err("private CBOR trailing".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "wire_tests.rs"]
pub(super) mod tests;

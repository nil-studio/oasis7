//! Protocol-only bounded blob states. Network, keys and installation remain outside WASM.
use crate::BrowserOrthogonalSigner;
use oasis7_client_api::{
    orthogonal_blob_read::{ExpectedReadMetadata, ReadMetadata},
    orthogonal_blob_upload::{
        CHUNK_BYTES, ExpectedStorageReply, StorageResult, UploadTicket, validate_storage_trust,
    },
    orthogonal_control::{BlobReadRequest, PRESIGN_PATH, PresignRequest, blob_read_path},
    world_service::{self as ws, WorldIdentity},
};
use oasis7_proto::orthogonal_intent::{SCOPE_BLOB_UPLOAD, SCOPE_PROJECTION_READ};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
type Result<T> = std::result::Result<T, String>;
fn error(_: impl std::fmt::Display) -> JsValue {
    JsValue::from_str("blob_transport_invalid")
}
fn decimal(value: &str) -> Result<u64> {
    let number = value.parse::<u64>().map_err(|_| "nonce")?;
    if number == 0 || number.to_string() != value {
        return Err("nonce".into());
    }
    Ok(number)
}
fn length(value: u32) -> Result<()> {
    if value == 0 {
        Err("blob bound".into())
    } else {
        Ok(())
    }
}
fn leaf(index: u32, bytes: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("oasis7.cas.chunk.v1");
    hash.update(&u64::from(index).to_le_bytes());
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
    *hash.finalize().as_bytes()
}
fn parent(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("oasis7.cas.parent.v1");
    hash.update(left);
    hash.update(right);
    *hash.finalize().as_bytes()
}
fn finish_request<T: Serialize>(
    path: &str,
    request: &T,
    key: [u8; 32],
    signature: &[u8],
) -> Result<Vec<u8>> {
    let signature: [u8; 64] = signature.try_into().map_err(|_| "signature width")?;
    let wire = ws::SignedReadRequest {
        request,
        subject_public_key: hex::encode(key),
        signature_hex: hex::encode(signature),
    };
    ws::private_goal::verify_owner_signature_strict(
        path,
        &wire.request,
        &wire.subject_public_key,
        &wire.signature_hex,
    )?;
    let bytes = serde_json::to_vec(&wire).map_err(|_| "serialization")?;
    if bytes.len() > 4096 {
        return Err("request bound".into());
    }
    Ok(bytes)
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    cid: [u8; 32],
    byte_len: u32,
    kind: u8,
    proof_root: [u8; 32],
}
#[wasm_bindgen]
impl BrowserOrthogonalSigner {
    /// # Errors
    /// Rejects sizes outside this consumer's bounded object limit or an unknown kind.
    pub fn blob_source(
        &self,
        byte_len: u32,
        kind: u8,
    ) -> std::result::Result<BrowserBlobSource, JsValue> {
        length(byte_len).map_err(error)?;
        if !(1..=3).contains(&kind) {
            return Err(error("kind"));
        }
        Ok(BrowserBlobSource {
            length: byte_len,
            kind,
            seen: 0,
            hash: blake3::Hasher::new(),
            leaves: Vec::new(),
            tree: None,
        })
    }
    /// # Errors
    /// Requires the original signer partition, certificate scope and bounded typed metadata.
    pub fn begin_blob_upload(
        &self,
        metadata: &str,
        nonce: &str,
    ) -> std::result::Result<BrowserBlobUpload, JsValue> {
        self.upload(metadata, nonce).map_err(error)
    }
    /// # Errors
    /// Requires an exact CID/length, canonical nonce and the certificate's read scope.
    pub fn begin_blob_read(
        &self,
        cid: &str,
        byte_len: u32,
        nonce: &str,
    ) -> std::result::Result<BrowserBlobRead, JsValue> {
        self.read_blob(cid, byte_len, nonce).map_err(error)
    }
}
impl BrowserOrthogonalSigner {
    fn upload(&self, metadata: &str, nonce: &str) -> Result<BrowserBlobUpload> {
        if metadata.len() > 2048 {
            return Err("metadata bound".into());
        }
        let m: Metadata = serde_json::from_str(metadata).map_err(|_| "metadata")?;
        length(m.byte_len)?;
        if !(1..=3).contains(&m.kind) {
            return Err("kind".into());
        }
        let (partition, cert) = self.blob_inputs();
        validate_storage_trust(partition.world(), partition.service())?;
        cert.verify(
            cert.issued_at_tick,
            cert.session_epoch,
            SCOPE_BLOB_UPLOAD,
            0,
        )
        .map_err(|_| "certificate")?;
        Ok(BrowserBlobUpload {
            world: partition.world().clone(),
            key: partition.service().into(),
            session: cert.session_pubkey,
            request: PresignRequest {
                world_wire_id: cert.world_id,
                actor_pubkey: cert.actor_id,
                session_epoch: cert.session_epoch,
                nonce: decimal(nonce)?.into(),
                cid: m.cid,
                byte_len: m.byte_len,
                kind: m.kind,
                proof_root: m.proof_root,
            },
            raw: Vec::new(),
            ticket: None,
            hash: blake3::Hasher::new(),
            index: 0,
            source_done: false,
            result: None,
        })
    }
    fn read_blob(&self, cid: &str, byte_len: u32, nonce: &str) -> Result<BrowserBlobRead> {
        length(byte_len)?;
        if cid.len() != 64 {
            return Err("CID".into());
        }
        let decoded = hex::decode(cid).map_err(|_| "CID")?;
        if hex::encode(&decoded) != cid {
            return Err("CID".into());
        }
        let cid: [u8; 32] = decoded.try_into().map_err(|_| "CID")?;
        let (partition, cert) = self.blob_inputs();
        validate_storage_trust(partition.world(), partition.service())?;
        cert.verify(
            cert.issued_at_tick,
            cert.session_epoch,
            SCOPE_PROJECTION_READ,
            0,
        )
        .map_err(|_| "certificate")?;
        Ok(BrowserBlobRead {
            world: partition.world().clone(),
            key: partition.service().into(),
            session: cert.session_pubkey,
            request: BlobReadRequest {
                world_wire_id: cert.world_id,
                actor_pubkey: cert.actor_id,
                session_epoch: cert.session_epoch,
                nonce: decimal(nonce)?.into(),
                cid,
                byte_len,
            },
            raw: Vec::new(),
            metadata: None,
            hash: blake3::Hasher::new(),
            seen: 0,
        })
    }
}
#[wasm_bindgen]
pub struct BrowserBlobSource {
    length: u32,
    kind: u8,
    seen: usize,
    hash: blake3::Hasher,
    leaves: Vec<[u8; 32]>,
    tree: Option<Vec<[u8; 32]>>,
}
impl BrowserBlobSource {
    fn build_tree(&self) -> Result<Vec<[u8; 32]>> {
        if self.seen != self.length as usize {
            return Err("source incomplete".into());
        }
        let width = self.leaves.len().next_power_of_two();
        let mut tree = vec![[0; 32]; width * 2];
        tree[width..width + self.leaves.len()].copy_from_slice(&self.leaves);
        for i in (1..width).rev() {
            tree[i] = parent(&tree[i * 2], &tree[i * 2 + 1]);
        }
        Ok(tree)
    }
}
#[wasm_bindgen]
impl BrowserBlobSource {
    /// # Errors
    /// Exactly one bounded raw chunk is accepted; no full-object buffer is retained.
    pub fn push_hash(&mut self, bytes: &[u8]) -> std::result::Result<(), JsValue> {
        let expected = (self.length as usize - self.seen).min(CHUNK_BYTES);
        if expected == 0 || bytes.len() != expected {
            return Err(error("source length"));
        }
        self.leaves.push(leaf(
            u32::try_from(self.leaves.len()).map_err(|_| "chunk count")?,
            bytes,
        ));
        self.hash.update(bytes);
        self.seen += bytes.len();
        if self.seen == self.length as usize {
            self.tree = Some(self.build_tree().map_err(error)?);
            self.leaves = Vec::new();
        }
        Ok(())
    }
    /// # Errors
    /// The complete source must have been hashed before metadata can be signed.
    pub fn metadata(&self) -> std::result::Result<String, JsValue> {
        let tree = self
            .tree
            .as_deref()
            .ok_or_else(|| error("source incomplete"))?;
        serde_json::to_string(&Metadata {
            cid: *self.hash.finalize().as_bytes(),
            byte_len: self.length,
            kind: self.kind,
            proof_root: tree[1],
        })
        .map_err(error)
    }
    /// # Errors
    /// Proofs are available only for actual chunks of the completed source.
    pub fn proof(&self, index: u32) -> std::result::Result<Vec<u8>, JsValue> {
        let tree = self
            .tree
            .as_deref()
            .ok_or_else(|| error("source incomplete"))?;
        let width = tree.len() / 2;
        if index
            >= self
                .length
                .div_ceil(u32::try_from(CHUNK_BYTES).map_err(|_| error("chunk bound"))?)
        {
            return Err(error("proof index"));
        }
        let mut at = width + index as usize;
        let mut proof = Vec::with_capacity(448);
        while at > 1 {
            proof.extend_from_slice(&tree[at ^ 1]);
            at /= 2;
        }
        Ok(proof)
    }
}
#[wasm_bindgen]
pub struct BrowserBlobUpload {
    world: WorldIdentity,
    key: String,
    session: [u8; 32],
    request: PresignRequest,
    raw: Vec<u8>,
    ticket: Option<UploadTicket>,
    hash: blake3::Hasher,
    index: u32,
    source_done: bool,
    result: Option<String>,
}
impl BrowserBlobUpload {
    fn expectation(&self, ticket: Option<UploadTicket>) -> Result<ExpectedStorageReply> {
        ExpectedStorageReply::new(
            self.world.clone(),
            self.key.clone(),
            &self.raw,
            self.request.clone(),
            ticket,
        )
    }
    fn accept_presign(&mut self, bytes: &[u8]) -> Result<String> {
        if self.ticket.is_some() || self.result.is_some() {
            return Err("presign phase".into());
        }
        let reply = self.expectation(None)?.verify(bytes)?;
        match &reply.payload().result {
            StorageResult::AlreadyPresent => {
                self.result = Some(serde_json::to_string(reply.payload()).map_err(|_| "reply")?);
                Ok("already_present".into())
            }
            StorageResult::Upload(ticket) => {
                self.ticket = Some(ticket.clone());
                Ok("upload".into())
            }
            StorageResult::Stored(_) => Err("presign phase".into()),
        }
    }
    fn next_frame(&mut self, bytes: &[u8], proof: &[u8]) -> Result<Vec<u8>> {
        let chunks = self
            .request
            .byte_len
            .div_ceil(u32::try_from(CHUNK_BYTES).map_err(|_| "chunk bound")?);
        let depth = chunks.next_power_of_two().trailing_zeros() as usize;
        if self.ticket.is_none() || self.index >= chunks || self.source_done {
            return Err("upload phase".into());
        }
        let size =
            (self.request.byte_len as usize - self.index as usize * CHUNK_BYTES).min(CHUNK_BYTES);
        if bytes.len() != size || proof.len() != depth * 32 {
            return Err("chunk bound".into());
        }
        let mut node = leaf(self.index, bytes);
        let mut index = self.index;
        for sibling in proof.chunks_exact(32) {
            let sibling: [u8; 32] = sibling.try_into().map_err(|_| "proof")?;
            node = if index & 1 == 0 {
                parent(&node, &sibling)
            } else {
                parent(&sibling, &node)
            };
            index >>= 1;
        }
        if node != self.request.proof_root {
            return Err("proof".into());
        }
        let mut frame = Vec::with_capacity(8 + proof.len() + size);
        frame.extend(self.index.to_le_bytes());
        frame.extend(u32::try_from(size).map_err(|_| "chunk size")?.to_le_bytes());
        frame.extend(proof);
        frame.extend(bytes);
        self.hash.update(bytes);
        self.index += 1;
        Ok(frame)
    }
    fn close_source(&mut self) -> Result<()> {
        if self.index
            != self
                .request
                .byte_len
                .div_ceil(u32::try_from(CHUNK_BYTES).map_err(|_| "chunk bound")?)
            || self.hash.finalize().as_bytes() != &self.request.cid
        {
            return Err("source EOF/CID".into());
        }
        self.source_done = true;
        Ok(())
    }
    fn accept_stored(&mut self, bytes: &[u8]) -> Result<()> {
        if !self.source_done || self.result.is_some() {
            return Err("incomplete upload".into());
        }
        let ticket = self.ticket.clone().ok_or("missing ticket")?;
        let reply = self.expectation(Some(ticket))?.verify(bytes)?;
        self.result = Some(serde_json::to_string(reply.payload()).map_err(|_| "reply")?);
        Ok(())
    }
}
#[wasm_bindgen]
impl BrowserBlobUpload {
    /// # Errors
    /// Returns the original typed numeric-CBOR signing domain.
    pub fn signing_bytes(&self) -> std::result::Result<Vec<u8>, JsValue> {
        ws::signing_bytes(PRESIGN_PATH, &self.request).map_err(error)
    }
    /// # Errors
    /// Only a strict signature by the pinned delegated key creates the original JSON.
    pub fn finish_request(&mut self, signature: &[u8]) -> std::result::Result<Vec<u8>, JsValue> {
        if !self.raw.is_empty() {
            return Err(error("already signed"));
        }
        self.raw =
            finish_request(PRESIGN_PATH, &self.request, self.session, signature).map_err(error)?;
        Ok(self.raw.clone())
    }
    /// # Errors
    /// Accepts only the matching strict presign phase, never a bare token.
    pub fn verify_presign(&mut self, bytes: &[u8]) -> std::result::Result<String, JsValue> {
        self.accept_presign(bytes).map_err(error)
    }
    /// # Errors
    /// Returns only a previously authenticated generation/token header.
    pub fn upload_token(&self) -> std::result::Result<String, JsValue> {
        let t = self.ticket.as_ref().ok_or_else(|| error("ticket"))?;
        Ok(format!(
            "{}.{}",
            hex::encode(t.generation),
            hex::encode(t.token)
        ))
    }
    /// # Errors
    /// The authenticated ticket is required before reading source bytes.
    pub fn lifetime_ms(&self) -> std::result::Result<u32, JsValue> {
        self.ticket
            .as_ref()
            .map(|t| t.lifetime_ms)
            .ok_or_else(|| error("ticket"))
    }
    /// # Errors
    /// A bad index/length/proof fails before any frame is returned.
    pub fn frame(&mut self, bytes: &[u8], proof: &[u8]) -> std::result::Result<Vec<u8>, JsValue> {
        self.next_frame(bytes, proof).map_err(error)
    }
    /// # Errors
    /// The caller must also verify its actual source EOF before sending the last frame.
    pub fn finish_source(&mut self) -> std::result::Result<(), JsValue> {
        self.close_source().map_err(error)
    }
    /// # Errors
    /// Complete source validation and the original ticket are required.
    pub fn verify_stored(&mut self, bytes: &[u8]) -> std::result::Result<(), JsValue> {
        self.accept_stored(bytes).map_err(error)
    }
    /// # Errors
    /// No result exists until strict `AlreadyPresent` or complete `Stored` succeeds.
    pub fn result_json(&self) -> std::result::Result<String, JsValue> {
        self.result.clone().ok_or_else(|| error("no result"))
    }
}
#[wasm_bindgen]
pub struct BrowserBlobRead {
    world: WorldIdentity,
    key: String,
    session: [u8; 32],
    request: BlobReadRequest,
    raw: Vec<u8>,
    metadata: Option<ReadMetadata>,
    hash: blake3::Hasher,
    seen: u32,
}
#[wasm_bindgen]
impl BrowserBlobRead {
    #[must_use]
    pub fn path(&self) -> String {
        blob_read_path(&self.request.cid)
    }
    /// # Errors
    /// Uses the exact CID route and typed canonical-CBOR read request.
    pub fn signing_bytes(&self) -> std::result::Result<Vec<u8>, JsValue> {
        ws::signing_bytes(&self.path(), &self.request).map_err(error)
    }
    /// # Errors
    /// A strict delegated-key signature is required once.
    pub fn finish_request(&mut self, signature: &[u8]) -> std::result::Result<Vec<u8>, JsValue> {
        if !self.raw.is_empty() {
            return Err(error("already signed"));
        }
        self.raw =
            finish_request(&self.path(), &self.request, self.session, signature).map_err(error)?;
        Ok(self.raw.clone())
    }
    /// # Errors
    /// Metadata must match the captured original, complete namespace and service key.
    pub fn verify_metadata(&mut self, bytes: &[u8]) -> std::result::Result<(), JsValue> {
        if self.metadata.is_some() {
            return Err(error("metadata phase"));
        }
        self.metadata = Some(
            ExpectedReadMetadata::new(
                &self.world,
                &self.key,
                &self.raw,
                self.request.cid,
                self.request.byte_len,
            )
            .map_err(error)?
            .verify(bytes)
            .map_err(error)?,
        );
        Ok(())
    }
    /// # Errors
    /// Only bounded provisional data within the exact expected length is accepted.
    pub fn push_read(&mut self, bytes: &[u8]) -> std::result::Result<(), JsValue> {
        if self.metadata.is_none()
            || bytes.len() > 65536
            || bytes.len() > self.request.byte_len.saturating_sub(self.seen) as usize
        {
            return Err(error("read bound"));
        }
        self.hash.update(bytes);
        self.seen += u32::try_from(bytes.len()).map_err(|_| "read size")?;
        Ok(())
    }
    /// # Errors
    /// The caller must observe actual network EOF before requesting completion.
    pub fn finish_read(&self) -> std::result::Result<String, JsValue> {
        if self.seen != self.request.byte_len
            || self.hash.finalize().as_bytes() != &self.request.cid
        {
            return Err(error("read EOF/CID"));
        }
        serde_json::to_string(self.metadata.as_ref().ok_or_else(|| error("metadata"))?)
            .map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use oasis7_client_storage::operation_store::orthogonal_outbox::OutboxPartition;
    use oasis7_proto::orthogonal_intent::{SessionDelegationCert, world_wire_id};
    fn signer() -> BrowserOrthogonalSigner {
        let actor = SigningKey::from_bytes(&[7; 32]);
        let session = SigningKey::from_bytes(&[8; 32]);
        let mut cert = SessionDelegationCert {
            world_id: world_wire_id("world", "genesis"),
            actor_id: actor.verifying_key().to_bytes(),
            session_pubkey: session.verifying_key().to_bytes(),
            session_epoch: 0,
            issued_at_tick: 0,
            expires_at_tick: 10000,
            allowed_scope_mask: SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ,
            max_quota_spend: 10,
            master_signature: [0; 64],
        };
        cert.sign(&actor).unwrap();
        let partition = OutboxPartition::new(
            WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            hex::encode(SigningKey::from_bytes(&[31; 32]).verifying_key().to_bytes()),
            cert.actor_id,
        )
        .unwrap();
        BrowserOrthogonalSigner::new(&serde_json::to_string(&partition).unwrap(), &cert.encode())
            .unwrap()
    }
    fn source(bytes: &[u8]) -> BrowserBlobSource {
        let mut source = signer()
            .blob_source(u32::try_from(bytes.len()).unwrap(), 2)
            .unwrap();
        for chunk in bytes.chunks(CHUNK_BYTES) {
            source.push_hash(chunk).unwrap();
        }
        source
    }
    #[test]
    fn typed_blob_max_nonce_and_external_signature_preserve_canonical_numeric_cbor() {
        let source = source(b"canonical source");
        let signer = signer();
        let mut upload = signer
            .upload(&source.metadata().unwrap(), "18446744073709551615")
            .unwrap();
        let bytes = upload.signing_bytes().unwrap();
        let key = SigningKey::from_bytes(&[8; 32]);
        let raw = upload.finish_request(&key.sign(&bytes).to_bytes()).unwrap();
        let original =
            ws::sign_read_request(PRESIGN_PATH, upload.request.clone(), &hex::encode([8; 32]))
                .unwrap();
        assert_eq!(raw, serde_json::to_vec(&original).unwrap());
        let generic = serde_json::to_value(&upload.request).unwrap();
        assert_ne!(bytes, ws::signing_bytes(PRESIGN_PATH, &generic).unwrap());
        assert!(
            finish_request(
                PRESIGN_PATH,
                &upload.request,
                key.verifying_key().to_bytes(),
                &[0; 64]
            )
            .is_err()
        );
        assert!(signer.upload(&source.metadata().unwrap(), "01").is_err());
        assert!(signer.upload(&source.metadata().unwrap(), "0").is_err());
        let mut extra: serde_json::Value =
            serde_json::from_str(&source.metadata().unwrap()).unwrap();
        extra["extra"] = true.into();
        assert!(signer.upload(&extra.to_string(), "1").is_err());
    }
    #[test]
    fn complete_source_proofs_and_exact_frame_gate_strict_stored_success() {
        let data = b"bounded body";
        let source = source(data);
        let signer = signer();
        let mut upload = signer.upload(&source.metadata().unwrap(), "1").unwrap();
        upload.raw = serde_json::to_vec(
            &ws::sign_read_request(PRESIGN_PATH, &upload.request, &hex::encode([8; 32])).unwrap(),
        )
        .unwrap();
        let ticket = UploadTicket {
            generation: [1; 32],
            token: [2; 32],
            lifetime_ms: 1000,
        };
        let secret = hex::encode([31; 32]);
        let presign = upload
            .expectation(None)
            .unwrap()
            .sign(2, StorageResult::Upload(ticket.clone()), &secret)
            .unwrap();
        assert_eq!(
            upload
                .accept_presign(&serde_json::to_vec(&presign).unwrap())
                .unwrap(),
            "upload"
        );
        let stored = upload
            .expectation(Some(ticket.clone()))
            .unwrap()
            .sign(3, StorageResult::Stored(ticket), &secret)
            .unwrap();
        let stored = serde_json::to_vec(&stored).unwrap();
        assert!(upload.accept_stored(&stored).is_err());
        assert!(upload.next_frame(b"wrong length", &[]).is_err());
        let frame = upload.next_frame(data, &[]).unwrap();
        assert_eq!(&frame[..4], &0u32.to_le_bytes());
        assert_eq!(
            &frame[4..8],
            &u32::try_from(data.len()).unwrap().to_le_bytes()
        );
        assert_eq!(&frame[8..], data);
        upload.close_source().unwrap();
        upload.accept_stored(&stored).unwrap();
        assert!(upload.result.is_some());
    }
    #[test]
    fn non_power_of_two_tree_is_bounded_and_every_independent_chunk_reaches_root() {
        let mut source = signer()
            .blob_source(u32::try_from(CHUNK_BYTES * 2 + 7).unwrap(), 2)
            .unwrap();
        source.push_hash(&vec![1; CHUNK_BYTES]).unwrap();
        source.push_hash(&vec![2; CHUNK_BYTES]).unwrap();
        source.push_hash(&[3; 7]).unwrap();
        let metadata: Metadata = serde_json::from_str(&source.metadata().unwrap()).unwrap();
        assert!(source.leaves.is_empty());
        assert_eq!(source.tree.as_ref().unwrap().len(), 8);
        for (index, data) in [vec![1; CHUNK_BYTES], vec![2; CHUNK_BYTES], vec![3; 7]]
            .iter()
            .enumerate()
        {
            let proof = source.proof(u32::try_from(index).unwrap()).unwrap();
            assert_eq!(proof.len(), 64);
            let mut node = leaf(u32::try_from(index).unwrap(), data);
            let mut at = index;
            for sibling in proof.chunks_exact(32) {
                let sibling = sibling.try_into().unwrap();
                node = if at & 1 == 0 {
                    parent(&node, &sibling)
                } else {
                    parent(&sibling, &node)
                };
                at >>= 1;
            }
            assert_eq!(node, metadata.proof_root);
        }
        assert!(decimal("18446744073709551616").is_err());
    }
    #[test]
    fn full_u32_length_has_a_bounded_tree_without_allocating_the_object() {
        assert!(length(u32::MAX).is_ok());
        assert!(length(0).is_err());
        let source = signer().blob_source(u32::MAX, 2).unwrap();
        assert_eq!(source.length, u32::MAX);
        assert!(source.leaves.is_empty() && source.tree.is_none());
        let leaves = u32::MAX.div_ceil(u32::try_from(CHUNK_BYTES).unwrap());
        assert_eq!(leaves, 16384);
        assert_eq!(leaves.next_power_of_two() * 2, 32768);
        let read = signer().read_blob(&"ab".repeat(32), u32::MAX, "1").unwrap();
        assert_eq!(read.request.byte_len, u32::MAX);
    }
}

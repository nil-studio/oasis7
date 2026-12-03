//! Opt-in native upload. Storage success never proves installation or Host admission.
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_blob_upload::*,
    orthogonal_control::{PRESIGN_PATH, PresignRequest},
    world_service::{WorldIdentity, sign_read_request},
};
use oasis7_proto::orthogonal_intent::{SCOPE_BLOB_UPLOAD, SessionDelegationCert, world_wire_id};
use reqwest::{Url, blocking::Body, header::HeaderMap};
use std::{
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, String>;
/// Supplies one exact raw chunk and at most 14 O7 chunk-proof siblings, bottom-up.
/// The source must perform bounded, terminating IO; a blocked user callback cannot be cancelled by HTTP.
pub trait UploadSource: Read + Send + 'static {
    fn proof(&mut self, index: u32) -> io::Result<Vec<[u8; 32]>>;
}
pub struct UploadConfig {
    pub endpoint: String,
    pub world: WorldIdentity,
    pub service_public_key: String,
    pub timeout: Duration,
}
/// Strict signed storage ACK only. No public constructor or deserializer.
pub struct VerifiedUpload {
    reply: VerifiedStorageReply,
}
impl VerifiedUpload {
    pub fn reply(&self) -> &StorageReply {
        self.reply.payload()
    }
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid upload source")
}
fn remaining(deadline: Instant) -> Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err("upload deadline".into())
    } else {
        Ok(left)
    }
}
fn before_deadline<T>(deadline: Instant, verify: impl FnOnce() -> Result<T>) -> Result<T> {
    remaining(deadline)?;
    let result = verify()?;
    remaining(deadline)?;
    Ok(result)
}
fn one<'a>(h: &'a HeaderMap, name: &str) -> Result<Option<&'a str>> {
    let mut v = h.get_all(name).iter();
    let out = v
        .next()
        .map(|x| x.to_str().map_err(|_| String::from("response header")))
        .transpose()?;
    if v.next().is_some() {
        return Err("duplicate response carrier".into());
    }
    Ok(out)
}
fn response(
    mut response: reqwest::blocking::Response,
    expected: &ExpectedStorageReply,
    deadline: Instant,
) -> Result<VerifiedStorageReply> {
    remaining(deadline)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("storage HTTP status {}", response.status()));
    }
    let h = response.headers();
    if one(h, "content-type")? != Some("application/json")
        || one(h, "content-encoding")?.is_some_and(|x| x != "identity")
        || h.contains_key("trailer")
        || h.contains_key("content-range")
    {
        return Err("storage response encoding".into());
    }
    let (cl, te) = (one(h, "content-length")?, one(h, "transfer-encoding")?);
    match (cl, te) {
        (Some(v), None)
            if v.parse::<usize>()
                .ok()
                .is_some_and(|n| n <= MAX_DATA_REPLY && n.to_string() == v) =>
        {
            ()
        }
        (None, Some("chunked")) => (),
        _ => return Err("storage response framing".into()),
    }
    let mut bytes = Vec::with_capacity(MAX_DATA_REPLY + 1);
    response
        .by_ref()
        .take((MAX_DATA_REPLY + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    remaining(deadline)?;
    before_deadline(deadline, || expected.verify(&bytes))
}
/// Two exact HTTP requests, no redirect/proxy/retry or transparent decompression.
/// Errors retain uncertainty: callers may presign again, never infer a Host effect.
pub fn upload_blob(
    config: &UploadConfig,
    request: PresignRequest,
    certificate: &[u8],
    session: &SigningKey,
    source: impl UploadSource,
) -> Result<VerifiedUpload> {
    validate_storage_trust(&config.world, &config.service_public_key)?;
    let began = Instant::now();
    if config.timeout.is_zero()
        || config.timeout > Duration::from_secs(120)
        || config.endpoint.len() > 512
    {
        return Err("upload limits".into());
    }
    let deadline = began + config.timeout;
    let origin = Url::parse(&config.endpoint).map_err(|_| "upload origin")?;
    let local = origin
        .host_str()
        .and_then(|s| s.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
        .is_some_and(|v| v.is_loopback());
    let canonical = origin.origin().ascii_serialization();
    if !(origin.scheme() == "https" || (origin.scheme() == "http" && local))
        || !(config.endpoint == canonical || config.endpoint == format!("{canonical}/"))
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
    {
        return Err("untrusted upload origin".into());
    }
    let cert = SessionDelegationCert::decode(certificate).map_err(|_| "upload certificate")?;
    if cert.actor_id != request.actor_pubkey
        || cert.session_epoch != request.session_epoch
        || cert.world_id != request.world_wire_id
        || cert.session_pubkey != session.verifying_key().to_bytes()
        || request.world_wire_id
            != world_wire_id(&config.world.world_id, &config.world.genesis_digest)
    {
        return Err("upload certificate binding".into());
    }
    cert.verify(
        cert.issued_at_tick,
        cert.session_epoch,
        SCOPE_BLOB_UPLOAD,
        0,
    )
    .map_err(|_| "upload certificate signature/scope")?;
    let secret = zeroize::Zeroizing::new(hex::encode(session.to_bytes()));
    let raw = serde_json::to_vec(&sign_read_request(PRESIGN_PATH, &request, &secret)?)
        .map_err(|e| e.to_string())?;
    drop(secret);
    let expected = ExpectedStorageReply::new(
        config.world.clone(),
        config.service_public_key.clone(),
        &raw,
        request.clone(),
        None,
    )?;
    let client = crate::formal_read_http_client(remaining(deadline)?).map_err(|e| e.to_string())?;
    let certificate = hex::encode(certificate);
    let presign_began = Instant::now();
    let signed = response(
        client
            .post(format!("{canonical}{PRESIGN_PATH}"))
            .version(reqwest::Version::HTTP_11)
            .header("connection", "close")
            .header("content-type", "application/json")
            .header("x-oasis7-session-certificate", &certificate)
            .body(raw.clone())
            .timeout(remaining(deadline)?)
            .send()
            .map_err(|e| e.to_string())?,
        &expected,
        deadline,
    )?;
    let ticket = match &signed.payload().result {
        StorageResult::AlreadyPresent => {
            remaining(deadline)?;
            return Ok(VerifiedUpload { reply: signed });
        }
        StorageResult::Upload(t) => t.clone(),
        _ => return Err("presign phase".into()),
    };
    // Relative lifetime is conservatively measured before presign, not upon receipt.
    let deadline =
        deadline.min(presign_began + Duration::from_millis(u64::from(ticket.lifetime_ms)));
    remaining(deadline)?;
    let expected = ExpectedStorageReply::new(
        config.world.clone(),
        config.service_public_key.clone(),
        &raw,
        request.clone(),
        Some(ticket.clone()),
    )?;
    let token = format!(
        "{}.{}",
        hex::encode(ticket.generation),
        hex::encode(ticket.token)
    );
    let signed_header = hex::encode(&raw);
    if signed_header.len()
        + certificate.len()
        + token.len()
        + canonical.len()
        + UPLOAD_PATH.len()
        + 512
        > 16384
    {
        return Err("upload headers".into());
    }
    let complete = Arc::new(AtomicBool::new(false));
    let reader = Frames::new(source, &request, deadline, complete.clone());
    let length = reader.wire_length();
    let uploaded = response(
        client
            .post(format!("{canonical}{UPLOAD_PATH}"))
            .version(reqwest::Version::HTTP_11)
            .header("connection", "close")
            .header("content-type", "application/octet-stream")
            .header("x-oasis7-signed-request", signed_header)
            .header("x-oasis7-session-certificate", certificate)
            .header("x-oasis7-upload-token", token)
            .body(Body::sized(reader, length))
            .timeout(remaining(deadline)?)
            .send()
            .map_err(|e| e.to_string())?,
        &expected,
        deadline,
    )?;
    if !complete.load(Ordering::Acquire) {
        return Err("upload body incomplete".into());
    }
    remaining(deadline)?;
    Ok(VerifiedUpload { reply: uploaded })
}
struct Frames<S> {
    source: S,
    request: PresignRequest,
    index: u32,
    depth: usize,
    chunks: u32,
    frame: Vec<u8>,
    position: usize,
    hash: blake3::Hasher,
    deadline: Instant,
    complete: Arc<AtomicBool>,
}
impl<S: UploadSource> Frames<S> {
    fn new(
        source: S,
        request: &PresignRequest,
        deadline: Instant,
        complete: Arc<AtomicBool>,
    ) -> Self {
        let chunks = request.byte_len.div_ceil(CHUNK_BYTES as u32);
        let depth = chunks.next_power_of_two().trailing_zeros() as usize;
        Self {
            source,
            request: request.clone(),
            index: 0,
            depth,
            chunks,
            frame: Vec::new(),
            position: 0,
            hash: blake3::Hasher::new(),
            deadline,
            complete,
        }
    }
    fn wire_length(&self) -> u64 {
        u64::from(self.request.byte_len) + u64::from(self.chunks) * (8 + self.depth as u64 * 32)
    }
    fn next(&mut self) -> io::Result<()> {
        if self.index == self.chunks {
            return Ok(());
        }
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let len = (u64::from(self.request.byte_len) - u64::from(self.index) * CHUNK_BYTES as u64)
            .min(CHUNK_BYTES as u64) as usize;
        let proof = self.source.proof(self.index)?;
        if proof.len() != self.depth {
            return Err(invalid());
        }
        self.frame.clear();
        self.frame.extend(self.index.to_le_bytes());
        self.frame.extend((len as u32).to_le_bytes());
        for sibling in &proof {
            self.frame.extend(sibling);
        }
        let at = self.frame.len();
        self.frame.resize(at + len, 0);
        self.source.read_exact(&mut self.frame[at..])?;
        self.hash.update(&self.frame[at..]);
        let mut h = blake3::Hasher::new_derive_key("oasis7.cas.chunk.v1");
        h.update(&u64::from(self.index).to_le_bytes());
        h.update(&(len as u64).to_le_bytes());
        h.update(&self.frame[at..]);
        let mut node = *h.finalize().as_bytes();
        let mut index = self.index;
        for sibling in proof {
            let (a, b) = if index & 1 == 0 {
                (node, sibling)
            } else {
                (sibling, node)
            };
            let mut h = blake3::Hasher::new_derive_key("oasis7.cas.parent.v1");
            h.update(&a);
            h.update(&b);
            node = *h.finalize().as_bytes();
            index >>= 1;
        }
        if node != self.request.proof_root {
            return Err(invalid());
        }
        self.index += 1;
        self.position = 0;
        if self.index == self.chunks {
            let mut extra = [0];
            if self.source.read(&mut extra)? != 0
                || self.hash.finalize().as_bytes() != &self.request.cid
            {
                return Err(invalid());
            }
        }
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}
impl<S: UploadSource> Read for Frames<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.position == self.frame.len() {
            self.next()?;
        }
        let n = out.len().min(self.frame.len() - self.position);
        out[..n].copy_from_slice(&self.frame[self.position..self.position + n]);
        self.position += n;
        if self.index == self.chunks && self.position == self.frame.len() {
            self.complete.store(true, Ordering::Release);
        }
        Ok(n)
    }
}
#[cfg(test)]
#[path = "native_blob_upload_tests.rs"]
mod tests;

//! Opt-in native CAS download. Callback output is provisional until success.
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_blob_read::{ExpectedReadMetadata, MAX_METADATA_BYTES, ReadMetadata},
    orthogonal_control::{BlobReadRequest, blob_read_path},
    world_service::{WorldIdentity, sign_read_request},
};
use oasis7_proto::orthogonal_intent::{
    SCOPE_PROJECTION_READ, SessionDelegationCert, world_wire_id,
};
use reqwest::{
    Url,
    header::{
        CONNECTION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, TRANSFER_ENCODING,
    },
};
use std::{
    io::{self, Read},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;
/// Trusted configuration supplied independently of the response.
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct DownloadConfig {
    pub endpoint: String,
    pub world: WorldIdentity,
    pub service_public_key: String,
    pub timeout: Duration,
}
/// Proves only complete verified bytes, never a Host/Outbox/install acknowledgement.
/// Publish callback output only after this result is returned.
#[derive(Debug)]
pub struct VerifiedDownload {
    metadata: ReadMetadata,
}
impl VerifiedDownload {
    pub fn metadata(&self) -> &ReadMetadata {
        &self.metadata
    }
}
fn one<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>> {
    let mut values = headers.get_all(name).iter();
    let value = values
        .next()
        .map(|v| {
            v.to_str()
                .map_err(|_| String::from("invalid response header"))
        })
        .transpose()?;
    if values.next().is_some() {
        return Err("duplicate response carrier".into());
    }
    Ok(value)
}
fn remaining(deadline: Instant) -> Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("download deadline".into());
    }
    Ok(left)
}
/// Signs and sends one exact GET. Current World authorization remains server-owned.
/// The 64KiB application buffer does not bound reqwest/Hyper/TLS internal buffers.
pub fn download_blob(
    config: &DownloadConfig,
    request: BlobReadRequest,
    certificate: &[u8],
    session: &SigningKey,
    mut deliver: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<VerifiedDownload> {
    let began = Instant::now();
    if config.timeout.is_zero()
        || config.timeout > Duration::from_secs(120)
        || config.endpoint.len() > 512
        || request.nonce.get() == 0
    {
        return Err("invalid download limits".into());
    }
    let deadline = began + config.timeout;
    let mut url = Url::parse(&config.endpoint).map_err(|_| "invalid download origin")?;
    let loopback = url
        .host_str()
        .and_then(|s| s.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
        .is_some_and(|v| v.is_loopback());
    let origin = url.origin().ascii_serialization();
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || (config.endpoint != origin && config.endpoint != format!("{origin}/"))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err("untrusted download origin".into());
    }
    let cert =
        SessionDelegationCert::decode(certificate).map_err(|_| "invalid download certificate")?;
    if cert.world_id != request.world_wire_id
        || cert.actor_id != request.actor_pubkey
        || cert.session_epoch != request.session_epoch
        || cert.session_pubkey != session.verifying_key().to_bytes()
        || request.world_wire_id
            != world_wire_id(&config.world.world_id, &config.world.genesis_digest)
    {
        return Err("download certificate binding".into());
    }
    // Only certificate signature/scope consistency is checked locally. This is
    // not a claim about the server's current epoch, tick, revocation or quota.
    cert.verify(
        cert.issued_at_tick,
        cert.session_epoch,
        SCOPE_PROJECTION_READ,
        0,
    )
    .map_err(|_| "download certificate signature/scope")?;
    let path = blob_read_path(&request.cid);
    let secret = zeroize::Zeroizing::new(hex::encode(session.to_bytes()));
    let signed = sign_read_request(&path, &request, &secret)?;
    drop(secret);
    let raw = serde_json::to_vec(&signed).map_err(|e| e.to_string())?;
    let expected = ExpectedReadMetadata::new(
        &config.world,
        &config.service_public_key,
        &raw,
        request.cid,
        request.byte_len,
    )?;
    let raw_hex = hex::encode(&raw);
    let cert_hex = hex::encode(certificate);
    // All other header names, delimiters, request line and automatic Host fit
    // this conservative fixed allowance; the origin itself is bounded above.
    if raw_hex.len() + cert_hex.len() + config.endpoint.len() + path.len() + 512 > 16384 {
        return Err("download header limit".into());
    }
    url.set_path(&path);
    let client = crate::formal_read_http_client(remaining(deadline)?).map_err(|e| e.to_string())?;
    let mut response = client
        .get(url)
        .version(reqwest::Version::HTTP_11)
        .header(CONNECTION, "close")
        .header("Accept", "application/octet-stream")
        .header("X-Oasis7-Signed-Request", raw_hex)
        .header("X-Oasis7-Session-Certificate", cert_hex)
        .timeout(remaining(deadline)?)
        .send()
        .map_err(|e| e.to_string())?;
    remaining(deadline)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("download status".into());
    }
    let headers = response.headers();
    if one(headers, CONTENT_ENCODING.as_str())?.is_some_and(|v| v != "identity")
        || one(headers, CONTENT_TYPE.as_str())? != Some("application/octet-stream")
        || headers.contains_key("content-range")
        || headers.contains_key("trailer")
    {
        return Err("download response encoding".into());
    }
    match (
        one(headers, TRANSFER_ENCODING.as_str())?,
        one(headers, CONTENT_LENGTH.as_str())?,
    ) {
        (Some("chunked"), None) => (),
        (None, Some(length)) if length == request.byte_len.to_string() => (),
        _ => return Err("download response framing".into()),
    }
    let metadata = one(headers, "x-oasis7-blob-metadata")?.ok_or("missing download metadata")?;
    if metadata.len() > MAX_METADATA_BYTES * 2
        || !metadata
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("download metadata carrier".into());
    }
    let metadata = expected.verify(&hex::decode(metadata).map_err(|_| "download metadata hex")?)?;
    let mut buffer = [0; 65536];
    let mut hash = blake3::Hasher::new();
    let mut length = 0_u64;
    loop {
        remaining(deadline)?;
        let n = response.read(&mut buffer).map_err(|e| e.to_string())?;
        remaining(deadline)?;
        if n == 0 {
            break;
        }
        length += n as u64;
        if length > u64::from(request.byte_len) {
            return Err("download length".into());
        }
        hash.update(&buffer[..n]);
        deliver(&buffer[..n]).map_err(|e| e.to_string())?;
        remaining(deadline)?;
    }
    if length != u64::from(request.byte_len) || hash.finalize().as_bytes() != &request.cid {
        return Err("download CID/length".into());
    }
    remaining(deadline)?;
    Ok(VerifiedDownload { metadata })
}

#[cfg(test)]
#[path = "native_blob_download_tests.rs"]
mod tests;

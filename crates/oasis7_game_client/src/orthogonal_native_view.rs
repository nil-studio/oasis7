//! Read-only Native H1 resource observations. No outbox or master signing key.
use super::*;
use oasis7_client_api::{
    orthogonal_control::{MAX_CONTROL_BYTES, SessionView, SessionViewRequest, verify_session_view},
    world_service::VIEW_PATH,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeViewRequest {
    pub endpoint: String,
    pub world: WorldIdentity,
    pub service_public_key: String,
    pub certificate_hex: String,
    pub agent_id: String,
    pub timeout_ms: Option<u64>,
}

/// Holds the exact signed bytes and independently supplied response trust.
/// Custom Native transports must use the same origin and GET path.
pub struct NativeViewQuery<'a> {
    config: &'a NativeViewRequest,
    original: Vec<u8>,
    certificate: SessionDelegationCert,
    deadline: Instant,
}

impl<'a> NativeViewQuery<'a> {
    pub fn prepare(config: &'a NativeViewRequest, session: &SigningKey) -> Result<Self> {
        let timeout = config.timeout_ms.unwrap_or(1500);
        if !(100..=30000).contains(&timeout)
            || config.endpoint.len() > 2048
            || config.agent_id.is_empty()
            || config.agent_id.len() > 256
            || config.world.world_id.len() > 512
            || config.world.genesis_digest.len() > 512
            || config.certificate_hex.len() > MAX_CONTROL_BYTES
            || config.service_public_key.len() != 64
        {
            return Err("native view metadata exceeds bounds".into());
        }
        let deadline = Instant::now() + Duration::from_millis(timeout);
        check_origin(&config.endpoint)?;
        config.world.validate().map_err(|e| e.to_string())?;
        let service: [u8; 32] = hex::decode(&config.service_public_key)
            .map_err(|_| "invalid service key")?
            .try_into()
            .map_err(|_| "invalid service key")?;
        if hex::encode(service) != config.service_public_key
            || ed25519_dalek::VerifyingKey::from_bytes(&service)
                .map_err(|_| "invalid service key")?
                .is_weak()
        {
            return Err("invalid service key".into());
        }
        let bytes = hex::decode(&config.certificate_hex).map_err(|_| "certificate malformed")?;
        let cert = SessionDelegationCert::decode(&bytes).map_err(|_| "certificate malformed")?;
        if hex::encode(&bytes) != config.certificate_hex
            || cert.session_pubkey != session.verifying_key().to_bytes()
            || cert.world_id != world_wire_id(&config.world.world_id, &config.world.genesis_digest)
        {
            return Err("certificate/key/World mismatch".into());
        }
        // Only the Host can establish the current epoch and live quota.
        cert.verify(
            cert.issued_at_tick,
            cert.session_epoch,
            SCOPE_PROJECTION_READ,
            0,
        )
        .map_err(|_| "view certificate signature/scope")?;
        let request = SessionViewRequest {
            world_wire_id: cert.world_id,
            actor_pubkey: cert.actor_id,
            session_epoch: cert.session_epoch,
            nonce: nonce()?,
            agent_id: config.agent_id.clone(),
        };
        let signed = {
            let material = Zeroizing::new(session.to_bytes());
            let key = Zeroizing::new(hex::encode(material.as_slice()));
            sign_read_request(VIEW_PATH, request, &key)?
        };
        let original = serde_json::to_vec(&signed).map_err(|_| "view request serialization")?;
        if original.len() > MAX_CONTROL_BYTES
            || original.len() * 2 + config.certificate_hex.len() + config.endpoint.len() + 512
                > 16384
        {
            return Err("view request exceeds carrier bounds".into());
        }
        Ok(Self {
            config,
            original,
            certificate: cert,
            deadline,
        })
    }
    pub fn headers(&self) -> [(&'static str, String); 2] {
        [
            (SIGNED, hex::encode(&self.original)),
            (CERTIFICATE, self.config.certificate_hex.clone()),
        ]
    }
    fn remaining(&self) -> Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "view deadline elapsed".into())
    }
    pub fn verify(self, bytes: &[u8]) -> Result<SessionView> {
        self.remaining()?;
        let view = verify_session_view(
            &self.original,
            bytes,
            &self.config.world,
            &self.config.service_public_key,
        )?;
        if !(self.certificate.issued_at_tick..=self.certificate.expires_at_tick)
            .contains(&view.commit_tick.get())
        {
            return Err("view outside certificate lifetime".into());
        }
        self.remaining()?;
        Ok(view)
    }
}

/// Query the configured Native H1 origin without redirects or automatic retries.
pub fn read_native_session_view(
    config: &NativeViewRequest,
    session: &SigningKey,
) -> Result<SessionView> {
    use reqwest::header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, TRANSFER_ENCODING};
    let query = NativeViewQuery::prepare(config, session)?;
    let client = crate::formal_http::direct_read_builder(query.remaining()?)
        .http1_only()
        .build()
        .map_err(|_| "view client unavailable")?;
    let mut request = client.get(format!("{}{VIEW_PATH}", config.endpoint));
    for (name, value) in query.headers() {
        request = request.header(name, value);
    }
    let response = request
        .timeout(query.remaining()?)
        .send()
        .map_err(|_| "view transport failed")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let headers = response.headers();
    if headers.contains_key(CONTENT_ENCODING)
        || headers.contains_key(TRANSFER_ENCODING)
        || headers.get_all(CONTENT_TYPE).iter().count() != 1
        || headers
            .get(CONTENT_TYPE)
            .is_none_or(|v| v != "application/json")
        || headers.get_all(CONTENT_LENGTH).iter().count() != 1
    {
        return Err("view response framing".into());
    }
    let len = response
        .content_length()
        .filter(|n| *n > 0 && *n <= MAX_RESPONSE_BYTES as u64)
        .ok_or("invalid view size")?;
    let mut bytes = Vec::with_capacity(len as usize);
    response
        .take(len + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "view response incomplete")?;
    if bytes.len() as u64 != len {
        return Err("view length mismatch".into());
    }
    query.verify(&bytes)
}

//! Borrowed binary HTTP framing for the orthogonal routes.
//! Bodies are never converted to UTF-8 or copied into a JSON string.
use oasis7_proto::orthogonal_intent::MAX_INTENT_BYTES;

pub const MAX_HEADER_BYTES: usize = 4096;
pub const MAX_CHUNK_BODY_BYTES: usize = 262_144 + 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Intent,
    Delegate,
    Revoke,
    Resume,
    Presign,
    Upload,
}
impl Route {
    pub fn body_limit(self) -> usize {
        match self {
            Self::Resume => 0,
            Self::Upload => MAX_CHUNK_BODY_BYTES,
            _ => MAX_INTENT_BYTES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramingError {
    Invalid,
    TooLarge,
    Incomplete,
}

pub struct Request<'a> {
    pub route: Route,
    pub target: &'a str,
    pub headers: &'a str,
    pub body: &'a [u8],
}
impl Request<'_> {
    pub fn header(&self, wanted: &str) -> Result<Option<&str>, FramingError> {
        let mut found = None;
        for line in self.headers.split("\r\n").skip(1) {
            let (name, value) = line.split_once(':').ok_or(FramingError::Invalid)?;
            if name.eq_ignore_ascii_case(wanted) {
                if found.is_some() {
                    return Err(FramingError::Invalid);
                }
                found = Some(value.trim());
            }
        }
        Ok(found)
    }
    pub fn certificate(&self) -> Result<Vec<u8>, FramingError> {
        let text = self
            .header("Oasis7-Delegation")?
            .ok_or(FramingError::Invalid)?;
        let length = oasis7_proto::orthogonal_intent::SESSION_CERT_DOMAIN.len() + 180;
        if text.len() != length * 2 {
            return Err(FramingError::Invalid);
        }
        let bytes = hex::decode(text).map_err(|_| FramingError::Invalid)?;
        oasis7_proto::orthogonal_intent::SessionDelegationCert::decode(&bytes)
            .map_err(|_| FramingError::Invalid)?;
        Ok(bytes)
    }
    /// Resume retains GET/no-body semantics while its entire typed request is
    /// signed in a bounded header. No actor or epoch comes from an unsigned query.
    pub fn resume_request(
        &self,
    ) -> Result<
        oasis7_client_api::world_service::SignedReadRequest<
            oasis7_client_api::orthogonal_control::ResumeRequest,
        >,
        FramingError,
    > {
        let text = self
            .header("Oasis7-Control")?
            .ok_or(FramingError::Invalid)?;
        if text.len() > 2048 {
            return Err(FramingError::TooLarge);
        }
        let bytes = hex::decode(text).map_err(|_| FramingError::Invalid)?;
        serde_json::from_slice(&bytes).map_err(|_| FramingError::Invalid)
    }
}

/// Unknown routes belong to the existing service. A recognized target with an
/// unsupported method is rejected here, rather than falling through elsewhere.
pub fn route(method: &str, target: &str) -> Result<Option<Route>, FramingError> {
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    let selected = match path {
        "/v1/intents" => Route::Intent,
        "/v1/sessions/delegate" => Route::Delegate,
        "/v1/sessions/revoke" => Route::Revoke,
        "/v1/sessions/resume" => Route::Resume,
        "/v1/blobs/presign" => Route::Presign,
        _ if path.starts_with("/v1/blobs/upload/") => Route::Upload,
        _ => return Ok(None),
    };
    if method
        != if selected == Route::Resume {
            "GET"
        } else {
            "POST"
        }
    {
        return Err(FramingError::Invalid);
    }
    Ok(Some(selected))
}

/// Call as soon as the complete header is available, before allocating/reading
/// the declared body. Duplicate lengths and transfer coding fail closed.
pub fn declared_body_length(header: &str, selected: Route) -> Result<usize, FramingError> {
    if header.len() > MAX_HEADER_BYTES {
        return Err(FramingError::TooLarge);
    }
    let mut length = None;
    for line in header.split("\r\n").skip(1).filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(FramingError::Invalid)?;
        if name.is_empty()
            || name
                .bytes()
                .any(|b| !b.is_ascii_alphanumeric() && b != b'-')
        {
            return Err(FramingError::Invalid);
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(FramingError::Invalid);
        }
        if name.eq_ignore_ascii_case("content-length") {
            let text = value.trim();
            if length.is_some() || text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(FramingError::Invalid);
            }
            let parsed = text.parse::<usize>().map_err(|_| FramingError::TooLarge)?;
            if parsed > selected.body_limit() {
                return Err(FramingError::TooLarge);
            }
            length = Some(parsed);
        }
    }
    match (selected, length) {
        (Route::Resume, None) => Ok(0),
        (_, Some(value)) => Ok(value),
        _ => Err(FramingError::Invalid),
    }
}

pub fn parse(bytes: &[u8]) -> Result<Option<Request<'_>>, FramingError> {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").ok_or(
        if bytes.len() > MAX_HEADER_BYTES {
            FramingError::TooLarge
        } else {
            FramingError::Incomplete
        },
    )?;
    if end + 4 > MAX_HEADER_BYTES {
        return Err(FramingError::TooLarge);
    }
    let headers = std::str::from_utf8(&bytes[..end]).map_err(|_| FramingError::Invalid)?;
    let mut first = headers
        .split("\r\n")
        .next()
        .ok_or(FramingError::Invalid)?
        .split(' ');
    let method = first.next().ok_or(FramingError::Invalid)?;
    let target = first.next().ok_or(FramingError::Invalid)?;
    if first.next() != Some("HTTP/1.1") || first.next().is_some() || !target.starts_with('/') {
        return Err(FramingError::Invalid);
    }
    let Some(selected) = route(method, target)? else {
        return Ok(None);
    };
    if target.contains('?') {
        return Err(FramingError::Invalid);
    }
    let length = declared_body_length(headers, selected)?;
    let body = &bytes[end + 4..];
    if body.len() < length {
        return Err(FramingError::Incomplete);
    }
    if body.len() != length {
        return Err(FramingError::Invalid);
    }
    Ok(Some(Request {
        route: selected,
        target,
        headers,
        body,
    }))
}

#[derive(Debug)]
pub struct HttpError {
    pub status: u16,
    pub message: String,
}
impl From<String> for HttpError {
    fn from(message: String) -> Self {
        Self {
            status: 400,
            message,
        }
    }
}
impl From<&str> for HttpError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl From<FramingError> for HttpError {
    fn from(error: FramingError) -> Self {
        Self {
            status: if error == FramingError::TooLarge {
                413
            } else {
                400
            },
            message: format!("{error:?}"),
        }
    }
}
impl From<crate::orthogonal_gateway::GatewayError> for HttpError {
    fn from(error: crate::orthogonal_gateway::GatewayError) -> Self {
        Self {
            status: error.http_status(),
            message: format!("{error:?}"),
        }
    }
}
impl From<oasis7_runtime::stage_s1::host_contract::HostAdmissionError> for HttpError {
    fn from(error: oasis7_runtime::stage_s1::host_contract::HostAdmissionError) -> Self {
        use oasis7_runtime::stage_s1::host_contract::HostAdmissionError::*;
        let status = match &error {
            Invalid(_) => 400,
            Unauthorized(_) => 403,
            Sequence(_) => 409,
            Execution(_) => 422,
            Persistence(_) | RecoveryRequired => 503,
        };
        Self {
            status,
            message: format!("{error:?}"),
        }
    }
}

struct PendingUpload {
    upload: crate::orthogonal_gateway::BlobUpload,
    actor: [u8; 32],
    epoch: u32,
    certificate_digest: [u8; 32],
    expires: u64,
    remaining: u32,
    next_chunk: u32,
    nonce: u64,
    request_digest: String,
}

/// A listener owns one of these beside its existing sole-writer Host. There is
/// no internal World constructor and no independent session/sequence ledger.
pub struct Service<H> {
    pub host: H,
    world: [u8; 16],
    blobs: crate::orthogonal_gateway::BlobGateway,
    uploads: std::collections::HashMap<[u8; 16], PendingUpload>,
}
impl<H: oasis7_runtime::stage_s1::host_contract::StageS1AdmissionHost> Service<H> {
    pub fn new(host: H, world: [u8; 16], blobs: crate::orthogonal_gateway::BlobGateway) -> Self {
        Self {
            host,
            world,
            blobs,
            uploads: std::collections::HashMap::with_capacity(16),
        }
    }
    pub fn handle(&mut self, bytes: &[u8]) -> Result<Option<serde_json::Value>, HttpError> {
        let Some(request) = parse(bytes)? else {
            return Ok(None);
        };
        let value = match request.route {
            Route::Presign => self.presign(&request)?,
            Route::Upload => self.upload(&request)?,
            Route::Intent => {
                let certificate = request.certificate()?;
                let result = crate::orthogonal_host_gateway::admit_intent(
                    &mut self.host,
                    self.world,
                    request.body,
                    &certificate,
                    &self.blobs,
                )?;
                serde_json::json!({"current_tick":result.current_tick,
                    "slot":slot_json(result.slot),"repeated":result.repeated})
            }
            Route::Delegate | Route::Revoke => {
                let result = if request.route == Route::Delegate {
                    crate::orthogonal_host_gateway::register_session(
                        &mut self.host,
                        self.world,
                        request.body,
                    )
                } else {
                    crate::orthogonal_host_gateway::revoke_session(
                        &mut self.host,
                        self.world,
                        request.body,
                    )
                }?;
                serde_json::json!({"current_tick":result.current_tick,
                    "actor_pubkey":hex::encode(result.actor_pubkey),
                    "session_epoch":result.session_epoch,
                    "receipt_hash":hex::encode(result.receipt_hash),"repeated":result.repeated})
            }
            Route::Resume => {
                let certificate = request.certificate()?;
                let signed = request.resume_request()?;
                let result = crate::orthogonal_host_gateway::resume(
                    &self.host,
                    self.world,
                    &certificate,
                    &signed,
                )?;
                serde_json::json!({"current_tick":result.current_tick,"slot":result.slot.map(slot_json)})
            }
        };
        Ok(Some(value))
    }
    /// A token is issued only after a registered session signed all metadata.
    /// It authorizes that upload alone; each chunk rechecks current authority.
    pub fn presign(&mut self, request: &Request<'_>) -> Result<serde_json::Value, HttpError> {
        let certificate = request.certificate()?;
        let signed: oasis7_client_api::world_service::SignedReadRequest<
            oasis7_client_api::orthogonal_control::PresignRequest,
        > = serde_json::from_slice(request.body).map_err(|e| e.to_string())?;
        let authority = crate::orthogonal_host_gateway::authorize_presign(
            &self.host,
            self.world,
            &certificate,
            &signed,
        )?;
        self.uploads
            .retain(|_, upload| upload.expires >= authority.current_tick);
        let request_digest = oasis7_client_api::world_service::request_digest(
            crate::orthogonal_gateway::PRESIGN_PATH,
            &signed.request,
        )?;
        for (token, pending) in &self.uploads {
            if pending.actor == signed.request.actor_pubkey
                && pending.epoch == signed.request.session_epoch
                && pending.nonce == signed.request.nonce
            {
                if pending.request_digest != request_digest {
                    return Err(HttpError {
                        status: 409,
                        message: "presign nonce reused for another request".into(),
                    });
                }
                return Ok(
                    serde_json::json!({"already_present":false,"upload_token":hex::encode(token)}),
                );
            }
        }
        let result = self.blobs.presign(
            signed.request.cid,
            signed.request.proof_root,
            signed.request.byte_len,
            authority.current_tick,
        )?;
        match result {
            crate::orthogonal_gateway::PresignResult::AlreadyPresent => {
                Ok(serde_json::json!({"already_present": true}))
            }
            crate::orthogonal_gateway::PresignResult::Upload(upload) => {
                if self.uploads.len() == 16 {
                    return Err(HttpError {
                        status: 429,
                        message: "upload capacity".into(),
                    });
                }
                let mut token = [0; 16];
                getrandom::fill(&mut token).map_err(|e| e.to_string())?;
                if self.uploads.contains_key(&token) {
                    return Err("upload token collision".into());
                }
                let expires = authority
                    .current_tick
                    .checked_add(600)
                    .ok_or("upload expiry overflow")?
                    .min(
                        oasis7_proto::orthogonal_intent::SessionDelegationCert::decode(
                            &certificate,
                        )
                        .map_err(|_| "certificate encoding")?
                        .expires_at_tick,
                    );
                self.uploads.insert(
                    token,
                    PendingUpload {
                        upload,
                        actor: signed.request.actor_pubkey,
                        epoch: signed.request.session_epoch,
                        certificate_digest: authority.certificate_digest,
                        expires,
                        remaining: signed.request.byte_len,
                        next_chunk: 0,
                        nonce: signed.request.nonce,
                        request_digest,
                    },
                );
                Ok(serde_json::json!({"already_present": false,"upload_token":hex::encode(token)}))
            }
        }
    }
    /// Wire: LE32 chunk index, u8 sibling count, fixed 32-byte siblings, raw
    /// chunk. At most 14 siblings cover the u32 total-length wire contract.
    pub fn upload(&mut self, request: &Request<'_>) -> Result<serde_json::Value, HttpError> {
        let text = request
            .target
            .strip_prefix("/v1/blobs/upload/")
            .ok_or("upload path")?;
        if text.len() != 32 {
            return Err("upload token length".into());
        }
        let mut token = [0; 16];
        hex::decode_to_slice(text, &mut token).map_err(|e| e.to_string())?;
        // Consuming the slot also ensures a failed proof drops its temporary
        // file/stream permit, rather than retaining poisoned uploads forever.
        let mut pending = self.uploads.remove(&token).ok_or("unknown upload")?;
        let authority = self
            .host
            .authority_view(self.world, pending.actor)?
            .ok_or("session unavailable")?;
        if !authority.active
            || authority.active_session_epoch != pending.epoch
            || authority.certificate_digest != pending.certificate_digest
            || authority.current_tick > pending.expires
            || authority.allowed_scope_mask & oasis7_proto::orthogonal_intent::SCOPE_BLOB_UPLOAD
                == 0
        {
            return Err(HttpError {
                status: 403,
                message: "upload authority expired or revoked".into(),
            });
        }
        let body = request.body;
        if body.len() < 5 {
            return Err("chunk header".into());
        }
        let index = u32::from_le_bytes(body[..4].try_into().map_err(|_| "chunk index")?);
        let count = usize::from(body[4]);
        if count > 14 || index != pending.next_chunk {
            return Err("chunk sequence or proof length".into());
        }
        let payload_offset = 5 + count * 32;
        let expected = pending.remaining.min(262_144) as usize;
        if body.len() != payload_offset + expected {
            return Err("chunk byte length".into());
        }
        let mut proof = [[0; 32]; 14];
        for (target, source) in proof
            .iter_mut()
            .zip(body[5..payload_offset].chunks_exact(32))
        {
            target.copy_from_slice(source);
        }
        pending
            .upload
            .push_chunk(&body[payload_offset..], &proof[..count])?;
        pending.remaining -= expected as u32;
        pending.next_chunk += 1;
        if pending.remaining == 0 {
            pending.upload.finish(authority.current_tick)?;
            Ok(serde_json::json!({"complete":true}))
        } else {
            self.uploads.insert(token, pending);
            Ok(serde_json::json!({"complete":false}))
        }
    }
}

fn slot_json(slot: oasis7_runtime::stage_s1::dedup_table::DedupSlot64) -> serde_json::Value {
    serde_json::json!({"last_seq":slot.last_seq,"session_epoch":slot.session_epoch,
        "outcome_code":slot.outcome_code,"last_active_window":slot.last_active_window,
        "actor_key_digest":hex::encode(slot.actor_key_digest),"receipt_hash":hex::encode(slot.receipt_hash)})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_body_is_borrowed_and_framing_is_unambiguous() {
        let mut raw = b"POST /v1/blobs/upload/token HTTP/1.1\r\nContent-Length: 3\r\n\r\n".to_vec();
        raw.extend([0xff, 0, 0xfe]);
        let request = parse(&raw).unwrap().unwrap();
        assert_eq!(request.body, [0xff, 0, 0xfe]);
        assert_eq!(request.body.as_ptr(), raw[raw.len() - 3..].as_ptr());
        raw.push(0);
        assert!(matches!(parse(&raw), Err(FramingError::Invalid)));
    }
    #[test]
    fn lengths_are_rejected_before_any_body_is_present() {
        for (header, expected) in [
            (
                "POST /v1/intents HTTP/1.1\r\nContent-Length: 4097",
                FramingError::TooLarge,
            ),
            (
                "POST /v1/intents HTTP/1.1\r\nContent-Length: 0\r\nContent-Length: 0",
                FramingError::Invalid,
            ),
            (
                "POST /v1/intents HTTP/1.1\r\nTransfer-Encoding: chunked",
                FramingError::Invalid,
            ),
            (
                "POST /v1/intents HTTP/1.1\r\nContent-Length: +1",
                FramingError::Invalid,
            ),
        ] {
            assert_eq!(declared_body_length(header, Route::Intent), Err(expected));
        }
        assert!(route("GET", "/v1/intents").is_err());
        assert_eq!(route("POST", "/legacy").unwrap(), None);
    }
}

impl From<crate::orthogonal_host_gateway::AdmissionError> for HttpError {
    fn from(error: crate::orthogonal_host_gateway::AdmissionError) -> Self {
        match error {
            crate::orthogonal_host_gateway::AdmissionError::Host(error) => error.into(),
            crate::orthogonal_host_gateway::AdmissionError::Blob(error) => error.into(),
        }
    }
}

#[cfg(test)]
mod service_tests {
    use super::*;
    use oasis7_runtime::stage_s1::host_contract::*;
    struct Authority(SessionAuthorityView);
    impl StageS1AdmissionHost for Authority {
        fn authority_view(
            &self,
            _: [u8; 16],
            _: [u8; 32],
        ) -> Result<Option<SessionAuthorityView>, HostAdmissionError> {
            Ok(Some(self.0))
        }
        fn admit_verified(
            &mut self,
            _: VerifiedIntent<'_>,
        ) -> Result<DurableIntentResult, HostAdmissionError> {
            unreachable!()
        }
        fn resume(
            &self,
            _: [u8; 16],
            _: [u8; 32],
            _: u32,
        ) -> Result<ResumeView, HostAdmissionError> {
            unreachable!()
        }
        fn register_session(
            &mut self,
            _: &[u8],
        ) -> Result<AuthorityOperationResult, HostAdmissionError> {
            unreachable!()
        }
        fn revoke_session(
            &mut self,
            _: &[u8],
        ) -> Result<AuthorityOperationResult, HostAdmissionError> {
            unreachable!()
        }
    }
    #[test]
    fn presign_retry_reuses_token_and_conflicting_nonce_is_rejected() {
        use ed25519_dalek::SigningKey;
        use oasis7_client_api::{
            orthogonal_control::PresignRequest, world_service::sign_read_request,
        };
        use oasis7_proto::{memory_budget::MemoryBudget, orthogonal_intent::*};
        let master = SigningKey::from_bytes(&[51; 32]);
        let session = SigningKey::from_bytes(&[52; 32]);
        let mut cert = SessionDelegationCert {
            world_id: [1; 16],
            actor_id: master.verifying_key().to_bytes(),
            session_pubkey: session.verifying_key().to_bytes(),
            session_epoch: 0,
            issued_at_tick: 0,
            expires_at_tick: 100,
            allowed_scope_mask: SCOPE_BLOB_UPLOAD,
            max_quota_spend: 100,
            master_signature: [0; 64],
        };
        cert.sign(&master).unwrap();
        let host = Authority(SessionAuthorityView {
            active: true,
            active_session_epoch: 0,
            session_pubkey: cert.session_pubkey,
            certificate_digest: *blake3::hash(&cert.encode()).as_bytes(),
            allowed_scope_mask: SCOPE_BLOB_UPLOAD,
            cumulative_quota_spend: 0,
            max_quota_spend: 100,
            current_tick: 10,
        });
        let root = std::env::temp_dir().join(format!("o7-http-service-{}", std::process::id()));
        let blobs = crate::orthogonal_gateway::BlobGateway::prepare(
            oasis7_cas::LocalCasStore::new(&root),
            &MemoryBudget::new(16 * 1024 * 1024, 0).unwrap(),
            [1; 16],
            [],
            10,
        )
        .unwrap();
        let mut service = Service::new(host, [1; 16], blobs);
        let mut control = PresignRequest {
            world_wire_id: [1; 16],
            actor_pubkey: cert.actor_id,
            session_epoch: 0,
            nonce: 1,
            cid: [9; 32],
            byte_len: 1,
            kind: BlobKind::Blueprint as u8,
            proof_root: [8; 32],
        };
        let encode = |control: &PresignRequest| {
            let signed = sign_read_request(
                crate::orthogonal_gateway::PRESIGN_PATH,
                control,
                &hex::encode(session.to_bytes()),
            )
            .unwrap();
            let body = serde_json::to_vec(&signed).unwrap();
            let mut request=format!("POST /v1/blobs/presign HTTP/1.1\r\nContent-Length: {}\r\nOasis7-Delegation: {}\r\n\r\n",body.len(),hex::encode(cert.encode())).into_bytes();
            request.extend(body);
            request
        };
        let raw = encode(&control);
        let first = service.handle(&raw).unwrap().unwrap();
        for _ in 0..32 {
            assert_eq!(service.handle(&raw).unwrap().unwrap(), first);
        }
        assert_eq!(service.uploads.len(), 1);
        control.proof_root[0] ^= 1;
        assert_eq!(service.handle(&encode(&control)).unwrap_err().status, 409);
        assert_eq!(service.uploads.len(), 1);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }
}

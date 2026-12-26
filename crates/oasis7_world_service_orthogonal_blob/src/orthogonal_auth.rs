//! Strict controls over the borrowed canonical World; this module never commits it.
use oasis7_client_api::{
    orthogonal_control::{self, AuthorityRequest, PRESIGN_PATH, PresignRequest, ResumeRequest},
    orthogonal_response::{
        self, ControlKind, ControlResponse, ControlResult, ExpectedResponse, SessionAuthority,
    },
    world_service::{
        SignedReadRequest, SignedServiceResponse, WorldIdentity,
        private_goal::verify_owner_signature_strict,
    },
};
use oasis7_proto::orthogonal_intent::{
    OrthogonalSessionLoan, OrthogonalSessionWorld, SCOPE_BLOB_UPLOAD, SCOPE_PROJECTION_READ,
    SessionAuthorityView, SessionDelegationCert, world_wire_id,
};
use serde::{Serialize, de::DeserializeOwned};
type Result<T> = std::result::Result<T, String>;
/// Decode directly into the closed resume schema. A bounded byte slice
/// can still expand into thousands of nodes in a generic JSON value tree.
/// Both this envelope and ResumeRequest reject duplicates and unknown keys.
pub(crate) fn decode_resume(raw: &[u8]) -> Result<SignedReadRequest<ResumeRequest>> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Envelope {
        request: ResumeRequest,
        subject_public_key: String,
        signature_hex: String,
    }
    if raw.len() > orthogonal_control::MAX_CONTROL_BYTES {
        return Err("control JSON malformed".into());
    }
    let signed: Envelope = serde_json::from_slice(raw).map_err(|_| "control JSON malformed")?;
    Ok(SignedReadRequest {
        request: signed.request,
        subject_public_key: signed.subject_public_key,
        signature_hex: signed.signature_hex,
    })
}

/// The owner must supply its durable Host commit tick, never WorldTime or request claims.
pub struct WorldAuthority<'a> {
    world: OrthogonalSessionLoan<'a>,
    identity: WorldIdentity,
    tick: u64,
}
/// A verified resume request and its exact response-binding bytes. The writer
/// must recheck the session at its own current height before reading history.
pub struct AuthorizedResume<'wire> {
    original: &'wire [u8],
    request: ResumeRequest,
    session: SessionAuthorityView,
}
impl AuthorizedResume<'_> {
    pub fn original(&self) -> &[u8] {
        self.original
    }
    pub fn request(&self) -> &ResumeRequest {
        &self.request
    }
    pub fn session(&self) -> &SessionAuthorityView {
        &self.session
    }
}

pub struct AuthorizedBlob {
    request: PresignRequest,
    certificate: Vec<u8>,
    original_digest: [u8; 32],
}
impl AuthorizedBlob {
    pub fn request(&self) -> &PresignRequest {
        &self.request
    }
    pub fn original_digest(&self) -> [u8; 32] {
        self.original_digest
    }
}
impl<'a> WorldAuthority<'a> {
    pub fn at_host_tick<W: OrthogonalSessionWorld + ?Sized>(
        world: &'a W,
        tick: u64,
    ) -> Result<Self> {
        Self::from_session_reader(OrthogonalSessionLoan::new(
            world.as_dyn_session_world(),
            tick,
        ))
    }

    // dark: #8601
    pub fn from_session_reader(world: impl Into<OrthogonalSessionLoan<'a>>) -> Result<Self> {
        let world = world.into();
        let tick = world.tick();
        let (name, genesis) = world.identity();
        let identity = WorldIdentity {
            world_id: name.to_owned(),
            genesis_digest: genesis.ok_or("missing World genesis")?.to_owned(),
        };
        identity.validate().map_err(|e| e.to_string())?;
        Ok(Self {
            world,
            identity,
            tick,
        })
    }
    pub fn identity(&self) -> &WorldIdentity {
        &self.identity
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn wire_id(&self) -> [u8; 16] {
        world_wire_id(&self.identity.world_id, &self.identity.genesis_digest)
    }
    fn view(&self, actor: [u8; 32]) -> Result<Option<SessionAuthorityView>> {
        let view = self.world.session_authority_view(self.wire_id(), actor)?;
        // The signed response, projection and CAS ticket all name this host
        // height. Never relabel a stale registry row with a newer height.
        if view.is_some_and(|row| row.current_tick != self.tick) {
            return Err("session authority height differs".into());
        }
        Ok(view)
    }
    fn session(
        &self,
        certificate: &[u8],
        world: [u8; 16],
        actor: [u8; 32],
        epoch: u32,
        scope: u64,
    ) -> Result<SessionAuthorityView> {
        let decoded = SessionDelegationCert::decode_borrowed(certificate)
            .map_err(|_| "certificate encoding")?;
        let cert = decoded.certificate();
        let view = self.view(actor)?.ok_or("unregistered actor")?;
        // A decoded certificate has an exact domain and fixed-width fields.
        // Its input bytes already have the canonical certificate encoding.
        if world != self.wire_id()
            || cert.world_id != world
            || cert.actor_id != actor
            || cert.session_epoch != epoch
            || !view.active
            || view.active_session_epoch != epoch
            || view.session_pubkey != cert.session_pubkey
            || view.certificate_digest != *blake3::hash(certificate).as_bytes()
            || view.allowed_scope_mask != cert.allowed_scope_mask
            || view.max_quota_spend != cert.max_quota_spend
            || view.allowed_scope_mask & scope != scope
            || view.cumulative_quota_spend > view.max_quota_spend
        {
            return Err("registered session differs".into());
        }
        decoded
            .verify(self.tick, epoch, scope, view.cumulative_quota_spend)
            .map_err(|_| "delegation invalid")?;
        Ok(view)
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn gameplay_session(
        &self,
        intent: &oasis7_proto::orthogonal_intent::IntentEnvelope,
        certificate: &[u8],
    ) -> Result<SessionAuthorityView> {
        let session = self.session(
            certificate,
            intent.world_id,
            intent.actor_id,
            intent.session_epoch,
            oasis7_proto::orthogonal_intent::SCOPE_GAMEPLAY,
        )?;
        intent
            .verify_session_signature_with_key(session.session_pubkey)
            .map_err(|_| "intent signature")?;
        // The Host alone classifies retry, expiry, asset availability and spend.
        Ok(session)
    }

    fn control<T: Serialize + DeserializeOwned>(
        &self,
        raw: &[u8],
        path: &str,
    ) -> Result<SignedReadRequest<T>> {
        let signed = orthogonal_control::decode_control::<T>(raw)?;
        Self::verify_control(path, &signed)?;
        Ok(signed)
    }
    fn verify_control<T: Serialize>(path: &str, signed: &SignedReadRequest<T>) -> Result<()> {
        verify_owner_signature_strict(
            path,
            &signed.request,
            &signed.subject_public_key,
            &signed.signature_hex,
        )
    }
    pub fn authority_response(
        &self,
        raw: &[u8],
        service_public_key: &str,
        secret: &str,
    ) -> Result<SignedServiceResponse<ControlResponse>> {
        let signed = self.control::<AuthorityRequest>(raw, ControlKind::Authority.path())?;
        let request = signed.request;
        if request.world_wire_id != self.wire_id()
            || request.nonce.get() == 0
            || signed.subject_public_key != hex::encode(request.actor_pubkey)
        {
            return Err("authority subject differs".into());
        }
        let view = self.view(request.actor_pubkey)?;
        let result = ControlResult::Authority {
            actor_pubkey: request.actor_pubkey,
            next_registration_epoch: view.map_or(Some(0), |v| v.next_registration_epoch),
            next_revocation_nonce: view
                .map_or(Some(1), |v| v.next_revocation_nonce)
                .map(Into::into),
            authority: view.map(SessionAuthority::from),
        };
        let expected = ExpectedResponse::new(
            ControlKind::Authority,
            self.identity.clone(),
            service_public_key.into(),
            raw,
        )?;
        orthogonal_response::sign_response(&expected, self.tick, result, secret)
    }
    pub fn authorize_blob(&self, raw: &[u8], certificate: &[u8]) -> Result<AuthorizedBlob> {
        let signed = self.control::<PresignRequest>(raw, PRESIGN_PATH)?;
        let request = signed.request;
        if request.nonce.get() == 0
            || request.byte_len == 0
            || ![
                oasis7_proto::orthogonal_intent::BlobKind::WasmModule,
                oasis7_proto::orthogonal_intent::BlobKind::Blueprint,
                oasis7_proto::orthogonal_intent::BlobKind::AgentArchive,
            ]
            .into_iter()
            .any(|kind| kind as u8 == request.kind)
        {
            return Err("presign metadata invalid".into());
        }
        let view = self.session(
            certificate,
            request.world_wire_id,
            request.actor_pubkey,
            request.session_epoch,
            SCOPE_BLOB_UPLOAD,
        )?;
        if signed.subject_public_key != hex::encode(view.session_pubkey) {
            return Err("session signing key differs".into());
        }
        Ok(AuthorizedBlob {
            request,
            certificate: certificate.to_vec(),
            original_digest: *blake3::hash(raw).as_bytes(),
        })
    }
    pub fn refresh_blob(&self, request: &AuthorizedBlob) -> Result<()> {
        let r = &request.request;
        self.session(
            &request.certificate,
            r.world_wire_id,
            r.actor_pubkey,
            r.session_epoch,
            SCOPE_BLOB_UPLOAD,
        )
        .map(|_| ())
    }
    /// Authenticates a ledger read only; no slot is converted into historical proofs.
    pub fn authorize_resume(&self, raw: &[u8], certificate: &[u8]) -> Result<ResumeRequest> {
        Ok(self.authorize_resume_original(raw, certificate)?.request)
    }

    pub fn authorize_resume_original<'wire>(
        &self,
        raw: &'wire [u8],
        certificate: &[u8],
    ) -> Result<AuthorizedResume<'wire>> {
        let signed = decode_resume(raw)?;
        Self::verify_control(ControlKind::Resume.path(), &signed)?;
        let r = signed.request;
        let view = self.session(
            certificate,
            r.world_wire_id,
            r.actor_pubkey,
            r.session_epoch,
            SCOPE_PROJECTION_READ,
        )?;
        if r.nonce.get() == 0
            || r.requested_session_epoch > r.session_epoch
            || signed.subject_public_key != hex::encode(view.session_pubkey)
        {
            return Err("resume subject differs".into());
        }
        Ok(AuthorizedResume {
            original: raw,
            request: r,
            session: view,
        })
    }
}

/// Owned read precheck, not a commit or historical ledger proof.
pub struct AuthorizedBlobRead {
    request: orthogonal_control::BlobReadRequest,
    certificate: Vec<u8>,
}
impl AuthorizedBlobRead {
    pub fn request(&self) -> &orthogonal_control::BlobReadRequest {
        &self.request
    }
}
impl WorldAuthority<'_> {
    pub fn authorize_blob_read(
        &self,
        raw: &[u8],
        certificate: &[u8],
    ) -> Result<AuthorizedBlobRead> {
        let signed =
            orthogonal_control::decode_control::<orthogonal_control::BlobReadRequest>(raw)?;
        self.authorize_signed_blob_read(signed, certificate)
    }

    pub(crate) fn authorize_signed_blob_read(
        &self,
        signed: SignedReadRequest<orthogonal_control::BlobReadRequest>,
        certificate: &[u8],
    ) -> Result<AuthorizedBlobRead> {
        let path = orthogonal_control::blob_read_path(&signed.request.cid);
        Self::verify_control(&path, &signed)?;
        let r = signed.request;
        let view = self.session(
            certificate,
            r.world_wire_id,
            r.actor_pubkey,
            r.session_epoch,
            SCOPE_PROJECTION_READ,
        )?;
        if r.nonce.get() == 0
            || r.byte_len == 0
            || signed.subject_public_key != hex::encode(view.session_pubkey)
        {
            return Err("blob read subject differs".into());
        }
        Ok(AuthorizedBlobRead {
            request: r,
            certificate: certificate.to_vec(),
        })
    }
    pub fn refresh_blob_read(&self, token: &AuthorizedBlobRead) -> Result<()> {
        let r = &token.request;
        self.session(
            &token.certificate,
            r.world_wire_id,
            r.actor_pubkey,
            r.session_epoch,
            SCOPE_PROJECTION_READ,
        )
        .map(|_| ())
    }
}

impl WorldAuthority<'_> {
    /// The request must be signed by the live session key. The audience is
    /// the certificate master, never a caller-selected projection subject.
    // dark: #8602
    pub fn authorize_session_view(
        &self,
        raw: &[u8],
        certificate: &[u8],
    ) -> Result<(orthogonal_control::SessionViewRequest, SessionAuthorityView)> {
        let signed = self.control::<orthogonal_control::SessionViewRequest>(
            raw,
            oasis7_client_api::world_service::VIEW_PATH,
        )?;
        let request = signed.request;
        if request.nonce.get() == 0 || request.agent_id.is_empty() || request.agent_id.len() > 256 {
            return Err("invalid view query".into());
        }
        let row = self.session(
            certificate,
            request.world_wire_id,
            request.actor_pubkey,
            request.session_epoch,
            SCOPE_PROJECTION_READ,
        )?;
        if signed.subject_public_key != hex::encode(row.session_pubkey) {
            return Err("view signer differs".into());
        }
        Ok((request, row))
    }
}

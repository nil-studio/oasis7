//! Shared TLS listener. Session controls and authorized CAS operations
//! borrow one writer and admission pool. No default bind or World copy.
use super::super::factory_runtime::local_gateway::GatewayError;
use super::*;
use ed25519_dalek::SigningKey;
use oasis7_cas::{
    LocalCasStore,
    verified_retention::{BlobDescriptor, Recovery},
};
use oasis7_world_service::{
    orthogonal_auth::WorldAuthority,
    orthogonal_blob::{BlobError, BlobProvider, CurrentWorld, TransferPool},
    orthogonal_blob_data_http::{
        BlobDataHttp, NativeControl, NativeDataListener, NativeTlsProfile,
    },
    orthogonal_blob_read_http::NativeResumeReply,
};
use std::{cell::RefCell, time::Duration};

// dark: #8601
pub(in super::super) struct ResumeOwner<'host, 'lock>(
    RefCell<SessionHost<'host, 'lock>>,
    BlobProvider,
);

impl<'host, 'lock> ResumeOwner<'host, 'lock> {
    // Observe the live paged writer only between completed test requests.
    #[cfg(test)]
    pub(super) fn paged_writer_cut<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Option<super::crash_tests::indexed::WriterCut> {
        match &mut *self.0.borrow_mut() {
            SessionHost::Paged(host, _) => Some(super::crash_tests::indexed::writer_cut(host, ctx)),
            SessionHost::Hot(_) => None,
        }
    }

    // dark: #8601
    pub(in super::super) fn recover<C: FnMut() -> bool>(
        host: &'host mut PaidGameplayHost<'lock>,
        store: LocalCasStore,
        proof: Recovery<impl IntoIterator<Item = BlobDescriptor>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        Self::recover_for(SessionHost::Hot(host), store, proof, ctx)
    }
    // dark: #8601
    pub(in super::super) fn recover_paged<C: FnMut() -> bool>(
        host: &'host mut super::super::factory_runtime::FactoryHost<'lock>,
        profile: &'host dyn Fn() -> oasis7_runtime::stage_s1_batch::FactoryProfile<'host>,
        store: LocalCasStore,
        proof: Recovery<impl IntoIterator<Item = BlobDescriptor>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        Self::recover_for(SessionHost::Paged(host, profile), store, proof, ctx)
    }
    fn recover_for<C: FnMut() -> bool>(
        host: SessionHost<'host, 'lock>,
        store: LocalCasStore,
        proof: Recovery<impl IntoIterator<Item = BlobDescriptor>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        if !host.uses_budget(ctx.memory_budget()) {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let current = host.authority()?;
        let tick = current.tick();
        let identity = current.identity().clone();
        // The recovery owner supplies the full durable asset closure.
        // Never relabel an older closure with the latest Host checkpoint.
        if proof.checkpoint.commit_tick != tick
            || proof.checkpoint.root_digest != ctx.root_digest(host.roots()).map_err(persistence)?
        {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let provider = BlobProvider::recover(
            store,
            TransferPool::new(ctx.memory_budget().clone()),
            identity,
            Some(proof),
            tick,
        )
        .map_err(|_| HostAdmissionError::RecoveryRequired)?;
        Ok(Self(RefCell::new(host), provider))
    }
}

impl CurrentWorld for ResumeOwner<'_, '_> {
    fn with_current<T>(
        &self,
        read: impl FnOnce(&WorldAuthority<'_>) -> oasis7_world_service::orthogonal_blob::Result<T>,
    ) -> oasis7_world_service::orthogonal_blob::Result<T> {
        let host = self
            .0
            .try_borrow()
            .map_err(|_| BlobError::AdmissionExpired)?;
        let current = host.authority().map_err(|_| BlobError::AdmissionExpired)?;
        read(&current)
    }
}

// dark: #8601
pub(in super::super) struct ResumeHttp<'a, 'host, 'lock> {
    reader: BlobDataHttp<'a, ResumeOwner<'host, 'lock>>,
    owner: &'a ResumeOwner<'host, 'lock>,
    service: &'a SigningKey,
    #[cfg(test)]
    pub(super) before_ack: Option<&'a AckProbe>,
}

#[cfg(test)]
type AckProbe = dyn Fn(&[u8]);

impl<'a, 'host, 'lock> ResumeHttp<'a, 'host, 'lock> {
    // dark: #8601
    pub(in super::super) fn new(
        owner: &'a ResumeOwner<'host, 'lock>,
        service: &'a SigningKey,
        timeout: Duration,
    ) -> Result<Self, String> {
        Self::new_with_origins(owner, service, Vec::new(), timeout)
    }

    pub(in super::super) fn new_with_origins(
        owner: &'a ResumeOwner<'host, 'lock>,
        service: &'a SigningKey,
        origins: Vec<String>,
        timeout: Duration,
    ) -> Result<Self, String> {
        let public = hex::encode(service.verifying_key().to_bytes());
        let reader = BlobDataHttp::new(&owner.1, owner, service, public, origins, timeout)?;
        Ok(Self {
            reader,
            owner,
            service,
            #[cfg(test)]
            before_ack: None,
        })
    }

    /// The input must already have a transport deadline. Release the mutable
    /// writer borrow before the caller starts response I/O.
    // dark: #8601
    pub(in super::super) fn prepare<C: FnMut() -> bool>(
        &self,
        input: &mut impl io::Read,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<NativeResumeReply<'_>, u16> {
        self.reader.prepare_native_resume(input, |original, body| {
            self.sign(original, body, work, limits, ctx)
        })
    }

    /// Enables CAS, intent and resume. Only the paged writer accepts session writes.
    // dark: #8601
    pub(in super::super) fn listen_with_gameplay_and_cas<'s>(
        &'s self,
        listener: std::net::TcpListener,
        profile: &'s NativeTlsProfile,
        authority: &'s str,
        assets_browser: &'s [(&'s str, &'s [u8])],
    ) -> Result<GameplayListener<'s, 'a, 'host, 'lock>, u16> {
        Ok(GameplayListener {
            endpoint: NativeDataListener::new(listener, &self.reader, profile, authority)?
                .with_browser(assets_browser)?,
            http: self,
        })
    }

    fn submit<C: FnMut() -> bool>(
        &self,
        request: NativeControl<'_>,
        body: &mut [u8],
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<usize, u16> {
        use oasis7_client_api::orthogonal_response::{
            ControlKind, ControlResult, ExpectedResponse, MAX_RESPONSE_BYTES, sign_response,
        };
        let (kind, original) = match &request {
            NativeControl::Authority(raw) => return self.read_session(raw, None, body, ctx),
            NativeControl::View(raw, cert) => return self.read_session(raw, Some(cert), body, ctx),
            NativeControl::Resume(original) => return self.sign(original, body, work, limits, ctx),
            NativeControl::Intent(intent) => (ControlKind::Intent, intent.original()),
            NativeControl::Register(bytes, _) => (ControlKind::Register, *bytes),
            NativeControl::Revoke(bytes, _) => (ControlKind::Revoke, *bytes),
        };
        let mut host = self.owner.0.try_borrow_mut().map_err(|_| 503_u16)?;
        if !host.uses_budget(ctx.memory_budget()) || body.len() != MAX_RESPONSE_BYTES {
            return Err(503);
        }
        // Prepay the fixed receipt, canonical signing and strict self-check
        // before admitting a write. A lost reply remains retryable by original.
        let _scratch = ctx
            .memory_budget()
            .reserve_ordinary(4 * MAX_RESPONSE_BYTES)
            .map_err(|_| 429_u16)?;
        ctx.charge_work(65536, (4 * MAX_RESPONSE_BYTES) as u64)
            .map_err(|_| 503_u16)?;
        let authority = host.authority().map_err(|_| 503_u16)?;
        let expected = ExpectedResponse::new(
            kind,
            authority.identity().clone(),
            hex::encode(self.service.verifying_key().to_bytes()),
            original,
        )
        .map_err(|_| 503_u16)?;
        // Session writes are enabled only for the indexed owner.
        // No transport claim can replace the current writer's signature check.
        let result = match (&mut *host, request) {
            (SessionHost::Hot(h), NativeControl::Intent(intent)) => h
                .submit_with_durability_probe(
                    PaidSubmission::Native(&intent),
                    work,
                    limits,
                    ctx,
                    #[cfg(test)]
                    |_, _| {},
                )
                .map(ControlResult::Intent),
            (SessionHost::Paged(h, profile), NativeControl::Intent(intent)) => h
                .submit_native(&intent, profile(), work, limits, ctx)
                .map(ControlResult::Intent),
            (SessionHost::Paged(h, profile), NativeControl::Register(bytes, scope)) => h
                .submit_authority(
                    SessionAuthorityOriginal::Register(bytes),
                    scope,
                    profile(),
                    work,
                    limits,
                    ctx,
                )
                .map(ControlResult::Register),
            (SessionHost::Paged(h, profile), NativeControl::Revoke(bytes, scope)) => h
                .submit_authority(
                    SessionAuthorityOriginal::Revoke(bytes),
                    scope,
                    profile(),
                    work,
                    limits,
                    ctx,
                )
                .map(ControlResult::Revoke),
            _ => return Err(404),
        }
        .map_err(write_status)?;
        let height = host.authority().map_err(|_| 503_u16)?.tick();
        let signed = sign_response(
            &expected,
            height,
            result,
            &hex::encode(self.service.to_bytes()),
        )
        .map_err(|_| 503_u16)?;
        let mut out = io::Cursor::new(body);
        serde_json::to_writer(&mut out, &signed).map_err(|_| 503_u16)?;
        let used = out.position() as usize;
        #[cfg(test)]
        if let Some(probe) = self.before_ack {
            probe(&out.get_ref()[..used]);
        }
        Ok(used)
    }

    // One exclusive borrow covers transport authentication, the qualified
    // WAL tip, the retained projection and the signature. No network I/O.
    fn read_session<C: FnMut() -> bool>(
        &self,
        raw: &[u8],
        certificate: Option<&[u8]>,
        body: &mut [u8],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<usize, u16> {
        use oasis7_agent_api::world_action::ResourceKind;
        use oasis7_client_api::{
            orthogonal_control::SessionView,
            orthogonal_response::MAX_RESPONSE_BYTES,
            world_service::{VIEW_PATH, request_digest, sign_service_response},
        };
        let mut host = self.owner.0.try_borrow_mut().map_err(|_| 503_u16)?;
        if !host.uses_budget(ctx.memory_budget()) || body.len() != MAX_RESPONSE_BYTES {
            return Err(503);
        }
        if !matches!(&*host, SessionHost::Paged(..)) {
            return Err(404);
        }
        // Closed 4 KiB queries, fixed-width session row, two counters,
        // bounded identifiers and signature images share this reservation.
        let _scratch = ctx
            .memory_budget()
            .reserve_ordinary(4 * MAX_RESPONSE_BYTES)
            .map_err(|_| 429_u16)?;
        ctx.charge_work(65536, (4 * MAX_RESPONSE_BYTES) as u64)
            .map_err(|_| 503_u16)?;
        let authority = host.authority().map_err(|_| 503_u16)?;
        let mut output = io::Cursor::new(body);
        if let Some(cert) = certificate {
            let (request, session) = authority
                .authorize_session_view(raw, cert)
                .map_err(|_| 403_u16)?;
            let world = authority.identity().clone();
            let SessionHost::Paged(h, _) = &mut *host else {
                return Err(404);
            };
            let parent = h
                .owner
                .qualify_intent_parent(h.reborrow_fence(), ctx)
                .map_err(write_status)?;
            let loan = h
                .runtime
                .lend_stage_s1_session_authority(&parent.append, request.actor_pubkey, ctx)
                .map_err(|_| 503_u16)?;
            if loan.view() != Some(&session) {
                return Err(403);
            }
            let (clock, resources) = loan
                .owner_resources(&request.agent_id, ctx)
                .map_err(write_status)?;
            // The transport has authenticated this master and the retained loan
            // has checked its Agent binding. Read only this session's paid slot.
            let progress = parent
                .resume_view(loan.actor(), session.active_session_epoch, ctx)
                .map_err(write_status)?;
            if progress.current_tick != loan.tip().tick() {
                return Err(503);
            }
            let balance = |kind| {
                oasis7_client_api::world_service::resource_basis::ResourceDecimalI64V1(
                    resources.get(kind),
                )
            };
            let payload = SessionView {
                request,
                world,
                commit_tick: loan.tip().tick().into(),
                simulation_tick: clock.into(),
                root_digest: loan.parent_root_digest(),
                authority: session.into(),
                last_committed_seq: progress.slot.map(|slot| slot.last_seq.into()),
                electricity: balance(ResourceKind::Electricity),
                data: balance(ResourceKind::Data),
            };
            let digest = request_digest(VIEW_PATH, &raw).map_err(|_| 503_u16)?;
            let signed = sign_service_response(
                VIEW_PATH,
                digest,
                payload,
                &hex::encode(self.service.to_bytes()),
            )
            .map_err(|_| 503_u16)?;
            serde_json::to_writer(&mut output, &signed).map_err(|_| 503_u16)?;
        } else {
            let reply = authority
                .authority_response(
                    raw,
                    &hex::encode(self.service.verifying_key().to_bytes()),
                    &hex::encode(self.service.to_bytes()),
                )
                .map_err(|_| 403_u16)?;
            let SessionHost::Paged(h, _) = &mut *host else {
                return Err(404);
            };
            let parent = h
                .owner
                .qualify_intent_parent(h.reborrow_fence(), ctx)
                .map_err(write_status)?;
            if parent.append.tip().tick() != reply.payload.current_tick.get()
                || parent.append.tip().world() != reply.payload.world_wire_id
            {
                return Err(503);
            }
            serde_json::to_writer(&mut output, &reply).map_err(|_| 503_u16)?;
        }
        Ok(output.position() as usize)
    }

    fn sign<C: FnMut() -> bool>(
        &self,
        original: &oasis7_world_service::orthogonal_auth::AuthorizedResume<'_>,
        body: &mut [u8],
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<usize, u16> {
        use oasis7_proto::memory_budget::MemoryLimitExceeded;
        let mut host = self.owner.0.try_borrow_mut().map_err(|_| 503_u16)?;
        if !host.uses_budget(ctx.memory_budget()) {
            return Err(503);
        }
        host.write_signed_resume(
            original,
            ResumeSigningKeys {
                public: &hex::encode(self.service.verifying_key().to_bytes()),
                private: &hex::encode(self.service.to_bytes()),
            },
            work,
            limits,
            ctx,
            body,
        )
        .map_err(|err| match err {
            HostAdmissionError::Unauthorized(_) => 403,
            // Only an ordinary reservation refusal is retryable. A corrupt
            // WAL, exhausted work allowance or broken writer remains a 503.
            HostAdmissionError::Persistence(source)
                if !ctx.is_poisoned()
                    && source.kind() == io::ErrorKind::Other
                    && source
                        .get_ref()
                        .is_some_and(|reason| reason.is::<MemoryLimitExceeded>()) =>
            {
                429
            }
            _ => 503,
        })
    }
}

/// Keep listener, signer and recovered writer inseparable at dispatch.
// dark: #8601
pub(in super::super) struct GameplayListener<'s, 'a, 'host, 'lock> {
    endpoint: NativeDataListener<'s, 'a, ResumeOwner<'host, 'lock>>,
    http: &'s ResumeHttp<'a, 'host, 'lock>,
}

impl GameplayListener<'_, '_, '_, '_> {
    /// Accept one connection under the listener's existing blocking mode.
    /// Capacity rejection occurs before TLS and cannot write plaintext.
    // dark: #8601
    pub(in super::super) fn serve_next<C: FnMut() -> bool>(
        &self,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), GatewayError> {
        let socket = self
            .endpoint
            .accept()
            .map_err(|error| match error.kind() {
                io::ErrorKind::WouldBlock
                | io::ErrorKind::Interrupted
                | io::ErrorKind::ConnectionAborted => GatewayError::Connection(408),
                _ => GatewayError::Unavailable,
            })?
            .ok_or(GatewayError::Connection(429))?;
        // A blocking accept can outlive the named lock or WAL endpoint.
        // Requalify before handing a socket to either ALPN path, including CAS.
        {
            let mut owner = self
                .http
                .owner
                .0
                .try_borrow_mut()
                .map_err(|_| GatewayError::Unavailable)?;
            if let SessionHost::Paged(host, _) = &mut *owner {
                host.qualify_local_gateway(ctx)
                    .map_err(|_| GatewayError::Unavailable)?;
            }
        }
        let result = socket
            .serve_with_controls(|control, body| self.http.submit(control, body, work, limits, ctx))
            .map_err(GatewayError::Connection);
        // A peer can disconnect after commit and before the response.
        // In either case checkpoint only after the transport releases its loan.
        let mut owner = self
            .http
            .owner
            .0
            .try_borrow_mut()
            .map_err(|_| GatewayError::Unavailable)?;
        if let SessionHost::Paged(host, _) = &mut *owner
            && host.local_checkpoint_due()
        {
            host.checkpoint_local(work, limits, ctx)
                .map_err(|_| GatewayError::Unavailable)?;
        }
        result
    }
}

fn write_status(error: HostAdmissionError) -> u16 {
    use oasis7_cas::verified_retention::RetentionError;
    match error {
        HostAdmissionError::Unauthorized(_) => 403,
        HostAdmissionError::Invalid(_) => 400,
        HostAdmissionError::Sequence(_) => 409,
        HostAdmissionError::Persistence(source) => match source
            .get_ref()
            .and_then(|err| err.downcast_ref::<AssetRefusal>())
        {
            Some(AssetRefusal(RetentionError::MissingBlob)) => 422,
            Some(AssetRefusal(RetentionError::Backpressure)) => 429,
            _ => 503,
        },
        _ => 503,
    }
}

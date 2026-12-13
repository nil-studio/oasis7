//! Opt-in shared TLS data listener. H1 adds resume to authorized CAS reads and
//! uploads. H2 serves CAS only. No default bind or background World copy.
use super::*;
use ed25519_dalek::SigningKey;
use oasis7_cas::{
    LocalCasStore,
    verified_retention::{BlobDescriptor, Recovery},
};
use oasis7_world_service::{
    orthogonal_auth::WorldAuthority,
    orthogonal_blob::{BlobError, BlobProvider, CurrentWorld, TransferPool},
    orthogonal_blob_data_http::{BlobDataHttp, NativeDataListener, NativeTlsProfile},
    orthogonal_blob_read_http::NativeResumeReply,
};
use std::{cell::RefCell, time::Duration};

// dark: #8601
pub(in super::super) struct ResumeOwner<'host, 'lock>(
    RefCell<&'host mut PaidGameplayHost<'lock>>,
    BlobProvider,
);

impl<'host, 'lock> ResumeOwner<'host, 'lock> {
    // dark: #8601
    pub(in super::super) fn recover<C: FnMut() -> bool>(
        host: &'host mut PaidGameplayHost<'lock>,
        store: LocalCasStore,
        proof: Recovery<impl IntoIterator<Item = BlobDescriptor>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        if !host.roots.uses_budget(ctx.memory_budget()) {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let tick = host.owner.writer.last_tick();
        let world = host
            .world
            .as_deref()
            .ok_or(HostAdmissionError::RecoveryRequired)?;
        let identity = WorldAuthority::at_host_tick(world, tick)
            .map_err(persistence)?
            .identity()
            .clone();
        // The recovery owner supplies the full durable asset closure.
        // Never relabel an older closure with the latest Host checkpoint.
        if proof.checkpoint.commit_tick != tick
            || proof.checkpoint.root_digest != ctx.root_digest(&host.roots).map_err(persistence)?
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
        let world = host.world.as_deref().ok_or(BlobError::AdmissionExpired)?;
        let current = WorldAuthority::at_host_tick(world, host.owner.writer.last_tick())
            .map_err(BlobError::Stream)?;
        read(&current)
    }
}

// dark: #8601
pub(in super::super) struct ResumeHttp<'a, 'host, 'lock> {
    reader: BlobDataHttp<'a, ResumeOwner<'host, 'lock>>,
    owner: &'a ResumeOwner<'host, 'lock>,
    service: &'a SigningKey,
}

impl<'a, 'host, 'lock> ResumeHttp<'a, 'host, 'lock> {
    // dark: #8601
    pub(in super::super) fn new(
        owner: &'a ResumeOwner<'host, 'lock>,
        service: &'a SigningKey,
        timeout: Duration,
    ) -> Result<Self, String> {
        let public = hex::encode(service.verifying_key().to_bytes());
        let reader = BlobDataHttp::new(&owner.1, owner, service, public, Vec::new(), timeout)?;
        Ok(Self {
            reader,
            owner,
            service,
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

    /// Enables authenticated CAS reads, presign and uploads alongside Native resume.
    // dark: #8601
    pub(in super::super) fn listen_with_cas<'s>(
        &'s self,
        listener: std::net::TcpListener,
        profile: &'s NativeTlsProfile,
        authority: &'s str,
    ) -> Result<DataResumeListener<'s, 'a, 'host, 'lock>, u16> {
        Ok(DataResumeListener {
            endpoint: NativeDataListener::new(listener, &self.reader, profile, authority)?,
            http: self,
        })
    }

    fn sign<C: FnMut() -> bool>(
        &self,
        original: &oasis7_world_service::orthogonal_auth::AuthorizedResume<'_>,
        body: &mut [u8],
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<usize, u16> {
        let mut host = self.owner.0.try_borrow_mut().map_err(|_| 503_u16)?;
        if !host.roots.uses_budget(ctx.memory_budget()) {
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
            _ => 503,
        })
    }
}

/// Keep listener, signer and recovered writer inseparable at dispatch.
// dark: #8601
pub(in super::super) struct DataResumeListener<'s, 'a, 'host, 'lock> {
    endpoint: NativeDataListener<'s, 'a, ResumeOwner<'host, 'lock>>,
    http: &'s ResumeHttp<'a, 'host, 'lock>,
}

impl DataResumeListener<'_, '_, '_, '_> {
    /// Accept one connection under the listener's existing blocking mode.
    /// Capacity rejection occurs before TLS and cannot write plaintext.
    // dark: #8601
    pub(in super::super) fn serve_next<C: FnMut() -> bool>(
        &self,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), u16> {
        let socket = self
            .endpoint
            .accept()
            .map_err(|error| match error.kind() {
                io::ErrorKind::WouldBlock => 408_u16,
                _ => 503,
            })?
            .ok_or(429_u16)?;
        socket.serve_with_resume(|original, body| self.http.sign(original, body, work, limits, ctx))
    }
}

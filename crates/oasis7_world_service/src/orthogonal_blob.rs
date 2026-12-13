//! Real CAS consumers. HTTP framing and authoritative gameplay commits are separate owners.
use crate::orthogonal_auth::{AuthorizedBlob, AuthorizedBlobRead, WorldAuthority};
use oasis7_cas::{LocalCasStore, bao_stream::BaoVerifiedStreamWriter, verified_retention::*};
use oasis7_client_api::world_service::WorldIdentity;
#[cfg(any(not(target_os = "linux"), test))]
use oasis7_proto::memory_budget::MemoryReservation;
use oasis7_proto::{
    memory_budget::{MemoryBudget, OrdinaryReservation},
    orthogonal_intent::{BlobKind, BlobRef, BlobRefList, world_wire_id},
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
// dark: #8602
#[cfg(target_os = "linux")]
#[allow(
    dead_code,
    reason = "dark: #8602 native H2 upload precedes listener routing"
)]
#[path = "orthogonal_blob_native_h2_upload.rs"]
mod h2_upload;
#[path = "orthogonal_blob_read_sink.rs"]
mod read_sink;
pub(crate) use read_sink::ReadTransportSink;
use read_sink::{CallbackSink, CheckedSink};

#[derive(Debug)]
pub enum BlobError {
    AdmissionExpired,
    Authority(String),
    Retention(RetentionError),
    Stream(String),
}
impl From<RetentionError> for BlobError {
    fn from(value: RetentionError) -> Self {
        Self::Retention(value)
    }
}
pub type Result<T> = std::result::Result<T, BlobError>;
fn stream(error: impl std::fmt::Debug) -> BlobError {
    BlobError::Stream(format!("{error:?}"))
}
/// Implement with a short canonical World read: release that read before returning.
/// The supplied tick must be the owner's durable Host tick, not simulation time.
pub trait CurrentWorld {
    fn with_current<T>(&self, read: impl FnOnce(&WorldAuthority<'_>) -> Result<T>) -> Result<T>;
}
#[derive(Clone)]
pub struct TransferPool(Arc<Pool>);
struct Pool {
    budget: MemoryBudget,
    active: AtomicUsize,
}
struct TransferSlot(TransferPool);
impl TransferPool {
    /// Clone one pool across all upload/read providers sharing the HTTP owner.
    pub fn new(parent: MemoryBudget) -> Self {
        Self(Arc::new(Pool {
            budget: parent,
            active: AtomicUsize::new(0),
        }))
    }
    fn acquire(&self) -> Result<TransferSlot> {
        self.0
            .active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 16).then_some(n + 1)
            })
            .map_err(|_| RetentionError::Backpressure)?;
        Ok(TransferSlot(self.clone()))
    }
}
impl Drop for TransferSlot {
    fn drop(&mut self) {
        self.0.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}
pub struct BlobProvider {
    store: LocalCasStore,
    scope: VerifiedAssetScope,
    identity: WorldIdentity,
    transfers: TransferPool,
    owner: Arc<()>,
}
/// A local durable storage ACK, never a gameplay or signed HTTP receipt.
pub struct StoredBlob(AuthorizedBlob);
impl StoredBlob {
    pub fn request(&self) -> &oasis7_client_api::orthogonal_control::PresignRequest {
        self.0.request()
    }
    pub fn original_digest(&self) -> [u8; 32] {
        self.0.original_digest()
    }
}
pub enum BlobAdmission {
    Existing(StoredBlob),
    Upload(UploadPermit),
}
/// Owned pending metadata; no self-referential publication or borrowed World lock.
pub struct UploadPermit {
    request: AuthorizedBlob,
    owner: Arc<()>,
    _slot: TransferSlot,
}
pub(crate) enum TransportAdmission<T> {
    Existing(T),
    Upload(Box<UploadPermit>, u64),
}
pub struct BlobUpload<'a> {
    provider: &'a BlobProvider,
    publication: Publication<'a>,
    writer: BaoVerifiedStreamWriter,
    _phase: OrdinaryPhase,
    // Release the transfer slot after the physical workspace on cancellation.
    permit: UploadPermit,
}
impl BlobProvider {
    #[cfg(target_os = "linux")]
    pub(crate) fn owns_resume_credit(
        &self,
        body: &oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
    ) -> bool {
        body.uses_budget(&self.transfers.0.budget)
    }

    pub(crate) fn reserve_transport_ordinary(
        &self,
        bytes: usize,
    ) -> Result<oasis7_proto::memory_budget::OrdinaryReservation> {
        self.transfers
            .0
            .budget
            .reserve_ordinary(bytes)
            .map_err(|_| RetentionError::Backpressure.into())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn phase_account(
        &self,
        phase: &mut OrdinaryPhase,
        bytes: usize,
    ) -> io::Result<oasis7_transport_storage::Account> {
        let credit =
            phase
                .transport_credit_from(&self.scope, bytes)
                .map_err(|error| match error {
                    PhaseCreditError::Capacity { .. } => io::ErrorKind::WouldBlock,
                    PhaseCreditError::InvalidScope => io::ErrorKind::InvalidData,
                })?;
        self.transport_account(credit)
            .map_err(|_| io::ErrorKind::OutOfMemory.into())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn transport_account(
        &self,
        credit: oasis7_proto::memory_budget::OrdinaryReservation,
    ) -> std::result::Result<
        oasis7_transport_storage::Account,
        oasis7_transport_storage::Error<std::convert::Infallible>,
    > {
        oasis7_transport_storage::Account::from_ordinary_credit(
            &self.transfers.0.budget,
            credit,
            |_, _| Ok(()),
        )
    }

    #[cfg(any(not(target_os = "linux"), test))]
    pub(crate) fn reserve_transport(&self, bytes: usize) -> Result<MemoryReservation> {
        self.transfers
            .0
            .budget
            .reserve(bytes, oasis7_proto::memory_budget::MemoryClass::Ordinary)
            .map_err(|_| RetentionError::Backpressure.into())
    }
    pub fn create_new(
        store: LocalCasStore,
        transfers: TransferPool,
        identity: WorldIdentity,
    ) -> Result<Self> {
        identity.validate().map_err(stream)?;
        let world = world_wire_id(&identity.world_id, &identity.genesis_digest);
        let scope = VerifiedAssetScope::create_new(store.clone(), &transfers.0.budget, world)?;
        Ok(Self {
            store,
            scope,
            identity,
            transfers,
            owner: Arc::new(()),
        })
    }
    /// Requires the actual complete durable closure; missing scope never falls back to creation.
    pub fn recover<I: IntoIterator<Item = BlobDescriptor>>(
        store: LocalCasStore,
        transfers: TransferPool,
        identity: WorldIdentity,
        proof: Option<Recovery<I>>,
        tick: u64,
    ) -> Result<Self> {
        identity.validate().map_err(stream)?;
        let world = world_wire_id(&identity.world_id, &identity.genesis_digest);
        let scope =
            VerifiedAssetScope::recover(store.clone(), &transfers.0.budget, world, proof, tick)?;
        Ok(Self {
            store,
            scope,
            identity,
            transfers,
            owner: Arc::new(()),
        })
    }
    fn check(&self, authority: &WorldAuthority<'_>, request: &AuthorizedBlob) -> Result<u64> {
        if authority.identity() != &self.identity {
            return Err(BlobError::Authority("storage World differs".into()));
        }
        authority
            .refresh_blob(request)
            .map_err(BlobError::Authority)?;
        Ok(authority.tick())
    }
    pub fn presign(
        &self,
        current: &impl CurrentWorld,
        request: AuthorizedBlob,
    ) -> Result<BlobAdmission> {
        self.presign_reserved(current, request, &mut None)
    }
    fn presign_reserved(
        &self,
        current: &impl CurrentWorld,
        request: AuthorizedBlob,
        reserved: &mut Option<TransferSlot>,
    ) -> Result<BlobAdmission> {
        let tick = current.with_current(|a| self.check(a, &request))?;
        let r = request.request();
        if self.scope.renew_existing(r.cid, r.byte_len, tick)? {
            return Ok(BlobAdmission::Existing(StoredBlob(request)));
        }
        let slot = match reserved.take() {
            Some(slot) => slot,
            None => self.transfers.acquire()?,
        };
        let existing = self
            .scope
            .begin_publication(tick)?
            .commit_existing(r.cid, r.byte_len)?;
        let latest = current.with_current(|a| self.check(a, &request))?;
        if existing {
            if !self.scope.renew_existing(r.cid, r.byte_len, latest)? {
                return Err(BlobError::AdmissionExpired);
            }
            *reserved = Some(slot);
            return Ok(BlobAdmission::Existing(StoredBlob(request)));
        }
        Ok(BlobAdmission::Upload(UploadPermit {
            request,
            owner: self.owner.clone(),
            _slot: slot,
        }))
    }
    pub(crate) fn identity(&self) -> &WorldIdentity {
        &self.identity
    }
    pub(crate) fn presign_transport<T>(
        &self,
        current: &impl CurrentWorld,
        request: AuthorizedBlob,
        prior: Option<UploadPermit>,
        reply: impl FnOnce(&StoredBlob, u64) -> io::Result<T>,
    ) -> Result<TransportAdmission<T>> {
        let mut reserved = Some(match prior {
            Some(permit) if Arc::ptr_eq(&permit.owner, &self.owner) => permit._slot,
            Some(_) => return Err(RetentionError::Invalid.into()),
            None => self.transfers.acquire()?,
        });
        match self.presign_reserved(current, request, &mut reserved)? {
            BlobAdmission::Upload(permit) => {
                let tick = current.with_current(|a| self.check(a, &permit.request))?;
                Ok(TransportAdmission::Upload(Box::new(permit), tick))
            }
            BlobAdmission::Existing(stored) => {
                let _slot = reserved;
                self.storage_ack(current, stored, None, |stored, tick, _| reply(stored, tick))
                    .map(TransportAdmission::Existing)
            }
        }
    }
    fn storage_ack<T>(
        &self,
        current: &impl CurrentWorld,
        stored: StoredBlob,
        phase: Option<(&mut OrdinaryPhase, usize)>,
        reply: impl FnOnce(&StoredBlob, u64, Option<OrdinaryReservation>) -> io::Result<T>,
    ) -> Result<T> {
        let tick = current.with_current(|a| self.check(a, &stored.0))?;
        let request = stored.request();
        if !self
            .scope
            .renew_existing(request.cid, request.byte_len, tick)?
        {
            return Err(BlobError::AdmissionExpired);
        }
        let mut refs = BlobRefList::default();
        refs.push(BlobRef {
            cid: request.cid,
            byte_len: request.byte_len,
            kind: [
                BlobKind::WasmModule,
                BlobKind::Blueprint,
                BlobKind::AgentArchive,
            ]
            .into_iter()
            .find(|kind| *kind as u8 == request.kind)
            .ok_or(RetentionError::Invalid)?,
        })
        .map_err(|_| RetentionError::Invalid)?;
        let (_lease, reply_credit) = if let Some((phase, bytes)) = phase {
            let lease = self
                .scope
                .lease_assets_from_publication_phase(&refs, tick, phase)?;
            let credit = phase.transport_credit(bytes).map_err(|error| match error {
                PhaseCreditError::InvalidScope => RetentionError::Invalid,
                PhaseCreditError::Capacity { .. } => RetentionError::Backpressure,
            })?;
            (lease, Some(credit))
        } else {
            (self.scope.lease_assets(&refs, tick)?, None)
        };
        let latest = current.with_current(|a| self.check(a, &stored.0))?;
        if !self
            .scope
            .renew_existing(request.cid, request.byte_len, latest)?
        {
            return Err(BlobError::AdmissionExpired);
        }
        let stable = current.with_current(|a| self.check(a, &stored.0))?;
        if stable != latest {
            return Err(BlobError::AdmissionExpired);
        }
        reply(&stored, stable, reply_credit).map_err(stream)
    }
    pub fn start_upload(
        &self,
        current: &impl CurrentWorld,
        permit: UploadPermit,
    ) -> Result<BlobUpload<'_>> {
        if !Arc::ptr_eq(&permit.owner, &self.owner) {
            return Err(RetentionError::Invalid.into());
        }
        let tick = current.with_current(|a| self.check(a, &permit.request))?;
        let publication = self.scope.begin_publication(tick)?;
        let phase = publication.ordinary_phase()?;
        let mut unique = [0u8; 16];
        getrandom::fill(&mut unique).map_err(stream)?;
        let r = permit.request.request();
        let writer = BaoVerifiedStreamWriter::new(
            self.store
                .root()
                .join(format!("orthogonal-upload-{}", hex::encode(unique))),
            r.cid,
            r.proof_root,
            u64::from(r.byte_len),
        )
        .map_err(stream)?;
        Ok(BlobUpload {
            provider: self,
            publication,
            writer,
            _phase: phase,
            permit,
        })
    }
    pub fn read(
        &self,
        current: &impl CurrentWorld,
        token: &AuthorizedBlobRead,
        mut deliver: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        self.read_transport(current, token, |part| match part {
            Some(bytes) => deliver(bytes),
            None => Ok(()),
        })
    }
    /// `None` is emitted only after verified EOF and final current authority.
    /// Retain the single network slot through the transport's final write.
    pub(crate) fn read_transport(
        &self,
        current: &impl CurrentWorld,
        token: &AuthorizedBlobRead,
        deliver: impl FnMut(Option<&[u8]>) -> io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        self.read_transport_sink(current, token, &mut CallbackSink(deliver))
    }
    pub(crate) fn read_transport_sink(
        &self,
        current: &impl CurrentWorld,
        token: &AuthorizedBlobRead,
        sink: &mut impl ReadTransportSink,
    ) -> Result<VerifiedAssetReadReceipt> {
        let check = || {
            current.with_current(|a| {
                if a.identity() != &self.identity {
                    return Err(BlobError::Authority("storage World differs".into()));
                }
                a.refresh_blob_read(token).map_err(BlobError::Authority)?;
                Ok(a.tick())
            })
        };
        let tick = check()?;
        let _slot = self.transfers.acquire()?;
        let r = token.request();
        let asset = BlobRef {
            cid: r.cid,
            byte_len: r.byte_len,
            kind: BlobKind::Blueprint,
        };
        let mut refs = BlobRefList::default();
        refs.push(asset).map_err(|_| RetentionError::Invalid)?;
        let lease = self.scope.lease_assets(&refs, tick)?;
        let mut checked = CheckedSink::new(sink, check);
        let result = match lease.stream_to_completion_with_sink(&asset, &mut checked) {
            Ok(completed) => completed.finish(|| checked.finish()).map_err(stream),
            Err(error) => Err(BlobError::Retention(error)),
        };
        match checked.take_denied() {
            Some(error) => Err(error),
            None => result,
        }
    }
    /// Owner-only maintenance: drains active publications/leases in the real scope.
    pub fn prepare_existing_legacy(&self, cid: [u8; 32], length: u32, tick: u64) -> Result<bool> {
        Ok(self.scope.prepare_existing_legacy(cid, length, tick)?)
    }
    pub fn expire(&self, tick: u64) -> Result<usize> {
        Ok(self.scope.expire(tick)?)
    }
}
impl<'a> BlobUpload<'a> {
    /// Lend the receive backing from this upload's publication phase. The
    /// callback borrows initialized backing, which is freed before this returns;
    /// the original phase still holds the charge after the free.
    #[cfg(target_os = "linux")]
    pub(crate) fn with_funded_receive<T>(
        &mut self,
        mut work: impl FnMut() -> io::Result<()>,
        receive: impl FnOnce(&mut Self, &mut [u8]) -> T,
    ) -> io::Result<T> {
        use oasis7_client_api::orthogonal_blob_upload::CHUNK_BYTES;
        use oasis7_transport_storage::{Account, Buffer, Error};

        fn status(error: Error<io::Error>) -> io::Error {
            match error {
                Error::Work(error) => error,
                Error::Capacity { .. } | Error::Memory { .. } => io::ErrorKind::WouldBlock.into(),
                _ => io::ErrorKind::Other.into(),
            }
        }

        work()?;
        let length = CHUNK_BYTES.min(self.permit.request.request().byte_len as usize);
        let bytes = length
            .checked_add(Account::prepaid_control_bytes())
            .ok_or(io::ErrorKind::InvalidData)?;
        let credit = self
            ._phase
            .transport_credit_from(&self.provider.scope, bytes)
            .map_err(|error| match error {
                PhaseCreditError::Capacity { .. } => io::ErrorKind::WouldBlock,
                PhaseCreditError::InvalidScope => io::ErrorKind::InvalidData,
            })?;
        let account =
            Account::from_ordinary_credit(&self.provider.transfers.0.budget, credit, |_, _| work())
                .map_err(status)?;
        let mut chunk = Buffer::from_account(account);
        chunk
            .try_extend_zeroed(length, |_, _| work())
            .map_err(status)?;
        work()?;
        Ok(receive(self, chunk.as_mut_slice()))
    }

    pub fn push_chunk(
        &mut self,
        current: &impl CurrentWorld,
        bytes: &[u8],
        siblings: &[[u8; 32]],
    ) -> Result<()> {
        current.with_current(|a| self.provider.check(a, &self.permit.request))?;
        self.writer.push_chunk(bytes, siblings).map_err(stream)
    }
    /// Transport must drop its inbound chunk before calling; workspace remains
    /// charged across finish, publish (including existing decode), and manifest commit.
    pub fn finish(self, current: &impl CurrentWorld) -> Result<StoredBlob> {
        let (stored, _slot, phase) = self.finish_storage(current)?;
        drop(phase);
        Ok(stored)
    }
    #[cfg(any(not(target_os = "linux"), test))]
    pub(crate) fn finish_transport<T>(
        self,
        current: &impl CurrentWorld,
        reply: impl FnOnce(&StoredBlob, u64) -> io::Result<T>,
    ) -> Result<T> {
        let provider = self.provider;
        let (stored, _slot, phase) = self.finish_storage(current)?;
        drop(phase);
        provider.storage_ack(current, stored, None, |stored, tick, _| reply(stored, tick))
    }

    /// Keep the publication phase and terminal lease through the final write.
    /// The reply borrows exact initialized backing funded by that same phase.
    /// Workspace bytes include reply capacity, account control, and scratch.
    #[cfg(target_os = "linux")]
    pub(crate) fn finish_transport_with_funded_ack<T>(
        self,
        current: &impl CurrentWorld,
        workspace_bytes: usize,
        reply_capacity: usize,
        reply: impl FnOnce(&StoredBlob, u64, &mut [u8]) -> io::Result<T>,
    ) -> Result<T> {
        use oasis7_transport_storage::{Account, Buffer};

        let backing_bytes = reply_capacity
            .checked_add(Account::prepaid_control_bytes())
            .filter(|&bytes| bytes <= workspace_bytes)
            .ok_or(RetentionError::Backpressure)?;
        let provider = self.provider;
        let (stored, _slot, mut phase) = self.finish_storage(current)?;
        let result = provider.storage_ack(
            current,
            stored,
            Some((&mut phase, workspace_bytes)),
            |stored, tick, credit| {
                let mut credit = credit.ok_or(io::ErrorKind::InvalidData)?;
                let body_credit = credit
                    .split(backing_bytes)
                    .map_err(|_| io::ErrorKind::WouldBlock)?;
                let _scratch = credit;
                let account = provider
                    .transport_account(body_credit)
                    .map_err(|_| io::ErrorKind::OutOfMemory)?;
                let mut body = Buffer::from_account(account);
                body.try_extend_zeroed(
                    reply_capacity,
                    |_, _| Ok::<_, std::convert::Infallible>(()),
                )
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
                reply(stored, tick, body.as_mut_slice())
            },
        );
        drop(phase);
        result
    }

    #[cfg(test)]
    pub(crate) fn replace_with_foreign_phase_for_test(&mut self) -> Publication<'a> {
        let foreign = self.provider.scope.begin_publication(2).unwrap();
        self._phase = foreign.ordinary_phase().unwrap();
        foreign
    }
    fn finish_storage(
        mut self,
        current: &impl CurrentWorld,
    ) -> Result<(StoredBlob, TransferSlot, OrdinaryPhase)> {
        current.with_current(|a| self.provider.check(a, &self.permit.request))?;
        self.writer.finish().map_err(stream)?;
        let receipt = self
            .publication
            .publish_verified(&self._phase, &mut self.writer)
            .map_err(|error| {
                self.provider.scope.require_recovery();
                BlobError::Retention(error)
            })?;
        self.publication.commit(receipt)?;
        let tick = current.with_current(|a| self.provider.check(a, &self.permit.request))?;
        let r = self.permit.request.request();
        if !self
            .provider
            .scope
            .renew_existing(r.cid, r.byte_len, tick)?
        {
            return Err(BlobError::AdmissionExpired);
        }
        Ok((
            StoredBlob(self.permit.request),
            self.permit._slot,
            self._phase,
        ))
    }
}

//! Real CAS consumers. HTTP framing and authoritative gameplay commits are separate owners.
#[path = "orthogonal_blob_read_sink.rs"]
mod read_sink;
use crate::orthogonal_auth::{AuthorizedBlob, AuthorizedBlobRead, WorldAuthority};
use oasis7_cas::{LocalCasStore, bao_stream::BaoVerifiedStreamWriter, verified_retention::*};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_proto::{
    memory_budget::{MemoryBudget, MemoryReservation},
    orthogonal_intent::{BlobKind, BlobRef, BlobRefList, world_wire_id},
};
use read_sink::{CallbackSink, CheckedSink};
pub(crate) use read_sink::{ReadFailure, ReadTransportSink};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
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
    // Abort drops the staging file and phase before making the slot reusable.
    writer: BaoVerifiedStreamWriter,
    _phase: OrdinaryPhase,
    publication: Publication<'a>,
    permit: UploadPermit,
}
impl BlobProvider {
    pub(crate) fn reserve_transport(&self, bytes: usize) -> Result<MemoryReservation> {
        self.transfers
            .0
            .budget
            .reserve(bytes, oasis7_proto::memory_budget::MemoryClass::Ordinary)
            .map_err(|_| RetentionError::Backpressure.into())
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
    pub(crate) fn transport_account(
        &self,
        credit: oasis7_proto::memory_budget::OrdinaryReservation,
    ) -> std::result::Result<
        oasis7_transport_storage::Account,
        oasis7_transport_storage::Error<std::convert::Infallible>,
    > {
        // Startup has a fixed eight-control allocation bound, not an
        // attacker-selected allocation loop or an arbitrary Work exemption.
        oasis7_transport_storage::Account::from_ordinary_credit(
            &self.transfers.0.budget,
            credit,
            |_, _| Ok(()),
        )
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
                self.storage_ack(current, stored, reply)
                    .map(TransportAdmission::Existing)
            }
        }
    }
    fn storage_ack<T>(
        &self,
        current: &impl CurrentWorld,
        stored: StoredBlob,
        reply: impl FnOnce(&StoredBlob, u64) -> io::Result<T>,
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
        let _lease = self.scope.lease_assets(&refs, tick)?;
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
        reply(&stored, stable).map_err(stream)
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
            permit,
            publication,
            writer,
            _phase: phase,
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
        self.read_transport_mode(current, token, false, &mut CallbackSink(deliver))
    }
    #[cfg(test)]
    pub(crate) fn read_transport_leased(
        &self,
        current: &impl CurrentWorld,
        token: &AuthorizedBlobRead,
        deliver: impl FnMut(Option<&[u8]>) -> io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        self.read_transport_mode(current, token, true, &mut CallbackSink(deliver))
    }
    pub(crate) fn read_transport_with_sink(
        &self,
        current: &impl CurrentWorld,
        token: &AuthorizedBlobRead,
        sink: &mut impl ReadTransportSink,
    ) -> Result<VerifiedAssetReadReceipt> {
        self.read_transport_mode(current, token, false, sink)
    }
    pub(crate) fn read_transport_leased_with_sink(
        &self,
        current: &impl CurrentWorld,
        token: &AuthorizedBlobRead,
        sink: &mut impl ReadTransportSink,
    ) -> Result<VerifiedAssetReadReceipt> {
        self.read_transport_mode(current, token, true, sink)
    }
    fn read_transport_mode(
        &self,
        current: &impl CurrentWorld,
        token: &AuthorizedBlobRead,
        retain_tail: bool,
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
        let lease = if retain_tail {
            Some(self.scope.lease_assets(&refs, tick)?)
        } else {
            None
        };
        // Declared after the real slot: every armed cleanup runs before that
        // slot can be returned, including an unwind in a concrete writer.
        let mut checked = CheckedSink::new(sink, &check);
        if let Some(lease) = lease {
            let result = lease.stream_to_completion_with_sink(&asset, &mut checked);
            if let Some(error) = checked.take_denied() {
                return Err(error);
            }
            let completion = match result {
                Ok(value) => value,
                Err(error) => {
                    let error = BlobError::from(error);
                    checked.fail_blob(&error);
                    return Err(error);
                }
            };
            checked.check_final()?;
            return completion.finish(|| checked.finish()).map_err(stream);
        }
        // Preserve the original unleased callback entry; production data HTTP
        // uses the leased sink path above. It does not gain a tail/phase claim.
        let mut denied = None;
        let result = self.scope.stream_verified_asset(&asset, tick, |bytes| {
            if let Err(error) = check() {
                denied = Some(error);
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            checked.sink_part(bytes)
        });
        if let Some(error) = denied {
            return Err(error);
        }
        let receipt = result?;
        check()?;
        checked.finish_unscoped().map_err(stream)?;
        Ok(receipt)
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
    pub(crate) fn begin_transport_input(
        &mut self,
        begin: impl FnOnce(&mut OrdinaryPhase) -> io::Result<()>,
    ) -> io::Result<()> {
        begin(&mut self._phase)
    }

    /// Construct the inbound HTTP payload buffer from this publication's phase.
    /// The caller drops it before entering the potentially overlapping publish codec.
    #[cfg(target_os = "linux")]
    pub(crate) fn transport_receive_buffer(
        &mut self,
        length: usize,
        mut poll: impl FnMut() -> io::Result<()>,
    ) -> std::result::Result<
        oasis7_transport_storage::Buffer<u8>,
        oasis7_transport_storage::Error<io::Error>,
    > {
        use oasis7_cas::bao_stream::BAO_CHUNK_BYTES;
        use oasis7_transport_storage::{Account, Buffer, Error};

        static ZERO_CHUNK: [u8; BAO_CHUNK_BYTES] = [0; BAO_CHUNK_BYTES];

        let zeroes = ZERO_CHUNK.get(..length).ok_or(Error::Layout)?;
        let amount = length
            .checked_add(Account::prepaid_control_bytes())
            .ok_or(Error::Layout)?;
        poll().map_err(Error::Work)?;
        let credit = self
            ._phase
            .transport_credit(amount)
            .map_err(|error| match error {
                PhaseCreditError::InvalidScope => Error::ForeignPool,
                PhaseCreditError::Capacity {
                    requested,
                    available,
                } => Error::Capacity {
                    requested,
                    available,
                },
            })?;
        let parent = &self.provider.transfers.0.budget;
        let account = Account::from_ordinary_credit(parent, credit, |_, _| poll())?;
        let mut buffer = Buffer::from_account(account);
        buffer.try_extend_from_slice(zeroes, |_, _| poll())?;
        Ok(buffer)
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
        self.finish_storage(current).map(|(stored, _slot)| stored)
    }
    pub(crate) fn finish_transport<T>(
        self,
        current: &impl CurrentWorld,
        reply: impl FnOnce(&StoredBlob, u64) -> io::Result<T>,
    ) -> Result<T> {
        let provider = self.provider;
        let (stored, _slot) = self.finish_storage(current)?;
        provider.storage_ack(current, stored, reply)
    }
    #[cfg(test)]
    pub(crate) fn replace_with_foreign_phase_for_test(&mut self) -> Publication<'a> {
        let foreign = self.provider.scope.begin_publication(2).unwrap();
        self._phase = foreign.ordinary_phase().unwrap();
        foreign
    }
    fn finish_storage(mut self, current: &impl CurrentWorld) -> Result<(StoredBlob, TransferSlot)> {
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
        drop(self._phase);
        Ok((StoredBlob(self.permit.request), self.permit._slot))
    }
}

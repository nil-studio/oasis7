//! Real CAS consumers. HTTP framing and authoritative gameplay commits are separate owners.
use crate::orthogonal_auth::{AuthorizedBlob, AuthorizedBlobRead, WorldAuthority};
use oasis7_cas::{LocalCasStore, bao_stream::BaoVerifiedStreamWriter, verified_retention::*};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_proto::{
    memory_budget::{MemoryBudget, MemoryReservation},
    orthogonal_intent::{BlobKind, BlobRef, world_wire_id},
};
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
pub struct BlobUpload<'a> {
    provider: &'a BlobProvider,
    permit: UploadPermit,
    publication: Publication<'a>,
    writer: BaoVerifiedStreamWriter,
    _workspace: MemoryReservation,
}
impl BlobProvider {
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
        let tick = current.with_current(|a| self.check(a, &request))?;
        let r = request.request();
        if self.scope.renew_existing(r.cid, r.byte_len, tick)? {
            return Ok(BlobAdmission::Existing(StoredBlob(request)));
        }
        let slot = self.transfers.acquire()?;
        let existing = self
            .scope
            .begin_publication(tick)?
            .commit_existing(r.cid, r.byte_len)?;
        let latest = current.with_current(|a| self.check(a, &request))?;
        if existing {
            if !self.scope.renew_existing(r.cid, r.byte_len, latest)? {
                return Err(BlobError::AdmissionExpired);
            }
            return Ok(BlobAdmission::Existing(StoredBlob(request)));
        }
        Ok(BlobAdmission::Upload(UploadPermit {
            request,
            owner: self.owner.clone(),
            _slot: slot,
        }))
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
        let workspace = publication.reserve_stream_workspace()?;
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
            _workspace: workspace,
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
        mut deliver: impl FnMut(Option<&[u8]>) -> io::Result<()>,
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
        let mut denied = None;
        let result = self.scope.stream_verified_asset(&asset, tick, |bytes| {
            if let Err(error) = check() {
                denied = Some(error);
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            // The canonical World borrow has ended before slow socket IO begins.
            deliver(Some(bytes))
        });
        if let Some(error) = denied {
            return Err(error);
        }
        let receipt = result?;
        check()?;
        deliver(None).map_err(stream)?;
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
impl BlobUpload<'_> {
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
    pub fn finish(mut self, current: &impl CurrentWorld) -> Result<StoredBlob> {
        current.with_current(|a| self.provider.check(a, &self.permit.request))?;
        self.writer.finish().map_err(stream)?;
        let receipt = self
            .writer
            .publish(&self.provider.store, self.publication.scope())
            .map_err(|error| {
                self.provider.scope.require_recovery();
                stream(error)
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
        Ok(StoredBlob(self.permit.request))
    }
}

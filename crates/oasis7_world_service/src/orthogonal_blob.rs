//! Authenticated storage provider; the HTTP owner supplies the current borrowed World.
use crate::orthogonal_auth::{AuthorizedBlob, WorldAuthority};
use oasis7_cas::{LocalCasStore, bao_stream::BaoVerifiedStreamWriter, verified_retention::*};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};

#[derive(Debug)]
pub enum BlobError {
    Authority(String),
    Retention(RetentionError),
    Stream(String),
}
impl From<RetentionError> for BlobError {
    fn from(error: RetentionError) -> Self {
        Self::Retention(error)
    }
}
type Result<T> = std::result::Result<T, BlobError>;
fn stream(error: impl std::fmt::Debug) -> BlobError {
    BlobError::Stream(format!("{error:?}"))
}
pub struct BlobProvider {
    store: LocalCasStore,
    scope: VerifiedAssetScope,
    budget: MemoryBudget,
    world: [u8; 16],
}
/// Local durable storage acknowledgment, not a signed HTTP or gameplay receipt.
pub struct StoredBlob(AuthorizedBlob);
impl StoredBlob {
    pub fn request(&self) -> &oasis7_client_api::orthogonal_control::PresignRequest {
        self.0.request()
    }
    pub fn original_digest(&self) -> [u8; 32] {
        self.0.original_digest()
    }
}
pub enum BlobAdmission<'a> {
    Existing(StoredBlob),
    Upload(BlobUpload<'a>),
}
pub struct BlobUpload<'a> {
    provider: &'a BlobProvider,
    request: AuthorizedBlob,
    publication: Publication<'a>,
    writer: BaoVerifiedStreamWriter,
    _memory: MemoryReservation,
}
impl BlobProvider {
    pub fn create_new(
        store: LocalCasStore,
        budget: &MemoryBudget,
        world: [u8; 16],
    ) -> Result<Self> {
        let scope = VerifiedAssetScope::create_new(store.clone(), budget, world)?;
        Ok(Self {
            store,
            scope,
            budget: budget.clone(),
            world,
        })
    }
    /// The caller must provide the actual complete durable Host closure, never an empty substitute.
    pub fn recover<I: IntoIterator<Item = BlobDescriptor>>(
        store: LocalCasStore,
        budget: &MemoryBudget,
        world: [u8; 16],
        proof: Option<Recovery<I>>,
        tick: u64,
    ) -> Result<Self> {
        let scope = VerifiedAssetScope::recover(store.clone(), budget, world, proof, tick)?;
        Ok(Self {
            store,
            scope,
            budget: budget.clone(),
            world,
        })
    }
    pub fn prepare_existing_legacy(&self, cid: [u8; 32], length: u32, tick: u64) -> Result<bool> {
        Ok(self.scope.prepare_existing_legacy(cid, length, tick)?)
    }
    pub fn expire(&self, tick: u64) -> Result<usize> {
        Ok(self.scope.expire(tick)?)
    }
    pub fn begin(
        &self,
        authority: &WorldAuthority<'_>,
        raw: &[u8],
        certificate: &[u8],
    ) -> Result<BlobAdmission<'_>> {
        let request = authority
            .authorize_blob(raw, certificate)
            .map_err(BlobError::Authority)?;
        if request.request().world_wire_id != self.world {
            return Err(BlobError::Authority("storage world differs".into()));
        }
        if self
            .scope
            .begin_publication(authority.tick())?
            .commit_existing(request.request().cid, request.request().byte_len)?
        {
            return Ok(BlobAdmission::Existing(StoredBlob(request)));
        }
        let publication = self.scope.begin_publication(authority.tick())?;
        let memory = self
            .budget
            .reserve(512 * 1024, MemoryClass::Ordinary)
            .map_err(|_| RetentionError::Backpressure)?;
        let mut unique = [0u8; 16];
        getrandom::fill(&mut unique).map_err(stream)?;
        let writer = BaoVerifiedStreamWriter::new(
            self.store
                .root()
                .join(format!("orthogonal-upload-{}", hex::encode(unique))),
            request.request().cid,
            request.request().proof_root,
            u64::from(request.request().byte_len),
        )
        .map_err(stream)?;
        Ok(BlobAdmission::Upload(BlobUpload {
            provider: self,
            request,
            publication,
            writer,
            _memory: memory,
        }))
    }
}
impl BlobUpload<'_> {
    pub fn push_chunk(
        &mut self,
        authority: &WorldAuthority<'_>,
        bytes: &[u8],
        siblings: &[[u8; 32]],
    ) -> Result<()> {
        authority
            .refresh_blob(&self.request)
            .map_err(BlobError::Authority)?;
        self.writer.push_chunk(bytes, siblings).map_err(stream)
    }
    /// The transport must release its inbound chunk before this separate phase.
    pub fn finish(mut self, authority: &WorldAuthority<'_>) -> Result<StoredBlob> {
        authority
            .refresh_blob(&self.request)
            .map_err(BlobError::Authority)?;
        self.writer.finish().map_err(stream)?;
        let receipt = self
            .writer
            .publish(&self.provider.store, self.publication.scope())
            .map_err(stream)?;
        self.publication.commit(receipt)?;
        Ok(StoredBlob(self.request))
    }
}

//! A real retained IWS page owner, with one continuing physical IO allowance.
//! IncrementalPageStore retains its shared kernel lease for this Arc's lifetime.
use oasis7_distfs::incremental_page_store::{IncrementalPageStore, PageIoBudget, PageStoreError};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
pub struct RetainedPageSource {
    store: Arc<IncrementalPageStore>,
    io: Mutex<PageIoBudget>,
    cancelled: AtomicBool,
    _charge: MemoryReservation,
}
pub struct RetainedPage(Arc<ReservedValue<Vec<u8>>>);
impl AsRef<[u8]> for RetainedPage {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}
impl RetainedPageSource {
    pub fn new(store: Arc<IncrementalPageStore>, io: PageIoBudget) -> Result<Self, ValueTreeError> {
        let charge = store
            .memory_budget()
            .reserve(4096, MemoryClass::Ordinary)
            .map_err(ValueTreeError::Memory)?;
        Ok(Self {
            store,
            io: Mutex::new(io),
            cancelled: AtomicBool::new(false),
            _charge: charge,
        })
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn store(&self) -> &IncrementalPageStore {
        &self.store
    }
    fn read(
        &self,
        id: &[u8; 32],
        max: usize,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        let mut io = self
            .io
            .lock()
            .map_err(|_| ValueTreeError::Invalid("snapshot IO poisoned"))?;
        let page = self
            .store
            .read_page(id, max, MemoryClass::Ordinary, &mut io, &self.cancelled)
            .map_err(|e| match e {
                PageStoreError::Cancelled => ValueTreeError::Cancelled,
                PageStoreError::UnsupportedPlatform => {
                    ValueTreeError::Invalid("snapshot page platform")
                }
                PageStoreError::Missing(_) => ValueTreeError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "physical page missing",
                )),
                PageStoreError::Memory(e) => ValueTreeError::Memory(e),
                PageStoreError::ResourceLimited(e) => ValueTreeError::ResourceLimited(e),
                PageStoreError::Corrupt(e) => ValueTreeError::Invalid(e),
                PageStoreError::Io(e) => ValueTreeError::Io(e),
            })?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(ValueTreeError::Cancelled);
        }
        Ok(page)
    }
}
impl MerkleNodeReader for RetainedPageSource {
    type Node = RetainedPage;
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(self.store.memory_budget())
    }
    fn read_node(&self, digest: &str, max: usize) -> Result<Option<Self::Node>, String> {
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err("snapshot page ID".into());
        }
        let id: [u8; 32] = hex::decode(digest)
            .map_err(|e| e.to_string())?
            .try_into()
            .map_err(|_| "snapshot page ID".to_string())?;
        self.read(&id, max)
            .map(|page| Some(RetainedPage(page)))
            .map_err(|e| e.to_string())
    }
}
impl ValueNodeReader for RetainedPageSource {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        if class != MemoryClass::Ordinary {
            return Err(ValueTreeError::Invalid("snapshot caller class"));
        }
        if !memory.same_pool(self.store.memory_budget()) {
            return Err(ValueTreeError::Invalid("snapshot caller pool"));
        }
        self.read(id, max)
    }
}

#[cfg(all(test, unix))]
#[path = "../tests/stage_s1_snapshot_source_tests.rs"]
mod stage_s1_snapshot_source_tests;

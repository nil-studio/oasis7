//! Bounded, durable physical representations of IWS pages. A successful put is
//! provisional storage, never world acceptance or a protected-root publication.
//! Logical pages remain retained; physical orphan reclamation retains every recipe.
//! Local path/lease/directory durability currently requires Unix; create/open
//! reject other platforms before reserving memory or changing the filesystem.
use oasis7_cas::frame_codec::{self, FrameDescriptor};
use oasis7_formal_protocol::incremental_value::{
    VALUE_MAX_NODE_BYTES, ValueNodeReader, ValueNodeWriter, ValueTreeError,
};
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation, ReservedValue,
};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[path = "incremental_page_store_files.rs"]
mod files;
#[path = "incremental_page_pack.rs"]
mod pack;
#[path = "incremental_page_store_recipe.rs"]
mod recipe;
#[path = "incremental_page_reclaim.rs"]
mod reclaim;
pub use reclaim::{
    PageReclaimFailure, PageReclaimReport, PageReclaimWork, reclaim_orphan_page_frames,
};

const FORMAT: &[u8] = b"oasis7.iws.physical-pages.v1\n";
const RAW_WORKSPACE: usize = 512 * 1024;
// Conservative codec admission includes the native zstd context and window,
// encoded/read buffers and Rust metadata. RSS remains separately measurable.
const ENCODE_WORKSPACE: usize = 16 * 1024 * 1024;
const DECODE_WORKSPACE: usize = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum PageStoreError {
    UnsupportedPlatform,
    Missing([u8; 32]),
    Corrupt(&'static str),
    ResourceLimited(&'static str),
    Memory(MemoryLimitExceeded),
    Io(io::Error),
    Cancelled,
}
impl std::fmt::Display for PageStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for PageStoreError {}
impl From<io::Error> for PageStoreError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<oasis7_private_fs::Error> for PageStoreError {
    fn from(error: oasis7_private_fs::Error) -> Self {
        use oasis7_private_fs::{Error, Invalid};
        match error {
            Error::Unsupported => Self::UnsupportedPlatform,
            Error::Io(error) => Self::Io(error),
            Error::Invalid(reason) => Self::Corrupt(match reason {
                Invalid::Type => "physical path type",
                Invalid::OwnerOrWriteMode => "physical path owner/write mode",
                Invalid::OpenIdentity => "physical path changed",
                Invalid::SyncType => "physical sync path",
                Invalid::SyncIdentity => "physical sync identity",
                Invalid::EmptyLength => "physical lease payload",
                Invalid::EmptyIdentity => "physical lease identity",
            }),
        }
    }
}
impl From<MemoryLimitExceeded> for PageStoreError {
    fn from(e: MemoryLimitExceeded) -> Self {
        Self::Memory(e)
    }
}
type Result<T> = std::result::Result<T, PageStoreError>;

#[derive(Debug, Clone, Copy)]
pub enum PageCompression {
    Raw,
    Zstd,
}

/// Physical allowances are independent of logical ValueIoBudget. Failed work
/// remains spent. Counters include recipes, frames and duplicate readback.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageIoBudget {
    pub reads_remaining: u64,
    pub read_bytes_remaining: u64,
    pub writes_remaining: u64,
    pub write_bytes_remaining: u64,
}
impl PageIoBudget {
    fn read_part(&mut self, bytes: usize) -> Result<()> {
        if self.read_bytes_remaining < bytes as u64 {
            return Err(PageStoreError::ResourceLimited("physical read allowance"));
        }
        self.read_bytes_remaining -= bytes as u64;
        Ok(())
    }
    fn read(&mut self, bytes: usize) -> Result<()> {
        if self.reads_remaining == 0 || self.read_bytes_remaining < bytes as u64 {
            return Err(PageStoreError::ResourceLimited("physical read allowance"));
        }
        self.reads_remaining -= 1;
        self.read_bytes_remaining -= bytes as u64;
        Ok(())
    }
    fn write(&mut self, bytes: usize) -> Result<()> {
        if self.writes_remaining == 0 || self.write_bytes_remaining < bytes as u64 {
            return Err(PageStoreError::ResourceLimited("physical write allowance"));
        }
        self.writes_remaining -= 1;
        self.write_bytes_remaining -= bytes as u64;
        Ok(())
    }
}

pub struct IncrementalPageStore {
    root: PathBuf,
    memory: MemoryBudget,
    compression: PageCompression,
    // A permanent shared kernel lease prevents later cooperative maintenance
    // from retiring representations under readers/writers. No TTL/PID lease.
    _lease: File,
    _charge: MemoryReservation,
}
// A single actual read retains its winning recipe under the original decode
// workspace until the caller finishes using its frame descriptors.
struct PageRead {
    bytes: Arc<ReservedValue<Vec<u8>>>,
    frames: Vec<FrameDescriptor>,
    _workspace: MemoryReservation,
}

impl IncrementalPageStore {
    /// Only create a fresh dedicated directory; never reinterpret an existing
    /// world or complete a partially initialized directory implicitly.
    pub fn create(root: &Path, memory: MemoryBudget, compression: PageCompression) -> Result<Self> {
        require_platform()?;
        let charge = admit_path(root, &memory, MemoryClass::Ordinary)?;
        files::create_store(root)?;
        Self::finish_open(root, memory, compression, charge)
    }
    /// Missing/unknown format or fixed guard fails without creating any files.
    pub fn open(
        root: &Path,
        memory: MemoryBudget,
        compression: PageCompression,
        class: MemoryClass,
    ) -> Result<Self> {
        require_platform()?;
        let charge = admit_path(root, &memory, class)?;
        Self::finish_open(root, memory, compression, charge)
    }
    fn finish_open(
        root: &Path,
        memory: MemoryBudget,
        compression: PageCompression,
        charge: MemoryReservation,
    ) -> Result<Self> {
        let lease = files::open_store(root)?;
        Ok(Self {
            root: root.to_owned(),
            memory,
            compression,
            _lease: lease,
            _charge: charge,
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Exact admission pool shared by this store's state/value sessions.
    /// This borrowed handle grants no owner qualification or allocation class.
    pub fn memory_budget(&self) -> &MemoryBudget {
        &self.memory
    }

    pub fn put_page(
        &self,
        id: [u8; 32],
        bytes: &ReservedValue<Vec<u8>>,
        io: &mut PageIoBudget,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        self.put_page_class(id, bytes, MemoryClass::Ordinary, io, cancelled)
    }
    fn put_page_class(
        &self,
        id: [u8; 32],
        bytes: &ReservedValue<Vec<u8>>,
        class: MemoryClass,
        io: &mut PageIoBudget,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        check_cancelled(cancelled)?;
        reclaim::check_publication(&self.root)?;
        if !bytes.uses_budget(&self.memory) || bytes.capacity() > bytes.reserved_bytes() {
            return Err(PageStoreError::Corrupt("unaccounted/cross-pool input"));
        }
        if bytes.is_empty()
            || bytes.len() > VALUE_MAX_NODE_BYTES
            || blake3::hash(bytes).as_bytes() != &id
        {
            return Err(PageStoreError::Corrupt("page length/hash"));
        }
        let _workspace = self.memory.reserve(
            match self.compression {
                PageCompression::Raw => RAW_WORKSPACE,
                PageCompression::Zstd => ENCODE_WORKSPACE,
            },
            class,
        )?;
        files::validate_store_io(&self.root, io, cancelled)?;
        files::validate_lease(&self.root, &self._lease)?;
        if files::exists(&self.root.join("recipes").join(hex::encode(id)))? {
            return self.check_existing(&id, bytes, class, io, cancelled);
        }
        let mut frames = Vec::with_capacity(recipe::MAX_FRAMES);
        for chunk in frame_codec::chunks(bytes) {
            check_cancelled(cancelled)?;
            let (descriptor, stored) =
                frame_codec::encode(chunk, matches!(self.compression, PageCompression::Zstd))?;
            files::publish(
                &self.root,
                "frames",
                &hex::encode(descriptor.stored),
                &stored,
                io,
                cancelled,
                true,
            )?;
            frames.push(descriptor);
        }
        let encoded = recipe::encode(&id, bytes.len(), &frames)?;
        files::publish(
            &self.root,
            "recipes",
            &hex::encode(id),
            &encoded,
            io,
            cancelled,
            false,
        )?;
        self.check_existing(&id, bytes, class, io, cancelled)
    }
    fn check_existing(
        &self,
        id: &[u8; 32],
        bytes: &[u8],
        class: MemoryClass,
        io: &mut PageIoBudget,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        let stored = self.read_page_with_recipe(id, VALUE_MAX_NODE_BYTES, class, io, cancelled)?;
        if stored.bytes.as_slice() != bytes {
            return Err(PageStoreError::Corrupt("immutable page differs"));
        }
        // An earlier publisher may have died after link() but before its
        // directory/file barriers. Readable bytes alone do not reestablish
        // durability. Sync the actually selected representation's closure,
        // including the winner of a concurrent raw/zstd recipe publication.
        // The verified recipe and its decode workspace remain live through
        // every barrier; no second locator read or cross-operation memo is used.
        let recipe_path = self.root.join("recipes").join(hex::encode(id));
        for frame in &stored.frames {
            check_cancelled(cancelled)?;
            files::sync(&self.root.join("frames").join(hex::encode(frame.stored)))?;
        }
        files::sync(&self.root.join("frames"))?;
        files::sync(&recipe_path)?;
        files::sync(&self.root.join("recipes"))?;
        Ok(())
    }

    pub fn read_page(
        &self,
        id: &[u8; 32],
        max_bytes: usize,
        class: MemoryClass,
        io: &mut PageIoBudget,
        cancelled: &AtomicBool,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>> {
        let read = self.read_page_with_recipe(id, max_bytes, class, io, cancelled)?;
        Ok(read.bytes)
    }

    fn read_page_with_recipe(
        &self,
        id: &[u8; 32],
        max_bytes: usize,
        class: MemoryClass,
        io: &mut PageIoBudget,
        cancelled: &AtomicBool,
    ) -> Result<PageRead> {
        check_cancelled(cancelled)?;
        let _workspace = self.memory.reserve(DECODE_WORKSPACE, class)?;
        files::validate_store_io(&self.root, io, cancelled)?;
        files::validate_lease(&self.root, &self._lease)?;
        let path = self.root.join("recipes").join(hex::encode(id));
        let encoded = files::read(&path, recipe::MAX_RECIPE_BYTES, io, cancelled).map_err(
            |error| match error {
                PageStoreError::Io(error) if error.kind() == io::ErrorKind::NotFound => {
                    PageStoreError::Missing(*id)
                }
                error => error,
            },
        )?;
        let (length, frames) = recipe::decode(id, &encoded)?;
        if length > max_bytes {
            return Err(PageStoreError::ResourceLimited("requested page bound"));
        }
        let charge = self.memory.reserve(length + 128, class)?;
        let mut output = Vec::with_capacity(length);
        // At most MAX_FRAMES entries, with total decoded bytes <= this page's
        // declared length. The existing decode workspace admits this local
        // reuse; no cache or carrier escapes into another operation/class.
        let mut decoded_frames: Vec<(FrameDescriptor, Vec<u8>)> =
            Vec::with_capacity(recipe::MAX_FRAMES);
        for frame in &frames {
            check_cancelled(cancelled)?;
            if let Some((_, decoded)) = decoded_frames.iter().find(|(known, _)| known == frame) {
                output.extend_from_slice(decoded);
                continue;
            }
            let path = self.root.join("frames").join(hex::encode(frame.stored));
            let stored = files::read(&path, frame_codec::FRAME_BYTES, io, cancelled)?;
            let decoded = frame_codec::decode(frame, &stored)
                .map_err(|_| PageStoreError::Corrupt("physical frame"))?;
            output.extend_from_slice(&decoded);
            decoded_frames.push((*frame, decoded));
        }
        check_cancelled(cancelled)?;
        if output.len() != length
            || output.capacity() > charge.bytes()
            || blake3::hash(&output).as_bytes() != id
        {
            return Err(PageStoreError::Corrupt("reconstructed page"));
        }
        Ok(PageRead {
            bytes: Arc::new(charge.retain(output)),
            frames,
            _workspace,
        })
    }

    /// One operation owns its physical allowance and cancellation state. It
    /// borrows this store's shared process memory pool, never creates a pool.
    pub fn value_session(&self, io: PageIoBudget) -> ValuePageSession<'_> {
        ValuePageSession {
            store: self,
            io: Mutex::new(io),
            cancelled: AtomicBool::new(false),
            caller_cancelled: None,
        }
    }
    /// Use one caller-owned flag throughout physical reads and writes. The
    /// ordinary session's local flag remains an additional boundary stop.
    pub fn value_session_with_cancelled<'a>(
        &'a self,
        io: PageIoBudget,
        cancelled: &'a AtomicBool,
    ) -> ValuePageSession<'a> {
        ValuePageSession {
            store: self,
            io: Mutex::new(io),
            cancelled: AtomicBool::new(false),
            caller_cancelled: Some(cancelled),
        }
    }
}
fn require_platform() -> Result<()> {
    if !cfg!(unix) {
        return Err(PageStoreError::UnsupportedPlatform);
    }
    Ok(())
}
fn admit_path(root: &Path, memory: &MemoryBudget, class: MemoryClass) -> Result<MemoryReservation> {
    if !root.is_absolute() || root.as_os_str().len() > 4096 {
        return Err(PageStoreError::ResourceLimited(
            "absolute bounded store path",
        ));
    }
    Ok(memory.reserve(root.as_os_str().len() * 4 + 4096, class)?)
}
fn check_cancelled(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::Acquire) {
        Err(PageStoreError::Cancelled)
    } else {
        Ok(())
    }
}

pub struct ValuePageSession<'a> {
    store: &'a IncrementalPageStore,
    io: Mutex<PageIoBudget>,
    pub cancelled: AtomicBool,
    caller_cancelled: Option<&'a AtomicBool>,
}
impl ValuePageSession<'_> {
    pub(crate) fn physical_cancelled(&self) -> &AtomicBool {
        self.caller_cancelled.unwrap_or(&self.cancelled)
    }
    pub(crate) fn check_cancelled(&self) -> Result<()> {
        check_cancelled(&self.cancelled)?;
        check_cancelled(self.physical_cancelled())
    }
    pub fn remaining_io(&self) -> Result<PageIoBudget> {
        self.io
            .lock()
            .map(|io| io.clone())
            .map_err(|_| PageStoreError::Corrupt("physical session poisoned"))
    }
}
impl ValuePageSession<'_> {
    /// Publishes the same paid producer bytes to an independent physical
    /// namespace without cloning their heap allocation or its reservation.
    pub fn put_node_borrowed(
        &mut self,
        id: [u8; 32],
        bytes: &ReservedValue<Vec<u8>>,
    ) -> std::result::Result<(), ValueTreeError> {
        if self.caller_cancelled.is_some() {
            self.check_cancelled().map_err(value_error)?;
        }
        let cancelled = self.caller_cancelled.unwrap_or(&self.cancelled);
        let io = self
            .io
            .get_mut()
            .map_err(|_| ValueTreeError::Invalid("physical session poisoned"))?;
        let result = self
            .store
            .put_page(id, bytes, io, cancelled)
            .map_err(value_error);
        if self.caller_cancelled.is_some() {
            self.check_cancelled().map_err(value_error)?;
        }
        result
    }
}
impl ValueNodeWriter for ValuePageSession<'_> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> std::result::Result<(), ValueTreeError> {
        self.put_node_borrowed(id, &bytes)
    }
}
impl ValueNodeReader for ValuePageSession<'_> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max_bytes: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> std::result::Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        if !self.store.memory.same_pool(memory) {
            return Err(ValueTreeError::Invalid("physical session memory pool"));
        }
        if self.caller_cancelled.is_some() {
            self.check_cancelled().map_err(value_error)?;
        }
        let mut io = self
            .io
            .lock()
            .map_err(|_| ValueTreeError::Invalid("physical session poisoned"))?;
        let result = self
            .store
            .read_page(id, max_bytes, class, &mut io, self.physical_cancelled())
            .map_err(value_error);
        if self.caller_cancelled.is_some() {
            self.check_cancelled().map_err(value_error)?;
        }
        result
    }
}
fn value_error(error: PageStoreError) -> ValueTreeError {
    match error {
        PageStoreError::UnsupportedPlatform => {
            ValueTreeError::Invalid("physical pages require Unix path/lease/directory fsync")
        }
        PageStoreError::Memory(error) => ValueTreeError::Memory(error),
        PageStoreError::ResourceLimited(reason) => ValueTreeError::ResourceLimited(reason),
        PageStoreError::Cancelled => ValueTreeError::Cancelled,
        PageStoreError::Corrupt(reason) => ValueTreeError::Invalid(reason),
        PageStoreError::Missing(_) => ValueTreeError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "physical page missing",
        )),
        PageStoreError::Io(error) => ValueTreeError::Io(error),
    }
}

#[cfg(all(test, unix))]
#[path = "incremental_page_store_tests.rs"]
mod tests;

#[cfg(all(test, not(unix)))]
#[test]
fn unsupported_platform_rejects_before_creating_store() {
    let path = std::env::temp_dir().join(format!(
        "oasis7-unsupported-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    assert!(matches!(
        IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw),
        Err(PageStoreError::UnsupportedPlatform)
    ));
    assert!(matches!(
        IncrementalPageStore::open(
            &path,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary
        ),
        Err(PageStoreError::UnsupportedPlatform)
    ));
    assert!(!path.exists());
    assert_eq!(memory.used(), 0);
}

#[path = "incremental_state_store.rs"]
mod state_store;
pub use state_store::{ChargedMerklePage, StatePageSession};

#[path = "incremental_buffered_page_writer.rs"]
mod buffered_writer;
pub use buffered_writer::{BUFFERED_PAGE_MAX_BYTES, BufferedPageWriter};

#[path = "incremental_object_store.rs"]
pub mod objects;

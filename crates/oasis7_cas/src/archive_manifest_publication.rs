//! Bounded retention of native O7AM bytes; not an archive head receipt.
use super::{ArchiveManifestV1, PIN_AND_PATH_SCRATCH_BYTES, archive_memory, invalid, wire_len};
use crate::{COMPRESSED_BLOB_HEADER_LEN, COMPRESSED_BLOB_MAGIC, LocalCasStore, WorldError};
use oasis7_proto::memory_budget::MemoryBudget;
use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{self, Read},
    path::{Component, Path},
};

const CHUNK: usize = 8192;
const PIN_PROBE: u64 = 67 + 128 + 1;
const MAX_PATH_BYTES: usize = 4096;
const MAX_PATH_COMPONENTS: usize = 32;
// unique_atomic_temp_path: includes u32 PID, u128 time and u64 sequence.
const TEMP_SUFFIX: usize = ".tmp---".len() + 10 + 39 + 20;

type Work<'a> = dyn FnMut(u64, u64) -> io::Result<()> + 'a;

/// Same caller owner throughout one raw archive publication. The physical
/// allowance is read input only. Work polls cancellation; never reenter CAS
/// from the callback, including while the retention guard is active.
pub struct RawArchivePublishBudget<'a> {
    pub memory: &'a MemoryBudget,
    pub physical_read_bytes: &'a mut u64,
    pub charge_work: &'a mut dyn FnMut(u64, u64) -> io::Result<()>,
}

#[derive(Debug)]
pub enum RawArchivePublishError {
    RetentionBusy,
    /// The recognized legacy representation is preserved, never normalized
    /// or repinned by the bounded raw entry.
    CompatibilityRequired,
    /// No manifest blob or pin was modified. Opening the retention lock
    /// may have initialized the empty lock file or CAS directories.
    Refused(WorldError),
    /// An error after starting the durable tail. Reconcile this same CID
    /// and scope; the error does not establish that nothing reached disk.
    PublicationUnknown {
        cid: [u8; 32],
        error: WorldError,
    },
}

impl fmt::Display for RawArchivePublishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RetentionBusy => f.write_str("archive CAS retention lock is busy"),
            Self::CompatibilityRequired => {
                f.write_str("archive CAS raw publication requires legacy compatibility")
            }
            Self::Refused(error) => write!(f, "archive CAS publication refused: {error:?}"),
            Self::PublicationUnknown { cid, error } => {
                write!(
                    f,
                    "archive CAS publication outcome unknown for {}: {error:?}",
                    blake3::Hash::from_bytes(*cid)
                )
            }
        }
    }
}

impl std::error::Error for RawArchivePublishError {}

impl From<WorldError> for RawArchivePublishError {
    fn from(value: WorldError) -> Self {
        Self::Refused(value)
    }
}

impl From<io::Error> for RawArchivePublishError {
    fn from(value: io::Error) -> Self {
        Self::Refused(value.into())
    }
}

type Result<T> = std::result::Result<T, RawArchivePublishError>;

impl LocalCasStore {
    /// Publish only the existing canonical raw O7AM representation in a
    /// private archive namespace. This does not select an archive head.
    /// After Work admits the native durability tail, filesystem sync is not
    /// interruptible and a subsequent error cannot establish rollback.
    // dark: #8601
    pub fn persist_raw_archive_manifest_bounded(
        &self,
        scope: &str,
        manifest: &ArchiveManifestV1,
        max_segments: usize,
        budget: RawArchivePublishBudget<'_>,
    ) -> Result<[u8; 32]> {
        let count = manifest.segments().len();
        if count > max_segments || scope.len() > 255 {
            return Err(invalid().into());
        }
        let (root_width, root_depth) = path_bound(self.root(), 0)?;
        (budget.charge_work)(1 + root_depth, root_width + scope.len() as u64)?;
        let _scratch = archive_memory(budget.memory, PIN_AND_PATH_SCRATCH_BYTES)?;
        #[cfg(windows)]
        {
            // The native validator rejects unsupported drive prefixes and
            // device components before probing any ancestor metadata.
            (budget.charge_work)(1 + 2 * root_depth, root_width * (1 + 2 * root_depth))?;
            crate::windows_local::validate_path(self.root())?;
        }
        self.check_archive_store(scope)?;
        let _wire = archive_memory(budget.memory, wire_len(count)?)?;
        manifest.validate_continuity_with_work(budget.charge_work)?;
        let bytes = manifest.encode_with_work(true, budget.charge_work)?;
        let mut hasher = blake3::Hasher::new();
        for chunk in bytes.chunks(CHUNK) {
            (budget.charge_work)(1 + (chunk.len() as u64).div_ceil(64), chunk.len() as u64)?;
            hasher.update(chunk);
        }
        let digest = hasher.finalize();
        let hash = digest.to_hex();
        let path = self.pin_scope_shard_path(scope, hash.as_str())?;
        let blob = self.blob_path(hash.as_str())?;
        let (pin_width, pin_depth) = path_bound(&path, TEMP_SUFFIX)?;
        let (blob_width, blob_depth) = path_bound(&blob, TEMP_SUFFIX)?;
        let width = pin_width.max(blob_width);
        let depth = pin_depth.max(blob_depth);
        // Pre-admit existing path/lock metadata, including Windows prefix
        // verification and limited file opens. The native lock never waits.
        (budget.charge_work)(16 + 16 * depth, (16 + 32 * depth) * width)?;
        #[cfg(windows)]
        crate::windows_local::validate_path(&path)?;
        let _retention = self
            .try_lock_retention()?
            .ok_or(RawArchivePublishError::RetentionBusy)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                debit(budget.physical_read_bytes, PIN_PROBE)?;
                (budget.charge_work)(8, 4 * PIN_PROBE)?;
                let pins = BTreeSet::from([hash.to_string()]);
                self.verify_pin_scope_shard_unlocked(scope, hash.as_str(), &pins)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let existing = crate::store::open_existing_blob(&blob)?;
        let already_staged = existing.is_some();
        if let Some(file) = existing {
            verify_raw(
                file,
                hash.as_str(),
                &bytes,
                budget.physical_read_bytes,
                budget.charge_work,
            )?;
        }

        // Pre-admit the native durability tail, not IO wall time. The blob
        // and singleton pin each use the original atomic writer with <=16
        // temporary names, including cleanup. Cover root-to-parent creation,
        // path qualification (Windows), namespace and ancestor syncs.
        let attempts =
            crate::ATOMIC_TEMP_CREATE_ATTEMPTS as u64 * if already_staged { 1 } else { 2 };
        let path_visits = 40 + 4 * attempts + 32 * depth;
        let path_bytes = (32 + 8 * attempts + 64 * depth) * width;
        let write_bytes = if already_staged {
            0
        } else {
            bytes.len() as u64
        };
        let visits = path_visits.checked_add(write_bytes).ok_or_else(invalid)?;
        (budget.charge_work)(visits, path_bytes + 4 * PIN_PROBE + write_bytes)?;

        (|| -> std::result::Result<(), WorldError> {
            if !already_staged {
                crate::write_bytes_atomic(&blob, &bytes)?;
            }
            #[cfg(unix)]
            fs::File::open(self.blobs_dir())?.sync_all()?;
            #[cfg(windows)]
            crate::windows_local::confirm_namespace(self.blobs_dir(), &blob)?;
            crate::bao_stream::durable_pin(self, hash.as_str(), scope)?;
            Ok(())
        })()
        .map_err(|error| RawArchivePublishError::PublicationUnknown {
            cid: *digest.as_bytes(),
            error,
        })?;
        Ok(*digest.as_bytes())
    }
}

fn path_bound(path: &Path, trailing: usize) -> Result<(u64, u64)> {
    let width = path
        .as_os_str()
        .len()
        .checked_add(trailing)
        .ok_or_else(invalid)?;
    if width > MAX_PATH_BYTES {
        return Err(invalid().into());
    }
    let depth = path.components().count();
    if !path.is_absolute()
        || depth > MAX_PATH_COMPONENTS
        || path.components().any(|part| part == Component::ParentDir)
    {
        return Err(invalid().into());
    }
    Ok((width as u64, depth as u64))
}

fn debit(remaining: &mut u64, amount: u64) -> Result<()> {
    *remaining = remaining.checked_sub(amount).ok_or_else(invalid)?;
    Ok(())
}

fn verify_raw(
    mut file: fs::File,
    hash: &str,
    expected: &[u8],
    remaining: &mut u64,
    work: &mut Work<'_>,
) -> Result<()> {
    let original = expected.len() as u64;
    let length = file.metadata()?.len();
    // Limit even a legacy file before reading its representation header.
    // This uses only the existing codec's wire length bound, not a decoder.
    let maximum = COMPRESSED_BLOB_HEADER_LEN
        .checked_add(zstd::zstd_safe::compress_bound(expected.len()))
        .ok_or_else(invalid)? as u64;
    if length == 0 || length > maximum {
        return Err(invalid().into());
    }
    debit(remaining, length.checked_add(1).ok_or_else(invalid)?)?;

    let mut prefix = [0; COMPRESSED_BLOB_HEADER_LEN];
    let prefix = &mut prefix[..length.min(COMPRESSED_BLOB_HEADER_LEN as u64) as usize];
    work(4, 2 * prefix.len() as u64)?;
    file.read_exact(prefix)?;
    if prefix.len() == COMPRESSED_BLOB_HEADER_LEN
        && prefix.starts_with(COMPRESSED_BLOB_MAGIC)
        && prefix[8..16] == original.to_le_bytes()
        && &prefix[16..] == hash.as_bytes()
    {
        return Err(RawArchivePublishError::CompatibilityRequired);
    }
    if length != original || prefix != &expected[..prefix.len()] {
        return Err(invalid().into());
    }
    let mut scratch = [0; CHUNK];
    for chunk in expected[prefix.len()..].chunks(CHUNK) {
        let count = chunk.len() as u64;
        work(1 + count.div_ceil(64), 2 * count)?;
        let observed = &mut scratch[..chunk.len()];
        file.read_exact(observed)?;
        if observed != chunk {
            return Err(invalid().into());
        }
    }
    work(1, 1)?;
    if file.read(&mut [0])? != 0 {
        return Err(invalid().into());
    }
    Ok(())
}

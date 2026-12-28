//! Stage S1 cold history index. A validated index is not an authority receipt.
use crate::{
    CheckpointReadBudget, HashAlgorithm, LocalCasStore, WorldError,
    local_blob_codec::read_paid_blake3_file,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use std::{collections::BTreeSet, fs, io, mem::size_of};
// dark: #8601
#[path = "archive_manifest_append.rs"]
mod append;
pub use append::{ArchiveManifestPrefixSelection, RetainedArchivePrefix};
// dark: #8601
#[path = "archive_manifest_publication.rs"]
mod publication;
pub use publication::{RawArchivePublishBudget, RawArchivePublishError};

pub(crate) const MAX_RAW_WAL_BYTES: u32 = 64 * 1024 * 1024;
pub(crate) const MAX_COLD_BUNDLE_BYTES: u32 = 65 * 1024 * 1024;
const HEADER_BYTES: usize = 109;
const ENTRY_BYTES: usize = 224;
pub(super) const PIN_AND_PATH_SCRATCH_BYTES: usize = 128 * 1024;

impl LocalCasStore {
    /// Retain the canonical index in an already initialized archive CAS. The
    /// caller supplies the actual previously retained checkpoints and bundles
    /// when building `manifest`. Publication here does not select a head.
    // dark: #8601
    pub fn persist_archive_manifest(
        &self,
        scope: &str,
        manifest: &ArchiveManifestV1,
        max_segments: usize,
        memory: &MemoryBudget,
    ) -> Result<[u8; 32], WorldError> {
        self.check_archive_store(scope)?;
        let count = manifest.segments().len();
        if count > max_segments {
            return Err(invalid());
        }
        manifest.validate_continuity()?;
        let _scratch = archive_memory(memory, PIN_AND_PATH_SCRATCH_BYTES)?;
        let _input = memory
            .reserve(wire_len(count)?, MemoryClass::Ordinary)
            .map_err(|_| invalid())?;
        let bytes = manifest.encode()?;
        let digest = blake3::hash(&bytes);
        let hash = digest.to_hex();

        let _retention = self.lock_retention()?;
        let path = self.pin_scope_shard_path(scope, hash.as_str())?;
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let pins = BTreeSet::from([hash.to_string()]);
                self.verify_pin_scope_shard_unlocked(scope, hash.as_str(), &pins)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let blob = self.blob_path(hash.as_str())?;
        if let Some(file) = crate::store::open_existing_blob(&blob)? {
            let mut physical_bytes = u64::MAX;
            let (length, _) = read_paid_blake3_file(
                file,
                hash.as_str(),
                bytes.len(),
                memory,
                &mut physical_bytes,
                "invalid Stage S1 archive manifest",
                |reader| io::copy(reader, &mut io::sink()),
            )?;
            if length != bytes.len() as u64 {
                return Err(invalid());
            }
        } else {
            // Preserve canonical bytes directly for new O7AM members.
            crate::write_bytes_atomic(&blob, &bytes)?;
        }
        #[cfg(unix)]
        fs::File::open(self.blobs_dir())?.sync_all()?;
        #[cfg(windows)]
        crate::windows_local::confirm_namespace(self.blobs_dir(), &self.blob_path(hash.as_str())?)?;
        crate::bao_stream::durable_pin(self, hash.as_str(), scope)?;
        Ok(*digest.as_bytes())
    }

    /// Reopen a retained index selected by a trusted archive head. A missing
    /// or inconsistent CAS receipt is a failure and is never repaired here.
    // dark: #8601
    pub fn read_retained_archive_manifest(
        &self,
        scope: &str,
        expected_scope: [u8; 32],
        cid: [u8; 32],
        max_segments: usize,
        memory: &MemoryBudget,
    ) -> Result<ReservedValue<ArchiveManifestV1>, WorldError> {
        let mut physical_bytes = u64::MAX;
        self.read_paid_retained_archive_manifest(
            scope,
            expected_scope,
            cid,
            max_segments,
            memory,
            &mut physical_bytes,
        )
    }

    /// Verify the scoped manifest while charging the exact physical source.
    pub fn read_paid_retained_archive_manifest(
        &self,
        scope: &str,
        expected_scope: [u8; 32],
        cid: [u8; 32],
        max_segments: usize,
        memory: &MemoryBudget,
        physical_bytes: &mut u64,
    ) -> Result<ReservedValue<ArchiveManifestV1>, WorldError> {
        self.read_metered_retained_archive_manifest(
            scope,
            expected_scope,
            cid,
            max_segments,
            memory,
            CheckpointReadBudget {
                physical_bytes,
                charge_work: &mut |_, _| Ok(()),
            },
        )
    }

    /// Charge logical archive indexing on the same Work owner as replay.
    // dark: #8601
    pub fn read_metered_retained_archive_manifest(
        &self,
        scope: &str,
        expected_scope: [u8; 32],
        cid: [u8; 32],
        max_segments: usize,
        memory: &MemoryBudget,
        budget: CheckpointReadBudget<'_>,
    ) -> Result<ReservedValue<ArchiveManifestV1>, WorldError> {
        let maximum = wire_len(max_segments)?;
        let input_work = (maximum as u64).checked_mul(3).ok_or_else(invalid)?;
        // Initialize the bounded input, decode it and verify the decoded CID.
        (budget.charge_work)(4, input_work)?;
        self.check_archive_store(scope)?;
        let _scratch = archive_memory(memory, PIN_AND_PATH_SCRATCH_BYTES)?;
        let _wire = memory
            .reserve(maximum, MemoryClass::Ordinary)
            .map_err(|_| invalid())?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(maximum).map_err(|_| invalid())?;
        if bytes.capacity() != maximum {
            return Err(invalid());
        }
        bytes.resize(maximum, 0);

        let _retention = self.lock_retention()?;
        let hash = blake3::Hash::from_bytes(cid).to_hex();
        self.verify_pin_scope_shard_unlocked(
            scope,
            hash.as_str(),
            &BTreeSet::from([hash.to_string()]),
        )?;
        let file = crate::store::open_existing_blob(&self.blob_path(hash.as_str())?)?.ok_or_else(
            || WorldError::BlobNotFound {
                content_hash: hash.to_string(),
            },
        )?;
        let (count, _) = read_paid_blake3_file(
            file,
            hash.as_str(),
            maximum,
            memory,
            budget.physical_bytes,
            "invalid Stage S1 archive manifest",
            |reader| {
                let mut filled = 0;
                while filled < bytes.len() {
                    let read = reader.read(&mut bytes[filled..])?;
                    if read == 0 {
                        break;
                    }
                    filled += read;
                }
                Ok(filled)
            },
        )?;
        let count_segments = count.checked_sub(HEADER_BYTES).ok_or_else(invalid)? / ENTRY_BYTES;
        if count != wire_len(count_segments)? {
            return Err(invalid());
        }
        // Both the fixed-width entry decoder and its continuity validator
        // walk the actual manifest. Charge them before materializing entries.
        (budget.charge_work)(1 + 4 * count_segments as u64, 3 * count as u64)?;
        let heap = count_segments
            .checked_mul(size_of::<ArchiveSegmentV1>())
            .and_then(|bytes| bytes.checked_add(size_of::<ArchiveManifestV1>()))
            .ok_or_else(invalid)?;
        let decoded = memory
            .reserve(heap, MemoryClass::Ordinary)
            .map_err(|_| invalid())?;
        let manifest = ArchiveManifestV1::decode(&bytes[..count], max_segments)?;
        if manifest.scope() != expected_scope {
            return Err(invalid());
        }
        Ok(decoded.retain(manifest))
    }

    pub(super) fn check_archive_store(&self, scope: &str) -> Result<(), WorldError> {
        if !cfg!(any(unix, windows))
            || self.hash_algorithm() != HashAlgorithm::Blake3
            || scope.len() > 255
        {
            return Err(invalid());
        }
        crate::pin_store::check_public_pin_scope(scope)?;
        crate::validate_pin_path_component(scope, "archive pin scope")?;
        if !fs::symlink_metadata(self.root())?.is_dir() {
            return Err(invalid());
        }
        Ok(())
    }
}

fn archive_memory(
    memory: &MemoryBudget,
    bytes: usize,
) -> Result<oasis7_proto::memory_budget::MemoryReservation, WorldError> {
    memory
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(|_| invalid())
}

fn invalid() -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: "invalid Stage S1 archive manifest".into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalOriginalV1 {
    pub byte_len: u32,
    pub hash: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveBundleV1 {
    pub cid: [u8; 32],
    pub compressed_len: u32,
    pub original: WalOriginalV1,
}

impl ArchiveBundleV1 {
    pub fn validate(&self) -> Result<(), WorldError> {
        if self.compressed_len == 0
            || self.compressed_len > MAX_COLD_BUNDLE_BYTES
            || self.original.byte_len == 0
            || self.original.byte_len > MAX_RAW_WAL_BYTES
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveSegmentV1 {
    /// Inclusive tick interval; the start root precedes the first tick.
    pub first_tick: u64,
    pub last_tick: u64,
    pub start_root: [u8; 32],
    pub end_root: [u8; 32],
    pub wal_segment_index: u64,
    pub base_checkpoint_cid: [u8; 32],
    pub end_receipts_root: [u8; 32],
    pub bundle: ArchiveBundleV1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveManifestV1 {
    scope: [u8; 32],
    genesis_root: [u8; 32],
    previous_manifest_cid: Option<[u8; 32]>,
    segments: Vec<ArchiveSegmentV1>,
}

impl ArchiveManifestV1 {
    pub fn new(
        scope: [u8; 32],
        genesis_root: [u8; 32],
        previous_manifest_cid: Option<[u8; 32]>,
        segments: Vec<ArchiveSegmentV1>,
    ) -> Result<Self, WorldError> {
        let value = Self {
            scope,
            genesis_root,
            previous_manifest_cid,
            segments,
        };
        value.validate_continuity()?;
        Ok(value)
    }

    pub fn scope(&self) -> [u8; 32] {
        self.scope
    }

    pub fn genesis_root(&self) -> [u8; 32] {
        self.genesis_root
    }

    pub fn previous_manifest_cid(&self) -> Option<[u8; 32]> {
        self.previous_manifest_cid
    }

    pub fn head_end_tick(&self) -> u64 {
        self.segments.last().map_or(0, |s| s.last_tick)
    }

    pub fn segments(&self) -> &[ArchiveSegmentV1] {
        &self.segments
    }

    pub fn validate_continuity(&self) -> Result<(), WorldError> {
        self.validate_continuity_with_work(&mut |_, _| Ok(()))
    }

    fn validate_continuity_with_work(
        &self,
        work: &mut dyn FnMut(u64, u64) -> io::Result<()>,
    ) -> Result<(), WorldError> {
        u32::try_from(self.segments.len()).map_err(|_| invalid())?;
        let mut previous_tick = 0u64;
        let mut previous_root = self.genesis_root;
        for (ordinal, segment) in self.segments.iter().enumerate() {
            work(8, ENTRY_BYTES as u64)?;
            segment.bundle.validate()?;
            if previous_tick.checked_add(1) != Some(segment.first_tick)
                || segment.last_tick < segment.first_tick
                || segment.start_root != previous_root
                || segment.wal_segment_index != ordinal as u64 + 1
            {
                return Err(invalid());
            }
            previous_tick = segment.last_tick;
            previous_root = segment.end_root;
        }
        Ok(())
    }

    /// Both endpoints must be covered; lookup is O(log S), without rescanning.
    pub fn locate_tick_range(
        &self,
        first_tick: u64,
        last_tick: u64,
    ) -> Result<&[ArchiveSegmentV1], WorldError> {
        if first_tick == 0 || first_tick > last_tick {
            return Err(invalid());
        }
        let first = self.segments.partition_point(|s| s.last_tick < first_tick);
        let last = self.segments.partition_point(|s| s.first_tick <= last_tick);
        let range = self.segments.get(first..last).ok_or_else(invalid)?;
        if range.first().is_none_or(|s| s.first_tick > first_tick)
            || range.last().is_none_or(|s| s.last_tick < last_tick)
        {
            return Err(invalid());
        }
        Ok(range)
    }

    /// Fixed-width O7AM v1; no platform-dependent padding or trailing data.
    pub fn encode(&self) -> Result<Vec<u8>, WorldError> {
        self.encode_with_work(false, &mut |_, _| Ok(()))
    }

    fn encode_with_work(
        &self,
        require_exact_capacity: bool,
        work: &mut dyn FnMut(u64, u64) -> io::Result<()>,
    ) -> Result<Vec<u8>, WorldError> {
        let count = u32::try_from(self.segments.len()).map_err(|_| invalid())?;
        let length = wire_len(self.segments.len())?;
        work(8, HEADER_BYTES as u64)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| invalid())?;
        if require_exact_capacity && bytes.capacity() != length {
            return Err(invalid());
        }
        bytes.extend_from_slice(b"O7AM");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes.extend_from_slice(&self.scope);
        bytes.extend_from_slice(&self.genesis_root);
        bytes.push(u8::from(self.previous_manifest_cid.is_some()));
        bytes.extend_from_slice(&self.previous_manifest_cid.unwrap_or([0; 32]));
        for segment in &self.segments {
            work(11, ENTRY_BYTES as u64)?;
            bytes.extend_from_slice(&segment.first_tick.to_le_bytes());
            bytes.extend_from_slice(&segment.last_tick.to_le_bytes());
            bytes.extend_from_slice(&segment.start_root);
            bytes.extend_from_slice(&segment.end_root);
            bytes.extend_from_slice(&segment.bundle.cid);
            bytes.extend_from_slice(&segment.bundle.compressed_len.to_le_bytes());
            bytes.extend_from_slice(&segment.bundle.original.byte_len.to_le_bytes());
            bytes.extend_from_slice(&segment.bundle.original.hash);
            bytes.extend_from_slice(&segment.wal_segment_index.to_le_bytes());
            bytes.extend_from_slice(&segment.base_checkpoint_cid);
            bytes.extend_from_slice(&segment.end_receipts_root);
        }
        Ok(bytes)
    }

    /// The caller bounds the number of index entries before allocating.
    pub fn decode(bytes: &[u8], max_segments: usize) -> Result<Self, WorldError> {
        if bytes.len() < HEADER_BYTES || &bytes[..8] != b"O7AM\x01\0\0\0" {
            return Err(invalid());
        }
        let count = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        if count > max_segments || bytes.len() != wire_len(count)? {
            return Err(invalid());
        }
        let previous_manifest_cid = match bytes[76] {
            0 if bytes[77..109] == [0; 32] => None,
            1 => Some(bytes[77..109].try_into().unwrap()),
            _ => return Err(invalid()),
        };
        let mut segments = Vec::new();
        segments.try_reserve_exact(count).map_err(|_| invalid())?;
        if segments.capacity() != count {
            return Err(invalid());
        }
        for entry in bytes[HEADER_BYTES..].chunks_exact(ENTRY_BYTES) {
            segments.push(ArchiveSegmentV1 {
                first_tick: u64::from_le_bytes(entry[..8].try_into().unwrap()),
                last_tick: u64::from_le_bytes(entry[8..16].try_into().unwrap()),
                start_root: entry[16..48].try_into().unwrap(),
                end_root: entry[48..80].try_into().unwrap(),
                wal_segment_index: u64::from_le_bytes(entry[152..160].try_into().unwrap()),
                base_checkpoint_cid: entry[160..192].try_into().unwrap(),
                end_receipts_root: entry[192..224].try_into().unwrap(),
                bundle: ArchiveBundleV1 {
                    cid: entry[80..112].try_into().unwrap(),
                    compressed_len: u32::from_le_bytes(entry[112..116].try_into().unwrap()),
                    original: WalOriginalV1 {
                        byte_len: u32::from_le_bytes(entry[116..120].try_into().unwrap()),
                        hash: entry[120..152].try_into().unwrap(),
                    },
                },
            });
        }
        Self::new(
            bytes[12..44].try_into().unwrap(),
            bytes[44..76].try_into().unwrap(),
            previous_manifest_cid,
            segments,
        )
    }
}

fn wire_len(count: usize) -> Result<usize, WorldError> {
    count
        .checked_mul(ENTRY_BYTES)
        .and_then(|length| length.checked_add(HEADER_BYTES))
        .ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(first_tick: u64, last_tick: u64, before: u8, after: u8) -> ArchiveSegmentV1 {
        ArchiveSegmentV1 {
            first_tick,
            last_tick,
            start_root: [before; 32],
            end_root: [after; 32],
            wal_segment_index: u64::from(before) + 1,
            base_checkpoint_cid: [before + 20; 32],
            end_receipts_root: [after + 40; 32],
            bundle: ArchiveBundleV1 {
                cid: [5; 32],
                compressed_len: 10,
                original: WalOriginalV1 {
                    byte_len: 100,
                    hash: [6; 32],
                },
            },
        }
    }

    fn assert_invalid_archive_manifest<T: std::fmt::Debug>(result: Result<T, WorldError>) {
        assert!(
            matches!(
                result,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "invalid Stage S1 archive manifest"
            ),
            "expected invalid Stage S1 archive manifest error, got {result:?}"
        );
    }

    #[test]
    fn contiguous_index_roundtrips_and_locates_inclusive_ranges() {
        let segments = vec![
            segment(1, 5, 0, 1),
            segment(6, 9, 1, 2),
            segment(10, 12, 2, 3),
        ];
        let manifest =
            ArchiveManifestV1::new([9; 32], [0; 32], Some([8; 32]), segments.clone()).unwrap();
        let bytes = manifest.encode().unwrap();
        let restored = ArchiveManifestV1::decode(&bytes, 3).unwrap();
        assert_eq!(restored, manifest);
        assert_eq!(restored.previous_manifest_cid(), Some([8; 32]));
        assert_eq!(restored.head_end_tick(), 12);
        let mut bad_tag = bytes.clone();
        bad_tag[76] = 2;
        assert_invalid_archive_manifest(ArchiveManifestV1::decode(&bad_tag, 3));
        let mut bad_index = bytes.clone();
        bad_index[HEADER_BYTES + ENTRY_BYTES + 152] = 1;
        assert_invalid_archive_manifest(ArchiveManifestV1::decode(&bad_index, 3));
        assert_eq!(
            restored.locate_tick_range(5, 10).unwrap(),
            segments.as_slice()
        );
        assert_eq!(restored.locate_tick_range(6, 9).unwrap(), &segments[1..2]);
        assert_invalid_archive_manifest(restored.locate_tick_range(9, 13));
        assert_invalid_archive_manifest(restored.locate_tick_range(0, 1));
        assert_invalid_archive_manifest(restored.locate_tick_range(9, 8));
        assert_invalid_archive_manifest(ArchiveManifestV1::decode(&bytes, 2));
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_invalid_archive_manifest(ArchiveManifestV1::decode(&trailing, 3));
        assert_invalid_archive_manifest(ArchiveManifestV1::decode(&bytes[..bytes.len() - 1], 3));
        let mut bad_root = bytes;
        bad_root[HEADER_BYTES + ENTRY_BYTES + 16] ^= 1;
        assert_invalid_archive_manifest(ArchiveManifestV1::decode(&bad_root, 3));
    }

    #[test]
    fn rejects_gaps_overlaps_wrong_roots_and_wrapped_ticks() {
        for segments in [
            vec![segment(2, 5, 0, 1)],
            vec![segment(1, 5, 0, 1), segment(7, 9, 1, 2)],
            vec![segment(1, 5, 0, 1), segment(5, 9, 1, 2)],
            vec![segment(1, 5, 0, 1), segment(6, 9, 7, 2)],
            vec![segment(1, u64::MAX, 0, 1), segment(0, 1, 1, 2)],
        ] {
            assert_invalid_archive_manifest(ArchiveManifestV1::new(
                [9; 32], [0; 32], None, segments,
            ));
        }
        let empty = ArchiveManifestV1::new([9; 32], [0; 32], None, Vec::new()).unwrap();
        assert_invalid_archive_manifest(empty.locate_tick_range(1, 1));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn bounded_raw_archive_publish_requires_exact_paid_retry_and_preserves_refusals() {
        use crate::BlobStore;

        const PIN_READ: u64 = 196;
        let root = crate::tests::temp_dir("bounded-raw-archive");
        fs::create_dir(&root).unwrap();
        let store = LocalCasStore::new(&root);
        let count = 40;
        let segments: Vec<_> = (1..=count)
            .map(|tick| segment(tick as u64, tick as u64, (tick - 1) as u8, tick as u8))
            .collect();
        let archive = ArchiveManifestV1::new([9; 32], [0; 32], None, segments.clone()).unwrap();
        let other = ArchiveManifestV1::new([9; 32], [0; 32], Some([7; 32]), segments).unwrap();
        let expected = archive.encode().unwrap();
        let cid = *blake3::hash(&expected).as_bytes();
        let other_cid = blake3::hash(&other.encode().unwrap()).to_hex();
        let hash = blake3::Hash::from_bytes(cid).to_hex();
        let blob = store.blob_path(hash.as_str()).unwrap();
        let pin = store.pin_scope_shard_path("wal", hash.as_str()).unwrap();
        let memory_size = PIN_AND_PATH_SCRATCH_BYTES + expected.len();
        let full = MemoryBudget::new(memory_size, 0).unwrap();
        let short = MemoryBudget::new(memory_size - 1, 0).unwrap();
        let raw_bytes = expected.len() as u64 + 1;
        let publish = |manifest: &ArchiveManifestV1,
                       memory: &MemoryBudget,
                       physical: &mut u64,
                       work: &mut dyn FnMut(u64, u64) -> io::Result<()>| {
            store.persist_raw_archive_manifest_bounded(
                "wal",
                manifest,
                count,
                RawArchivePublishBudget {
                    memory,
                    physical_read_bytes: physical,
                    charge_work: work,
                },
            )
        };
        let mut no_read = 0;
        assert!(matches!(
            publish(&archive, &short, &mut no_read, &mut |_, _| Ok(())),
            Err(RawArchivePublishError::Refused(_))
        ));
        assert!(!blob.exists() && !pin.exists());
        assert_eq!(short.used(), 0);
        let held = store.acquire_retention_guard().unwrap();
        assert!(matches!(
            publish(&archive, &full, &mut no_read, &mut |_, _| Ok(())),
            Err(RawArchivePublishError::RetentionBusy)
        ));
        assert!(!blob.exists() && !pin.exists());
        drop(held);

        let mut fresh_checkpoints = 0;
        assert_eq!(
            publish(&archive, &full, &mut no_read, &mut |_, _| {
                fresh_checkpoints += 1;
                Ok(())
            })
            .unwrap(),
            cid,
        );
        assert_eq!(no_read, 0);
        assert_eq!(fs::read(&blob).unwrap(), expected);
        let original_pin = fs::read(&pin).unwrap();
        let mut points = 0;
        assert!(matches!(
            publish(&other, &full, &mut no_read, &mut |_, _| {
                points += 1;
                if points == fresh_checkpoints {
                    Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "cancel before durable O7AM publication",
                    ))
                } else {
                    Ok(())
                }
            }),
            Err(RawArchivePublishError::Refused(_))
        ));
        assert_eq!(points, fresh_checkpoints);
        assert!(!store.blob_path(other_cid.as_str()).unwrap().exists());
        assert!(
            !store
                .pin_scope_shard_path("wal", other_cid.as_str())
                .unwrap()
                .exists()
        );

        for (mut allowance, left) in [
            (PIN_READ - 1, PIN_READ - 1),
            (PIN_READ + raw_bytes - 1, raw_bytes - 1),
        ] {
            assert!(matches!(
                publish(&archive, &full, &mut allowance, &mut |_, _| Ok(())),
                Err(RawArchivePublishError::Refused(_))
            ));
            assert_eq!(allowance, left);
            assert_eq!(fs::read(&pin).unwrap(), original_pin);
            assert_eq!(fs::read(&blob).unwrap(), expected);
        }
        let reopened = LocalCasStore::new(&root);
        let mut exact = PIN_READ + raw_bytes;
        assert_eq!(
            reopened
                .persist_raw_archive_manifest_bounded(
                    "wal",
                    &archive,
                    count,
                    RawArchivePublishBudget {
                        memory: &full,
                        physical_read_bytes: &mut exact,
                        charge_work: &mut |_, _| Ok(()),
                    },
                )
                .unwrap(),
            cid
        );
        assert_eq!(exact, 0);
        assert_eq!(full.used(), 0);
        let garbage = reopened.put_bytes(b"unretained test payload").unwrap();
        assert!(reopened.prune_unpinned(0).unwrap() > 0);
        assert!(!reopened.has(&garbage).unwrap());
        let reader_memory = MemoryBudget::new(
            memory_size + count * size_of::<ArchiveSegmentV1>() + size_of::<ArchiveManifestV1>(),
            0,
        )
        .unwrap();
        let loaded = reopened
            .read_retained_archive_manifest("wal", [9; 32], cid, count, &reader_memory)
            .unwrap();
        assert_eq!(*loaded, archive);
        drop(loaded);
        assert_eq!(reader_memory.used(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn retained_archive_reopens_exact_bytes_after_retry_and_gc() {
        use crate::BlobStore;

        let root = crate::tests::temp_dir("retained-archive");
        fs::create_dir(&root).unwrap();
        let store = LocalCasStore::new(&root);
        let memory = MemoryBudget::new(PIN_AND_PATH_SCRATCH_BYTES + 8192, 0).unwrap();
        let archive = ArchiveManifestV1::new(
            [9; 32],
            [0; 32],
            None,
            vec![segment(1, 5, 0, 1), segment(6, 9, 1, 2)],
        )
        .unwrap();
        let expected = archive.encode().unwrap();
        let cid = store
            .persist_archive_manifest("wal", &archive, 2, &memory)
            .unwrap();
        assert_eq!(&cid, blake3::hash(&expected).as_bytes());
        let reopened = LocalCasStore::new(&root);
        assert_eq!(
            reopened
                .persist_archive_manifest("wal", &archive, 2, &memory)
                .unwrap(),
            cid
        );
        assert_eq!(memory.used(), 0);

        let garbage = reopened.put_bytes(b"discarded provisional index").unwrap();
        assert!(reopened.prune_unpinned(0).unwrap() > 0);
        assert!(!reopened.has(&garbage).unwrap());
        let result = reopened
            .read_retained_archive_manifest("wal", [9; 32], cid, 2, &memory)
            .unwrap();
        assert_eq!(*result, archive);
        assert_eq!(result.encode().unwrap(), expected);
        assert_eq!(memory.used(), result.reserved_bytes());
        drop(result);
        assert_eq!(memory.used(), 0);

        let physical_length = expected.len() as u64 + 1;
        for refusal in [0, 1, 2] {
            let mut physical = physical_length;
            let mut checkpoints = 0;
            let read = reopened.read_metered_retained_archive_manifest(
                "wal",
                [9; 32],
                cid,
                2,
                &memory,
                CheckpointReadBudget {
                    physical_bytes: &mut physical,
                    charge_work: &mut |visits, bytes| {
                        assert!(visits > 0 && bytes > 0);
                        let checkpoint = checkpoints;
                        checkpoints += 1;
                        if checkpoint == refusal {
                            return Err(io::Error::other("archive manifest Work refusal"));
                        }
                        Ok(())
                    },
                },
            );
            if refusal == 2 {
                assert_eq!(*read.unwrap(), archive);
                assert_eq!(checkpoints, 2);
            } else {
                assert!(matches!(
                    read,
                    Err(WorldError::Io(message)) if message == "archive manifest Work refusal"
                ));
                assert_eq!(checkpoints, refusal + 1);
            }
            assert_eq!(physical, if refusal == 0 { physical_length } else { 0 });
            assert_eq!(memory.used(), 0);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn archive_wrong_scope_short_budget_and_conflicting_receipt_fail_closed() {
        use crate::BlobStore;

        let root = crate::tests::temp_dir("retained-archive-refusal");
        fs::create_dir(&root).unwrap();
        let store = LocalCasStore::new(&root);
        let memory = MemoryBudget::new(PIN_AND_PATH_SCRATCH_BYTES + 8192, 0).unwrap();
        let short =
            MemoryBudget::new(PIN_AND_PATH_SCRATCH_BYTES + wire_len(1).unwrap() - 1, 0).unwrap();
        let archive =
            ArchiveManifestV1::new([9; 32], [0; 32], None, vec![segment(1, 5, 0, 1)]).unwrap();
        assert!(
            store
                .persist_archive_manifest("wal", &archive, 0, &memory)
                .is_err()
        );
        assert!(
            store
                .persist_archive_manifest("wal", &archive, 1, &short)
                .is_err()
        );
        assert!(store.list_effective_pins().unwrap().is_empty());
        assert_eq!(short.used(), 0);
        let cid = store
            .persist_archive_manifest("wal", &archive, 1, &memory)
            .unwrap();
        assert!(
            store
                .read_retained_archive_manifest("other", [9; 32], cid, 1, &memory)
                .is_err()
        );
        assert!(
            store
                .read_retained_archive_manifest("wal", [8; 32], cid, 1, &memory)
                .is_err()
        );
        assert!(
            store
                .read_retained_archive_manifest("wal", [9; 32], cid, 0, &memory)
                .is_err()
        );
        assert!(
            store
                .read_retained_archive_manifest("wal", [9; 32], cid, 1, &short)
                .is_err()
        );
        assert_eq!(memory.used(), 0);
        let hash = blake3::Hash::from_bytes(cid).to_hex();
        let wrong = store.put_bytes(b"different retained object").unwrap();
        store
            .replace_pin_scope_shard("wal", hash.as_str(), &BTreeSet::from([wrong.clone()]))
            .unwrap();
        assert!(
            store
                .persist_archive_manifest("wal", &archive, 1, &memory)
                .is_err()
        );
        assert!(
            store
                .read_retained_archive_manifest("wal", [9; 32], cid, 1, &memory)
                .is_err()
        );
        assert_eq!(store.list_effective_pins().unwrap(), [wrong]);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn compatible_compressed_archive_charges_decoder_before_retry_or_read() {
        use crate::BlobStore;

        let root = crate::tests::temp_dir("retained-compressed-archive");
        let store = LocalCasStore::new(&root);
        let count = 16;
        let entries = (1..=count)
            .map(|tick| segment(tick as u64, tick as u64, (tick - 1) as u8, tick as u8))
            .collect();
        let archive = ArchiveManifestV1::new([9; 32], [0; 32], None, entries).unwrap();
        let bytes = archive.encode().unwrap();
        let cid = *blake3::hash(&bytes).as_bytes();
        let hash = store.put_bytes(&bytes).unwrap();
        let path = store.blob_path(&hash).unwrap();
        let compressed = fs::read(&path).unwrap();
        assert!(compressed.starts_with(crate::COMPRESSED_BLOB_MAGIC));

        let ordinary = PIN_AND_PATH_SCRATCH_BYTES + wire_len(count).unwrap() + 8192;
        let small = MemoryBudget::new(ordinary, 0).unwrap();
        let full =
            MemoryBudget::new(ordinary + crate::verified_retention::PREPARATION_BYTES, 0).unwrap();
        let mut wrapped_read = compressed.len() as u64 + 1;
        assert!(matches!(
            store.persist_raw_archive_manifest_bounded(
                "wal",
                &archive,
                count,
                RawArchivePublishBudget {
                    memory: &small,
                    physical_read_bytes: &mut wrapped_read,
                    charge_work: &mut |_, _| Ok(()),
                },
            ),
            Err(RawArchivePublishError::CompatibilityRequired)
        ));
        assert_eq!(wrapped_read, 0);
        assert_eq!(fs::read(&path).unwrap(), compressed);
        assert_eq!(small.used(), 0);
        assert!(
            store
                .persist_archive_manifest("wal", &archive, count, &small)
                .is_err()
        );
        assert!(store.list_effective_pins().unwrap().is_empty());
        assert_eq!(
            store
                .persist_archive_manifest("wal", &archive, count, &full)
                .unwrap(),
            cid
        );
        assert!(
            store
                .read_retained_archive_manifest("wal", [9; 32], cid, count, &small)
                .is_err()
        );
        let mut physical_bytes = compressed.len() as u64;
        assert!(
            store
                .read_paid_retained_archive_manifest(
                    "wal",
                    [9; 32],
                    cid,
                    count,
                    &full,
                    &mut physical_bytes
                )
                .is_err()
        );
        assert_eq!(physical_bytes, compressed.len() as u64);
        physical_bytes += 1;
        let read = store
            .read_paid_retained_archive_manifest(
                "wal",
                [9; 32],
                cid,
                count,
                &full,
                &mut physical_bytes,
            )
            .unwrap();
        assert_eq!(physical_bytes, 0);
        assert_eq!(*read, archive);
        drop(read);
        assert_eq!(fs::read(&path).unwrap(), compressed);
        let mut overlong = compressed;
        overlong.extend_from_slice(&0x184D2A50u32.to_le_bytes());
        overlong.extend_from_slice(&8192u32.to_le_bytes());
        overlong.extend_from_slice(&[0; 8192]);
        fs::write(path, overlong).unwrap();
        physical_bytes = u64::MAX;
        assert!(
            store
                .read_paid_retained_archive_manifest(
                    "wal",
                    [9; 32],
                    cid,
                    count,
                    &full,
                    &mut physical_bytes
                )
                .is_err()
        );
        assert_eq!(physical_bytes, u64::MAX);
        assert_eq!(small.used(), 0);
        assert_eq!(full.used(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}

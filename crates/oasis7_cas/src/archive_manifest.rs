//! Stage S1 cold history index. A validated index is not an authority receipt.
use crate::WorldError;

pub const MAX_RAW_WAL_BYTES: u32 = 64 * 1024 * 1024;
pub const MAX_COLD_BUNDLE_BYTES: u32 = 65 * 1024 * 1024;
const HEADER_BYTES: usize = 109;
const ENTRY_BYTES: usize = 224;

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
        u32::try_from(self.segments.len()).map_err(|_| invalid())?;
        let mut previous_tick = 0u64;
        let mut previous_root = self.genesis_root;
        for (ordinal, segment) in self.segments.iter().enumerate() {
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
        let count = u32::try_from(self.segments.len()).map_err(|_| invalid())?;
        let length = wire_len(self.segments.len())?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| invalid())?;
        bytes.extend_from_slice(b"O7AM");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes.extend_from_slice(&self.scope);
        bytes.extend_from_slice(&self.genesis_root);
        bytes.push(u8::from(self.previous_manifest_cid.is_some()));
        bytes.extend_from_slice(&self.previous_manifest_cid.unwrap_or([0; 32]));
        for segment in &self.segments {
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
        assert!(ArchiveManifestV1::decode(&bad_tag, 3).is_err());
        let mut bad_index = bytes.clone();
        bad_index[HEADER_BYTES + ENTRY_BYTES + 152] = 1;
        assert!(ArchiveManifestV1::decode(&bad_index, 3).is_err());
        assert_eq!(
            restored.locate_tick_range(5, 10).unwrap(),
            segments.as_slice()
        );
        assert_eq!(restored.locate_tick_range(6, 9).unwrap(), &segments[1..2]);
        assert!(restored.locate_tick_range(9, 13).is_err());
        assert!(restored.locate_tick_range(0, 1).is_err());
        assert!(restored.locate_tick_range(9, 8).is_err());
        assert!(ArchiveManifestV1::decode(&bytes, 2).is_err());
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(ArchiveManifestV1::decode(&trailing, 3).is_err());
        assert!(ArchiveManifestV1::decode(&bytes[..bytes.len() - 1], 3).is_err());
        let mut bad_root = bytes;
        bad_root[HEADER_BYTES + ENTRY_BYTES + 16] ^= 1;
        assert!(ArchiveManifestV1::decode(&bad_root, 3).is_err());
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
            assert!(ArchiveManifestV1::new([9; 32], [0; 32], None, segments).is_err());
        }
        let empty = ArchiveManifestV1::new([9; 32], [0; 32], None, Vec::new()).unwrap();
        assert!(empty.locate_tick_range(1, 1).is_err());
    }
}

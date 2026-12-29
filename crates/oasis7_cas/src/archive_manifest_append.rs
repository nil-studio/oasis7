//! Prepare an append from observed O7AM bytes without changing retention.
use super::{
    ArchiveManifestV1, ArchiveSegmentV1, ENTRY_BYTES, HEADER_BYTES, archive_memory, invalid,
    wire_len,
};
use crate::{CheckpointReadBudget, LocalCasStore, WorldError};
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
use std::{io, mem::size_of, ptr};

/// The archive selection supplied by the caller's existing durable owner.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ArchiveManifestPrefixSelection<'a> {
    pub pin_scope: &'a str,
    pub wal_scope: [u8; 32],
    pub manifest_cid: [u8; 32],
}

/// Exact prefix observed in one CAS. This is not a retention lease or proof
/// that the caller's current WAL selection still refers to this prefix.
// dark: #8601
pub struct RetainedArchivePrefix<'a> {
    store: &'a LocalCasStore,
    selection: ArchiveManifestPrefixSelection<'a>,
    manifest: ReservedValue<ArchiveManifestV1>,
}

impl LocalCasStore {
    /// Observe the specified retained prefix through the existing compatible
    /// reader. That reader can wait on retention; acquire this observation
    /// separately, outside any writer fence or bounded publication operation.
    // dark: #8601
    pub fn read_retained_archive_prefix<'a>(
        &'a self,
        selection: ArchiveManifestPrefixSelection<'a>,
        max_segments: usize,
        memory: &MemoryBudget,
        budget: CheckpointReadBudget<'_>,
    ) -> Result<RetainedArchivePrefix<'a>, WorldError> {
        (budget.charge_work)(3, size_of::<RetainedArchivePrefix<'_>>() as u64)?;
        let manifest = self.read_metered_retained_archive_manifest(
            selection.pin_scope,
            selection.wal_scope,
            selection.manifest_cid,
            max_segments,
            memory,
            budget,
        )?;
        Ok(RetainedArchivePrefix {
            store: self,
            selection,
            manifest,
        })
    }
}

impl RetainedArchivePrefix<'_> {
    /// Prepare exactly one provisional append, without locks, I/O or publication.
    /// The caller must requalify the WAL/heads and the entry's checkpoint and
    /// bundle evidence independently before any durable head update.
    pub fn prepare_successor(
        &self,
        store: &LocalCasStore,
        expected: ArchiveManifestPrefixSelection<'_>,
        next: ArchiveSegmentV1,
        max_segments: usize,
        memory: &MemoryBudget,
        charge_work: &mut dyn FnMut(u64, u64) -> io::Result<()>,
    ) -> Result<ReservedValue<ArchiveManifestV1>, WorldError> {
        if expected.pin_scope.len() > 255 {
            return Err(invalid());
        }
        charge_work(
            8,
            (HEADER_BYTES + ENTRY_BYTES + expected.pin_scope.len()) as u64,
        )?;
        if !ptr::eq(self.store, store)
            || self.selection != expected
            || !self.manifest.uses_budget(memory)
        {
            return Err(invalid());
        }
        let old = &self.manifest.segments;
        let last = old.last().ok_or_else(invalid)?;
        let count = old.len().checked_add(1).ok_or_else(invalid)?;
        if count > max_segments
            || u32::try_from(count).is_err()
            || last.wal_segment_index.checked_add(1) != Some(next.wal_segment_index)
            || last.last_tick.checked_add(1) != Some(next.first_tick)
            || next.first_tick > next.last_tick
            || last.end_root != next.start_root
        {
            return Err(invalid());
        }
        next.bundle.validate()?;
        wire_len(count)?;

        let row_size = size_of::<ArchiveSegmentV1>();
        let heap = count
            .checked_mul(row_size)
            .and_then(|bytes| bytes.checked_add(size_of::<ArchiveManifestV1>()))
            .ok_or_else(invalid)?;
        charge_work(1, u64::try_from(heap).map_err(|_| invalid())?)?;
        // Both the old and new backing are charged while both are live.
        let fee = archive_memory(memory, heap)?;
        let mut segments = Vec::new();
        segments.try_reserve_exact(count).map_err(|_| invalid())?;
        if segments.capacity() != count {
            return Err(invalid());
        }
        for row in old.iter().chain(std::iter::once(&next)) {
            charge_work(1, 2 * row_size as u64)?;
            segments.push(*row);
        }

        // Decode already qualified every old row. The new boundary is the
        // only addition, so no unmetered second continuity pass is needed.
        Ok(fee.retain(ArchiveManifestV1 {
            scope: self.manifest.scope,
            genesis_root: self.manifest.genesis_root,
            previous_manifest_cid: Some(self.selection.manifest_cid),
            segments,
        }))
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use crate::archive_manifest::{
        ArchiveBundleV1, PIN_AND_PATH_SCRATCH_BYTES, RawArchivePublishBudget, WalOriginalV1,
    };
    use oasis7_proto::memory_budget::MemoryClass;
    use std::fs;

    fn entry(ticks: (u64, u64), before: u8, after: u8) -> ArchiveSegmentV1 {
        ArchiveSegmentV1 {
            first_tick: ticks.0,
            last_tick: ticks.1,
            start_root: [before; 32],
            end_root: [after; 32],
            wal_segment_index: u64::from(before) + 1,
            base_checkpoint_cid: [before + 20; 32],
            end_receipts_root: [after + 40; 32],
            bundle: ArchiveBundleV1 {
                cid: [after + 50; 32],
                compressed_len: 10,
                original: WalOriginalV1 {
                    byte_len: 100,
                    hash: [after + 60; 32],
                },
            },
        }
    }

    fn charge(allowance: &mut (u64, u64), visits: u64, bytes: u64) -> io::Result<()> {
        let short = || io::Error::other("archive successor Work exhausted");
        *allowance = (
            allowance.0.checked_sub(visits).ok_or_else(short)?,
            allowance.1.checked_sub(bytes).ok_or_else(short)?,
        );
        Ok(())
    }

    #[test]
    fn retained_o7am_successor_requires_sampled_prefix_and_exact_preparation_budgets() {
        let root = crate::tests::temp_dir("paid-archive-successor");
        fs::create_dir(&root).unwrap();
        let opening = LocalCasStore::new(&root);
        let limit = PIN_AND_PATH_SCRATCH_BYTES + 8192;
        let memory = MemoryBudget::new(limit, 0).unwrap();
        let first = entry((1, 5), 0, 1);
        let next = entry((6, 9), 1, 2);
        let old = ArchiveManifestV1::new([9; 32], [0; 32], None, vec![first]).unwrap();
        let old_wire = old.encode().unwrap();
        let prefix_cid = opening
            .persist_archive_manifest("wal", &old, 1, &memory)
            .unwrap();
        assert_eq!(prefix_cid, *blake3::hash(&old_wire).as_bytes());
        let other = ArchiveManifestV1::new(
            [9; 32],
            [0; 32],
            None,
            vec![ArchiveSegmentV1 {
                end_receipts_root: [99; 32],
                ..first
            }],
        )
        .unwrap();
        let other_cid = opening
            .persist_archive_manifest("wal", &other, 1, &memory)
            .unwrap();
        assert_ne!(other_cid, prefix_cid);

        let reopened = LocalCasStore::new(&root);
        let source = ArchiveManifestPrefixSelection {
            pin_scope: "wal",
            wal_scope: [9; 32],
            manifest_cid: prefix_cid,
        };
        let mut physical = old_wire.len() as u64 + 1;
        let observed = reopened
            .read_retained_archive_prefix(
                source,
                1,
                &memory,
                CheckpointReadBudget {
                    physical_bytes: &mut physical,
                    charge_work: &mut |_, _| Ok(()),
                },
            )
            .unwrap();
        assert_eq!(physical, 0);
        let initial_used = memory.used();
        assert_eq!(initial_used, observed.manifest.reserved_bytes());

        let expected =
            ArchiveManifestV1::new([9; 32], [0; 32], Some(prefix_cid), vec![first, next]).unwrap();
        let expected_wire = expected.encode().unwrap();
        let next_cid = *blake3::hash(&expected_wire).as_bytes();
        let next_hash = blake3::Hash::from_bytes(next_cid).to_hex();
        let next_blob = reopened.blob_path(next_hash.as_str()).unwrap();
        let next_pin = reopened
            .pin_scope_shard_path("wal", next_hash.as_str())
            .unwrap();
        let prepare =
            |expected, next, max, memory, work: &mut dyn FnMut(u64, u64) -> io::Result<()>| {
                observed.prepare_successor(&reopened, expected, next, max, memory, work)
            };

        for wrong in [
            ArchiveManifestPrefixSelection {
                manifest_cid: other_cid,
                ..source
            },
            ArchiveManifestPrefixSelection {
                pin_scope: "different-wal",
                ..source
            },
            ArchiveManifestPrefixSelection {
                wal_scope: [11; 32],
                ..source
            },
        ] {
            let res = prepare(wrong, next, 2, &memory, &mut |_, _| Ok(()));
            assert!(
                matches!(
                    res,
                    Err(WorldError::DistributedValidationFailed { ref reason })
                        if reason == "invalid Stage S1 archive manifest"
                ),
                "unexpected wrong-selection error: {res:?}"
            );
        }
        let wrong_store =
            observed.prepare_successor(&opening, source, next, 2, &memory, &mut |_, _| Ok(()));
        assert!(
            matches!(
                wrong_store,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "invalid Stage S1 archive manifest"
            ),
            "unexpected wrong-store error: {wrong_store:?}"
        );
        let max_seg_res = prepare(source, next, 1, &memory, &mut |_, _| Ok(()));
        assert!(
            matches!(
                max_seg_res,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "invalid Stage S1 archive manifest"
            ),
            "unexpected max_segments error: {max_seg_res:?}"
        );
        let foreign_memory = MemoryBudget::new(limit, 0).unwrap();
        let foreign_res = prepare(source, next, 2, &foreign_memory, &mut |_, _| Ok(()));
        assert!(
            matches!(
                foreign_res,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "invalid Stage S1 archive manifest"
            ),
            "unexpected foreign_memory error: {foreign_res:?}"
        );
        for wrong in [
            ArchiveSegmentV1 {
                wal_segment_index: 3,
                ..next
            },
            ArchiveSegmentV1 {
                first_tick: 7,
                ..next
            },
            ArchiveSegmentV1 {
                start_root: [12; 32],
                ..next
            },
        ] {
            let res = prepare(source, wrong, 2, &memory, &mut |_, _| Ok(()));
            assert!(
                matches!(
                    res,
                    Err(WorldError::DistributedValidationFailed { ref reason })
                        if reason == "invalid Stage S1 archive manifest"
                ),
                "unexpected discontinuity error: {res:?}"
            );
        }

        let mut exact_work = (0, 0);
        let prepared = prepare(source, next, 2, &memory, &mut |visits, bytes| {
            exact_work.0 += visits;
            exact_work.1 += bytes;
            Ok(())
        })
        .unwrap();
        assert_eq!(*prepared, expected);
        assert_eq!(prepared.encode().unwrap(), expected_wire);
        let output_heap = size_of::<ArchiveManifestV1>() + 2 * size_of::<ArchiveSegmentV1>();
        assert_eq!(prepared.reserved_bytes(), output_heap);
        assert_eq!(memory.used(), initial_used + output_heap);
        drop(prepared);
        let padding = memory
            .reserve(
                limit - initial_used - output_heap + 1,
                MemoryClass::Ordinary,
            )
            .unwrap();
        let mem_res = prepare(source, next, 2, &memory, &mut |_, _| Ok(()));
        assert!(
            matches!(
                mem_res,
                Err(WorldError::DistributedValidationFailed { ref reason })
                    if reason == "invalid Stage S1 archive manifest"
            ),
            "unexpected memory budget exhaustion error: {mem_res:?}"
        );
        drop(padding);
        let mut work_short = (exact_work.0, exact_work.1 - 1);
        assert!(matches!(
            prepare(source, next, 2, &memory, &mut |v, b| charge(&mut work_short, v, b)),
            Err(WorldError::Io(message)) if message == "archive successor Work exhausted"
        ));
        assert_eq!(memory.used(), initial_used);
        assert!(!next_blob.exists() && !next_pin.exists());

        let padding = memory
            .reserve(limit - initial_used - output_heap, MemoryClass::Ordinary)
            .unwrap();
        let prepared = prepare(source, next, 2, &memory, &mut |v, b| {
            charge(&mut exact_work, v, b)
        })
        .unwrap();
        assert_eq!(exact_work, (0, 0));
        assert_eq!(*prepared, expected);
        assert_eq!(memory.used(), limit);
        drop(padding);
        assert!(!next_blob.exists() && !next_pin.exists());

        // Retain only as a raw CAS candidate. No WAL or archive heads are selected.
        for (mut allowance, initial) in [(0, 0), (196 + expected_wire.len() as u64 + 1, 1)] {
            assert_eq!(
                reopened
                    .persist_raw_archive_manifest_bounded(
                        "wal",
                        &prepared,
                        2,
                        RawArchivePublishBudget {
                            memory: &memory,
                            physical_read_bytes: &mut allowance,
                            charge_work: &mut |_, _| Ok(()),
                        },
                    )
                    .unwrap(),
                next_cid,
            );
            assert_eq!(allowance, 0, "exact physical allowance (attempt {initial})");
        }
        assert!(next_pin.is_file());
        assert_eq!(fs::read(&next_blob).unwrap(), expected_wire);
        let reloaded = LocalCasStore::new(&root)
            .read_retained_archive_manifest("wal", source.wal_scope, next_cid, 2, &memory)
            .unwrap();
        assert_eq!(*reloaded, expected);
        assert_eq!(reloaded.segments(), &[first, next]);
        assert_eq!(reloaded.previous_manifest_cid(), Some(prefix_cid));
        assert_eq!(observed.manifest.encode().unwrap(), old_wire);
        assert!(!root.join("ARCHIVE_HEAD").exists() && !root.join("LATEST_CHECKPOINT").exists());
        drop(reloaded);
        drop(prepared);
        drop(observed);
        assert_eq!(memory.used(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}

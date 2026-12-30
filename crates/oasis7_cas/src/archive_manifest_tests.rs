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
        assert_invalid_archive_manifest(ArchiveManifestV1::new([9; 32], [0; 32], None, segments));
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
    assert!(matches!(
        store.persist_archive_manifest("wal", &archive, 0, &memory),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(matches!(
        store.persist_archive_manifest("wal", &archive, 1, &short),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(store.list_effective_pins().unwrap().is_empty());
    assert_eq!(short.used(), 0);
    let cid = store
        .persist_archive_manifest("wal", &archive, 1, &memory)
        .unwrap();
    assert!(matches!(
        store.read_retained_archive_manifest("other", [9; 32], cid, 1, &memory),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(matches!(
        store.read_retained_archive_manifest("wal", [8; 32], cid, 1, &memory),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(matches!(
        store.read_retained_archive_manifest("wal", [9; 32], cid, 0, &memory),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(matches!(
        store.read_retained_archive_manifest("wal", [9; 32], cid, 1, &short),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert_eq!(memory.used(), 0);
    let hash = blake3::Hash::from_bytes(cid).to_hex();
    let wrong = store.put_bytes(b"different retained object").unwrap();
    store
        .replace_pin_scope_shard("wal", hash.as_str(), &BTreeSet::from([wrong.clone()]))
        .unwrap();
    assert!(matches!(
        store.persist_archive_manifest("wal", &archive, 1, &memory),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(matches!(
        store.read_retained_archive_manifest("wal", [9; 32], cid, 1, &memory),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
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
    assert!(matches!(
        store.persist_archive_manifest("wal", &archive, count, &small),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert!(store.list_effective_pins().unwrap().is_empty());
    assert_eq!(
        store
            .persist_archive_manifest("wal", &archive, count, &full)
            .unwrap(),
        cid
    );
    assert!(matches!(
        store.read_retained_archive_manifest("wal", [9; 32], cid, count, &small),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    let mut physical_bytes = compressed.len() as u64;
    assert!(matches!(
        store.read_paid_retained_archive_manifest(
            "wal",
            [9; 32],
            cid,
            count,
            &full,
            &mut physical_bytes
        ),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
    assert_eq!(physical_bytes, compressed.len() as u64);
    physical_bytes += 1;
    let read = store
        .read_paid_retained_archive_manifest("wal", [9; 32], cid, count, &full, &mut physical_bytes)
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
    assert!(matches!(
        store.read_paid_retained_archive_manifest(
            "wal",
            [9; 32],
            cid,
            count,
            &full,
            &mut physical_bytes
        ),
        Err(WorldError::DistributedValidationFailed { .. } | WorldError::Io(_))
    ));
    assert_eq!(physical_bytes, u64::MAX);
    assert_eq!(small.used(), 0);
    assert_eq!(full.used(), 0);
    fs::remove_dir_all(root).unwrap();
}

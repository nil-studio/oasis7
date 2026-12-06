use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
pub(in super::super) struct Fixture {
    pub(in super::super) root: PathBuf,
    pub(in super::super) lock: LocalFlockSequencer,
    pub(in super::super) scope: WalScope,
}
pub(in super::super) fn temporary_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "o7-anchor-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}
impl Fixture {
    pub(in super::super) fn new() -> Self {
        let root = temporary_root();
        let lock = LocalFlockSequencer::acquire(&root).unwrap();
        Self {
            root,
            lock,
            scope: WalScope::new("world", "genesis").unwrap(),
        }
    }
    pub(in super::super) fn path(&self) -> PathBuf {
        self.root.join("wal")
    }
    pub(in super::super) fn writer(&self) -> io::Result<AnchoredWriter> {
        AnchoredWriter::create_genesis(
            &self.path(),
            self.scope,
            [1; 32],
            WalFence::Local(&self.lock),
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}
pub(in super::super) fn frame(tick: u64) -> WalFrame {
    WalFrame {
        epoch: 1,
        tick,
        payload: vec![9; 100],
    }
}
#[test]
fn anchored_order_same_fd_single_sync_and_lock() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let original = fs::read(segment_path(&f.path(), 1)).unwrap();
    assert!(LocalFlockSequencer::acquire(&f.path()).is_err());
    assert!(!f.path().join("LOCK").exists() && !f.path().join("BINDING").exists());
    assert_eq!(fs::read(segment_path(&f.path(), 1)).unwrap(), original);
    let foreign = LocalFlockSequencer::acquire(&f.root.join("foreign")).unwrap();
    let mut syncs = 0;
    assert!(
        writer
            .commit_with_io(
                &frame(1),
                [2; 32],
                WalFence::Local(&foreign),
                |file| {
                    syncs += 1;
                    file.sync_data()
                },
                &mut |_| Ok(())
            )
            .is_err()
    );
    assert_eq!(syncs, 0);
    let path = segment_path(&f.path(), 1);
    let inode = writer.file.metadata().unwrap().ino();
    let mut stages = Vec::new();
    writer
        .commit_with_io(
            &frame(1),
            [2; 32],
            WalFence::Local(&f.lock),
            |file| {
                assert_eq!(file.metadata()?.ino(), inode);
                assert!(LocalFlockSequencer::acquire(&f.root).is_err());
                syncs += 1;
                file.sync_data()
            },
            &mut |stage| {
                stages.push(stage);
                let (_, guard) = read_prefix(&mut open_regular(&path, false)?, f.scope, 1)?;
                assert_eq!(guard.tick, if stage == 4 { 0 } else { 1 });
                assert_eq!(
                    fs::metadata(&path)?.len(),
                    PREFIX_LEN + frame(1).encode()?.len() as u64
                );
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(stages, [4, 5, 6]);
    assert_eq!(syncs, 1);
    assert_eq!(writer.last_tick(), 1);
    assert!(!writer.is_poisoned());
    assert!(f.writer().is_err());
}
#[test]
fn anchored_create_and_append_faults_never_publish_writer_or_ack() {
    for fail in 0..4 {
        let f = Fixture::new();
        let mut stages = Vec::new();
        assert!(
            AnchoredWriter::create_with_io(
                &f.path(),
                f.scope,
                [1; 32],
                WalFence::Local(&f.lock),
                &mut |stage| {
                    stages.push(stage);
                    if stage == fail {
                        Err(io::Error::other("injected namespace failure"))
                    } else {
                        Ok(())
                    }
                }
            )
            .is_err()
        );
        assert_eq!(stages, (0..=fail).collect::<Vec<_>>());
        assert!(f.writer().is_err());
        assert_eq!(
            fs::metadata(segment_path(&f.path(), 1)).unwrap().len(),
            PREFIX_LEN
        );
    }
    for fail in 4..=7 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let result = writer.commit_with_io(
            &frame(1),
            [2; 32],
            WalFence::Local(&f.lock),
            |file| {
                if fail == 7 {
                    Err(io::Error::other("sync failed"))
                } else {
                    file.sync_data()
                }
            },
            &mut |stage| {
                if stage == fail {
                    Err(io::Error::other("body/guard/sync boundary"))
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err());
        assert!(writer.is_poisoned());
        assert_eq!(writer.last_tick(), 0);
        let before = fs::read(segment_path(&f.path(), 1)).unwrap();
        assert!(
            writer
                .commit(&frame(1), [2; 32], WalFence::Local(&f.lock))
                .is_err()
        );
        assert_eq!(before, fs::read(segment_path(&f.path(), 1)).unwrap());
    }
}
#[test]
fn anchored_rotation_inventory_precedes_body_and_faults_poison() {
    for fail in 0..=4 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let full = WalFrame {
            epoch: 1,
            tick: 1,
            payload: vec![1; command_wal::MAX_PAYLOAD],
        };
        for tick in 1..=7 {
            writer
                .commit(
                    &WalFrame {
                        tick,
                        ..full.clone()
                    },
                    [tick as u8; 32],
                    WalFence::Local(&f.lock),
                )
                .unwrap();
        }
        let old_seal = writer.guard.seal(writer.header);
        let mut stages = Vec::new();
        let result = writer.commit_with_io(
            &WalFrame { tick: 8, ..full },
            [8; 32],
            WalFence::Local(&f.lock),
            |file| file.sync_data(),
            &mut |stage| {
                stages.push(stage);
                if stage < 4 {
                    assert_eq!(fs::metadata(segment_path(&f.path(), 2))?.len(), PREFIX_LEN);
                }
                if stage == 3 {
                    assert_eq!(read_inventory(&f.path(), f.scope)?.active, 2);
                }
                if stage == fail && fail < 4 {
                    Err(io::Error::other("rotation fault"))
                } else {
                    Ok(())
                }
            },
        );
        if fail < 4 {
            assert!(result.is_err());
            assert!(writer.is_poisoned());
            assert_eq!(stages, (0..=fail).collect::<Vec<_>>());
        } else {
            result.unwrap();
            assert_eq!(stages, [0, 1, 2, 3, 4, 5, 6]);
            assert_eq!(writer.header.previous_seal, old_seal);
            assert_eq!(writer.header.base_tick, 7);
            assert_eq!(writer.last_tick(), 8);
        }
    }
}
#[test]
fn anchored_missing_replaced_corrupt_names_and_epoch_are_rejected_before_write() {
    use std::os::unix::fs::symlink;
    for damage in 0..5 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let path = segment_path(&f.path(), 1);
        match damage {
            0 => fs::remove_file(f.path().join("INVENTORY")).unwrap(),
            1 => fs::write(f.path().join("INVENTORY"), [0; INVENTORY_LEN]).unwrap(),
            2 => {
                fs::rename(&path, f.path().join("saved")).unwrap();
                symlink(f.path().join("saved"), &path).unwrap();
            }
            3 => {
                fs::rename(&path, f.path().join("saved")).unwrap();
                fs::copy(f.path().join("saved"), &path).unwrap();
            }
            _ => {
                writer
                    .file
                    .seek(SeekFrom::Start(HEADER_LEN as u64))
                    .unwrap();
                writer.file.write_all(&[0; GUARD_LEN]).unwrap();
            }
        }
        let len = writer.file.metadata().unwrap().len();
        assert!(
            writer
                .commit(&frame(1), [2; 32], WalFence::Local(&f.lock))
                .is_err()
        );
        assert!(writer.is_poisoned());
        assert_eq!(writer.file.metadata().unwrap().len(), len);
    }
    let root = temporary_root();
    fs::create_dir_all(&root).unwrap();
    let scope = WalScope::new("world", "genesis").unwrap();
    let directory = root.join("wal");
    let lease = root.join("LEASE");
    let old = EpochFencedSequencer::acquire(&lease, scope.wire, 0, 10).unwrap();
    let mut writer =
        AnchoredWriter::create_genesis(&directory, scope, [1; 32], WalFence::Fenced(&old, 1))
            .unwrap();
    let new = EpochFencedSequencer::acquire(&lease, scope.wire, 11, 20).unwrap();
    assert!(
        writer
            .commit(&frame(1), [2; 32], WalFence::Fenced(&old, 11))
            .is_err()
    );
    assert_eq!(writer.file.metadata().unwrap().len(), PREFIX_LEN);
    writer
        .commit(
            &WalFrame {
                epoch: 2,
                ..frame(1)
            },
            [2; 32],
            WalFence::Fenced(&new, 12),
        )
        .unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn three_sealed_anchored_wal_segments_survive_cold_cas_roundtrip() {
    use crate::stage_s1::commit_record::CommitRecord;
    use oasis7_cas::{
        LocalCasStore,
        archive_manifest::WalOriginalV1,
        cold_wal_bundle::{seal_wal_segment_to_cas, stream_cold_wal_bundle},
    };

    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    // Maximum-sized valid CommitRecords force the real 64 MiB rotation.
    // Twenty-two frames seal three segments and leave a nonempty active one.
    let event_len = command_wal::MAX_PAYLOAD - 85;
    for tick in 1..=22u64 {
        let events = vec![tick as u8; event_len];
        let receipts = vec![tick as u8];
        let record = CommitRecord {
            deterministic_time_ms: tick * 1000,
            expected_state_root: *blake3::hash(&events).as_bytes(),
            expected_receipts_root: *blake3::hash(&receipts).as_bytes(),
            original_events: events,
            original_receipts: receipts,
        };
        writer
            .commit(
                &WalFrame {
                    epoch: 1,
                    tick,
                    payload: record.encode().unwrap(),
                },
                record.expected_receipts_root,
                WalFence::Local(&f.lock),
            )
            .unwrap();
    }
    assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 4);
    assert_eq!(writer.last_tick(), 22);
    drop(writer);

    let cas = LocalCasStore::new(f.root.join("archive"));
    let mut bundles = Vec::new();
    for index in 1..=3 {
        let path = segment_path(&f.path(), index);
        let mut file = open_regular(&path, false).unwrap();
        let (header, guard) = read_prefix(&mut file, f.scope, index).unwrap();
        let mut successor = open_regular(&segment_path(&f.path(), index + 1), false).unwrap();
        let (next, _) = read_prefix(&mut successor, f.scope, index + 1).unwrap();
        assert_eq!(next.previous_seal, guard.seal(header));
        assert_eq!(next.base_tick, guard.tick);
        assert_eq!(guard.end, file.metadata().unwrap().len());
        assert_eq!(guard.tick, index * 7);
        file.rewind().unwrap();
        let mut digest = blake3::Hasher::new();
        let byte_len = io::copy(&mut file, &mut digest).unwrap();
        let original = WalOriginalV1 {
            byte_len: u32::try_from(byte_len).unwrap(),
            hash: *digest.finalize().as_bytes(),
        };
        file.rewind().unwrap();
        let bundle = seal_wal_segment_to_cas(&cas, "archive", original, file).unwrap();
        assert!(cas.is_effectively_pinned(&hex::encode(bundle.cid)).unwrap());
        bundles.push(bundle);
    }
    cas.prune_orphan_blobs().unwrap();
    drop(cas);

    let cas = LocalCasStore::new(f.root.join("archive"));
    let restored = f.root.join("restored");
    fs::create_dir(&restored).unwrap();
    for (offset, bundle) in bundles.into_iter().enumerate() {
        let index = offset as u64 + 1;
        let mut expected = open_regular(&segment_path(&f.path(), index), false).unwrap();
        let mut output = File::create(segment_path(&restored, index)).unwrap();
        stream_cold_wal_bundle(&cas, bundle, |reader| {
            let mut actual = [0; 64 * 1024];
            let mut original = [0; 64 * 1024];
            loop {
                let n = reader.read(&mut actual)?;
                if n == 0 {
                    break;
                }
                expected.read_exact(&mut original[..n])?;
                assert_eq!(&actual[..n], &original[..n]);
                output.write_all(&actual[..n])?;
            }
            assert_eq!(expected.read(&mut [0])?, 0);
            output.sync_all()
        })
        .unwrap();
    }
    // The active segment is deliberately not eligible for cold retirement.
    fs::copy(segment_path(&f.path(), 4), segment_path(&restored, 4)).unwrap();
    fs::copy(f.path().join("INVENTORY"), restored.join("INVENTORY")).unwrap();
    let mut seen = 0u64;
    let recovered = AnchoredWriter::recover_genesis(
        &restored,
        f.scope,
        [1; 32],
        &mut AnchorRecoveryWork {
            metadata_ops: 64,
            frames: 32,
            bytes: 4 * command_wal::SEGMENT_BYTES,
        },
        WalFence::Local(&f.lock),
        |frame| {
            seen += 1;
            assert_eq!(frame.tick, seen);
            assert_eq!(frame.epoch, 1);
            let record = CommitRecord::decode(&frame.payload)?;
            assert_eq!(record.deterministic_time_ms, seen * 1000);
            assert_eq!(record.original_events.len(), event_len);
            assert!(record.original_events.iter().all(|b| *b == seen as u8));
            assert_eq!(record.original_receipts, [seen as u8]);
            let state = *blake3::hash(&record.original_events).as_bytes();
            let receipts = *blake3::hash(&record.original_receipts).as_bytes();
            record.verify_roots(state, receipts)?;
            Ok(receipts)
        },
    )
    .unwrap();
    assert_eq!(seen, 22);
    assert_eq!(recovered.last_tick(), 22);
    assert!(segment_path(&f.path(), 1).exists());
    assert!(segment_path(&f.path(), 4).exists());
}

use super::*;
use oasis7_proto::memory_budget::MemoryBudget;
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
    assert_err_contains(
        LocalFlockSequencer::acquire(&f.path()),
        "WAL fence identity",
    );
    assert!(!f.path().join("LOCK").exists() && !f.path().join("BINDING").exists());
    assert_eq!(fs::read(segment_path(&f.path(), 1)).unwrap(), original);
    let foreign = LocalFlockSequencer::acquire(&f.root.join("foreign")).unwrap();
    let mut syncs = 0;
    assert_err_contains(
        writer.commit_with_io(
            &frame(1),
            [2; 32],
            WalFence::Local(&foreign),
            |file| {
                syncs += 1;
                file.sync_data()
            },
            &mut |_| Ok(()),
        ),
        "WAL fence directory mismatch",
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
                assert_err_contains(LocalFlockSequencer::acquire(&f.root), "WouldBlock");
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
    assert_err_contains(f.writer(), "RecoveryRequired: existing anchored profile");
}
#[test]
fn anchored_create_and_append_faults_never_publish_writer_or_ack() {
    for fail in 0..4 {
        let f = Fixture::new();
        let mut stages = Vec::new();
        assert_err_contains(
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
                },
            ),
            "injected namespace failure",
        );
        assert_eq!(stages, (0..=fail).collect::<Vec<_>>());
        assert_err_contains(f.writer(), "RecoveryRequired: existing anchored profile");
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
        assert_err_contains(
            result,
            if fail == 7 {
                "sync failed"
            } else {
                "body/guard/sync boundary"
            },
        );
        assert!(writer.is_poisoned());
        assert_eq!(writer.last_tick(), 0);
        let before = fs::read(segment_path(&f.path(), 1)).unwrap();
        assert_err_contains(
            writer.commit(&frame(1), [2; 32], WalFence::Local(&f.lock)),
            "invalid anchored WAL",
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
            assert_err_contains(result, "rotation fault");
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
        let commit_result = writer.commit(&frame(1), [2; 32], WalFence::Local(&f.lock));
        if damage == 0 {
            assert_err_any(commit_result, &["NotFound", "No such file"]);
        } else {
            assert_err_any(
                commit_result,
                &[
                    "invalid anchored WAL",
                    "WAL fence identity",
                    "symlink",
                    "regular",
                ],
            );
        }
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
    let before = writer
        .qualify_intent_tip(WalFence::Fenced(&old, 2), |_, _| Ok(()))
        .unwrap();
    let new = EpochFencedSequencer::acquire(&lease, scope.wire, 11, 20).unwrap();
    assert_err_contains(
        writer.qualify_intent_tip(WalFence::Fenced(&old, 11), |_, _| Ok(())),
        "StaleEpochRejected",
    );
    let after = writer
        .qualify_intent_tip(WalFence::Fenced(&new, 11), |_, _| Ok(()))
        .unwrap();
    assert_eq!(before.world(), after.world());
    assert_eq!(before.tick(), after.tick());
    assert_eq!(before.ledger(), after.ledger());
    assert_eq!(before.committed_epoch(), after.committed_epoch());
    assert_eq!(before.fence_epoch(), Some(1));
    assert_eq!(after.fence_epoch(), Some(2));
    assert_err_contains(
        writer.commit(&frame(1), [2; 32], WalFence::Fenced(&old, 11)),
        "StaleEpochRejected",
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
    use crate::stage_s1::{archive_inventory::ArchiveInventoryV2, commit_record::CommitRecord};
    use oasis7_cas::{
        LocalCasStore,
        archive_manifest::WalOriginalV1,
        cold_wal_bundle::{seal_wal_segment_to_cas, stream_cold_wal_bundle},
    };
    use oasis7_proto::memory_budget::MemoryBudget;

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
    let memory = MemoryBudget::new(2 * command_wal::MAX_PAYLOAD, 0).unwrap();
    let work = |metadata_ops, frames| AnchorRecoveryWork {
        metadata_ops,
        frames,
        bytes: 12 * command_wal::SEGMENT_BYTES,
    };
    let inventory = fs::read(f.path().join("INVENTORY")).unwrap();
    let foreign = LocalFlockSequencer::acquire(&f.root.join("foreign")).unwrap();
    for (index, metadata_ops, fence, expected) in [
        (4, 64, WalFence::Local(&f.lock), "WAL segment is not sealed"),
        (1, 2, WalFence::Local(&f.lock), "anchor work exhausted"),
        (
            1,
            64,
            WalFence::Local(&foreign),
            "WAL fence directory mismatch",
        ),
    ] {
        assert_err_contains(
            writer.open_sealed_segment(
                index,
                &memory,
                &mut work(metadata_ops, 21),
                fence,
                |_, _| panic!("refusal must precede original replay"),
            ),
            expected,
        );
        assert!(!writer.is_poisoned());
        assert_eq!(writer.last_tick(), 22);
        assert_eq!(memory.used(), 0);
    }

    let cas = LocalCasStore::new(f.root.join("archive"));
    let mut bundles = Vec::new();
    let mut work = work(64, 21);
    let mut expected_tick = 1;
    let mut ledger = [1; 32];
    for index in 1..=3 {
        let previous = ledger;
        let segment = writer
            .open_sealed_segment(
                index,
                &memory,
                &mut work,
                WalFence::Local(&f.lock),
                |prior, frame| {
                    assert_eq!(prior, ledger);
                    assert_eq!(frame.tick, expected_tick);
                    expected_tick += 1;
                    let record = CommitRecord::decode(&frame.payload)?;
                    let state = *blake3::hash(&record.original_events).as_bytes();
                    ledger = *blake3::hash(&record.original_receipts).as_bytes();
                    record.verify_roots(state, ledger)?;
                    Ok(ledger)
                },
            )
            .unwrap();
        let info = segment.info();
        assert_eq!(info.scope_digest, f.scope.digest);
        assert_eq!(info.segment_index, index);
        assert_eq!(
            (info.first_tick, info.last_tick),
            ((index - 1) * 7 + 1, index * 7)
        );
        assert_eq!((info.previous_ledger, info.last_ledger), (previous, ledger));
        let proposed = segment
            .prepare_archive_inventory([3; 32], [4; 32], &mut work)
            .unwrap();
        let image = proposed.encode();
        let decoded = ArchiveInventoryV2::decode(image, f.scope).unwrap();
        assert_eq!(decoded, proposed);
        assert_eq!(decoded.retired_up_to_index(), index);
        assert_eq!(decoded.checkpoint_tick(), info.last_tick);
        assert_eq!(decoded.archive_manifest_digest(), [3; 32]);
        assert_eq!(decoded.latest_checkpoint_cid(), [4; 32]);
        assert_err_contains(
            ArchiveInventoryV2::decode(image, WalScope::new("other", "genesis").unwrap()),
            "invalid anchored WAL",
        );
        let mut dirty = image;
        dirty[248] = 1;
        assert_err_contains(
            ArchiveInventoryV2::decode(dirty, f.scope),
            "invalid anchored WAL",
        );
        let mut wrong = open_regular(&segment_path(&f.path(), index), false).unwrap();
        assert_err_contains(
            decoded.verify_first_retained(&mut wrong, &mut work),
            "invalid anchored WAL",
        );
        let mut successor = open_regular(&segment_path(&f.path(), index + 1), false).unwrap();
        let mut short = AnchorRecoveryWork {
            metadata_ops: 2,
            frames: 0,
            bytes: PREFIX_LEN - 1,
        };
        assert_err_contains(
            decoded.verify_first_retained(&mut successor, &mut short),
            "anchor work exhausted",
        );
        assert_eq!(successor.stream_position().unwrap(), 0);
        assert_eq!(short.metadata_ops, 2);
        decoded
            .verify_first_retained(&mut successor, &mut work)
            .unwrap();
        let original = WalOriginalV1 {
            byte_len: info.byte_len,
            hash: info.byte_digest,
        };
        let bundle = seal_wal_segment_to_cas(&cas, "archive", original, segment).unwrap();
        assert!(cas.is_effectively_pinned(&hex::encode(bundle.cid)).unwrap());
        bundles.push(bundle);
    }
    assert_eq!(work.frames, 0);
    assert_eq!(memory.used(), 0);
    assert_eq!(fs::read(f.path().join("INVENTORY")).unwrap(), inventory);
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

    let path = segment_path(&f.path(), 1);
    let mut corruption = OpenOptions::new().write(true).open(path).unwrap();
    corruption
        .seek(SeekFrom::Start(
            PREFIX_LEN + command_wal::HEADER_BYTES as u64,
        ))
        .unwrap();
    let mutated_after_replay = writer
        .open_sealed_segment(
            1,
            &memory,
            &mut AnchorRecoveryWork {
                metadata_ops: 64,
                frames: 7,
                bytes: 4 * command_wal::SEGMENT_BYTES,
            },
            WalFence::Local(&f.lock),
            |_, frame| {
                let record = CommitRecord::decode(&frame.payload)?;
                let state = *blake3::hash(&record.original_events).as_bytes();
                let receipts = *blake3::hash(&record.original_receipts).as_bytes();
                record.verify_roots(state, receipts)?;
                if frame.tick == 1 {
                    corruption.write_all(&[0xff])?;
                }
                Ok(receipts)
            },
        )
        .unwrap();
    let info = mutated_after_replay.info();
    let original = WalOriginalV1 {
        byte_len: info.byte_len,
        hash: info.byte_digest,
    };
    assert_err_contains(
        seal_wal_segment_to_cas(&cas, "archive-recheck", original, mutated_after_replay),
        "sealed WAL original identity mismatch",
    );
    let corrupt_err = writer
        .open_sealed_segment(
            1,
            &memory,
            &mut AnchorRecoveryWork {
                metadata_ops: 64,
                frames: 7,
                bytes: 4 * command_wal::SEGMENT_BYTES,
            },
            WalFence::Local(&f.lock),
            |_, _| panic!("corrupt originals cannot reach replay"),
        )
        .err()
        .expect("corrupt sealed segment must fail");
    assert_eq!(corrupt_err.kind(), io::ErrorKind::InvalidData);
    assert!(writer.is_poisoned());
    assert_eq!(memory.used(), 0);
}

#[test]
fn prepared_original_appends_the_legacy_bytes_and_replays_the_durable_guard() {
    use oasis7_proto::memory_budget::MemoryBudget;
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let original = frame(1);
    let expected = original.encode().unwrap();
    let memory = MemoryBudget::new(expected.len(), 0).unwrap();
    let mut remaining = (5u64, 492u64);
    let prepared = PreparedWalFrame::prepare_with_work(
        original.tick,
        original.epoch,
        &original.payload,
        &memory,
        |visits, bytes| {
            remaining.0 = remaining.0.checked_sub(visits).unwrap();
            remaining.1 = remaining.1.checked_sub(bytes).unwrap();
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(remaining, (0, 0));
    assert_eq!(prepared.encoded(), expected);
    assert_eq!(memory.used(), expected.len());

    let mut syncs = 0;
    writer
        .commit_frame_with_io(
            AppendFrame::Prepared(&prepared),
            [2; 32],
            WalFence::Local(&fixture.lock),
            |file| {
                assert_eq!(memory.used(), expected.len());
                syncs += 1;
                file.sync_data()
            },
            &mut |_| Ok(()),
        )
        .unwrap();
    assert_eq!(syncs, 1);
    drop(prepared);
    assert_eq!(memory.used(), 0);
    let path = segment_path(&fixture.path(), 1);
    let raw = fs::read(path).unwrap();
    assert_eq!(&raw[PREFIX_LEN as usize..], expected);
    assert_eq!(writer.guard.frame_digest, hash(&[], &expected));

    let mut replayed = 0;
    writer
        .scan_committed(
            &memory,
            &mut AnchorRecoveryWork {
                frames: 1,
                metadata_ops: 256,
                bytes: 1 << 20,
            },
            WalFence::Local(&fixture.lock),
            |actual| {
                assert_eq!(actual, &original);
                assert_eq!(memory.used(), original.payload.len());
                replayed += 1;
                Ok([2; 32])
            },
        )
        .unwrap();
    assert_eq!(replayed, 1);
    assert_eq!(memory.used(), 0);
}

#[test]
fn denied_preparation_and_stale_prepared_frame_leave_the_anchored_file_unchanged() {
    use oasis7_proto::memory_budget::MemoryBudget;
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let path = segment_path(&fixture.path(), 1);
    let before = fs::read(&path).unwrap();
    let original = frame(1);
    let length = original.encode().unwrap().len();
    let memory = MemoryBudget::new(length, 0).unwrap();
    let short = MemoryBudget::new(length - 1, 0).unwrap();

    assert_err_contains(
        PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &short, |_, _| Ok(())),
        "MemoryLimitExceeded",
    );
    assert_eq!(short.used(), 0);
    assert_err_contains(
        PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &memory, |_, bytes| {
            if bytes > 491 {
                return Err(io::Error::other("work exhausted"));
            }
            Ok(())
        }),
        "work exhausted",
    );
    assert_eq!(memory.used(), 0);
    let canceled =
        PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &memory, |visits, _| {
            if visits == 0 {
                assert_eq!(memory.used(), length);
                return Err(io::Error::new(io::ErrorKind::Interrupted, "canceled"));
            }
            Ok(())
        });
    assert_eq!(canceled.err().unwrap().kind(), io::ErrorKind::Interrupted);
    assert_eq!(memory.used(), 0);

    let stale =
        PreparedWalFrame::prepare_with_work(0, 1, &original.payload, &memory, |_, _| Ok(()))
            .unwrap();
    assert_err_contains(
        writer.commit_prepared(stale, [2; 32], WalFence::Local(&fixture.lock)),
        "invalid anchored WAL",
    );
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(before, fs::read(&path).unwrap());

    let next = PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &memory, |_, _| Ok(()))
        .unwrap();
    writer
        .commit_prepared(next, [2; 32], WalFence::Local(&fixture.lock))
        .unwrap();
    assert_eq!(writer.last_tick(), 1);
    assert_eq!(memory.used(), 0);
}

#[test]
fn intent_endpoint_prepays_the_actual_local_and_fenced_binding_reads() {
    let local = Fixture::new();
    let mut local_writer = local.writer().unwrap();
    let local_record = fs::metadata(local.root.join("BINDING")).unwrap().len();
    let local_required = local_record + INVENTORY_LEN as u64 + PREFIX_LEN;
    let mut seen = None;
    assert_err_contains(
        local_writer.qualify_intent_endpoint(WalFence::Local(&local.lock), |visits, bytes| {
            seen = Some((visits, bytes));
            if bytes > local_required - 1 {
                return Err(io::Error::other("short endpoint work"));
            }
            Ok(())
        }),
        "short endpoint work",
    );
    assert_eq!(seen, Some((64, local_required)));
    assert_eq!(
        local_writer
            .qualify_intent_endpoint(WalFence::Local(&local.lock), |_, bytes| {
                assert_eq!(bytes, local_required);
                Ok(())
            })
            .unwrap(),
        (local.scope.wire, 0)
    );

    let original = frame(1);
    let ledger = *blake3::hash(&original.payload).as_bytes();
    local_writer
        .commit(&original, ledger, WalFence::Local(&local.lock))
        .unwrap();
    let qualified = local_writer
        .qualify_intent_tip(WalFence::Local(&local.lock), |visits, bytes| {
            assert_eq!(
                (visits, bytes),
                (65, local_required + size_of::<QualifiedIntentTip>() as u64)
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(qualified.world(), local.scope.wire);
    assert_eq!(qualified.tick(), original.tick);
    assert_eq!(qualified.committed_epoch(), original.epoch);
    assert_eq!(qualified.ledger(), ledger);
    assert_eq!(qualified.fence_epoch(), None);

    let binding = local.root.join("BINDING");
    let previous = fs::read(&binding).unwrap();
    fs::write(&binding, &previous[..previous.len() - 1]).unwrap();
    let short = local_writer
        .qualify_intent_tip(WalFence::Local(&local.lock), |_, bytes| {
            assert_eq!(
                bytes,
                local_required + size_of::<QualifiedIntentTip>() as u64
            );
            Err(io::Error::other("short tip work"))
        })
        .unwrap_err();
    assert_eq!(short.to_string(), "short tip work");
    assert!(!local_writer.is_poisoned());
    fs::write(binding, previous).unwrap();

    let root = temporary_root();
    fs::create_dir_all(&root).unwrap();
    let leaf = "epoch-lease-".to_owned() + &"x".repeat(220);
    let lease = EpochFencedSequencer::acquire(&root.join(leaf), local.scope.wire, 1, 100).unwrap();
    let mut fenced = AnchoredWriter::create_genesis(
        &root.join("wal"),
        local.scope,
        [1; 32],
        WalFence::Fenced(&lease, 2),
    )
    .unwrap();
    let record = fs::metadata(root.join("BINDING")).unwrap().len();
    let required = 2 * record + 32 + INVENTORY_LEN as u64 + PREFIX_LEN;
    let mut seen = None;
    assert_err_contains(
        fenced.qualify_intent_endpoint(WalFence::Fenced(&lease, 3), |visits, bytes| {
            seen = Some((visits, bytes));
            if bytes > required - 1 {
                return Err(io::Error::other("short endpoint work"));
            }
            Ok(())
        }),
        "short endpoint work",
    );
    assert_eq!(seen, Some((96, required)));
    assert_eq!(
        fenced
            .qualify_intent_endpoint(WalFence::Fenced(&lease, 3), |_, bytes| {
                assert_eq!(bytes, required);
                Ok(())
            })
            .unwrap(),
        (local.scope.wire, 0)
    );
    let qualified = fenced
        .qualify_intent_tip(WalFence::Fenced(&lease, 3), |visits, bytes| {
            assert_eq!(
                (visits, bytes),
                (97, required + size_of::<QualifiedIntentTip>() as u64)
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(qualified.tick(), 0);
    assert_eq!(qualified.ledger(), [1; 32]);
    assert_eq!(qualified.committed_epoch(), 0);
    assert_eq!(qualified.fence_epoch(), Some(1));
    drop(fenced);
    drop(lease);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn qualified_append_rechecks_the_original_writer_before_changing_durable_bytes() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let frame = frame(1);
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let path = segment_path(&fixture.path(), 1);
    let original = fs::read(&path).unwrap();
    let record = fs::metadata(fixture.root.join("BINDING")).unwrap().len();
    let required = record + 4 * (INVENTORY_LEN as u64 + PREFIX_LEN) + 736;
    let prepare = || {
        PreparedWalFrame::prepare_with_work(
            frame.tick,
            frame.epoch,
            &frame.payload,
            &memory,
            |_, _| Ok(()),
        )
        .unwrap()
    };

    let binding = fixture.root.join("BINDING");
    let before = fs::read(&binding).unwrap();
    let admission = writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap();
    assert_eq!(admission.tip().ledger(), [1; 32]);
    assert_eq!(admission.tip().tick(), 0);
    fs::write(&binding, &before[..before.len() - 1]).unwrap();
    let short = admission
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (72, required));
                Err(io::Error::other("short final work"))
            },
        )
        .unwrap_err();
    assert_eq!(short.to_string(), "short final work");
    assert_eq!(memory.used(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::write(&binding, before).unwrap();

    let foreign = Fixture::new();
    let _foreign_writer = foreign.writer().unwrap();
    assert_err_contains(
        writer
            .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
            .unwrap()
            .commit_prepared(
                prepare(),
                [2; 32],
                WalFence::Local(&foreign.lock),
                |_, _| Ok(()),
            ),
        "WAL fence directory mismatch",
    );
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(fs::read(&path).unwrap(), original);

    writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap()
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (72, required));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 1);
    let physical = fs::read(&path).unwrap();
    assert_eq!(&physical[PREFIX_LEN as usize..], &frame.encode().unwrap());
    assert_eq!(writer.guard.ledger, [2; 32]);
}

#[test]
fn qualified_append_refuses_a_new_physical_lease_generation() {
    let root = temporary_root();
    fs::create_dir_all(&root).unwrap();
    let scope = WalScope::new("world", "genesis").unwrap();
    let lease_path = root.join("lease");
    let original = EpochFencedSequencer::acquire(&lease_path, scope.wire, 1, 100).unwrap();
    let directory = root.join("wal");
    let mut writer =
        AnchoredWriter::create_genesis(&directory, scope, [1; 32], WalFence::Fenced(&original, 2))
            .unwrap();
    let path = segment_path(&directory, 1);
    let before = fs::read(&path).unwrap();
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let payload = frame(1).payload;
    let prepare =
        || PreparedWalFrame::prepare_with_work(1, 2, &payload, &memory, |_, _| Ok(())).unwrap();
    let admitted = writer
        .qualify_intent_append(WalFence::Fenced(&original, 3), |_, _| Ok(()))
        .unwrap();
    assert_eq!(admitted.tip().fence_epoch(), Some(1));
    let successor = EpochFencedSequencer::acquire(&lease_path, scope.wire, 101, 200).unwrap();
    let stale = admitted
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Fenced(&successor, 102),
            |_, _| Ok(()),
        )
        .unwrap_err();
    assert_eq!(stale.to_string(), "StaleEpochRejected");
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(fs::read(&path).unwrap(), before);

    let admitted = writer
        .qualify_intent_append(WalFence::Fenced(&successor, 103), |_, _| Ok(()))
        .unwrap();
    assert_eq!(admitted.tip().fence_epoch(), Some(2));
    admitted
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Fenced(&successor, 104),
            |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 1);
    assert_eq!(writer.guard.epoch, 2);
    drop(writer);
    drop(successor);
    drop(original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn qualified_append_prepays_the_actual_segment_rotation() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let mut large = WalFrame {
        epoch: 1,
        tick: 1,
        payload: vec![9; command_wal::MAX_PAYLOAD],
    };
    for tick in 1..=7 {
        large.tick = tick;
        writer
            .commit(&large, [tick as u8; 32], WalFence::Local(&fixture.lock))
            .unwrap();
    }
    large.tick = 8;
    let remaining = (command_wal::SEGMENT_BYTES - writer.guard.end) as usize;
    large
        .payload
        .truncate(remaining - command_wal::HEADER_BYTES);
    writer
        .commit(&large, [8; 32], WalFence::Local(&fixture.lock))
        .unwrap();
    drop(large);
    assert_eq!(writer.guard.end, command_wal::SEGMENT_BYTES);
    let sealed = writer.guard;
    let inventory_path = fixture.path().join("INVENTORY");
    let original_inventory = fs::read(&inventory_path).unwrap();
    let next_path = segment_path(&fixture.path(), 2);
    let small = frame(9);
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let prepare = || {
        PreparedWalFrame::prepare_with_work(9, 1, &small.payload, &memory, |_, _| Ok(())).unwrap()
    };
    let binding = fs::metadata(fixture.root.join("BINDING")).unwrap().len();
    let required = binding + 16 * (INVENTORY_LEN as u64 + PREFIX_LEN) + 736;
    let short = writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap()
        .commit_prepared(
            prepare(),
            [9; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (104, required));
                assert!(bytes > required - 1);
                Err(io::Error::other("short rotation work"))
            },
        )
        .unwrap_err();
    assert_eq!(short.to_string(), "short rotation work");
    assert_eq!(writer.guard, sealed);
    assert_eq!(memory.used(), 0);
    assert!(!writer.is_poisoned());
    assert!(!next_path.exists());
    assert_eq!(fs::read(&inventory_path).unwrap(), original_inventory);

    writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap()
        .commit_prepared(
            prepare(),
            [9; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (104, required));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(
        read_inventory(&fixture.path(), fixture.scope)
            .unwrap()
            .active,
        2
    );
    assert_eq!(writer.header.previous, 1);
    assert_eq!(writer.header.base_tick, 8);
    assert_eq!(writer.header.base_ledger, [8; 32]);
    assert_eq!(writer.guard.ledger, [9; 32]);
    assert_eq!(writer.last_tick(), 9);
    assert_eq!(memory.used(), 0);
    assert_eq!(
        &fs::read(next_path).unwrap()[PREFIX_LEN as usize..],
        &small.encode().unwrap()
    );
}

#[track_caller]
fn assert_err_contains<T, E: std::fmt::Debug>(result: Result<T, E>, expected: &str) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error containing {expected:?}, got {rendered}"
    );
}

#[track_caller]
fn assert_err_any<T, E: std::fmt::Debug>(result: Result<T, E>, expected: &[&str]) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}

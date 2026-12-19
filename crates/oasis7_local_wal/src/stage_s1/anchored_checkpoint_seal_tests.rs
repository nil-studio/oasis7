use super::super::anchored_writer::{
    open_regular, read_inventory, read_prefix, segment_path,
    tests::{Fixture, frame},
};
use super::super::archive_inventory::{ArchiveInventoryV2, RetiredArchivePrefix};
use super::*;
use oasis7_proto::memory_budget::MemoryBudget;
use std::fs;

fn work() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 256,
        frames: 8,
        bytes: 32 << 20,
    }
}

#[test]
fn checkpoint_seal_preserves_acked_original_and_same_tip_is_idempotent() {
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let first = frame(1);
    writer
        .commit(&first, [2; 32], WalFence::Local(&f.lock))
        .unwrap();
    let first_path = segment_path(&f.path(), 1);
    let active_path = segment_path(&f.path(), 2);
    let original = fs::read(&first_path).unwrap();
    for (tick, ledger) in [(0, [1; 32]), (1, [3; 32]), (2, [2; 32])] {
        assert_err_contains(
            writer.seal_at_checkpoint(tick, ledger, &mut work(), WalFence::Local(&f.lock)),
            "checkpoint is not the current durable WAL tip",
        );
    }
    let mut short = AnchorRecoveryWork { bytes: 1, ..work() };
    assert_err_contains(
        writer.seal_at_checkpoint(1, [2; 32], &mut short, WalFence::Local(&f.lock)),
        "anchor work exhausted",
    );
    assert!(!active_path.exists());
    assert!(!writer.is_poisoned());
    assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 1);
    assert_eq!(short.metadata_ops, 256);

    for _ in 0..2 {
        assert_eq!(
            writer
                .seal_at_checkpoint(1, [2; 32], &mut work(), WalFence::Local(&f.lock))
                .unwrap(),
            1
        );
        assert_eq!(writer.last_tick(), 1);
        assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 2);
        assert_eq!(fs::read(&first_path).unwrap(), original);
        assert_eq!(fs::metadata(&active_path).unwrap().len(), PREFIX_LEN);
    }
    assert!(!segment_path(&f.path(), 3).exists());
    let actual = writer
        .open_sealed_segment(
            1,
            &MemoryBudget::new(1 << 20, 0).unwrap(),
            &mut work(),
            WalFence::Local(&f.lock),
            |parent, frame| {
                assert_eq!(parent, [1; 32]);
                assert_eq!(frame, &first);
                Ok([2; 32])
            },
        )
        .unwrap();
    assert_eq!(
        actual.info().byte_digest,
        *blake3::hash(&original).as_bytes()
    );
    writer
        .commit(&frame(2), [3; 32], WalFence::Local(&f.lock))
        .unwrap();
    assert_err_contains(
        writer.seal_at_checkpoint(1, [2; 32], &mut work(), WalFence::Local(&f.lock)),
        "checkpoint is not the current durable WAL tip",
    );
    assert_eq!(writer.last_tick(), 2);
}

#[test]
fn archive_boundary_rechecks_the_physical_retained_chain_and_live_header() {
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let fence = || WalFence::Local(&f.lock);
    for (tick, ledger) in [(1, [2; 32]), (2, [3; 32])] {
        writer.commit(&frame(tick), ledger, fence()).unwrap();
        writer
            .seal_at_checkpoint(tick, ledger, &mut work(), fence())
            .unwrap();
    }
    let propose = |writer: &mut AnchoredWriter| {
        writer
            .open_sealed_segment(
                1,
                &MemoryBudget::new(1 << 20, 0).unwrap(),
                &mut work(),
                fence(),
                |parent, original| {
                    assert_eq!(parent, [1; 32]);
                    assert_eq!(original, &frame(1));
                    Ok([2; 32])
                },
            )
            .unwrap()
            .prepare_archive_inventory([4; 32], [5; 32], &mut work())
            .unwrap()
    };
    let proposed = propose(&mut writer);

    writer.commit(&frame(3), [6; 32], fence()).unwrap();
    let original_inventory = fs::read(f.path().join("INVENTORY")).unwrap();
    let mut exact = work();
    writer
        .check_archive_boundary(&proposed, &mut exact, fence())
        .unwrap();
    assert_eq!(exact.frames, work().frames);

    let second = segment_path(&f.path(), 2);
    let (first_retained, _) =
        read_prefix(&mut open_regular(&second, false).unwrap(), f.scope, 2).unwrap();
    let wrong_ledger = ArchiveInventoryV2::for_sealed_segment(
        f.scope,
        writer.header,
        RetiredArchivePrefix {
            segment: 1,
            tick: first_retained.base_tick,
            epoch: first_retained.base_epoch,
            ledger: [99; 32],
            seal: first_retained.previous_seal,
        },
        [4; 32],
        [5; 32],
        &mut work(),
    )
    .unwrap();
    assert_eq!(
        writer
            .check_archive_boundary(&wrong_ledger, &mut work(), fence())
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(!writer.is_poisoned());

    let original = fs::read(&second).unwrap();
    fs::write(
        &second,
        &original[..usize::try_from(PREFIX_LEN).unwrap() - 1],
    )
    .unwrap();
    let mut short = AnchorRecoveryWork {
        bytes: work().bytes - exact.bytes - 8 * PREFIX_LEN - 1,
        ..work()
    };
    assert_eq!(
        writer
            .check_archive_boundary(&proposed, &mut short, fence())
            .unwrap_err()
            .to_string(),
        "anchor work exhausted"
    );
    assert!(!writer.is_poisoned());
    fs::write(&second, &original).unwrap();
    writer
        .check_archive_boundary(&proposed, &mut work(), fence())
        .unwrap();
    assert_eq!(fs::read(&second).unwrap(), original);
    assert_eq!(
        fs::read(f.path().join("INVENTORY")).unwrap(),
        original_inventory
    );

    writer
        .seal_at_checkpoint(3, [6; 32], &mut work(), fence())
        .unwrap();
    assert_eq!(
        writer
            .check_archive_boundary(&proposed, &mut work(), fence())
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(!writer.is_poisoned());
    assert_eq!(writer.last_tick(), 3);

    let current = propose(&mut writer);
    fs::write(
        &second,
        &original[..usize::try_from(PREFIX_LEN).unwrap() - 1],
    )
    .unwrap();
    assert_eq!(
        writer
            .check_archive_boundary(&current, &mut work(), fence())
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert!(writer.is_poisoned());
}

#[test]
fn selected_archive_reads_the_named_inventory_with_its_real_retained_headers() {
    use std::ffi::OsStr;

    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let fence = || WalFence::Local(&f.lock);
    for tick in 1..=3 {
        let ledger = [tick as u8 + 1; 32];
        writer.commit(&frame(tick), ledger, fence()).unwrap();
        if tick != 3 {
            writer
                .seal_at_checkpoint(tick, ledger, &mut work(), fence())
                .unwrap();
        }
    }
    let selected = writer
        .open_sealed_segment(
            1,
            &MemoryBudget::new(1 << 20, 0).unwrap(),
            &mut work(),
            fence(),
            |parent, original| {
                assert_eq!(parent, [1; 32]);
                assert_eq!(original, &frame(1));
                Ok([2; 32])
            },
        )
        .unwrap()
        .prepare_archive_inventory([4; 32], [5; 32], &mut work())
        .unwrap();
    drop(writer);
    let leaf = OsStr::new("wal");
    assert_err_contains(
        ArchiveInventoryV2::read_selected(leaf, f.scope, &mut work(), fence()),
        "invalid anchored WAL",
    );

    let named = f.path().join("INVENTORY");
    let encoded = selected.encode();
    fs::write(&named, encoded).unwrap();
    let retired = segment_path(&f.path(), 1);
    let first = segment_path(&f.path(), 2);
    fs::remove_file(&retired).unwrap();
    let mut short = AnchorRecoveryWork { bytes: 1, ..work() };
    assert_eq!(
        ArchiveInventoryV2::read_selected(leaf, f.scope, &mut short, fence())
            .unwrap_err()
            .to_string(),
        "anchor work exhausted"
    );
    assert_eq!(short.metadata_ops, work().metadata_ops);
    assert_eq!(
        ArchiveInventoryV2::read_selected(leaf, f.scope, &mut work(), fence()).unwrap(),
        selected
    );
    std::os::unix::fs::symlink(&f.path(), f.root.join("alias")).unwrap();
    for foreign in [OsStr::new("alias"), OsStr::new("nested/../wal")] {
        assert_err_contains(
            ArchiveInventoryV2::read_selected(foreign, f.scope, &mut work(), fence()),
            "invalid anchored WAL",
        );
    }
    let original = fs::read(&first).unwrap();
    fs::write(
        &first,
        &original[..usize::try_from(PREFIX_LEN).unwrap() - 1],
    )
    .unwrap();
    assert_err_any(
        ArchiveInventoryV2::read_selected(leaf, f.scope, &mut work(), fence()),
        &[
            "UnexpectedEof",
            "failed to fill whole buffer",
            "invalid anchored WAL",
        ],
    );
    assert!(!retired.exists());
    assert_eq!(fs::read(&named).unwrap(), encoded);

    fs::write(&first, original).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let recover = |selected, expected: &[u64]| {
        let mut seen = Vec::new();
        let (writer, ledger) = AnchoredWriter::recover_selected_archive_paid_linked(
            leaf,
            f.scope,
            selected,
            &memory,
            &mut work(),
            fence(),
            |wire, parent, original| {
                assert_eq!(wire, f.scope.wire);
                assert_eq!(parent, [original.tick as u8; 32]);
                assert_eq!(original, &frame(original.tick));
                seen.push(original.tick);
                Ok([original.tick as u8 + 1; 32])
            },
        )
        .unwrap();
        assert_eq!(seen, expected);
        assert_eq!(ledger, [writer.last_tick() as u8 + 1; 32]);
        writer
    };
    let mut writer = recover(selected, &[2, 3]);
    assert_eq!(writer.last_tick(), 3);
    assert!(matches!(
        writer.open_sealed_segment(1, &memory, &mut work(), fence(), |_, _| panic!("retired segment reached the visitor")),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput
    ));
    assert_err_contains(
        writer.scan_committed(&memory, &mut work(), fence(), |_| {
            panic!("genesis reader reached archived original")
        }),
        "archive checkpoint required",
    );
    assert!(!writer.is_poisoned());
    writer
        .seal_at_checkpoint(3, [4; 32], &mut work(), fence())
        .unwrap();
    writer.commit(&frame(4), [5; 32], fence()).unwrap();
    drop(writer);

    let advanced = ArchiveInventoryV2::read_selected(leaf, f.scope, &mut work(), fence()).unwrap();
    assert_ne!(advanced, selected);
    assert_eq!(advanced.retired_up_to_index(), 1);
    assert_eq!(
        advanced.archive_manifest_digest(),
        selected.archive_manifest_digest()
    );
    assert_eq!(
        advanced.latest_checkpoint_cid(),
        selected.latest_checkpoint_cid()
    );
    assert_err_any(
        AnchoredWriter::recover_selected_archive_paid_linked(
            leaf,
            f.scope,
            selected,
            &memory,
            &mut work(),
            fence(),
            |_, _, _| panic!("superseded selected image reached application"),
        ),
        &[
            "committed WAL checkpoint selection changed",
            "invalid anchored WAL",
        ],
    );
    let writer = recover(advanced, &[2, 3, 4]);
    assert_eq!(writer.last_tick(), 4);
    assert!(!retired.exists());
}

#[test]
fn recovered_archive_retries_the_checkpoint_with_an_empty_first_retained_segment() {
    use std::ffi::OsStr;

    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let fence = || WalFence::Local(&f.lock);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    writer.commit(&frame(1), [2; 32], fence()).unwrap();
    writer
        .seal_at_checkpoint(1, [2; 32], &mut work(), fence())
        .unwrap();
    let selected = writer
        .open_sealed_segment(1, &memory, &mut work(), fence(), |_, _| Ok([2; 32]))
        .unwrap()
        .prepare_archive_inventory([4; 32], [5; 32], &mut work())
        .unwrap();
    drop(writer);
    let encoded = selected.encode();
    let named = f.path().join("INVENTORY");
    fs::write(&named, encoded).unwrap();
    let retired = segment_path(&f.path(), 1);
    fs::remove_file(&retired).unwrap();
    let (mut writer, ledger) = AnchoredWriter::recover_selected_archive_paid_linked(
        OsStr::new("wal"),
        f.scope,
        selected,
        &memory,
        &mut work(),
        fence(),
        |_, _, _| panic!("an empty retained segment has no original to apply"),
    )
    .unwrap();
    assert_eq!(ledger, [2; 32]);
    for _ in 0..2 {
        assert_eq!(
            writer
                .seal_at_checkpoint(1, ledger, &mut work(), fence())
                .unwrap(),
            1
        );
        assert!(!writer.is_poisoned());
        assert_eq!(fs::read(&named).unwrap(), encoded);
    }
    writer.commit(&frame(2), [3; 32], fence()).unwrap();
    assert_eq!(writer.last_tick(), 2);
    assert!(!retired.exists());
    assert!(!segment_path(&f.path(), 3).exists());
}

#[test]
fn archive_inventory_sync_and_rename_failures_recover_the_visible_selection() {
    use super::super::archive_inventory::ARCHIVE_INVENTORY_TEMP;
    use std::ffi::OsStr;

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    for failed_phase in 1..=3 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let fence = || WalFence::Local(&f.lock);
        writer.commit(&frame(1), [2; 32], fence()).unwrap();
        writer
            .seal_at_checkpoint(1, [2; 32], &mut work(), fence())
            .unwrap();
        let archive = writer
            .open_sealed_segment(1, &memory, &mut work(), fence(), |parent, frame1| {
                assert_eq!(parent, [1; 32]);
                assert_eq!(frame1, &frame(1));
                Ok([2; 32])
            })
            .unwrap()
            .prepare_archive_inventory([4; 32], [5; 32], &mut work())
            .unwrap();
        let retired = segment_path(&f.path(), 1);
        let old = fs::read(&retired).unwrap();
        let result = writer.publish_archive_with(archive, &mut work(), fence(), &mut |phase| {
            if phase == failed_phase {
                Err(io::Error::other("archive namespace interrupted"))
            } else {
                Ok(())
            }
        });
        assert_err_contains(result, "archive namespace interrupted");
        assert!(writer.is_poisoned());
        assert_eq!(fs::read(&retired).unwrap(), old);
        drop(writer);

        let leaf = OsStr::new("wal");
        let temporary = f.path().join(ARCHIVE_INVENTORY_TEMP);
        let selected = ArchiveInventoryV2::read_selected(leaf, f.scope, &mut work(), fence());
        let mut writer = if failed_phase == 1 {
            assert!(temporary.exists());
            assert_err_contains(selected, "invalid anchored WAL");
            let (mut recovered, ledger) = AnchoredWriter::recover_genesis_paid_linked(
                &f.path(),
                f.scope,
                [1; 32],
                &memory,
                &mut work(),
                fence(),
                |_, parent, original| {
                    assert_eq!(parent, [1; 32]);
                    assert_eq!(original, &frame(1));
                    Ok([2; 32])
                },
            )
            .unwrap();
            assert_eq!(ledger, [2; 32]);
            recovered
                .publish_archive_inventory(archive, &mut work(), fence())
                .unwrap();
            recovered
        } else {
            assert_eq!(selected.unwrap(), archive);
            let (recovered, ledger) = AnchoredWriter::recover_selected_archive_paid_linked(
                leaf,
                f.scope,
                archive,
                &memory,
                &mut work(),
                fence(),
                |_, _, _| panic!("published archive has no warm original"),
            )
            .unwrap();
            assert_eq!(ledger, [2; 32]);
            recovered
        };
        assert!(!temporary.exists());
        fs::remove_file(&retired).unwrap();
        writer
            .publish_archive_inventory(archive, &mut work(), fence())
            .unwrap();
        assert_eq!(
            ArchiveInventoryV2::read_selected(leaf, f.scope, &mut work(), fence()).unwrap(),
            archive
        );
        writer.commit(&frame(2), [3; 32], fence()).unwrap();
        assert_eq!(writer.last_tick(), 2);
    }
}

#[test]
fn checkpoint_heads_stay_provisional_until_the_wal_inventory_is_selected() {
    use std::ffi::OsStr;

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    for failed_phase in [10, 11, 12, 1, 2, 3] {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let fence = || WalFence::Local(&f.lock);
        writer.commit(&frame(1), [2; 32], fence()).unwrap();
        writer
            .seal_at_checkpoint(1, [2; 32], &mut work(), fence())
            .unwrap();
        let archive = writer
            .open_sealed_segment(1, &memory, &mut work(), fence(), |parent, event| {
                assert_eq!(parent, [1; 32]);
                assert_eq!(event, &frame(1));
                Ok([2; 32])
            })
            .unwrap()
            .prepare_archive_inventory([4; 32], [5; 32], &mut work())
            .unwrap();
        let root = f.path();
        let world = root.parent().unwrap();
        let retained = segment_path(&root, 1);
        let original = fs::read(&retained).unwrap();
        let stopped =
            writer.publish_archive_selection(archive, &mut work(), fence(), true, &mut |phase| {
                if phase == failed_phase {
                    Err(io::Error::other("interrupted checkpoint publication"))
                } else {
                    Ok(())
                }
            });
        assert_err_contains(stopped, "interrupted checkpoint publication");
        assert!(writer.is_poisoned());
        assert_eq!(fs::read(&retained).unwrap(), original);
        drop(writer);

        let leaf = OsStr::new("wal");
        let selected = ArchiveInventoryV2::read_selected(leaf, f.scope, &mut work(), fence());
        let (mut writer, ledger) = if matches!(failed_phase, 2 | 3) {
            assert_eq!(selected.unwrap(), archive);
            AnchoredWriter::recover_selected_archive_paid_linked(
                leaf,
                f.scope,
                archive,
                &memory,
                &mut work(),
                fence(),
                |_, _, _| panic!("empty warm suffix"),
            )
            .unwrap()
        } else {
            assert_err_contains(selected, "invalid anchored WAL");
            let mut recovered = AnchoredWriter::recover_genesis_paid_linked(
                &root,
                f.scope,
                [1; 32],
                &memory,
                &mut work(),
                fence(),
                |_, parent, event| {
                    assert_eq!(parent, [1; 32]);
                    assert_eq!(event, &frame(1));
                    Ok([2; 32])
                },
            )
            .unwrap();
            assert_err_contains(
                recovered
                    .0
                    .check_archive_checkpoint_heads(&mut work(), fence()),
                "invalid anchored WAL",
            );
            recovered
        };
        assert_eq!(ledger, [2; 32]);
        writer
            .publish_archive_with_checkpoint_heads(archive, &mut work(), fence())
            .unwrap();
        assert_eq!(
            writer
                .check_archive_checkpoint_heads(&mut work(), fence())
                .unwrap(),
            archive
        );
        assert!(!world.join("ARCHIVE_HEAD.tmp").exists());
        assert!(!world.join("LATEST_CHECKPOINT.tmp").exists());
        assert_eq!(fs::read(&retained).unwrap(), original);
        assert_err_contains(
            writer.read_retired_archive_original::<()>(archive, 2, &mut work(), fence(), |_, _| {
                panic!("a warm original cannot enter retirement preflight")
            }),
            "segment is not retired",
        );
        assert_err_contains(
            writer.read_retired_archive_original(archive, 1, &mut work(), fence(), |_, _| Ok(())),
            "invalid anchored WAL",
        );
        let copied = writer
            .read_retired_archive_original(archive, 1, &mut work(), fence(), |length, source| {
                assert_eq!(length, original.len() as u64);
                let mut bytes = Vec::new();
                source.read_to_end(&mut bytes)?;
                Ok(bytes)
            })
            .unwrap();
        assert_eq!(copied, Some(original.clone()));
        writer.commit(&frame(2), [3; 32], fence()).unwrap();
        writer
            .seal_at_checkpoint(2, [3; 32], &mut work(), fence())
            .unwrap();
        let advanced = writer
            .check_archive_checkpoint_heads(&mut work(), fence())
            .unwrap();
        assert_eq!(
            advanced.archive_manifest_digest(),
            archive.archive_manifest_digest()
        );
        assert_ne!(advanced, archive);

        fs::write(world.join("LATEST_CHECKPOINT"), b"foreign checkpoint").unwrap();
        assert_err_contains(
            writer.check_archive_checkpoint_heads(&mut work(), fence()),
            "invalid anchored WAL",
        );
        assert_err_contains(
            writer.read_retired_archive_original::<()>(
                advanced,
                1,
                &mut work(),
                fence(),
                |_, _| panic!("a foreign checkpoint head cannot lend an original"),
            ),
            "invalid anchored WAL",
        );
        assert_eq!(fs::read(&retained).unwrap(), original);
    }
}

#[test]
fn strict_cold_reopen_requires_both_committed_heads_after_real_publish_cuts() {
    use super::super::{
        anchored_writer::{WalScope, tests::temporary_root},
        command_wal::WalFrame,
        sequencer::LocalFlockSequencer,
    };
    use std::{ffi::OsStr, fs::OpenOptions, io::Write, path::PathBuf};

    struct World(PathBuf);
    impl Drop for World {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let scope = WalScope::new("world", "genesis").unwrap();
    let leaf = OsStr::new("wal");
    let replay = |wire, parent, original: &WalFrame| {
        assert_eq!(wire, scope.wire);
        assert_eq!(parent, [original.tick as u8; 32]);
        assert_eq!(original, &frame(original.tick));
        Ok([original.tick as u8 + 1; 32])
    };
    for cut in [Some(11), Some(12), None] {
        let world = World(temporary_root());
        let directory = world.0.join(leaf);
        let lock = LocalFlockSequencer::acquire(&world.0).unwrap();
        let fence = || WalFence::Local(&lock);
        let mut writer =
            AnchoredWriter::create_genesis(&directory, scope, [1; 32], fence()).unwrap();
        for tick in 1..=3 {
            let ledger = [tick as u8 + 1; 32];
            writer.commit(&frame(tick), ledger, fence()).unwrap();
            if tick < 3 {
                writer
                    .seal_at_checkpoint(tick, ledger, &mut work(), fence())
                    .unwrap();
            }
        }
        let propose = |writer: &mut AnchoredWriter, index| {
            writer
                .open_sealed_segment(index, &memory, &mut work(), fence(), |parent, original| {
                    replay(scope.wire, parent, original)
                })
                .unwrap()
                .prepare_archive_inventory([index as u8; 32], [index as u8 + 10; 32], &mut work())
                .unwrap()
        };
        let first = propose(&mut writer, 1);
        writer
            .publish_archive_with_checkpoint_heads(first, &mut work(), fence())
            .unwrap();
        let mut read_work = work();
        assert_eq!(
            ArchiveInventoryV2::read_selected_checkpoint(leaf, scope, &mut read_work, fence())
                .unwrap(),
            first
        );
        let mut exact = AnchorRecoveryWork {
            bytes: work().bytes - read_work.bytes,
            ..work()
        };
        assert_eq!(
            ArchiveInventoryV2::read_selected_checkpoint(leaf, scope, &mut exact, fence()).unwrap(),
            first
        );
        let mut short = AnchorRecoveryWork {
            bytes: work().bytes - read_work.bytes - 1,
            ..work()
        };
        assert_eq!(
            ArchiveInventoryV2::read_selected_checkpoint(leaf, scope, &mut short, fence())
                .unwrap_err()
                .to_string(),
            "anchor work exhausted"
        );
        let latest = world.0.join("LATEST_CHECKPOINT");
        let previous_head = fs::read(&latest).unwrap();
        let second = propose(&mut writer, 2);
        let outcome =
            writer.publish_archive_selection(second, &mut work(), fence(), true, &mut |phase| {
                if Some(phase) == cut {
                    assert_err_contains(LocalFlockSequencer::acquire(&world.0), "WouldBlock");
                    return Err(io::Error::other("injected cold publication cut"));
                }
                Ok(())
            });
        if cut.is_some() {
            assert_err_contains(outcome, "injected cold publication cut");
        } else {
            outcome.unwrap();
        }
        drop(writer);
        drop(lock);

        // A new independently acquired OS lock owner reads the preserved files.
        let new_lock = LocalFlockSequencer::acquire(&world.0).unwrap();
        let fence = || WalFence::Local(&new_lock);
        let snapshot = || {
            [&world.0, &directory]
                .into_iter()
                .flat_map(|directory| {
                    fs::read_dir(directory)
                        .unwrap()
                        .map(|entry| entry.unwrap().path())
                })
                .filter(|path| path.is_file())
                .map(|path| {
                    let bytes = fs::read(&path).unwrap();
                    (path, bytes)
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = snapshot();
        assert_eq!(
            ArchiveInventoryV2::read_selected(leaf, scope, &mut work(), fence()).unwrap(),
            if cut.is_some() { first } else { second }
        );
        assert_eq!(
            AnchoredWriter::recover_selected_checkpoint_paid_linked(
                leaf,
                scope,
                first,
                &memory,
                &mut work(),
                fence(),
                |_, _, _| panic!("unqualified cold selection reached replay"),
            )
            .err()
            .unwrap()
            .kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(snapshot(), before);
        if cut.is_some() {
            assert_eq!(
                ArchiveInventoryV2::read_selected_checkpoint(leaf, scope, &mut work(), fence())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::WouldBlock
            );
            let mut bad = fs::read(&latest).unwrap();
            assert_eq!(bad == previous_head, cut == Some(11));
            bad[119] ^= 1;
            fs::write(&latest, bad).unwrap();
            assert_eq!(
                ArchiveInventoryV2::read_selected_checkpoint(leaf, scope, &mut work(), fence())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        } else {
            let selected =
                ArchiveInventoryV2::read_selected_checkpoint(leaf, scope, &mut work(), fence())
                    .unwrap();
            assert_eq!(selected, second);

            // An out-of-contract file change during provisional replay must
            // not escape qualification or truncate an otherwise repairable tail.
            let active = segment_path(&directory, 3);
            OpenOptions::new()
                .append(true)
                .open(&active)
                .unwrap()
                .write_all(&[0])
                .unwrap();
            assert_eq!(
                AnchoredWriter::recover_selected_checkpoint_paid_linked(
                    leaf,
                    scope,
                    selected,
                    &memory,
                    &mut work(),
                    fence(),
                    |wire, parent, original| {
                        fs::write(&latest, &previous_head)?;
                        replay(wire, parent, original)
                    },
                )
                .err()
                .unwrap()
                .kind(),
                io::ErrorKind::WouldBlock
            );
            let mut expected = before.clone();
            expected.get_mut(&active).unwrap().push(0);
            expected.insert(latest.clone(), previous_head);
            assert_eq!(snapshot(), expected);
            fs::write(&latest, &before[&latest]).unwrap();

            let mut seen = Vec::new();
            let (mut reopened, ledger) = AnchoredWriter::recover_selected_checkpoint_paid_linked(
                leaf,
                scope,
                selected,
                &memory,
                &mut work(),
                fence(),
                |wire, parent, original| {
                    assert_err_contains(LocalFlockSequencer::acquire(&world.0), "WouldBlock");
                    seen.push(original.tick);
                    replay(wire, parent, original)
                },
            )
            .unwrap();
            assert_eq!(seen, [3]);
            assert_eq!(ledger, [4; 32]);
            assert_eq!(snapshot(), before);
            reopened.commit(&frame(4), [5; 32], fence()).unwrap();
            assert_eq!(reopened.last_tick(), 4);
        }
    }
}

#[test]
fn failed_checkpoint_publication_recovers_the_original_tip() {
    for phase in 0..=3 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let first = frame(1);
        writer
            .commit(&first, [2; 32], WalFence::Local(&f.lock))
            .unwrap();
        let first_path = segment_path(&f.path(), 1);
        let original = fs::read(&first_path).unwrap();
        assert_err_contains(
            writer.seal_checkpoint_with_io(
                1,
                [2; 32],
                &mut work(),
                WalFence::Local(&f.lock),
                &mut |observed| {
                    if observed == phase {
                        Err(io::Error::other("checkpoint publication fault"))
                    } else {
                        Ok(())
                    }
                },
            ),
            "checkpoint publication fault",
        );
        assert!(writer.is_poisoned());
        drop(writer);

        let mut restored = 0;
        let mut writer = AnchoredWriter::recover_genesis_paid(
            &f.path(),
            f.scope,
            [1; 32],
            &MemoryBudget::new(1 << 20, 0).unwrap(),
            &mut work(),
            WalFence::Local(&f.lock),
            |record| {
                assert_eq!(record, &first);
                restored += 1;
                Ok([2; 32])
            },
        )
        .unwrap();
        assert_eq!(restored, 1);
        assert_eq!(writer.last_tick(), 1);
        assert_eq!(fs::read(first_path).unwrap(), original);
        assert_eq!(
            writer
                .seal_at_checkpoint(1, [2; 32], &mut work(), WalFence::Local(&f.lock))
                .unwrap(),
            1
        );
        assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 2);
    }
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

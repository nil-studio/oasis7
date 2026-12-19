use crate::stage_s1::command_wal::*;
use crate::stage_s1::crc32c::crc32c;

#[track_caller]
fn assert_err_any<T, E: std::fmt::Debug>(result: std::result::Result<T, E>, expected: &[&str]) {
    let Some(err) = result.err() else {
        panic!("expected error matching {expected:?}");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}
#[test]
fn wal_standard_crc_and_corruption_policy() {
    assert_eq!(crc32c(&[b"123456789"]), 0xe3069283);
    let dir = std::env::temp_dir().join(format!("o7-wal-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let frame = WalFrame {
        epoch: 1,
        tick: 1,
        payload: vec![7; 100],
    };
    let path = dir.join("frame");
    let bytes = frame.encode().unwrap();

    std::fs::write(&path, &bytes).unwrap();
    let mut replay = Vec::new();
    assert_eq!(
        recover_segment(&path, true, 1, 0, |f| {
            replay.push(f);
            Ok(())
        })
        .unwrap(),
        1
    );
    assert_eq!(replay, vec![frame]);
    for len in 1..bytes.len() {
        std::fs::write(&path, &bytes[..len]).unwrap();
        assert_eq!(
            recover_segment(&path, true, 0, 0, |_| panic!("incomplete frame emitted")).unwrap(),
            0
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        std::fs::write(&path, &bytes[..len]).unwrap();
        assert_err_any(
            recover_segment(&path, true, 1, 0, |_| Ok(())),
            &[
                "CorruptCommittedTailFrame",
                "WAL",
                "InvalidData",
                "InvalidInput",
            ],
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), len as u64);
    }
    for index in 0..32 {
        let mut corrupt = bytes.clone();
        corrupt[index] ^= 1;
        std::fs::write(&path, &corrupt).unwrap();
        assert_err_any(
            recover_segment(&path, true, 0, 0, |_| Ok(())),
            &[
                "CorruptCommittedTailFrame",
                "WAL",
                "InvalidData",
                "InvalidInput",
            ],
        );
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
    }
    let mut bad = bytes.clone();
    bad[40] ^= 1;
    std::fs::write(&path, &bad).unwrap();
    assert_err_any(
        recover_segment(&path, true, 0, 0, |_| Ok(())),
        &[
            "CorruptCommittedTailFrame",
            "WAL",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_eq!(std::fs::read(&path).unwrap(), bad);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wal_append_lock_and_epoch_fence() {
    use crate::stage_s1::sequencer::*;
    let dir = std::env::temp_dir().join(format!("o7-fence-{}", std::process::id()));
    let guard = LocalFlockSequencer::acquire(&dir).unwrap();
    assert_err_any(
        LocalFlockSequencer::acquire(&dir),
        &[
            "WouldBlock",
            "lock",
            "Resource temporarily unavailable",
            "AlreadyExists",
            "fence",
        ],
    );
    drop(guard);
    let _guard = LocalFlockSequencer::acquire(&dir).unwrap();
    let epoch_dir = dir.join("epoch-owner");
    std::fs::create_dir(&epoch_dir).unwrap();
    let path = epoch_dir.join("LEASE");
    let old = EpochFencedSequencer::acquire(&path, [1; 16], 0, 10).unwrap();
    assert_eq!(old.lease().encode().len(), 32);
    assert_err_any(
        EpochFencedSequencer::acquire(&path, [1; 16], 5, 20),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    let mut wal = CommandWal::create(&epoch_dir, 1, 0).unwrap();
    let frame = WalFrame {
        epoch: 1,
        tick: 1,
        payload: vec![1],
    };
    old.commit(&mut wal, &frame, 5).unwrap();
    let new = EpochFencedSequencer::acquire(&path, [1; 16], 11, 20).unwrap();
    let mut frame = WalFrame {
        epoch: 1,
        tick: 2,
        payload: vec![2],
    };
    assert_err_any(
        old.commit(&mut wal, &frame, 11),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    frame.epoch = 2;
    new.commit(&mut wal, &frame, 12).unwrap();
    drop(wal);
    drop(_guard);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wal_directory_ancestors_are_durable_before_segment_publication() {
    let path = std::env::temp_dir()
        .join(format!("o7-wal-dir-{}", std::process::id()))
        .join("new")
        .join("wal");
    let mut seen = Vec::new();
    assert_err_any(
        CommandWal::create_with_sync_for_test(&path, 1, 0, |directory| {
            seen.push(directory.to_path_buf());
            if seen.len() == 2 {
                Err(std::io::Error::other("injected parent fsync failure"))
            } else {
                Ok(())
            }
        }),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_eq!(
        seen,
        path.canonicalize()
            .unwrap()
            .ancestors()
            .take(2)
            .map(std::path::Path::to_path_buf)
            .collect::<Vec<_>>()
    );
    assert!(!path.join("wal_00000000000000000001.seg").exists());
    let parent_count = path.canonicalize().unwrap().ancestors().count();
    let mut calls = 0;
    assert_err_any(
        CommandWal::create_with_sync_for_test(&path, 1, 0, |_| {
            calls += 1;
            if calls > parent_count {
                Err(std::io::Error::other(
                    "injected segment directory fsync failure",
                ))
            } else {
                Ok(())
            }
        }),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert!(!path.join("wal_00000000000000000001.seg").exists());
    let mut seen = Vec::new();
    let wal = CommandWal::create_with_sync_for_test(&path, 1, 0, |directory| {
        seen.push(directory.to_path_buf());
        Ok(())
    })
    .unwrap();
    let canonical = path.canonicalize().unwrap();
    let mut expected = canonical
        .ancestors()
        .map(std::path::Path::to_path_buf)
        .collect::<Vec<_>>();
    expected.push(canonical);
    assert_eq!(seen, expected);
    drop(wal);
    std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
}

#[test]
fn wal_recovery_never_follows_a_segment_symlink() {
    use std::os::unix::fs::symlink;
    let path = std::env::temp_dir().join(format!("o7-wal-symlink-{}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    let target = path.join("target");
    std::fs::write(&target, b"untouched").unwrap();
    let link = path.join("segment");
    symlink(&target, &link).unwrap();
    assert_err_any(
        recover_segment(&link, true, 0, 0, |_| Ok(())),
        &[
            "CorruptCommittedTailFrame",
            "WAL",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_eq!(std::fs::read(target).unwrap(), b"untouched");
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn newest_segment_cannot_finish_below_the_confirmed_tick() {
    let dir = std::env::temp_dir().join(format!("o7-missing-ack-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("segment");
    for bytes in [
        Vec::new(),
        WalFrame {
            epoch: 1,
            tick: 1,
            payload: vec![7],
        }
        .encode()
        .unwrap(),
    ] {
        std::fs::write(&path, &bytes).unwrap();
        assert_err_any(
            recover_segment(&path, true, 2, 0, |_| Ok(())),
            &[
                "CorruptCommittedTailFrame",
                "WAL",
                "InvalidData",
                "InvalidInput",
            ],
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let expected = if bytes.is_empty() { 0 } else { 1 };
        assert_eq!(
            recover_segment(&path, false, 2, 0, |_| Ok(())).unwrap(),
            expected
        );
    }
    std::fs::write(&path, []).unwrap();
    assert_eq!(
        recover_segment(&path, true, 2, 2, |_| panic!(
            "empty suffix emitted a frame"
        ))
        .unwrap(),
        2
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wal_epoch_fence_rejects_unrelated_directory() {
    use crate::stage_s1::sequencer::EpochFencedSequencer;
    let root = std::env::temp_dir().join(format!("o7-fence-directory-{}", std::process::id()));
    std::fs::create_dir_all(root.join("owner")).unwrap();
    std::fs::create_dir_all(root.join("foreign")).unwrap();
    let lease = EpochFencedSequencer::acquire(&root.join("owner/LEASE"), [1; 16], 0, 10).unwrap();
    let mut wal = CommandWal::create(&root.join("foreign"), 1, 0).unwrap();
    let path = root.join("foreign/wal_00000000000000000001.seg");
    let before = std::fs::read(&path).unwrap();
    let result = lease.commit(
        &mut wal,
        &WalFrame {
            epoch: 1,
            tick: 1,
            payload: vec![7],
        },
        1,
    );
    assert_err_any(
        result,
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_epoch_fence_rejects_symlink_lease_name() {
    use crate::stage_s1::sequencer::EpochFencedSequencer;
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("o7-fence-symlink-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("LEASE");
    let lease = EpochFencedSequencer::acquire(&path, [1; 16], 0, 10).unwrap();
    let mut wal = CommandWal::create(&root, 1, 0).unwrap();
    std::fs::rename(&path, root.join("saved-lease")).unwrap();
    symlink(root.join("saved-lease"), &path).unwrap();
    let segment = root.join("wal_00000000000000000001.seg");
    let before = std::fs::read(&segment).unwrap();
    assert_err_any(
        lease.commit(
            &mut wal,
            &WalFrame {
                epoch: 1,
                tick: 1,
                payload: vec![7],
            },
            1,
        ),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_eq!(std::fs::read(segment).unwrap(), before);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_fence_retains_real_lock_through_sync_and_rejects_replacement() {
    use crate::stage_s1::sequencer::*;
    let root = std::env::temp_dir().join(format!("o7-fence-sync-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("LEASE");
    let lease = EpochFencedSequencer::acquire(&path, [1; 16], 0, 10).unwrap();
    let mut wal = CommandWal::create(&root, 1, 0).unwrap();
    let frame = WalFrame {
        epoch: 1,
        tick: 1,
        payload: vec![7],
    };
    let mut syncs = 0;
    lease
        .commit_with_sync(&mut wal, &frame, 1, |file| {
            let other = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)?;
            assert_err_any(
                other.try_lock(),
                &[
                    "WouldBlock",
                    "lock",
                    "Resource temporarily unavailable",
                    "AlreadyExists",
                    "fence",
                ],
            );
            assert_eq!(file.metadata()?.len(), frame.encode()?.len() as u64);
            syncs += 1;
            file.sync_data()
        })
        .unwrap();
    assert_eq!(syncs, 1);
    let next = WalFrame { tick: 2, ..frame };
    assert_err_any(
        lease.commit(&mut wal, &next, 11),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_err_any(
        lease.commit_with_sync(&mut wal, &next, 1, |_| {
            Err(std::io::Error::other("unknown sync"))
        }),
        &["unknown sync", "WAL", "lease"],
    );
    let after_unknown = std::fs::read(root.join("wal_00000000000000000001.seg")).unwrap();
    assert_err_any(
        lease.commit(&mut wal, &next, 1),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_eq!(
        std::fs::read(root.join("wal_00000000000000000001.seg")).unwrap(),
        after_unknown
    );
    assert_err_any(
        lease.with_wal_write(1, |permit| {
            std::fs::rename(&path, root.join("old-lease"))?;
            std::fs::write(&path, lease.lease().encode())?;
            permit.check(&root, [1; 16], Some(1))
        }),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn wal_local_fence_rejects_foreign_directory_and_replaced_lock() {
    use crate::stage_s1::sequencer::LocalFlockSequencer;
    let root = std::env::temp_dir().join(format!("o7-local-fence-{}", std::process::id()));
    let local = LocalFlockSequencer::acquire(&root.join("owner")).unwrap();
    let mut foreign = CommandWal::create(&root.join("foreign"), 1, 0).unwrap();
    let frame = WalFrame {
        epoch: 1,
        tick: 1,
        payload: vec![7],
    };
    assert_err_any(
        local.commit(&mut foreign, &frame),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    let mut own = CommandWal::create(&root.join("owner"), 1, 0).unwrap();
    local.commit(&mut own, &frame).unwrap();
    let before = std::fs::read(root.join("owner/wal_00000000000000000001.seg")).unwrap();
    std::fs::rename(root.join("owner/LOCK"), root.join("owner/old-lock")).unwrap();
    std::fs::write(root.join("owner/LOCK"), []).unwrap();
    assert_err_any(
        local.commit(&mut own, &WalFrame { tick: 2, ..frame }),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert_eq!(
        std::fs::read(root.join("owner/wal_00000000000000000001.seg")).unwrap(),
        before
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_epoch_fence_rejects_identical_lease_in_a_replaced_inode() {
    use crate::stage_s1::sequencer::EpochFencedSequencer;
    let root = std::env::temp_dir().join(format!("o7-fence-copy-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("LEASE");
    let lease = EpochFencedSequencer::acquire(&path, [1; 16], 0, 10).unwrap();
    let mut wal = CommandWal::create(&root, 1, 0).unwrap();
    std::fs::rename(&path, root.join("old-lease")).unwrap();
    std::fs::write(&path, lease.lease().encode()).unwrap();
    assert_err_any(
        lease.commit(
            &mut wal,
            &WalFrame {
                epoch: 1,
                tick: 1,
                payload: vec![7],
            },
            1,
        ),
        &[
            "WAL",
            "lease",
            "fence",
            "StaleEpochRejected",
            "InvalidData",
            "InvalidInput",
        ],
    );
    assert!(
        std::fs::read(root.join("wal_00000000000000000001.seg"))
            .unwrap()
            .is_empty()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_parent_and_child_locks_cannot_both_own_the_child_wal() {
    use crate::stage_s1::sequencer::LocalFlockSequencer;
    let root = std::env::temp_dir().join(format!("o7-nested-fence-{}", std::process::id()));
    let parent = LocalFlockSequencer::acquire(&root).unwrap();
    let child = LocalFlockSequencer::acquire(&root.join("child")).unwrap();
    let mut wal = CommandWal::create(&root.join("child"), 1, 0).unwrap();
    let frame = WalFrame {
        epoch: 1,
        tick: 1,
        payload: vec![7],
    };
    let parent_wrote = parent.commit(&mut wal, &frame).is_ok();
    let child_wrote = child
        .commit(
            &mut wal,
            &WalFrame {
                tick: if parent_wrote { 2 } else { 1 },
                ..frame
            },
        )
        .is_ok();
    assert!(
        !parent_wrote && child_wrote,
        "both independent directory locks were accepted for one WAL"
    );
    std::fs::remove_dir_all(root).unwrap();
}

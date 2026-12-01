use crate::stage_s1::command_wal::*;
#[cfg(unix)]
use crate::stage_s1::crc32c::crc32c;
#[cfg(unix)]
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
        assert!(recover_segment(&path, true, 1, 0, |_| Ok(())).is_err());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), len as u64);
    }
    for index in 0..32 {
        let mut corrupt = bytes.clone();
        corrupt[index] ^= 1;
        std::fs::write(&path, &corrupt).unwrap();
        assert!(recover_segment(&path, true, 0, 0, |_| Ok(())).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
    }
    let mut bad = bytes.clone();
    bad[40] ^= 1;
    std::fs::write(&path, &bad).unwrap();
    assert!(recover_segment(&path, true, 0, 0, |_| Ok(())).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bad);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn wal_append_lock_and_epoch_fence() {
    use crate::stage_s1::sequencer::*;
    let dir = std::env::temp_dir().join(format!("o7-fence-{}", std::process::id()));
    let guard = LocalFlockSequencer::acquire(&dir).unwrap();
    assert!(LocalFlockSequencer::acquire(&dir).is_err());
    drop(guard);
    let _guard = LocalFlockSequencer::acquire(&dir).unwrap();
    let path = dir.join("LEASE");
    let old = EpochFencedSequencer::acquire(&path, [1; 16], 0, 10).unwrap();
    assert_eq!(old.lease().encode().len(), 32);
    assert!(EpochFencedSequencer::acquire(&path, [1; 16], 5, 20).is_err());
    let mut wal = CommandWal::create(&dir, 1, 0).unwrap();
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
    assert!(old.commit(&mut wal, &frame, 11).is_err());
    frame.epoch = 2;
    new.commit(&mut wal, &frame, 12).unwrap();
    drop(wal);
    drop(_guard);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wal_record_dual_roots_and_bounds() {
    use crate::stage_s1::commit_record::CommitRecord;
    let record = CommitRecord {
        deterministic_time_ms: 5,
        expected_state_root: [1; 32],
        expected_receipts_root: [2; 32],
        original_events: vec![3, 4],
        original_receipts: vec![5],
    };
    let bytes = record.encode().unwrap();
    let decoded = CommitRecord::decode(&bytes).unwrap();
    assert_eq!(decoded.original_events, vec![3, 4]);
    assert!(decoded.verify_roots([1; 32], [2; 32]).is_ok());
    assert!(decoded.verify_roots([1; 32], [9; 32]).is_err());
    for len in 0..bytes.len() {
        assert!(CommitRecord::decode(&bytes[..len]).is_err());
    }
}

#[cfg(unix)]
#[test]
fn wal_directory_ancestors_are_durable_before_segment_publication() {
    let path = std::env::temp_dir()
        .join(format!("o7-wal-dir-{}", std::process::id()))
        .join("new")
        .join("wal");
    let mut seen = Vec::new();
    assert!(
        CommandWal::create_with_sync_for_test(&path, 1, 0, |directory| {
            seen.push(directory.to_path_buf());
            if seen.len() == 2 {
                Err(std::io::Error::other("injected parent fsync failure"))
            } else {
                Ok(())
            }
        })
        .is_err()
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
    assert!(
        CommandWal::create_with_sync_for_test(&path, 1, 0, |_| {
            calls += 1;
            if calls > parent_count {
                Err(std::io::Error::other(
                    "injected segment directory fsync failure",
                ))
            } else {
                Ok(())
            }
        })
        .is_err()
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
#[cfg(not(unix))]
#[test]
fn wal_unsupported_directory_backend_rejects_before_creation() {
    let path = std::env::temp_dir().join(format!("o7-unsupported-wal-{}", std::process::id()));
    assert!(
        matches!(CommandWal::create(&path,0,0),Err(e) if e.kind()==std::io::ErrorKind::Unsupported)
    );
    assert!(!path.exists());
}

#[cfg(unix)]
#[test]
fn wal_recovery_never_follows_a_segment_symlink() {
    use std::os::unix::fs::symlink;
    let path = std::env::temp_dir().join(format!("o7-wal-symlink-{}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    let target = path.join("target");
    std::fs::write(&target, b"untouched").unwrap();
    let link = path.join("segment");
    symlink(&target, &link).unwrap();
    assert!(recover_segment(&link, true, 0, 0, |_| Ok(())).is_err());
    assert_eq!(std::fs::read(target).unwrap(), b"untouched");
    std::fs::remove_dir_all(path).unwrap();
}

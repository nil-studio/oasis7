use crate::stage_s1::command_wal::CommandWal;
#[test]
fn wal_backend_matches_the_current_platform_durability_contract() {
    let path = std::env::temp_dir().join(format!("o7-platform-wal-{}", std::process::id()));
    assert!(!path.exists());
    match (cfg!(unix), CommandWal::create(&path, 0, 0)) {
        (true, Ok(wal)) => {
            assert!(path.join("wal_00000000000000000000.seg").is_file());
            drop(wal);
            std::fs::remove_dir_all(path).unwrap();
        }
        (false, Err(error)) => {
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
            assert!(!path.exists());
        }
        (true, Err(error)) => panic!("Unix WAL backend failed: {error}"),
        (false, Ok(_)) => panic!("unsupported platform published a WAL writer"),
    }
}

#[cfg(unix)]
#[test]
fn wal_segment_rotation_cleans_up_new_segment_when_directory_sync_fails() {
    use crate::stage_s1::command_wal::{SEGMENT_BYTES, WalFrame};

    let path = std::env::temp_dir().join(format!("o7-wal-rotate-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    let mut wal = CommandWal::create(&path, 0, 0).expect("create initial segment");
    wal.set_length_for_test(SEGMENT_BYTES);
    let frame = WalFrame {
        epoch: 1,
        tick: 1,
        payload: b"rotate".to_vec(),
    };
    let err = wal
        .commit_with_sync_and_dir_sync(
            &frame,
            |_| Ok(()),
            |_| Err(std::io::Error::other("injected rotation dir sync failure")),
        )
        .expect_err("rotation dir sync failure must propagate");
    assert!(
        err.to_string()
            .contains("injected rotation dir sync failure")
    );
    assert_eq!(wal.segment_for_test(), 0);
    assert!(!path.join("wal_00000000000000000001.seg").exists());

    // Overflowing self.length (u64::MAX) also triggers rotation check without panicking.
    let mut wal2 = CommandWal::create(&path.join("overflow"), 0, 0).expect("create overflow wal");
    wal2.set_length_for_test(u64::MAX);
    wal2.commit_with_sync_and_dir_sync(&frame, |_| Ok(()), |_| Ok(()))
        .expect("u64::MAX length rotates cleanly into segment 1");
    assert_eq!(wal2.segment_for_test(), 1);
    drop(wal);
    drop(wal2);
    std::fs::remove_dir_all(&path).expect("cleanup");
}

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

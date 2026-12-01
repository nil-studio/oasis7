use crate::stage_s1::command_wal::CommandWal;
#[test]
fn wal_backend_matches_the_current_platform_durability_contract() {
    let path = std::env::temp_dir().join(format!("o7-platform-wal-{}", std::process::id()));
    assert!(!path.exists());
    match CommandWal::create(&path, 0, 0) {
        Ok(wal) => {
            assert!(cfg!(unix));
            assert!(path.join("wal_00000000000000000000.seg").is_file());
            drop(wal);
            std::fs::remove_dir_all(path).unwrap();
        }
        Err(error) => {
            assert!(!cfg!(unix));
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
            assert!(!path.exists());
        }
    }
}

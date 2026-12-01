use crate::stage_s1::command_wal::CommandWal;
#[test]
fn wal_unsupported_directory_backend_rejects_before_creation() {
    let path = std::env::temp_dir().join(format!("o7-unsupported-wal-{}", std::process::id()));
    assert!(
        matches!(CommandWal::create(&path,0,0),Err(e) if e.kind()==std::io::ErrorKind::Unsupported)
    );
    assert!(!path.exists());
}

use super::*;
use oasis7_test_support::TestTempDir;

struct ModeRestoreGuard(Vec<PathBuf>);

impl Drop for ModeRestoreGuard {
    fn drop(&mut self) {
        for path in self.0.iter().rev() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
        }
    }
}

#[test]
fn content_directory_traverses_search_only_ancestor_but_requires_readable_leaf() {
    let temp = TestTempDir::new("signer-ancestor-search");
    let base = fs::canonicalize(temp.path()).unwrap().join("base");
    fs::create_dir(&base).unwrap();
    let leaf = base.join("leaf");
    fs::create_dir(&leaf).unwrap();
    let _restore = ModeRestoreGuard(vec![base.clone(), leaf.clone()]);
    fs::set_permissions(&base, fs::Permissions::from_mode(0o111)).unwrap();
    let directory = Directory::open(&leaf, false).unwrap();
    directory.write_new("request.json", b"fixture").unwrap();
    assert_eq!(directory.read("request.json", 32).unwrap(), b"fixture");
    fs::set_permissions(&leaf, fs::Permissions::from_mode(0o111)).unwrap();
    assert_local_fs_dir_identity_err(
        &Directory::open(&leaf, false),
        "Directory::open(&leaf, false)",
    );
}

#[test]
fn identity_check_does_not_require_directory_read_permission() {
    let temp = TestTempDir::new("signer-search");
    let path = fs::canonicalize(temp.path()).unwrap().join("search");
    fs::create_dir(&path).unwrap();
    let _restore = ModeRestoreGuard(vec![path.clone()]);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o111)).unwrap();
    assert_local_fs_dir_identity_err(
        &Directory::open(&path, false),
        "Directory::open(&path, false)",
    );
    let identity = directory_identity_inner(&path, false).unwrap();
    assert_eq!(identity.ino(), fs::symlink_metadata(&path).unwrap().ino());
}

fn assert_local_fs_dir_identity_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

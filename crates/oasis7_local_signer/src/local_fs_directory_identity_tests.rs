use super::*;
#[test]
fn content_directory_traverses_search_only_ancestor_but_requires_readable_leaf() {
    let base = std::env::temp_dir().join(format!("signer-ancestor-search-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let base = fs::canonicalize(base).unwrap();
    let leaf = base.join("leaf");
    fs::create_dir(&leaf).unwrap();
    fs::set_permissions(&base, fs::Permissions::from_mode(0o111)).unwrap();
    let directory = Directory::open(&leaf, false).unwrap();
    directory.write_new("request.json", b"fixture").unwrap();
    assert_eq!(directory.read("request.json", 32).unwrap(), b"fixture");
    fs::set_permissions(&leaf, fs::Permissions::from_mode(0o111)).unwrap();
    assert!(Directory::open(&leaf, false).is_err());
    fs::set_permissions(&leaf, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn identity_check_does_not_require_directory_read_permission() {
    let path = std::env::temp_dir().join(format!("signer-search-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let path = fs::canonicalize(path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o111)).unwrap();
    assert!(Directory::open(&path, false).is_err());
    let identity = directory_identity_inner(&path, false).unwrap();
    assert_eq!(identity.ino(), fs::symlink_metadata(&path).unwrap().ino());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_dir(path).unwrap();
}

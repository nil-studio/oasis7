use super::super::{PageStoreError, files};
use super::Fixture;
use std::{fs, io::Write, os::unix::fs::PermissionsExt};

#[test]
fn current_permissions_nofollow_and_multi_link_semantics_are_preserved() {
    let fixture = Fixture::new();
    let root = fixture.store();
    files::create_directory(&root).unwrap();
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let path = root.join("original");
    let mut file = files::options()
        .unwrap()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(b"physical bytes").unwrap();
    file.sync_all().unwrap();
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    files::open_regular(&path).unwrap();
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    assert!(matches!(
        files::open_regular(&alias),
        Err(PageStoreError::Corrupt("physical path type"))
    ));
    assert_private_fs_contract_err(&files::sync(&alias), "files::sync(&alias)");
    fs::hard_link(&path, root.join("pack-alias")).unwrap();
    files::open_regular(&path).unwrap(); // Physical packs legitimately have many aliases.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
    assert!(matches!(
        files::open_regular(&path),
        Err(PageStoreError::Corrupt("physical path owner/write mode"))
    ));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o722)).unwrap();
    assert!(matches!(
        files::directory(&root),
        Err(PageStoreError::Corrupt("physical path owner/write mode"))
    ));
    files::sync(&root).unwrap(); // System ancestor barriers do not require private permissions.
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn empty_lease_validation_keeps_the_original_handle_and_single_link_rules() {
    let fixture = Fixture::new();
    let root = fixture.store();
    files::create_directory(&root).unwrap();
    let path = root.join("lease");
    let mut held = files::options()
        .unwrap()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    held.try_lock_shared().unwrap();
    files::validate_lease(&root, &held).unwrap();
    let contender = files::open_regular(&path).unwrap();
    assert_private_fs_contract_err(&contender.try_lock(), "contender.try_lock()");
    let extra = root.join("extra");
    fs::hard_link(&path, &extra).unwrap();
    assert!(matches!(
        files::validate_lease(&root, &held),
        Err(PageStoreError::Corrupt("physical lease identity"))
    ));
    fs::remove_file(extra).unwrap();
    held.write_all(b"x").unwrap();
    assert!(matches!(
        files::validate_lease(&root, &held),
        Err(PageStoreError::Corrupt("physical lease payload"))
    ));
    held.set_len(0).unwrap();
    fs::rename(&path, root.join("old-lease")).unwrap();
    files::options()
        .unwrap()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    assert!(matches!(
        files::validate_lease(&root, &held),
        Err(PageStoreError::Corrupt("physical lease identity"))
    ));
    held.unlock().unwrap();
}

#[test]
fn existence_keeps_unreadable_owner_names_and_original_error_classes() {
    let fixture = Fixture::new();
    let root = fixture.store();
    files::create_directory(&root).unwrap();
    let path = root.join("retirement-or-recipe");
    assert!(!files::exists(&path).unwrap());
    fs::write(&path, b"original").unwrap();
    for mode in [0o200, 0o000] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert!(files::exists(&path).unwrap());
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    for invalid in [&alias, &root] {
        assert!(matches!(
            files::exists(invalid),
            Err(PageStoreError::Corrupt("physical path type"))
        ));
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
    assert!(matches!(
        files::exists(&path),
        Err(PageStoreError::Corrupt("physical path owner/write mode"))
    ));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert!(!files::exists(&root.join("absent/child")).unwrap());
}

fn assert_private_fs_contract_err<T, E: std::fmt::Debug>(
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

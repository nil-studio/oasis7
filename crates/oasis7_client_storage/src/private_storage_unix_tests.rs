#![cfg(test)]

use crate::{
    operation_store::OperationStore,
    private_storage::{KEY_MARKER, random},
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(crate) use std::os::unix::fs::symlink;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        Self(std::env::temp_dir().canonicalize().unwrap().join(format!(
            "o7-client-secret-{}",
            hex::encode(random::<16>().unwrap())
        )))
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}
pub(crate) fn secret_policy() {
    let root = Root::new();
    drop(OperationStore::open(&root.0, [1; 32]).unwrap());
    let marker = root.0.join(KEY_MARKER);
    let original = fs::read(&marker).unwrap();
    for (target, valid, invalid) in [
        (&root.0, 0o700, [0o755, 0o500]),
        (&marker, 0o600, [0o644, 0o400]),
    ] {
        for mode in invalid {
            fs::set_permissions(target, fs::Permissions::from_mode(mode)).unwrap();
            assert_private_storage_unix_err(
                &OperationStore::open_existing(&root.0, [1; 32]),
                "OperationStore::open_existing(&root.0, [1; 32])",
            );
            assert_eq!(
                fs::metadata(target).unwrap().permissions().mode() & 0o777,
                mode
            );
            fs::set_permissions(target, fs::Permissions::from_mode(valid)).unwrap();
            assert_eq!(fs::read(&marker).unwrap(), original);
            drop(OperationStore::open_existing(&root.0, [1; 32]).unwrap());
        }
    }
}
pub(crate) fn namespace() {
    let root = Root::new();
    assert_private_storage_unix_err(
        &OperationStore::open_existing(&root.0, [1; 32]),
        "OperationStore::open_existing(&root.0, [1; 32])",
    );
    assert!(!root.0.exists());
    drop(OperationStore::open(&root.0, [1; 32]).unwrap());
    let marker = root.0.join(KEY_MARKER);
    let original = fs::read(&marker).unwrap();
    assert_private_storage_unix_err(
        &OperationStore::open_existing(&root.0, [2; 32]),
        "OperationStore::open_existing(&root.0, [2; 32])",
    );
    let linked = root.0.join("linked");
    fs::hard_link(&marker, &linked).unwrap();
    assert_private_storage_unix_err(
        &OperationStore::open_existing(&root.0, [1; 32]),
        "OperationStore::open_existing(&root.0, [1; 32])",
    );
    fs::remove_file(linked).unwrap();
    let alias = Root::new();
    std::os::unix::fs::symlink(&root.0, &alias.0).unwrap();
    assert_private_storage_unix_err(
        &OperationStore::open_existing(&alias.0, [1; 32]),
        "OperationStore::open_existing(&alias.0, [1; 32])",
    );
    fs::remove_file(&alias.0).unwrap();
    assert_eq!(fs::read(&marker).unwrap(), original);
    fs::remove_file(marker).unwrap();
    fs::write(root.0.join("orphan"), b"must not adopt").unwrap();
    assert_private_storage_unix_err(
        &OperationStore::open(&root.0, [1; 32]),
        "OperationStore::open(&root.0, [1; 32])",
    );
    assert_eq!(fs::read(root.0.join("orphan")).unwrap(), b"must not adopt");
}

pub(crate) struct RecordBlocker {
    path: PathBuf,
    saved: PathBuf,
}
impl RecordBlocker {
    pub(crate) fn new(root: &Path, path: &Path) -> Self {
        let saved = root.join("blocked-original");
        fs::rename(path, &saved).unwrap();
        fs::create_dir(path).unwrap();
        Self {
            path: path.into(),
            saved,
        }
    }
    pub(crate) fn original(&self) -> Vec<u8> {
        fs::read(&self.saved).unwrap()
    }
}
impl Drop for RecordBlocker {
    fn drop(&mut self) {
        fs::remove_dir(&self.path).unwrap();
        fs::rename(&self.saved, &self.path).unwrap();
    }
}

#[allow(dead_code)]
fn assert_private_storage_unix_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected private storage Unix permission rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

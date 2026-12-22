#![cfg(test)]

use super::*;
use crate::operation_store::OperationStore;
pub(crate) use std::os::windows::fs::symlink_file as symlink;
use std::{fs, os::windows::ffi::OsStrExt};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::*, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, SetFileSecurityW,
    },
};

struct Root(std::path::PathBuf);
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
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
fn owner(path: &Path) -> String {
    let mut descriptor = std::ptr::null_mut();
    let mut sid = std::ptr::null_mut();
    let mut text = std::ptr::null_mut();
    // SAFETY: the OS allocates the descriptor and SID string; both remain live
    // until copied and are freed once. No capability handle is extracted.
    unsafe {
        assert_eq!(
            GetNamedSecurityInfoW(
                wide(path).as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut sid,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut descriptor
            ),
            0
        );
        assert_ne!(ConvertSidToStringSidW(sid, &mut text), 0);
        let length = (0..256).find(|&index| *text.add(index) == 0).unwrap();
        let result = String::from_utf16(std::slice::from_raw_parts(text, length)).unwrap();
        LocalFree(text.cast());
        LocalFree(descriptor);
        result
    }
}
fn acl(path: &Path, sddl: &str) {
    let sddl: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: owned nul-terminated inputs; the allocated descriptor lives
    // through the synchronous setter and is freed before asserting success.
    unsafe {
        assert_ne!(
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut()
            ),
            0
        );
        let result = SetFileSecurityW(
            wide(path).as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        );
        LocalFree(descriptor);
        assert_ne!(result, 0);
    }
}

#[test]
fn windows_operator_key_uses_existing_secret_namespace_and_rejects_acl_or_aliases() {
    use crate::private_key_file::read_private_key_file;
    let root = Root::new();
    assert_private_storage_windows_err(
        read_private_key_file(&root.0.join("key")),
        "read_private_key_file(&root.0.join(\"key\"))",
    );
    assert!(!root.0.exists());
    let directory = open_root(&root.0).unwrap();
    assert!(publish_immutable(&directory, "key", &[7; 32]).unwrap());
    drop(directory);
    let path = root.0.join("key");
    let sid = owner(&root.0);
    assert_eq!(&*read_private_key_file(&path).unwrap(), &[7; 32]);
    for target in [&root.0, &path] {
        for grants in [
            format!("(A;;FA;;;{sid})(A;;FR;;;WD)"),
            format!("(A;;FR;;;{sid})"),
            format!("(D;;SD;;;WD)(A;;FA;;;{sid})"),
        ] {
            acl(target, &format!("D:P{grants}"));
            assert_private_storage_windows_err(
                read_private_key_file(&path),
                "read_private_key_file(&path)",
            );
            acl(target, &format!("D:P(A;;FA;;;{sid})"));
            assert_eq!(fs::read(&path).unwrap(), [7; 32]);
            assert_eq!(&*read_private_key_file(&path).unwrap(), &[7; 32]);
        }
    }
    for name in ["key:ads", "CON", "key.", "key "] {
        assert_private_storage_windows_err(
            read_private_key_file(&root.0.join(name)),
            "read_private_key_file(&root.0.join(name))",
        );
    }
    let alias = root.0.join("alias");
    symlink(&path, &alias).unwrap();
    assert_private_storage_windows_err(
        read_private_key_file(&alias),
        "read_private_key_file(&alias)",
    );
    fs::remove_file(&alias).unwrap();
    let directory_alias = root.0.with_extension("alias");
    std::os::windows::fs::symlink_dir(&root.0, &directory_alias).unwrap();
    assert_private_storage_windows_err(
        read_private_key_file(&directory_alias.join("key")),
        "read_private_key_file(&directory_alias.join(\"key\"))",
    );
    fs::remove_dir(directory_alias).unwrap();
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

pub(crate) fn secret_policy() {
    let root = Root::new();
    drop(OperationStore::open(&root.0, [1; 32]).unwrap());
    let sid = owner(&root.0);
    let marker = root.0.join(super::super::KEY_MARKER);
    let original = fs::read(&marker).unwrap();
    for target in [&root.0, &marker] {
        for grants in [
            format!("(A;;FA;;;{sid})(A;;FR;;;WD)"),
            format!("(A;;FR;;;{sid})(A;IO;FA;;;{sid})"),
        ] {
            acl(target, &format!("D:P{grants}"));
            // The shared IWS capability permits read-only foreign access.
            // This consumer must additionally enforce the secret policy.
            let directory = Directory::open(&root.0).unwrap();
            let facts = if target == &root.0 {
                directory.security_facts().unwrap()
            } else {
                directory
                    .options(FileRole::Data)
                    .read(true)
                    .open(super::super::KEY_MARKER)
                    .unwrap()
                    .security_facts()
                    .unwrap()
            };
            assert!(
                facts.foreign_allow_mask != 0
                    || facts.current_owner_allow_mask & FILE_GENERIC_WRITE != FILE_GENERIC_WRITE
            );
            drop(directory);
            assert_private_storage_windows_err(
                OperationStore::open_existing(&root.0, [1; 32]),
                "OperationStore::open_existing(&root.0, [1; 32])",
            );
            acl(target, &format!("D:P(A;;FA;;;{sid})"));
            assert_eq!(fs::read(&marker).unwrap(), original);
            drop(OperationStore::open_existing(&root.0, [1; 32]).unwrap());
        }
    }
    acl(&root.0, &format!("D:P(A;;FRFWFX;;;{sid})"));
    let directory = Directory::open(&root.0).unwrap();
    assert_eq!(
        directory.security_facts().unwrap().current_owner_allow_mask & FILE_DELETE_CHILD,
        0
    );
    drop(directory);
    assert_private_storage_windows_err(
        OperationStore::open_existing(&root.0, [1; 32]),
        "OperationStore::open_existing(&root.0, [1; 32])",
    );
    acl(&root.0, &format!("D:P(A;;FA;;;{sid})"));
    assert_eq!(fs::read(&marker).unwrap(), original);
    acl(&marker, &format!("D:P(D;;SD;;;WD)(A;;FA;;;{sid})"));
    assert_private_storage_windows_err(
        OperationStore::open_existing(&root.0, [1; 32]),
        "OperationStore::open_existing(&root.0, [1; 32])",
    );
    acl(&marker, &format!("D:P(A;;FA;;;{sid})"));
    assert_eq!(fs::read(marker).unwrap(), original);
    let directory = open_root(&root.0).unwrap();
    let record = root.0.join("record");
    assert!(
        super::super::publish_bounded_record(
            &directory,
            &[1; 32],
            "record",
            b"SECRET01",
            b"aad",
            b"old",
            1024
        )
        .unwrap()
    );
    let before = fs::read(&record).unwrap();
    let mut previous = directory
        .options(FileRole::Data)
        .read(true)
        .open("record")
        .unwrap();
    replace_bounded_record(
        &directory,
        &[1; 32],
        "record",
        b"SECRET01",
        b"aad",
        b"replacement",
        1024,
    )
    .unwrap();
    let mut retained = Vec::new();
    previous.read_to_end(&mut retained).unwrap();
    assert_eq!(
        retained, before,
        "held Data must retain the original inode bytes"
    );
    drop(previous);
    assert_eq!(
        super::super::read_bounded_record(
            &directory,
            &[1; 32],
            "record",
            b"SECRET01",
            b"aad",
            1024
        )
        .unwrap()
        .unwrap()
        .as_slice(),
        b"replacement"
    );
    let before = fs::read(&record).unwrap();
    acl(&record, &format!("D:P(A;;FA;;;{sid})(A;;FR;;;WD)"));
    assert_private_storage_windows_err(
        replace_bounded_record(
            &directory,
            &[1; 32],
            "record",
            b"SECRET01",
            b"aad",
            b"new",
            1024,
        ),
        "replace_bounded_record( &directory, &[1; 32], \"record\", b\"SECRET01\", b\"a",
    );
    assert_eq!(fs::read(&record).unwrap(), before);
    acl(&record, &format!("D:P(A;;FA;;;{sid})"));
    drop(directory);
}

pub(crate) fn namespace() {
    let root = Root::new();
    assert_private_storage_windows_err(
        OperationStore::open_existing(&root.0, [1; 32]),
        "OperationStore::open_existing(&root.0, [1; 32])",
    );
    assert!(!root.0.exists());
    drop(OperationStore::open(&root.0, [1; 32]).unwrap());
    let marker = root.0.join(super::super::KEY_MARKER);
    let original = fs::read(&marker).unwrap();
    assert_private_storage_windows_err(
        OperationStore::open_existing(&root.0, [2; 32]),
        "OperationStore::open_existing(&root.0, [2; 32])",
    );
    let linked = root.0.join("linked");
    fs::hard_link(&marker, &linked).unwrap();
    assert_private_storage_windows_err(
        OperationStore::open_existing(&root.0, [1; 32]),
        "OperationStore::open_existing(&root.0, [1; 32])",
    );
    fs::remove_file(linked).unwrap();
    for name in ["stream:ads", "CON", "escape.", "escape "] {
        assert_private_storage_windows_err(
            OperationStore::open(&root.0.join(name), [1; 32]),
            "OperationStore::open(&root.0.join(name), [1; 32])",
        );
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    let alias = Root::new();
    let mut children = crate::test_children::Children(vec![
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&alias.0)
            .arg(&root.0)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    ]);
    assert_eq!(children.results(), [0]);
    assert_private_storage_windows_err(
        OperationStore::open_existing(&alias.0, [1; 32]),
        "OperationStore::open_existing(&alias.0, [1; 32])",
    );
    fs::remove_dir(&alias.0).unwrap();
    assert_eq!(fs::read(&marker).unwrap(), original);
    fs::remove_file(marker).unwrap();
    fs::write(root.0.join("orphan"), b"must not adopt").unwrap();
    assert_private_storage_windows_err(
        OperationStore::open(&root.0, [1; 32]),
        "OperationStore::open(&root.0, [1; 32])",
    );
    assert_eq!(fs::read(root.0.join("orphan")).unwrap(), b"must not adopt");
}

pub(crate) struct RecordBlocker {
    _directory: Directory,
    _file: PrivateFile,
    path: std::path::PathBuf,
}
impl RecordBlocker {
    pub(crate) fn new(root: &Path, path: &Path) -> Self {
        let directory = Directory::open(root).unwrap();
        let file = directory
            .options(FileRole::Lease)
            .read(true)
            .open(path.file_name().unwrap())
            .unwrap();
        Self {
            _directory: directory,
            _file: file,
            path: path.into(),
        }
    }
    pub(crate) fn original(&self) -> Vec<u8> {
        fs::read(&self.path).unwrap()
    }
}

#[allow(dead_code)]
fn assert_private_storage_windows_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected private storage Windows ACL rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

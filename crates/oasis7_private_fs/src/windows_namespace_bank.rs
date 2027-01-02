#![cfg(test)]

use crate::namespace_tests::Root;
use crate::windows::{FileRole, PrivateDirectory};
use std::{fs, path::PathBuf};
use std::{
    io::{BufRead, BufReader, Read, Seek, Write},
    os::windows::ffi::OsStrExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SetFileSecurityW,
    },
};

fn directory(root: &Root) -> PrivateDirectory {
    PrivateDirectory::create(&root.0).unwrap()
}
fn no_inherit(dir: &PrivateDirectory, file: &crate::windows::PrivateFile) {
    let flags = crate::windows::inheritance_flags(dir, file).unwrap();
    assert!(!flags.is_empty());
    assert!(
        flags
            .iter()
            .all(|flags| flags & windows_sys::Win32::Foundation::HANDLE_FLAG_INHERIT == 0)
    );
}
fn create(dir: &PrivateDirectory, name: &str, role: FileRole) -> crate::windows::PrivateFile {
    dir.options(role)
        .read(true)
        .write(true)
        .create_new(true)
        .open(name)
        .unwrap()
}
pub fn namespace() {
    let root = Root::new();
    let dir = directory(&root);
    assert_eq!(
        PrivateDirectory::create(&root.0).err().unwrap().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    let original = dir.security_facts().unwrap().identity;
    assert_eq!(original.len(), 24);
    let mut stage = create(&dir, "stage", FileRole::Data);
    no_inherit(&dir, &stage);
    stage.write_all(b"committed").unwrap();
    stage.sync_all().unwrap();
    let source = stage.security_facts().unwrap().identity;
    dir.hard_link(&stage, Path::new("linked")).unwrap();
    assert_eq!(stage.security_facts().unwrap().links, 2);
    assert_eq!(
        dir.options(FileRole::Data)
            .read(true)
            .open("linked")
            .unwrap()
            .security_facts()
            .unwrap()
            .identity,
        source
    );
    dir.remove_file(Path::new("linked")).unwrap();
    dir.replace(&mut stage, Path::new("published")).unwrap();
    stage.rewind().unwrap();
    let mut data = Vec::new();
    stage.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"committed");
    let blocker = dir
        .options(FileRole::Lease)
        .read(true)
        .open("published")
        .unwrap();
    let remove_err = dir.remove_file(Path::new("published")).err().unwrap();
    assert!(
        remove_err.raw_os_error() == Some(32)
            || remove_err.kind() == std::io::ErrorKind::PermissionDenied,
        "expected sharing violation or permission denied, got {remove_err:?}"
    );
    assert!(dir.exists(Path::new("published")).unwrap());
    drop(blocker);
    dir.remove_file(Path::new("published")).unwrap();
    assert!(!dir.exists(Path::new("published")).unwrap());
    drop(stage);
    // Replacement must work while callers and the backend's validator still
    // hold DELETE-sharing Data handles to the existing target. MoveFileEx's
    // ordinary replacement failed here even though absent-target rename passed.
    let name = "existing-旧-🦀";
    let mut previous = create(&dir, name, FileRole::Data);
    previous.write_all(b"original inode").unwrap();
    previous.sync_all().unwrap();
    let original_identity = previous.security_facts().unwrap().identity;
    let mut replacement = create(&dir, "replacement", FileRole::Data);
    replacement.write_all(b"new inode").unwrap();
    let replacement_identity = replacement.security_facts().unwrap().identity;
    assert_ne!(original_identity, replacement_identity);
    dir.replace(&mut replacement, Path::new(name)).unwrap();
    previous.rewind().unwrap();
    let mut original_bytes = Vec::new();
    previous.read_to_end(&mut original_bytes).unwrap();
    assert_eq!(original_bytes, b"original inode");
    let mut current = dir.options(FileRole::Data).read(true).open(name).unwrap();
    assert_eq!(
        current.security_facts().unwrap().identity,
        replacement_identity
    );
    let mut current_bytes = Vec::new();
    current.read_to_end(&mut current_bytes).unwrap();
    assert_eq!(current_bytes, b"new inode");
    assert_eq!(
        replacement.security_facts().unwrap().identity,
        replacement_identity
    );
    // Reading a held inode is allowed; old name-bound capabilities must not
    // attest the replacement's identity or flush it as the old named object.
    assert_eq!(
        previous.security_facts().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        previous.sync_all().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    drop((previous, current, replacement));
    dir.remove_file(Path::new(name)).unwrap();
    let files: Vec<_> = (0..16)
        .map(|n| create(&dir, &format!("slot{n}"), FileRole::Data))
        .collect();
    assert_eq!(
        dir.options(FileRole::Data)
            .read(true)
            .open("slot0")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(files);
    assert!(dir.options(FileRole::Data).read(true).open("slot0").is_ok());
    for name in [
        "../escape",
        "stream:ads",
        "CON",
        "name.",
        "name ",
        "\\\\server\\share",
    ] {
        let bad_err = dir
            .options(FileRole::Data)
            .write(true)
            .create_new(true)
            .open(name)
            .err()
            .unwrap();
        assert!(
            matches!(
                bad_err.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::InvalidInput
            ),
            "unexpected error for {name:?}: {bad_err:?}"
        );
    }
    assert!(!root.0.parent().unwrap().join("escape").exists());
    assert_eq!(dir.security_facts().unwrap().identity, original);
    dir.create_directory(Path::new("occupied")).unwrap();
    let mut pending = create(&dir, "pending", FileRole::Data);
    pending.write_all(b"keep-on-error").unwrap();
    assert_eq!(
        dir.replace(&mut pending, Path::new("occupied"))
            .err()
            .unwrap()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(fs::read(root.0.join("pending")).unwrap(), b"keep-on-error");
    pending.sync_all().unwrap();
    drop(pending);
    let blocked = create(&dir, "blocked", FileRole::Lease);
    let mut attempted = create(&dir, "attempted", FileRole::Data);
    attempted.write_all(b"retain-after-flush").unwrap();
    let blocked_err = dir
        .replace(&mut attempted, Path::new("blocked"))
        .err()
        .unwrap();
    assert!(
        blocked_err.raw_os_error() == Some(32)
            || blocked_err.kind() == std::io::ErrorKind::PermissionDenied,
        "expected sharing violation or permission denied, got {blocked_err:?}"
    );
    assert_eq!(
        fs::read(root.0.join("attempted")).unwrap(),
        b"retain-after-flush"
    );
    assert_eq!(fs::read(root.0.join("blocked")).unwrap(), b"");
    assert_eq!(
        attempted.sync_all().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    drop(attempted);
    drop(blocked);
    let alias = Root::new();
    assert!(
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&alias.0)
            .arg(&root.0)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        PrivateDirectory::open(&alias.0).err().unwrap().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(dir.security_facts().unwrap().identity, original);
    fs::remove_dir(&alias.0).unwrap();
    let mut held = dir
        .options(FileRole::Data)
        .read(true)
        .open("slot0")
        .unwrap();
    drop(dir);
    assert_eq!(held.read(&mut [0]).unwrap(), 0);
    assert_eq!(held.security_facts().unwrap().links, 1);
}
fn set_acl(path: &Path, sddl: &str) {
    let sddl: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: owned nul-terminated inputs and a uniquely allocated descriptor.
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
            path.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        );
        LocalFree(descriptor);
        assert_ne!(result, 0);
    }
}
fn current_sid_text() -> String {
    crate::windows_security::Sid::current()
        .unwrap()
        .create(|attributes| {
            let mut owner = std::ptr::null_mut();
            let mut defaulted = 0;
            let mut text = std::ptr::null_mut();
            // SAFETY: the descriptor and SID are live throughout this callback;
            // the string is allocated by Windows and freed once after copying.
            unsafe {
                assert_ne!(
                    windows_sys::Win32::Security::GetSecurityDescriptorOwner(
                        attributes.lpSecurityDescriptor,
                        &mut owner,
                        &mut defaulted
                    ),
                    0
                );
                assert_ne!(
                    windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW(
                        owner, &mut text
                    ),
                    0
                );
                let length = (0..256).find(|&n| *text.add(n) == 0).unwrap();
                let result = String::from_utf16(std::slice::from_raw_parts(text, length)).unwrap();
                LocalFree(text.cast());
                Ok(result)
            }
        })
        .unwrap()
}
pub fn security() {
    let root = Root::new();
    let dir = directory(&root);
    let file = create(&dir, "secret", FileRole::Data);
    let facts = file.security_facts().unwrap();
    assert_eq!(facts.foreign_allow_mask, 0);
    assert_eq!(facts.all_deny_mask, 0);
    assert_ne!(facts.current_owner_allow_mask, 0);
    assert_eq!(facts.links, 1);
    let path = root.0.join("secret");
    set_acl(&path, "D:P(A;;FA;;;WD)");
    assert_eq!(
        file.security_facts().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        dir.options(FileRole::Data)
            .read(true)
            .open("secret")
            .err()
            .unwrap()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let mut replacement = create(&dir, "replacement", FileRole::Data);
    replacement.write_all(b"do-not-heal").unwrap();
    assert_eq!(
        dir.replace(&mut replacement, Path::new("secret"))
            .err()
            .unwrap()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    replacement.sync_all().unwrap();
    assert_eq!(
        file.security_facts().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        fs::read(root.0.join("replacement")).unwrap(),
        b"do-not-heal"
    );
    drop(replacement);
    // Restore with the same real current SID so cleanup does not depend on a foreign grant.
    crate::windows_security::Sid::current()
        .unwrap()
        .create(|attributes| {
            let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: descriptor belongs to this synchronous create callback.
            if unsafe {
                SetFileSecurityW(
                    path.as_ptr(),
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    attributes.lpSecurityDescriptor,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
        .unwrap();
    assert!(file.security_facts().is_ok());
    let sid = current_sid_text();
    set_acl(&path, &format!("D:P(A;;FA;;;{sid})(A;;FR;;;WD)"));
    let facts = file.security_facts().unwrap();
    assert_ne!(facts.foreign_allow_mask, 0);
    assert_eq!(facts.all_deny_mask, 0);
    set_acl(&path, &format!("D:P(A;IO;FA;;;{sid})(A;;FR;;;WD)"));
    let facts = file.security_facts().unwrap();
    assert_eq!(facts.current_owner_allow_mask, 0);
    // INHERIT_ONLY does not control the attached object (Microsoft ACE_HEADER).
    set_acl(&path, &format!("D:P(A;;FR;;;{sid})(A;IO;FA;;;{sid})"));
    let facts = file.security_facts().unwrap();
    assert_ne!(facts.current_owner_allow_mask, 0);
    assert_eq!(
        facts.current_owner_allow_mask & windows_sys::Win32::Storage::FileSystem::FILE_WRITE_DATA,
        0
    );
    set_acl(&path, &format!("D:P(D;;SD;;;WD)(A;;FA;;;{sid})"));
    let facts = file.security_facts().unwrap();
    assert_ne!(facts.all_deny_mask, 0);
    assert_eq!(facts.current_owner_deny_mask, 0);
    // Object-specific grants are a valid OS ACL but not an interpretable
    // ordinary-file capability; they must never silently become authority.
    set_acl(
        &path,
        &format!("D:P(OA;;FR;00000000-0000-0000-0000-000000000001;;WD)(A;;FA;;;{sid})"),
    );
    assert_eq!(
        file.security_facts().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    set_acl(&path, &format!("D:P(A;;FA;;;{sid})"));
}
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}
fn launch(root: &Root, mode: &str) -> Running {
    let mut child = Running(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "namespace_tests::private_namespace_child",
                "--nocapture",
            ])
            .env("O7_PRIVATE_CHILD", mode)
            .env("O7_PRIVATE_ROOT", &root.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if line.unwrap().ends_with("namespace-ready") {
                let _ = send.send(());
                break;
            }
        }
    });
    receive.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(child.0.try_wait().unwrap().is_none());
    child
}
pub fn process() {
    let root = Root::new();
    let dir = directory(&root);
    let lease = create(&dir, "lease", FileRole::Lease);
    no_inherit(&dir, &lease);
    lease.try_lock().unwrap();
    let mut child = launch(&root, "pause");
    drop(lease);
    let lease = dir
        .options(FileRole::Lease)
        .read(true)
        .write(true)
        .open("lease")
        .unwrap();
    lease.try_lock().unwrap();
    assert!(child.0.try_wait().unwrap().is_none());
    drop(lease);
    // Lock ownership alone does not prove Windows handle non-inheritance.
    // A leaked NoDELETE handle would still block these namespace operations.
    dir.remove_file(Path::new("lease")).unwrap();
    let rmdir_err = fs::remove_dir(&root.0).unwrap_err();
    assert!(
        matches!(rmdir_err.raw_os_error(), Some(5 | 32 | 145))
            || rmdir_err.kind() == std::io::ErrorKind::PermissionDenied,
        "expected held directory handle to block remove_dir, got {rmdir_err:?}"
    );
    drop(dir);
    fs::remove_dir(&root.0).unwrap();
    assert!(child.0.try_wait().unwrap().is_none());
    drop(child);
    let dir = directory(&root);
    let child = launch(&root, "publish");
    drop(child);
    drop(dir);
    let recovered = PrivateDirectory::open(&root.0).unwrap();
    let mut file = recovered
        .options(FileRole::Data)
        .read(true)
        .open("durable")
        .unwrap();
    let mut data = Vec::new();
    file.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"after-kill");
    assert_eq!(
        recovered
            .options(FileRole::Data)
            .write(true)
            .create_new(true)
            .open("durable")
            .err()
            .unwrap()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
}
pub fn child() {
    let Ok(mode) = std::env::var("O7_PRIVATE_CHILD") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("O7_PRIVATE_ROOT").unwrap());
    if mode == "publish" {
        let dir = PrivateDirectory::open(&root).unwrap();
        let mut stage = create(&dir, "pending", FileRole::Data);
        stage.write_all(b"after-kill").unwrap();
        dir.replace(&mut stage, Path::new("durable")).unwrap();
    }
    println!("namespace-ready");
    std::io::stdout().flush().unwrap();
    let mut byte = [0];
    std::io::stdin().read_exact(&mut byte).unwrap();
}

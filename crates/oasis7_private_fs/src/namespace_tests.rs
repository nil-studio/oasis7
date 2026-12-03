use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self(std::env::temp_dir().join(format!(
            "o7-namespace-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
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

#[test]
fn private_namespace_identity_publication_and_resource_bounds() {
    platform::namespace();
}
#[test]
fn private_namespace_security_facts_and_acl_damage_fail_closed() {
    platform::security();
}
#[test]
fn private_namespace_process_crash_restart_and_no_inheritance() {
    platform::process();
}
#[test]
fn private_namespace_child() {
    platform::child();
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    fn contract() {
        let root = Root::new();
        if crate::supported() {
            crate::create_directory(&root.0).unwrap();
            let path = root.0.join("file");
            let mut file = crate::file_options()
                .unwrap()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            std::io::Write::write_all(&mut file, b"preserved").unwrap();
            file.sync_all().unwrap();
            crate::sync(&path).unwrap();
            assert_eq!(fs::read(path).unwrap(), b"preserved");
        } else {
            assert!(matches!(
                crate::create_directory(&root.0),
                Err(crate::Error::Unsupported)
            ));
            assert!(!root.0.exists());
        }
    }
    pub fn namespace() {
        contract();
    }
    pub fn security() {
        contract();
    }
    pub fn process() {
        contract();
    }
    pub fn child() {}
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::windows::{FileRole, PrivateDirectory};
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
        assert!(PrivateDirectory::create(&root.0).is_err());
        let original = dir.security_facts().unwrap().identity;
        assert_eq!(original.len(), 24);
        let mut stage = create(&dir, "stage", FileRole::Data);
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
        assert!(dir.remove_file(Path::new("published")).is_err());
        assert!(dir.exists(Path::new("published")).unwrap());
        drop(blocker);
        dir.remove_file(Path::new("published")).unwrap();
        assert!(!dir.exists(Path::new("published")).unwrap());
        drop(stage);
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
            assert!(
                dir.options(FileRole::Data)
                    .write(true)
                    .create_new(true)
                    .open(name)
                    .is_err()
            );
        }
        assert!(!root.0.parent().unwrap().join("escape").exists());
        assert_eq!(dir.security_facts().unwrap().identity, original);
        dir.create_directory(Path::new("occupied")).unwrap();
        let mut pending = create(&dir, "pending", FileRole::Data);
        pending.write_all(b"keep-on-error").unwrap();
        assert!(dir.replace(&mut pending, Path::new("occupied")).is_err());
        assert_eq!(fs::read(root.0.join("pending")).unwrap(), b"keep-on-error");
        assert!(pending.sync_all().is_err());
        drop(pending);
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
        assert!(PrivateDirectory::open(&alias.0).is_err());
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
                    let result =
                        String::from_utf16(std::slice::from_raw_parts(text, length)).unwrap();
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
        assert!(file.security_facts().is_err());
        assert!(
            dir.options(FileRole::Data)
                .read(true)
                .open("secret")
                .is_err()
        );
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
            facts.current_owner_allow_mask
                & windows_sys::Win32::Storage::FileSystem::FILE_WRITE_DATA,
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
        assert!(file.security_facts().is_err());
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
        drop(child);
        drop(lease);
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
        assert!(
            recovered
                .options(FileRole::Data)
                .write(true)
                .create_new(true)
                .open("durable")
                .is_err()
        );
    }
    pub fn child() {
        let Ok(mode) = std::env::var("O7_PRIVATE_CHILD") else {
            return;
        };
        let root = PathBuf::from(std::env::var_os("O7_PRIVATE_ROOT").unwrap());
        let dir = PrivateDirectory::open(&root).unwrap();
        if mode == "publish" {
            let mut stage = create(&dir, "pending", FileRole::Data);
            stage.write_all(b"after-kill").unwrap();
            dir.replace(&mut stage, Path::new("durable")).unwrap();
        }
        println!("namespace-ready");
        std::io::stdout().flush().unwrap();
        let mut byte = [0];
        std::io::stdin().read_exact(&mut byte).unwrap();
    }
}

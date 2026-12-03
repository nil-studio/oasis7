#![cfg(test)]

use crate::namespace_tests::Root;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

pub fn namespace() {
    let root = Root::new();
    crate::create_directory(&root.0).unwrap();
    let path = root.0.join("original");
    let mut file = crate::file_options()
        .unwrap()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(b"preserved").unwrap();
    file.sync_all().unwrap();
    let alias = root.0.join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert_eq!(fs::read(&alias).unwrap(), b"preserved");
    crate::open_regular(&alias).unwrap();
    fs::rename(&path, root.0.join("published")).unwrap();
    crate::sync(&root.0).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"");
    assert_eq!(fs::read(root.0.join("published")).unwrap(), b"preserved");
}
pub fn security() {
    let root = Root::new();
    crate::create_directory(&root.0).unwrap();
    assert_eq!(
        fs::metadata(&root.0).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let path = root.0.join("secret");
    crate::file_options()
        .unwrap()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
    assert!(crate::exists(&path).unwrap());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
    assert!(matches!(
        crate::exists(&path),
        Err(crate::Error::Invalid(crate::Invalid::OwnerOrWriteMode))
    ));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&path, root.0.join("alias")).unwrap();
    assert!(crate::open_regular(&root.0.join("alias")).is_err());
}
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}
pub fn process() {
    let root = Root::new();
    crate::create_directory(&root.0).unwrap();
    let path = root.0.join("lease");
    let lease = crate::file_options()
        .unwrap()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    lease.try_lock().unwrap();
    let mut child = Running(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "namespace_tests::private_namespace_child",
                "--nocapture",
            ])
            .env("O7_UNIX_PRIVATE_CHILD", &root.0)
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
    drop(lease);
    crate::open_regular(&path).unwrap().try_lock().unwrap();
    drop(child);
    assert_eq!(fs::read(root.0.join("durable")).unwrap(), b"after-kill");
}
pub fn child() {
    let Some(root) = std::env::var_os("O7_UNIX_PRIVATE_CHILD") else {
        return;
    };
    let path = std::path::PathBuf::from(root).join("durable");
    let mut file = crate::file_options()
        .unwrap()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(b"after-kill").unwrap();
    file.sync_all().unwrap();
    println!("namespace-ready");
    std::io::stdout().flush().unwrap();
    std::io::stdin().read_exact(&mut [0]).unwrap();
}

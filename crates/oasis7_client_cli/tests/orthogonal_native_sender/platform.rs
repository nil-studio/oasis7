//! Platform fixture creation, never a substitute for production key loading.
use std::path::Path;

#[cfg(unix)]
pub fn create_root(path: &Path) {
    std::fs::create_dir(path).unwrap();
}
#[cfg(windows)]
pub fn create_root(path: &Path) {
    drop(oasis7_client_storage::private_storage::Directory::create(path).unwrap());
}
#[cfg(unix)]
pub fn write_key(path: &Path, bytes: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
#[cfg(windows)]
pub fn write_key(path: &Path, bytes: &[u8]) {
    use oasis7_client_storage::private_storage::{Directory, publish_immutable};
    let directory = Directory::open(path.parent().unwrap()).unwrap();
    assert!(
        publish_immutable(
            &directory,
            path.file_name().unwrap().to_str().unwrap(),
            bytes
        )
        .unwrap()
    );
}
#[cfg(unix)]
pub fn bad_permissions(path: &Path, mut rejected: impl FnMut()) {
    use std::os::unix::fs::PermissionsExt;
    for mode in [0o644, 0o660] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        rejected();
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
#[cfg(windows)]
pub fn bad_permissions(path: &Path, mut rejected: impl FnMut()) {
    let run = |args: &[&str]| {
        let mut command = std::process::Command::new("icacls");
        command.arg(path).args(args);
        assert!(super::bounded_output(command).status.success());
    };
    run(&["/grant", "*S-1-1-0:R"]);
    rejected();
    run(&["/remove:g", "*S-1-1-0"]);
}
#[cfg(unix)]
pub fn symlink(from: &Path, to: &Path) {
    std::os::unix::fs::symlink(from, to).unwrap();
}
#[cfg(windows)]
pub fn symlink(from: &Path, to: &Path) {
    std::os::windows::fs::symlink_file(from, to).unwrap();
}

//! Platform fixture creation, never a substitute for production key loading.
use std::path::Path;
use std::process::Command;
pub fn create_root(path: &Path) {
    drop(oasis7_client_storage::private_storage::open_root(path).unwrap());
}
pub fn write_key(path: &Path, bytes: &[u8]) {
    use oasis7_client_storage::private_storage::{open_root, publish_immutable};
    assert!(path.parent().unwrap().is_dir());
    let directory = open_root(path.parent().unwrap()).unwrap();
    assert!(
        publish_immutable(
            &directory,
            path.file_name().unwrap().to_str().unwrap(),
            bytes
        )
        .unwrap()
    );
}
fn run(mut command: Command) {
    command.stdin(std::process::Stdio::null());
    let output = super::bounded_output(command);
    assert!(output.status.success(), "{:?}", output);
}
pub fn bad_permissions(path: &Path, mut rejected: impl FnMut()) {
    if cfg!(windows) {
        let change = |args: &[&str]| {
            let mut command = Command::new("icacls");
            command.arg(path).args(args);
            run(command);
        };
        change(&["/grant", "*S-1-1-0:R"]);
        rejected();
        change(&["/remove:g", "*S-1-1-0"]);
    } else {
        let change = |mode: &str| {
            let mut command = Command::new("chmod");
            command.arg(mode).arg(path);
            run(command);
        };
        for mode in ["644", "660"] {
            change(mode);
            rejected();
        }
        change("600");
    }
}
pub fn symlink(from: &Path, to: &Path) {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cmd");
        command.args(["/C", "mklink"]).arg(to).arg(from);
        command
    } else {
        let mut command = Command::new("ln");
        command.arg("-s").arg(from).arg(to);
        command
    };
    command.stdin(std::process::Stdio::null());
    run(command);
}

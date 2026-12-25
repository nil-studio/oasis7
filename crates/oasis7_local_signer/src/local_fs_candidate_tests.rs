use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_SCRATCH: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let id = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "oasis7-local-signer-candidate-{}-{id}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create scratch directory");
        Self(fs::canonicalize(path).expect("canonical scratch path"))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn owner_uid(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").uid()
}

#[test]
fn protected_metadata_rejects_owner_write_nonexec_and_hardlink_drift() {
    assert!(protected_facts(0, 0o755, false, true, 1, true));
    for (uid, mode, regular, links) in [
        (501, 0o755, true, 1),
        (0, 0o775, true, 1),
        (0, 0o757, true, 1),
        (0, 0o644, true, 1),
        (0, 0o755, false, 1),
        (0, 0o755, true, 2),
    ] {
        assert!(!protected_facts(uid, mode, false, regular, links, true));
    }
    assert!(!protected_facts(501, 0o755, true, false, 1, false));
    assert!(!protected_facts(0, 0o777, true, false, 1, false));
}

#[test]
fn retained_directory_survives_ancestor_swap_without_redirecting_read_or_publish() {
    let scratch = Scratch::new();
    let ancestor = scratch.path().join("documents");
    let jobs = ancestor.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let root = Directory::open(&jobs, false).unwrap();
    let old = scratch.path().join("old-documents");
    fs::rename(&ancestor, &old).unwrap();
    fs::create_dir_all(&jobs).unwrap();
    let job = root.child("job-01", true).unwrap();
    job.write_new("request.json", b"original").unwrap();
    job.sync().unwrap();
    assert_eq!(job.read("request.json", 64).unwrap(), b"original");
    assert_eq!(
        fs::read(old.join("jobs/job-01/request.json")).unwrap(),
        b"original"
    );
    assert!(!jobs.join("job-01").exists());
}

#[test]
fn retained_job_descriptor_rejects_leaf_symlink_replacement() {
    let scratch = Scratch::new();
    let directory = Directory::open(scratch.path(), false).unwrap();
    let actual = scratch.path().join("actual");
    fs::create_dir(&actual).unwrap();
    std::os::unix::fs::symlink(actual, scratch.path().join("job-01")).unwrap();
    assert_local_fs_candidate_err(
        &directory.child("job-01", false),
        "directory.child(\"job-01\", false)",
    );
}

#[test]
fn identity_rejects_symlink_and_non_directory_paths() {
    let scratch = Scratch::new();
    let real = scratch.path().join("real");
    fs::create_dir(&real).unwrap();
    fs::create_dir(real.join("leaf")).unwrap();
    let alias = scratch.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    assert_local_fs_candidate_err(
        &directory_identity_inner(&alias, false),
        "directory_identity_inner(&alias, false)",
    );
    assert_local_fs_candidate_err(
        &directory_identity_inner(&alias.join("leaf"), false),
        "directory_identity_inner(&alias.join(\"leaf\"), false)",
    );
    let file = scratch.path().join("file");
    fs::write(&file, b"fixture").unwrap();
    assert_local_fs_candidate_err(
        &directory_identity_inner(&file, false),
        "directory_identity_inner(&file, false)",
    );
    assert_local_fs_candidate_err(&directory_identity(&real), "directory_identity(&real)"); // non-root fixture denied
}

#[cfg(target_os = "macos")]
#[test]
fn search_descriptor_rejects_extended_directory_acl() {
    let scratch = Scratch::new();
    let path = scratch.path().join("acl-directory");
    fs::create_dir(&path).unwrap();
    let fd = openat(
        File::open(scratch.path()).unwrap().as_fd(),
        "acl-directory",
        OFlag::from_bits_retain(libc::O_SEARCH) | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW,
        Mode::empty(),
    )
    .unwrap();
    let file = File::from(fd);
    reject_extended_acl(&file).unwrap();
    let user = std::process::Command::new("/usr/bin/id")
        .arg("-un")
        .output()
        .unwrap();
    assert!(user.status.success());
    let user = String::from_utf8(user.stdout).unwrap();
    assert!(
        std::process::Command::new("/bin/chmod")
            .args(["+a", &format!("user:{} allow list", user.trim())])
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
    assert_local_fs_candidate_err(&reject_extended_acl(&file), "reject_extended_acl(&file)");
}

#[cfg(target_os = "macos")]
#[test]
fn protected_system_worker_read_checks_real_darwin_acl_and_mode() {
    assert!(
        !read_protected(Path::new("/usr/bin/true"), 1024 * 1024, true)
            .unwrap()
            .is_empty()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn darwin_extended_acl_on_disposable_file_is_rejected() {
    let scratch = Scratch::new();
    let path = scratch.path().join("candidate.json");
    fs::write(&path, b"public fixture").unwrap();
    let file = File::open(&path).unwrap();
    reject_extended_acl(&file).unwrap();
    reject_path_extended_acl(&path).unwrap();
    let user = std::process::Command::new("/usr/bin/id")
        .arg("-un")
        .output()
        .unwrap();
    assert!(user.status.success());
    let user = String::from_utf8(user.stdout).unwrap();
    let status = std::process::Command::new("/bin/chmod")
        .args(["+a", &format!("user:{} allow write", user.trim())])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    assert_local_fs_candidate_err(&reject_extended_acl(&file), "reject_extended_acl(&file)");
    assert_local_fs_candidate_err(
        &reject_path_extended_acl(&path),
        "reject_path_extended_acl(&path)",
    );
}

#[test]
fn system_sudo_metadata_cannot_validate_alternate_executables() {
    assert_local_fs_candidate_err(
        &validate_system_sudo_metadata(Path::new("/bin/sh")),
        "validate_system_sudo_metadata(Path::new(\"/bin/sh\"))",
    );
    assert_local_fs_candidate_err(
        &validate_system_sudo_metadata(Path::new("/usr/bin/../bin/sudo")),
        "validate_system_sudo_metadata(Path::new(\"/usr/bin/../bin/sudo\"))",
    );
}

#[test]
fn candidate_open_rejects_symlink_components_and_oversized_files() {
    let scratch = Scratch::new();
    let actual_dir = scratch.path().join("actual");
    fs::create_dir(&actual_dir).expect("create candidate directory");
    let actual = actual_dir.join("candidate.json");
    fs::write(&actual, b"candidate").expect("write candidate");
    let uid = owner_uid(&actual);

    let parent_link = scratch.path().join("parent-link");
    std::os::unix::fs::symlink(&actual_dir, &parent_link).expect("create parent symlink");
    assert_local_fs_candidate_err(
        &read_candidate_bytes(&parent_link.join("candidate.json"), uid, 64),
        "read_candidate_bytes(&parent_link.join(\"candidate.json\"), uid, 64)",
    );

    let final_link = scratch.path().join("final-link");
    std::os::unix::fs::symlink(&actual, &final_link).expect("create final symlink");
    assert_local_fs_candidate_err(
        &read_candidate_bytes(&final_link, uid, 64),
        "read_candidate_bytes(&final_link, uid, 64)",
    );

    assert_local_fs_candidate_err(
        &read_candidate_bytes(&actual, uid, 4),
        "read_candidate_bytes(&actual, uid, 4)",
    );
}

#[test]
fn candidate_open_checks_owner_and_group_or_other_write_bits() {
    let scratch = Scratch::new();
    let path = scratch.path().join("candidate.json");
    fs::write(&path, b"candidate").expect("write candidate");
    let uid = owner_uid(&path);
    let other_uid = if uid == 0 { 1 } else { 0 };

    assert_local_fs_candidate_err(
        &read_candidate_bytes(&path, other_uid, 64),
        "read_candidate_bytes(&path, other_uid, 64)",
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o620)).expect("set group writable mode");
    assert_local_fs_candidate_err(
        &read_candidate_bytes(&path, uid, 64),
        "read_candidate_bytes(&path, uid, 64)",
    );
}

#[test]
fn candidate_bytes_are_read_from_the_validated_open_file_after_path_replacement() {
    let scratch = Scratch::new();
    let path = scratch.path().join("candidate.json");
    fs::write(&path, b"reviewed bytes").expect("write original candidate");
    let uid = owner_uid(&path);

    let opened = open_candidate_file(&path, uid, 64).expect("open candidate descriptor");
    let moved = scratch.path().join("opened-candidate.json");
    fs::rename(&path, &moved).expect("move opened candidate path");
    fs::write(&path, b"replacement bytes").expect("replace pathname");

    assert_eq!(
        read_open_candidate(opened, 64).expect("read validated descriptor"),
        b"reviewed bytes"
    );
}

#[test]
fn candidate_open_rejects_fifo_without_blocking() {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    let scratch = Scratch::new();
    let fifo = scratch.path().join("candidate.fifo");
    nix::unistd::mkfifo(&fifo, Mode::S_IRUSR | Mode::S_IWUSR).expect("create candidate fifo");
    let uid = owner_uid(scratch.path());
    let candidate = fifo.clone();
    let (started_tx, started_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        started_tx.send(()).expect("signal test start");
        result_tx
            .send(read_candidate_bytes(&candidate, uid, 64))
            .expect("send candidate result");
    });

    started_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("candidate worker starts");
    let result = result_rx.recv_timeout(Duration::from_secs(1));
    let returned_promptly = result.is_ok();
    let final_result = if let Ok(result) = result {
        result
    } else {
        // Release a regressed blocking open so the test can fail cleanly.
        let writer = OpenOptions::new()
            .write(true)
            .open(&fifo)
            .expect("release blocking fifo reader");
        drop(writer);
        result_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("candidate open returns after fifo release")
    };
    worker.join().expect("candidate worker completes");

    assert!(returned_promptly, "candidate FIFO open blocked");
    assert!(matches!(final_result, Err(SignerError::InvalidInput(_))));
}

fn assert_local_fs_candidate_err<T, E: std::fmt::Debug>(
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

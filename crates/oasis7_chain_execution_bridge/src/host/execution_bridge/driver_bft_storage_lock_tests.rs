use super::*;
use crate::node_operations::admission_tests::{InheritedDescriptors, isolate_fork_test};

#[test]
fn failed_carrier_validation_releases_claim_with_inherited_fd() {
    if isolate_fork_test() {
        return;
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let path =
        std::env::temp_dir().join(format!("oasis7-invalid-bft-lock-{}", hex::encode(random)));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let lock = BftLock::acquire(file, "busy").unwrap();
    let inherited = InheritedDescriptors::fork();
    fn validate(lock: BftLock, path: &Path) -> Result<(), String> {
        // Empty carrier is invalid once initialization is no longer allowed.
        verify_lock_carrier(&lock, path)
    }
    let result = validate(lock, &path);
    assert_bft_storage_lock_err(&result, "result");
    assert!(inherited.is_waiting());
    let reopened = lock_carrier(&path);
    let reopened_ok = reopened.is_ok();
    drop(inherited);
    assert!(reopened_ok);
    assert_bft_storage_lock_err(&lock_carrier(&path), "lock_carrier(&path)");
    drop(reopened);
    drop(lock_carrier(&path).unwrap());
    fs::remove_file(&path).unwrap();
}

#[test]
fn foreign_owner_claim_refuses_carrier_access() {
    let mut lock = BftLock::test_placeholder();
    // No process has this PID. Exercise rejection without allocating after fork.
    lock.owner_pid = -1;
    assert_bft_storage_lock_err(&lock.ensure_owner(), "lock.ensure_owner()");
    assert_bft_storage_lock_err(&lock.file_metadata(), "lock.file_metadata()");
    assert_bft_storage_lock_err(
        &lock_carrier_identity(&lock),
        "lock_carrier_identity(&lock)",
    );
    assert_bft_storage_lock_err(
        &verify_lock_carrier(&lock, Path::new("unused-carrier")),
        "verify_lock_carrier(&lock, Path::new(\"unused-carrier\"))",
    );
}

#[test]
fn forked_child_cannot_release_parent_claim() {
    if isolate_fork_test() {
        return;
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let path = std::env::temp_dir().join(format!("oasis7-owner-bft-lock-{}", hex::encode(random)));
    let lock = lock_carrier(&path).unwrap();
    // SAFETY: child runs only getpid/flock/_exit, no allocation or Rust drop.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        let inherited_owner = lock.is_owner();
        lock.release_if_owner();
        unsafe { libc::_exit(if inherited_owner { 1 } else { 0 }) };
    }
    let mut status = 0;
    assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
    assert_eq!(status, 0);
    assert_bft_storage_lock_err(&lock_carrier(&path), "lock_carrier(&path)");
    drop(lock);
    drop(lock_carrier(&path).unwrap());
    fs::remove_file(&path).unwrap();
}

fn assert_bft_storage_lock_err<T, E: std::fmt::Debug>(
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

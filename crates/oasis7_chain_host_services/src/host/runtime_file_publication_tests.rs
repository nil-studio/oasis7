use super::*;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};
struct Root(std::path::PathBuf);
impl Root {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "oasis7-host-publication-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn production_publication_orders_barriers_and_replaces_complete_bytes() {
    let root = Root::new();
    let file = root.0.join("created/nested/state.json");
    let observed = Rc::new(RefCell::new(Vec::new()));
    let capture = observed.clone();
    with_observer(
        move |step, path| {
            capture.borrow_mut().push(step);
            if step == PublicationStep::Renamed {
                assert_eq!(fs::read(path)?, b"first");
            }
            Ok(())
        },
        || write(&file, b"first"),
    )
    .unwrap();
    assert_eq!(
        *observed.borrow(),
        [
            PublicationStep::Written,
            PublicationStep::FileSynced,
            PublicationStep::Renamed,
            PublicationStep::NamespaceConfirmed
        ]
    );
    write(&file, b"second complete bytes").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"second complete bytes");
    assert!(!file.with_extension("json.tmp").exists());
}
#[test]
fn interruption_before_rename_keeps_original_and_never_reports_success() {
    for step in [PublicationStep::Written, PublicationStep::FileSynced] {
        let root = Root::new();
        let file = root.0.join("state.json");
        write(&file, b"original").unwrap();
        let error = with_observer(
            move |actual, _| {
                if actual == step {
                    Err(io::Error::other("injected publication interruption"))
                } else {
                    Ok(())
                }
            },
            || write(&file, b"replacement"),
        )
        .unwrap_err();
        assert!(error.contains("injected publication interruption"));
        assert_eq!(fs::read(&file).unwrap(), b"original");
        assert_eq!(
            fs::read(file.with_extension("json.tmp")).unwrap(),
            b"replacement"
        );
    }
}
#[test]
fn interruption_after_rename_preserves_visible_result_without_rollback_or_retry() {
    let root = Root::new();
    let file = root.0.join("state.json");
    write(&file, b"original").unwrap();
    let calls = Rc::new(RefCell::new(0));
    let capture = calls.clone();
    let result = with_observer(
        move |step, _| {
            if step == PublicationStep::Renamed {
                *capture.borrow_mut() += 1;
                return Err(io::Error::other("namespace completion unknown"));
            }
            Ok(())
        },
        || write(&file, b"replacement"),
    );
    assert!(result.unwrap_err().contains("namespace completion unknown"));
    assert_eq!(*calls.borrow(), 1);
    assert_eq!(fs::read(&file).unwrap(), b"replacement");
}
#[test]
fn real_rename_failure_preserves_destination_and_unsuccessful_temporary() {
    let root = Root::new();
    let target = root.0.join("state.json");
    fs::create_dir(&target).unwrap();
    assert!(write(&target, b"cannot replace directory").is_err());
    assert!(target.is_dir());
    assert_eq!(
        fs::read(target.with_extension("json.tmp")).unwrap(),
        b"cannot replace directory"
    );
}

#[cfg(unix)]
#[test]
fn actual_file_sync_failure_keeps_original_namespace_and_returns_error() {
    let root = Root::new();
    let target = root.0.join("state.json");
    write(&target, b"original").unwrap();
    let temporary = target.with_extension("json.tmp");
    // A real local device accepts write_all but rejects fsync. This exercises
    // the actual syscall failure, not an observer-injected synthetic error.
    std::os::unix::fs::symlink("/dev/null", &temporary).unwrap();
    let observed = Rc::new(RefCell::new(Vec::new()));
    let capture = observed.clone();
    let result = with_observer(
        move |step, _| {
            capture.borrow_mut().push(step);
            Ok(())
        },
        || write(&target, b"replacement"),
    );
    assert!(result.is_err());
    assert_eq!(*observed.borrow(), [PublicationStep::Written]);
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert!(
        fs::symlink_metadata(&temporary)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

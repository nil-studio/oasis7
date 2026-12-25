use super::*;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Barrier},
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

fn list_temp_entries(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect()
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
    assert!(list_temp_entries(file.parent().unwrap()).is_empty());
}

#[test]
fn interruption_before_rename_keeps_original_cleans_temp_and_never_reports_success() {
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
        assert!(
            list_temp_entries(&root.0).is_empty(),
            "failed publication must clean up temporary file at {step:?}"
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
fn real_rename_failure_preserves_destination_and_cleans_up_temporary() {
    let root = Root::new();
    let target = root.0.join("state.json");
    fs::create_dir(&target).unwrap();
    let err = write(&target, b"cannot replace directory")
        .expect_err("directory target must reject rename");
    assert!(err.contains("publish state file"));
    assert!(target.is_dir());
    assert!(list_temp_entries(&root.0).is_empty());
}

#[test]
fn shared_stem_and_concurrent_publications_do_not_collide_or_leak_temporaries() {
    let root = Root::new();
    let json_path = root.0.join("state.json");
    let cbor_path = root.0.join("state.cbor");
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for worker in 0..4_usize {
        let target = if worker % 2 == 0 {
            json_path.clone()
        } else {
            cbor_path.clone()
        };
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for round in 0..10_usize {
                let body = format!("worker-{worker}-round-{round}-{}", "z".repeat(48));
                write(&target, body.as_bytes()).expect("concurrent write must succeed");
            }
        }));
    }
    for handle in handles {
        handle.join().expect("publication worker must not panic");
    }
    assert!(
        fs::read_to_string(&json_path)
            .unwrap()
            .starts_with("worker-")
    );
    assert!(
        fs::read_to_string(&cbor_path)
            .unwrap()
            .starts_with("worker-")
    );
    assert!(list_temp_entries(&root.0).is_empty());
}

#[cfg(unix)]
#[test]
fn actual_file_sync_failure_keeps_original_namespace_and_returns_error() {
    let root = Root::new();
    let target = root.0.join("state.json");
    write(&target, b"original").unwrap();
    let temporary = root.0.join("dev-null-stage.tmp");
    // A real local device accepts write_all but rejects fsync. This exercises
    // the actual syscall failure in publish_staged_file, not a synthetic error.
    std::os::unix::fs::symlink("/dev/null", &temporary).unwrap();
    let dev_null_file = OpenOptions::new().write(true).open(&temporary).unwrap();
    let observed = Rc::new(RefCell::new(Vec::new()));
    let capture = observed.clone();
    let err = publish_staged_file(
        &target,
        &root.0,
        &temporary,
        dev_null_file,
        b"replacement",
        false,
        move |step, _| {
            capture.borrow_mut().push(step);
            Ok(())
        },
    )
    .expect_err("fsync against /dev/null must fail");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(*observed.borrow(), [PublicationStep::Written]);
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert!(
        fs::symlink_metadata(&temporary)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

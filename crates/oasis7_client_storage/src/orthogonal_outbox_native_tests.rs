use super::*;
use crate::test_children::Children;
use crate::{operation_store::OperationStore, private_storage};
use std::{process::Stdio, time::Duration};
fn root() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    std::env::temp_dir().canonicalize().unwrap().join(format!(
        "o7-outbox-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}
fn record_path(root: &std::path::Path) -> std::path::PathBuf {
    let records: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|v| v.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("outbox-")
                && p.extension().is_none()
        })
        .collect();
    assert_eq!(records.len(), 1);
    records[0].clone()
}
#[test]
fn native_restart_and_per_original_proofs_preserve_unproven_forty_one() {
    let root = root();
    let store = OperationStore::open(&root, [1; 32]).unwrap();
    let native = store.create_outbox(part(), &resume(0, 39, &[])).unwrap();
    let originals: Vec<_> = (40..=42).map(|seq| raw(0, seq, 0)).collect();
    for original in &originals {
        assert_eq!(
            native
                .enqueue(&authority(0), &cert(0), original)
                .unwrap()
                .original(),
            original
        );
    }
    assert_eq!(
        native
            .enqueue(&authority(0), &cert(0), &originals[0])
            .unwrap()
            .original(),
        originals[0]
    );
    native
        .remember_certificate(&authority(0), &cert(0))
        .unwrap();
    native.set_cursor(Some("projection:17".into())).unwrap();
    let restored = store.open_outbox(part()).unwrap();
    assert_eq!(restored.cursor().unwrap().as_deref(), Some("projection:17"));
    assert_eq!(restored.last_service_tick().unwrap(), 39);
    assert_eq!(restored.certificate().unwrap(), Some(cert(0)));
    assert_eq!(restored.next_sequence(0).unwrap(), Some(43));
    assert_eq!(restored.pending().unwrap().len(), 3);
    assert_eq!(
        restored
            .reconcile(&resume(
                0,
                42,
                &[originals[0].clone(), originals[2].clone()]
            ))
            .unwrap(),
        2
    );
    assert_eq!(restored.pending().unwrap()[0].original(), originals[1]);
    assert_eq!(restored.reconcile(&resume(1, 0, &[])).unwrap(), 0);
    assert_eq!(restored.pending().unwrap()[0].epoch(), 0);
    assert_eq!(
        restored
            .reconcile(&resume(0, 42, &[originals[1].clone()]))
            .unwrap(),
        1
    );
    let mut foreign = part();
    foreign.world.genesis_digest.push('x');
    let before = std::fs::read(record_path(&root)).unwrap();
    assert!(matches!(
        store.open_outbox(foreign),
        Err(OutboxError::RecoveryRequired)
    ));
    assert_eq!(std::fs::read(record_path(&root)).unwrap(), before);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn new_epoch_enqueue_waits_for_exact_older_original_proof_after_sealed_reopen() {
    let root = root();
    let store = OperationStore::open(&root, [1; 32]).unwrap();
    let native = store.create_outbox(part(), &resume(0, 39, &[])).unwrap();
    let old = raw(0, 40, 0);
    let old_cert = cert(0);
    native.enqueue(&authority(0), &old_cert, &old).unwrap();
    native.reconcile(&resume(1, 0, &[])).unwrap();
    assert_eq!(native.reconcile(&bare_resume_at(0, 42, 100)).unwrap(), 0);
    let path = record_path(&root);
    let ciphertext = std::fs::read(&path).unwrap();
    drop(native);
    drop(store);

    let store = OperationStore::open_existing(&root, [1; 32]).unwrap();
    let native = store.open_outbox(part()).unwrap();
    let current = raw(1, 1, 0);
    let current_cert = cert(1);
    assert_eq!(native.next_sequence(1).unwrap(), Some(1));
    assert!(matches!(
        native.enqueue(&authority(1), &current_cert, &current),
        Err(OutboxError::RecoveryRequired)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), ciphertext);
    assert_eq!(native.next_sequence(1).unwrap(), Some(1));
    let saved = native.pending().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].original(), old);
    assert_eq!(saved[0].certificate(), old_cert);
    assert_eq!(native.reconcile(&resume(0, 42, &[old])).unwrap(), 1);
    let current_packet = native
        .enqueue(&authority(1), &current_cert, &current)
        .unwrap();
    assert_eq!(current_packet.original(), current);
    assert_eq!(native.next_sequence(1).unwrap(), Some(2));
    drop(native);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_continue_status_reads_one_authenticated_version_without_rewriting() {
    let root = root();
    let key = [1; 32];
    let old = [raw(0, 40, 0), raw(0, 41, 0)];
    {
        let store = OperationStore::open(&root, key).unwrap();
        let outbox = store.create_outbox(part(), &resume(0, 39, &[])).unwrap();
        for original in &old {
            outbox.enqueue(&authority(0), &cert(0), original).unwrap();
        }
        outbox.reconcile(&resume(1, 0, &[])).unwrap();
    }
    let observer_store = OperationStore::open_existing(&root, key).unwrap();
    let writer_store = OperationStore::open_existing(&root, key).unwrap();
    let observer = observer_store.open_outbox(part()).unwrap();
    let writer = writer_store.open_outbox(part()).unwrap();
    let path = record_path(&root);
    assert_eq!(
        observer.continuation_status(1).unwrap(),
        NativeContinueStatus {
            retained: 2,
            old_epoch_requires_proof: vec![0],
            next_sequence: Some(1),
            server_tick: 100,
        }
    );

    // Force the former report's separate reads across two real commits.
    let old_blockers: std::collections::BTreeSet<_> = observer
        .pending()
        .unwrap()
        .iter()
        .map(DurablePacket::epoch)
        .filter(|&epoch| epoch != 1)
        .collect();
    assert_eq!(writer.reconcile(&resume(0, 41, &old)).unwrap(), 2);
    let old_retained = observer.pending().unwrap().len();
    let before_append = NativeContinueStatus {
        retained: 0,
        old_epoch_requires_proof: vec![],
        next_sequence: Some(1),
        server_tick: 100,
    };
    let ciphertext = std::fs::read(&path).unwrap();
    assert_eq!(observer.continuation_status(1).unwrap(), before_append);
    assert_eq!(observer.continuation_status(1).unwrap(), before_append);
    assert_eq!(std::fs::read(&path).unwrap(), ciphertext);

    let current_cert = cert(1);
    writer
        .enqueue(
            &authority_for(&current_cert, 101),
            &current_cert,
            &raw(1, 1, 0),
        )
        .unwrap();
    assert_eq!(
        (
            old_blockers,
            old_retained,
            observer.next_sequence(1).unwrap(),
            observer.last_service_tick().unwrap()
        ),
        ([0].into(), 0, Some(2), 101),
    );
    let after_append = NativeContinueStatus {
        retained: 1,
        old_epoch_requires_proof: vec![],
        next_sequence: Some(2),
        server_tick: 101,
    };
    let ciphertext = std::fs::read(&path).unwrap();
    assert_eq!(observer.continuation_status(1).unwrap(), after_append);
    assert_eq!(observer.continuation_status(1).unwrap(), after_append);
    assert_eq!(std::fs::read(&path).unwrap(), ciphertext);
    assert_eq!(
        observer.continuation_status(0),
        Err(OutboxError::RecoveryRequired)
    );

    drop(observer);
    drop(writer);
    drop(observer_store);
    drop(writer_store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn bounded_portable_state_commits_a_complete_ciphertext_and_never_self_assigns_an_epoch() {
    let mut state = OutboxState::initialize(part(), &resume(0, 0, &[])).unwrap();
    for seq in 1..=64 {
        let original = raw(0, seq, 4096);
        assert_eq!(original.len(), 4096);
        state.enqueue(&authority(0), &cert(0), &original).unwrap();
    }
    assert_eq!(
        state.enqueue(&authority(0), &cert(0), &raw(0, 65, 0)),
        Err(OutboxError::Backpressure)
    );
    assert!(matches!(
        state.enqueue(&authority(1), &cert(1), &raw(1, 1, 0)),
        Err(OutboxError::Backpressure | OutboxError::RecoveryRequired)
    ));
    state.reconcile(&resume(1, 0, &[])).unwrap();
    assert_eq!(state.pending().len(), 64);
    assert_eq!(
        state.enqueue(&authority(1), &cert(1), &raw(1, 1, 0)),
        Err(OutboxError::Backpressure)
    );
    let encoded = state.encode().unwrap();
    assert!(encoded.len() + 48 < 1 << 20);
    assert!(OutboxState::decode(&part(), &encoded).is_ok());
    let root = root();
    let store = OperationStore::open(&root, [1; 32]).unwrap();
    let native = store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
    native
        .transact(|target| {
            *target = state.clone();
            Ok(())
        })
        .unwrap();
    assert!(std::fs::metadata(record_path(&root)).unwrap().len() < 1 << 20);
    assert_eq!(
        store.open_outbox(part()).unwrap().pending().unwrap().len(),
        64
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn concurrent_signed_conflicts_emit_only_the_atomic_winner() {
    let root = root();
    let store = OperationStore::open(&root, [1; 32]).unwrap();
    let native = store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
    let first = raw(0, 1, 0);
    let second = raw(0, 1, 512);
    let view = authority(0);
    let certificate = cert(0);
    std::thread::scope(|s| {
        let a = s.spawn(|| native.enqueue(&view, &certificate, &first));
        let b = s.spawn(|| native.enqueue(&view, &certificate, &second));
        assert_eq!(
            usize::from(a.join().unwrap().is_ok()) + usize::from(b.join().unwrap().is_ok()),
            1
        );
    });
    assert_eq!(
        store.open_outbox(part()).unwrap().pending().unwrap().len(),
        1
    );
    let mut bad = first.clone();
    bad[0] ^= 1;
    assert!(matches!(
        native.enqueue(&view, &certificate, &bad),
        Err(OutboxError::Invalid)
    ));
    assert!(matches!(
        native.enqueue(&view, &certificate, &vec![0; 4097]),
        Err(OutboxError::Invalid)
    ));
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn missing_corrupt_and_unknown_write_results_do_not_return_packets_or_recreate_files() {
    for mode in 0..3 {
        let root = root();
        let store = OperationStore::open(&root, [1; 32]).unwrap();
        let native = store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
        let path = record_path(&root);
        if mode == 0 {
            std::fs::remove_file(&path).unwrap();
        } else if mode == 1 {
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[40] ^= 1;
            std::fs::write(&path, bytes).unwrap();
        } else {
            let result = native.transact(|state| {
                let candidate = state.insert(&authority(0), &cert(0), &raw(0, 1, 0))?;
                std::fs::rename(&path, root.join("saved")).unwrap();
                std::fs::create_dir(&path).unwrap();
                Ok(candidate)
            });
            assert!(matches!(result, Err(OutboxError::Storage(_))));
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(root.join("saved"), &path).unwrap();
            assert!(matches!(
                native.pending(),
                Err(OutboxError::RecoveryRequired)
            ));
            assert!(store.open_outbox(part()).is_ok());
        }
        if mode < 2 {
            assert!(matches!(
                store.open_outbox(part()),
                Err(OutboxError::RecoveryRequired | OutboxError::Storage(_))
            ));
            assert!(matches!(
                store.create_outbox(part(), &resume(0, 0, &[])),
                Err(OutboxError::RecoveryRequired | OutboxError::Storage(_))
            ));
        }
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn processes_share_the_same_sequence_lock() {
    const CHILD: &str = "O7_OUTBOX_NATIVE_CHILD_ROOT";
    if let Some(path) = std::env::var_os(CHILD) {
        let store = OperationStore::open_existing(std::path::Path::new(&path), [1; 32]).unwrap();
        let native = store.open_outbox(part()).unwrap();
        let size = std::env::var("O7_OUTBOX_NATIVE_CHILD_SIZE")
            .unwrap()
            .parse()
            .unwrap();
        std::process::exit(
            if native
                .enqueue(&authority(0), &cert(0), &raw(0, 1, size))
                .is_ok()
            {
                0
            } else {
                3
            },
        );
    }
    let root = root();
    let store = OperationStore::open(&root, [1; 32]).unwrap();
    store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
    let mut children = Children(Vec::new());
    for size in [0, 512] {
        children.0.push(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "operation_store::orthogonal_outbox::tests::native::processes_share_the_same_sequence_lock"])
            .env(CHILD, &root).env("O7_OUTBOX_NATIVE_CHILD_SIZE", size.to_string())
            .stdout(Stdio::null()).stderr(Stdio::inherit())
            .spawn().unwrap());
    }
    let mut statuses = children.results();
    statuses.sort_unstable();
    assert_eq!(statuses, [0, 3]);
    assert_eq!(
        store.open_outbox(part()).unwrap().pending().unwrap().len(),
        1
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn killed_transaction_reopens_only_originals_that_reached_durable_storage() {
    const CHILD: &str = "O7_OUTBOX_CRASH_CHILD_ROOT";
    if let Some(root) = std::env::var_os(CHILD) {
        let store = OperationStore::open_existing(std::path::Path::new(&root), [1; 32]).unwrap();
        let native = store.open_outbox(part()).unwrap();
        let pause = || {
            use std::io::Write;
            println!("outbox-transaction-ready");
            std::io::stdout().flush().unwrap();
            std::io::Read::read_exact(&mut std::io::stdin(), &mut [0]).unwrap();
        };
        if std::env::var("O7_OUTBOX_CRASH_PHASE").unwrap() == "before" {
            native
                .transact(|state| {
                    let candidate = state.insert(&authority(0), &cert(0), &raw(0, 2, 0))?;
                    pause();
                    Ok(candidate)
                })
                .unwrap();
        } else {
            native
                .enqueue(&authority(0), &cert(0), &raw(0, 2, 0))
                .unwrap();
            pause();
        }
        panic!("crash child was allowed to complete");
    }
    for phase in ["before", "after"] {
        let root = root();
        let store = OperationStore::open(&root, [1; 32]).unwrap();
        let native = store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
        let first = raw(0, 1, 0);
        native.enqueue(&authority(0), &cert(0), &first).unwrap();
        let mut children = Children(Vec::new());
        children.0.push(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "operation_store::orthogonal_outbox::tests::native::killed_transaction_reopens_only_originals_that_reached_durable_storage", "--nocapture"])
            .env(CHILD, &root).env("O7_OUTBOX_CRASH_PHASE", phase)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .spawn().unwrap());
        let stdout = children.0[0].stdout.take().unwrap();
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                if line.unwrap().ends_with("outbox-transaction-ready") {
                    send.send(()).unwrap();
                    break;
                }
            }
        });
        receive.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(children.0[0].try_wait().unwrap().is_none());
        children.0[0].kill().unwrap();
        assert_ne!(children.results(), [0]);
        let recovered = store.open_outbox(part()).unwrap();
        let pending = recovered.pending().unwrap();
        assert_eq!(pending.len(), if phase == "before" { 1 } else { 2 });
        assert_eq!(pending[0].original(), first);
        if phase == "after" {
            assert_eq!(pending[1].original(), raw(0, 2, 0));
        }
        assert_eq!(
            recovered.next_sequence(0).unwrap(),
            Some(pending.len() as u64 + 1)
        );
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn missing_lock_and_linked_records_are_never_adopted() {
    use private_storage::symlink;
    for mode in 0..3 {
        let root = root();
        let store = OperationStore::open(&root, [1; 32]).unwrap();
        let native = store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
        let path = record_path(&root);
        if mode == 0 {
            std::fs::remove_file(path.with_extension("lock")).unwrap();
        } else if mode == 1 {
            std::fs::rename(&path, root.join("saved")).unwrap();
            symlink(root.join("saved"), &path).unwrap();
        } else {
            std::fs::hard_link(&path, root.join("saved")).unwrap();
        }
        assert!(matches!(
            native.pending(),
            Err(OutboxError::RecoveryRequired | OutboxError::Storage(_))
        ));
        assert!(matches!(
            store.open_outbox(part()),
            Err(OutboxError::RecoveryRequired | OutboxError::Storage(_))
        ));
        assert!(matches!(
            store.create_outbox(part(), &resume(0, 0, &[])),
            Err(OutboxError::RecoveryRequired | OutboxError::Storage(_))
        ));
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn duplicate_original_persists_the_latest_verified_tick_before_new_admission() {
    let root = root();
    let store = OperationStore::open(&root, [1; 32]).unwrap();
    let native = store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
    let original = raw(0, 1, 0);
    native.enqueue(&authority(0), &cert(0), &original).unwrap();
    let packet = native
        .enqueue(&authority_for(&cert(0), 100), &cert(0), &original)
        .unwrap();
    assert_eq!(packet.original(), original);
    let reopened = store.open_outbox(part()).unwrap();
    let tick = reopened.last_service_tick().unwrap();
    let stale = reopened
        .enqueue(&authority_for(&cert(0), 80), &cert(0), &raw(0, 2, 0))
        .is_ok();
    assert_eq!(
        (tick, stale, reopened.pending().unwrap().len()),
        (100, false, 1)
    );
    reopened
        .enqueue(&authority_for(&cert(0), 100), &cert(0), &raw(0, 2, 0))
        .unwrap();
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn denied_record_replacement_poison_preserves_original_bytes_until_reopen() {
    let root = root();
    let store = OperationStore::open(&root, [1; 32]).unwrap();
    let native = store.create_outbox(part(), &resume(0, 0, &[])).unwrap();
    let first = raw(0, 1, 0);
    native.enqueue(&authority(0), &cert(0), &first).unwrap();
    let path = record_path(&root);
    let before = std::fs::read(&path).unwrap();
    let second = raw(0, 2, 0);
    let mut blocker = None;
    assert!(matches!(
        native.transact(|state| {
            let candidate = state.insert(&authority(0), &cert(0), &second)?;
            blocker = Some(private_storage::RecordBlocker::new(&root, &path));
            Ok(candidate)
        }),
        Err(OutboxError::Storage(_))
    ));
    assert_eq!(blocker.as_ref().unwrap().original(), before);
    assert!(matches!(
        native.pending(),
        Err(OutboxError::RecoveryRequired)
    ));
    drop(blocker);
    assert!(matches!(
        native.pending(),
        Err(OutboxError::RecoveryRequired)
    ));
    let reopened = store.open_outbox(part()).unwrap();
    assert_eq!(reopened.pending().unwrap()[0].original(), first);
    assert_eq!(reopened.next_sequence(0).unwrap(), Some(2));
    assert_eq!(
        reopened
            .enqueue(&authority(0), &cert(0), &second)
            .unwrap()
            .original(),
        second
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

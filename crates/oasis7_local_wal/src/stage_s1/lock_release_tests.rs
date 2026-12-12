use super::super::command_wal::{CommandWal, WalFrame};
use super::*;
use std::os::fd::FromRawFd;

struct PausedFork(libc::pid_t, File);
impl PausedFork {
    fn new() -> Self {
        // The child deliberately retains fork-copied descriptors before exec.
        // It only calls async-signal-safe syscalls, never Rust allocation/Drop.
        unsafe {
            let mut pipe = [0; 2];
            assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
            for fd in pipe {
                assert_eq!(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC), 0);
            }
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                libc::close(pipe[1]);
                let mut byte = 0_u8;
                while libc::read(pipe[0], (&mut byte as *mut u8).cast(), 1) < 0 {}
                libc::_exit(0);
            }
            libc::close(pipe[0]);
            Self(pid, File::from_raw_fd(pipe[1]))
        }
    }
    fn assert_alive(&self) {
        // WNOHANG observes this exact child without releasing the pipe gate.
        assert_eq!(
            unsafe { libc::waitpid(self.0, std::ptr::null_mut(), libc::WNOHANG) },
            0
        );
    }
}
impl Drop for PausedFork {
    fn drop(&mut self) {
        use std::io::Write;
        let _ = self.1.write_all(&[1]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let result = unsafe { libc::waitpid(self.0, std::ptr::null_mut(), libc::WNOHANG) };
            if result == self.0
                || (result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted)
            {
                return;
            }
            if std::time::Instant::now() >= deadline {
                // Only our unreaped child can have this PID; terminate and reap.
                unsafe {
                    libc::kill(self.0, libc::SIGKILL);
                    while libc::waitpid(self.0, std::ptr::null_mut(), 0) < 0
                        && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                    {
                    }
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}
fn root() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "o7-lock-release-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    path
}
fn frame(tick: u64) -> WalFrame {
    WalFrame {
        epoch: 1,
        tick,
        payload: vec![42],
    }
}
#[test]
fn epoch_transaction_releases_its_locks_while_a_fork_copy_is_alive() {
    let path = root();
    let epoch = EpochFencedSequencer::acquire(&path.join("LEASE"), [1; 16], 0, 100).unwrap();
    let mut wal = CommandWal::create(&path, 1, 0).unwrap();
    let mut child = None;
    epoch
        .commit_with_sync(&mut wal, &frame(1), 1, |file| {
            child = Some(PausedFork::new());
            file.sync_data()
        })
        .unwrap();
    child.as_ref().unwrap().assert_alive();
    epoch
        .commit(&mut wal, &frame(2), 2)
        .expect("parent must release its original LOCK, not only close one descriptor");
    child.as_ref().unwrap().assert_alive();
    drop(child.take());
    let rejected: io::Result<()> = epoch.with_wal_write(3, |_| {
        child = Some(PausedFork::new());
        Err(io::Error::other("intentional prewrite refusal"))
    });
    assert!(rejected.is_err());
    child.as_ref().unwrap().assert_alive();
    epoch.commit(&mut wal, &frame(3), 3).unwrap();
    drop(child.take());
    super::super::owned_lock::fail_next_release();
    let unknown = epoch
        .commit_with_sync(&mut wal, &frame(4), 4, |file| {
            child = Some(PausedFork::new());
            file.sync_data()
        })
        .unwrap_err();
    assert!(super::super::owned_lock::release_unknown(&unknown));
    child.as_ref().unwrap().assert_alive();
    assert!(
        wal.commit(&frame(5))
            .unwrap_err()
            .to_string()
            .contains("requires recovery")
    );
    let mut ticks = Vec::new();
    super::super::command_wal::recover_segment(
        &path.join("wal_00000000000000000001.seg"),
        true,
        4,
        0,
        |f| {
            ticks.push(f.tick);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(ticks, [1, 2, 3, 4]); // The error did not erase the already-synced frame.
    EpochFencedSequencer::acquire(&path.join("LEASE"), [1; 16], 101, 200).unwrap();
    drop(child);
    std::fs::remove_dir_all(path).unwrap();
}
#[test]
fn local_owner_drop_releases_its_lock_while_a_fork_copy_is_alive() {
    let path = root();
    let owner = LocalFlockSequencer::acquire(&path).unwrap();
    let child = PausedFork::new();
    child.assert_alive();
    drop(owner);
    let next = LocalFlockSequencer::acquire(&path).expect("close is not unlock across fork copies");
    child.assert_alive();
    drop(next);
    drop(child);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn anchored_release_uncertainty_preserves_the_synced_tick_and_requires_recovery() {
    use super::super::anchored_writer::{AnchoredWriter, WalFence, WalScope};
    let path = root();
    let scope = WalScope::new("world", "genesis").unwrap();
    let epoch = EpochFencedSequencer::acquire(&path.join("LEASE"), scope.wire, 0, 100).unwrap();
    let mut writer = AnchoredWriter::create_genesis(
        &path.join("wal"),
        scope,
        [0; 32],
        WalFence::Fenced(&epoch, 1),
    )
    .unwrap();
    super::super::owned_lock::fail_next_release();
    let mut child = None;
    let unknown = writer
        .commit_with_io(
            &frame(1),
            [1; 32],
            WalFence::Fenced(&epoch, 1),
            |file| {
                child = Some(PausedFork::new());
                file.sync_data()
            },
            &mut |_| Ok(()),
        )
        .unwrap_err();
    assert!(super::super::owned_lock::release_unknown(&unknown));
    assert!(writer.is_poisoned());
    assert_eq!(writer.last_tick(), 1);
    child.as_ref().unwrap().assert_alive();
    assert!(
        writer
            .commit(&frame(2), [2; 32], WalFence::Fenced(&epoch, 2))
            .is_err()
    );
    EpochFencedSequencer::acquire(&path.join("LEASE"), scope.wire, 101, 200).unwrap();
    drop(child);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn retired_original_release_uncertainty_requires_recovery_without_removing_bytes() {
    use super::super::anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope};
    use oasis7_proto::memory_budget::MemoryBudget;

    let path = root();
    let directory = path.join("wal");
    let scope = WalScope::new("world", "genesis").unwrap();
    let epoch = EpochFencedSequencer::acquire(&path.join("LEASE"), scope.wire, 0, 100).unwrap();
    let fence = || WalFence::Fenced(&epoch, 1);
    let budget = || AnchorRecoveryWork {
        metadata_ops: 1024,
        frames: 8,
        bytes: 1 << 20,
    };
    let mut writer = AnchoredWriter::create_genesis(&directory, scope, [0; 32], fence()).unwrap();
    writer.commit(&frame(1), [1; 32], fence()).unwrap();
    writer
        .seal_at_checkpoint(1, [1; 32], &mut budget(), fence())
        .unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let selected = writer
        .open_sealed_segment(1, &memory, &mut budget(), fence(), |_, _| Ok([1; 32]))
        .unwrap()
        .prepare_archive_inventory([2; 32], [3; 32], &mut budget())
        .unwrap();
    writer
        .publish_archive_with_checkpoint_heads(selected, &mut budget(), fence())
        .unwrap();
    let original = directory.join("wal_00000000000000000001.seg");
    let preserved = std::fs::read(&original).unwrap();
    let mut copied = None;
    super::super::owned_lock::fail_next_release();
    let error = writer
        .read_retired_archive_original(selected, 1, &mut budget(), fence(), |length, input| {
            let mut bytes = Vec::new();
            input.read_to_end(&mut bytes)?;
            assert_eq!(length, bytes.len() as u64);
            copied = Some(bytes);
            Ok(())
        })
        .unwrap_err();
    assert!(super::super::owned_lock::release_unknown(&error));
    assert!(writer.is_poisoned());
    assert_eq!(copied.as_ref(), Some(&preserved));
    assert_eq!(std::fs::read(original).unwrap(), preserved);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn prepared_append_reports_recovery_required_for_a_real_synced_tick() {
    use super::super::{
        anchored_writer::{
            AnchorRecoveryWork, AnchoredWriter, PreparedAppendError, WalFence, WalScope,
        },
        command_wal::PreparedWalFrame,
    };
    use oasis7_proto::memory_budget::MemoryBudget;

    let path = root();
    let directory = path.join("wal");
    let scope = WalScope::new("world", "genesis").unwrap();
    let epoch = EpochFencedSequencer::acquire(&path.join("LEASE"), scope.wire, 0, 100).unwrap();
    let fence = || WalFence::Fenced(&epoch, 1);
    let mut writer = AnchoredWriter::create_genesis(&directory, scope, [0; 32], fence()).unwrap();
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let first = frame(1);
    let prepare = || {
        PreparedWalFrame::prepare_with_work(
            first.tick,
            first.epoch,
            &first.payload,
            &memory,
            |_, _| Ok(()),
        )
        .unwrap()
    };
    let loan = writer
        .qualify_intent_append(fence(), |_, _| Ok(()))
        .unwrap();
    assert!(matches!(
        loan.commit_prepared_with_outcome(prepare(), [1; 32], fence(), |_, _| Err(
            io::Error::other("work refused")
        )),
        Err(PreparedAppendError::Rejected(_))
    ));
    assert_eq!(writer.last_tick(), 0);
    assert!(!writer.is_poisoned());

    let loan = writer
        .qualify_intent_append(fence(), |_, _| Ok(()))
        .unwrap();
    super::super::owned_lock::fail_next_release();
    let error = loan.commit_prepared_confirmed(prepare(), [1; 32], fence(), |_, _| Ok(()));
    assert!(
        matches!(error, Err(PreparedAppendError::RecoveryRequired(error)) if super::super::owned_lock::release_unknown(&error))
    );
    assert!(writer.is_poisoned());
    assert_eq!(writer.last_tick(), 1);
    drop(writer);

    let mut restored = 0;
    let mut writer = AnchoredWriter::recover_genesis_paid(
        &directory,
        scope,
        [0; 32],
        &memory,
        &mut AnchorRecoveryWork {
            metadata_ops: 256,
            frames: 4,
            bytes: 1 << 20,
        },
        fence(),
        |record| {
            assert_eq!(record, &first);
            restored += 1;
            Ok([1; 32])
        },
    )
    .unwrap();
    assert_eq!(restored, 1);
    assert_eq!(writer.last_tick(), 1);
    let second = frame(2);
    let prepared = PreparedWalFrame::prepare_with_work(
        second.tick,
        second.epoch,
        &second.payload,
        &memory,
        |_, _| Ok(()),
    )
    .unwrap();
    let different = PreparedWalFrame::prepare_with_work(
        second.tick,
        second.epoch,
        b"different original",
        &memory,
        |_, _| Ok(()),
    )
    .unwrap();
    let loan = writer
        .qualify_intent_append(fence(), |_, _| Ok(()))
        .unwrap();
    let expected = loan
        .prepared_identity(&prepared, [2; 32], |_, _| Ok(()))
        .unwrap();
    let wrong_original = loan
        .prepared_identity(&different, [2; 32], |_, _| Ok(()))
        .unwrap();
    let wrong_ledger = loan
        .prepared_identity(&prepared, [3; 32], |_, _| Ok(()))
        .unwrap();
    let confirmed = loan
        .commit_prepared_confirmed(prepared, [2; 32], fence(), |_, _| Ok(()))
        .unwrap();
    assert!(confirmed.matches(&expected));
    assert!(!confirmed.matches(&wrong_original));
    assert!(!confirmed.matches(&wrong_ledger));
    assert_eq!(writer.last_tick(), 2);
    drop(writer);
    drop(epoch);
    std::fs::remove_dir_all(path).unwrap();
}

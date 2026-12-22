use super::*;
use std::{
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
fn root() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "o7-windows-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path).unwrap();
    path
}
fn scope() -> WalScope {
    WalScope::new("world", "genesis").unwrap()
}
fn frame(tick: u64) -> WalFrame {
    WalFrame {
        epoch: 1,
        tick,
        payload: vec![tick as u8; 100],
    }
}
fn recover(root: &Path, lock: &LocalFlockSequencer) -> io::Result<AnchoredWriter> {
    recover_directory(&root.join("wal"), lock)
}
fn recover_directory(directory: &Path, lock: &LocalFlockSequencer) -> io::Result<AnchoredWriter> {
    AnchoredWriter::recover_genesis(
        directory,
        scope(),
        [0; 32],
        &mut AnchorRecoveryWork {
            metadata_ops: 100,
            frames: 100,
            bytes: 100_000_000,
        },
        WalFence::Local(lock),
        |value| Ok([value.tick as u8; 32]),
    )
}
fn junction(alias: &Path, target: &Path) {
    let mut command = Command::new(if cfg!(windows) { "cmd" } else { "ln" });
    if cfg!(windows) {
        command.args(["/C", "mklink", "/J"]);
    } else {
        command.arg("-s");
    }
    if cfg!(windows) {
        command.arg(alias).arg(target);
    } else {
        command.arg(target).arg(alias);
    }
    assert!(command.output().unwrap().status.success());
}
struct Running(Child, PathBuf);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = fs::remove_file(&self.1);
    }
}
fn spawn(root: &Path, phase: &str) -> Running {
    let log = root.with_extension("child.log");
    let output = File::create(&log).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "stage_s1::anchored_writer::windows_process_tests::writer_child",
            "--nocapture",
        ])
        .env("O7_WAL_CHILD_ROOT", root)
        .env("O7_WAL_CHILD_PHASE", phase)
        .stdout(Stdio::from(output.try_clone().unwrap()))
        .stderr(Stdio::from(output))
        .spawn()
        .unwrap();
    let mut child = Running(child, log.clone());
    let deadline = Instant::now() + Duration::from_secs(30);
    while !root.join("ready").exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "{}",
            fs::read_to_string(&log).unwrap()
        );
        assert!(
            Instant::now() < deadline,
            "child startup: {}",
            fs::read_to_string(&log).unwrap()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    child
}
fn ready(root: &Path) -> ! {
    fs::write(root.join("ready"), b"ready").unwrap();
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}
#[test]
fn writer_child() {
    let Some(root) = std::env::var_os("O7_WAL_CHILD_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let phase = std::env::var("O7_WAL_CHILD_PHASE").unwrap();
    if phase == "probe" {
        assert_windows_wal_process_err(
            LocalFlockSequencer::acquire(&root),
            "LocalFlockSequencer::acquire(&root)",
        );
        ready(&root);
    }
    let lock = LocalFlockSequencer::acquire(&root).unwrap();
    let mut writer =
        AnchoredWriter::create_genesis(&root.join("wal"), scope(), [0; 32], WalFence::Local(&lock))
            .unwrap();
    writer
        .commit(&frame(1), [1; 32], WalFence::Local(&lock))
        .unwrap();
    fs::write(root.join("ack"), b"1").unwrap();
    let phase: u8 = phase.parse().unwrap();
    writer
        .commit_with_io(
            &frame(2),
            [2; 32],
            WalFence::Local(&lock),
            |file| file.sync_data(),
            &mut |at| {
                if at == phase {
                    ready(&root);
                }
                Ok(())
            },
        )
        .unwrap();
    panic!("unreached child phase");
}
#[test]
fn process_crash_preserves_ack_and_unknown_suffix_without_inherited_locks() {
    let path = root();
    let lock = LocalFlockSequencer::acquire(&path).unwrap();
    let probe = spawn(&path, "probe");
    drop(lock);
    let lock = LocalFlockSequencer::acquire(&path).unwrap();
    drop(probe);
    drop(lock);
    fs::remove_dir_all(&path).unwrap();
    for phase in [4, 5, 6] {
        let path = root();
        let mut child = spawn(&path, &phase.to_string());
        assert_windows_wal_process_err(
            LocalFlockSequencer::acquire(&path),
            "LocalFlockSequencer::acquire(&path)",
        );
        assert_windows_wal_process_err(
            EpochFencedSequencer::acquire(&path.join("LEASE"), scope().wire, 0, 100),
            "EpochFencedSequencer::acquire(&path.join(\"LEASE\"), scope().wire, 0, 100)",
        );
        assert_eq!(fs::read(path.join("ack")).unwrap(), b"1");
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        let lock = LocalFlockSequencer::acquire(&path).unwrap();
        let mut writer = recover(&path, &lock).unwrap();
        assert_eq!(writer.last_tick(), 2);
        assert_eq!(fs::read(path.join("ack")).unwrap(), b"1");
        writer
            .commit(&frame(3), [3; 32], WalFence::Local(&lock))
            .unwrap();
        drop(writer);
        assert_eq!(recover(&path, &lock).unwrap().last_tick(), 3);
        drop(lock);
        fs::remove_dir_all(path).unwrap();
    }
}
#[test]
fn windows_identity_and_known_metadata_never_heal_or_grant_two_writers() {
    let path = root();
    let lock = LocalFlockSequencer::acquire(&path).unwrap();
    let binding = fs::read(path.join("BINDING")).unwrap();
    let identity = super::super::fence_identity::coordination_identity(
        &open_regular(&path.join("LOCK"), false).unwrap(),
    )
    .unwrap();
    assert_eq!(identity.len(), if cfg!(windows) { 24 } else { 8 });
    assert_eq!(&binding[..4], if cfg!(windows) { b"O7F2" } else { b"O7F1" });
    assert_eq!(&binding[4..4 + identity.len()], identity.as_slice());
    assert_windows_wal_process_err(
        LocalFlockSequencer::acquire(&path),
        "LocalFlockSequencer::acquire(&path)",
    );
    assert_windows_wal_process_err(
        EpochFencedSequencer::acquire(&path.join("LEASE"), scope().wire, 0, 100),
        "EpochFencedSequencer::acquire(&path.join(\"LEASE\"), scope().wire, 0, 100)",
    );
    let renamed = fs::rename(path.join("LOCK"), path.join("moved"));
    if cfg!(windows) {
        assert_windows_wal_process_err(renamed, "renamed");
    } else {
        renamed.unwrap();
        assert_windows_wal_process_err(
            lock.wal_permit().check(&path, scope().wire, None),
            "lock.wal_permit().check(&path, scope().wire, None)",
        );
        fs::rename(path.join("moved"), path.join("LOCK")).unwrap();
    }
    for name in ["owner.", "owner ", "owner:stream", "NUL", "COM1"] {
        let acquired = LocalFlockSequencer::acquire(&path.join(name));
        if cfg!(windows) {
            assert_windows_wal_process_err(
                acquired,
                "LocalFlockSequencer::acquire(&path.join(name))",
            );
        } else {
            drop(acquired.expect("non-Windows process lock acquisition"));
        }
    }
    let target = path.join("target");
    let alias = path.join("junction");
    fs::create_dir(&target).unwrap();
    junction(&alias, &target);
    let acquired = LocalFlockSequencer::acquire(&alias);
    if cfg!(windows) {
        assert_windows_wal_process_err(acquired, "LocalFlockSequencer::acquire(&alias)");
    } else {
        drop(acquired.expect("non-Windows junction lock acquisition"));
    }
    if cfg!(windows) {
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    } else {
        assert!(target.join("BINDING").is_file());
    }
    fs::write(target.join("INVENTORY"), b"unchanged").unwrap();
    assert_windows_wal_process_err(
        super::super::local_files::confirm_namespace(&alias, &alias.join("INVENTORY")),
        "super::super::local_files::confirm_namespace(&alias, &alias.join(\"INVENT",
    );
    super::super::local_files::confirm_namespace(&target, &target.join("INVENTORY")).unwrap();
    assert_eq!(fs::read(target.join("INVENTORY")).unwrap(), b"unchanged");
    let mut writer =
        AnchoredWriter::create_genesis(&path.join("wal"), scope(), [0; 32], WalFence::Local(&lock))
            .unwrap();
    writer
        .commit(&frame(1), [1; 32], WalFence::Local(&lock))
        .unwrap();
    drop(writer);
    let wal_bytes = fs::read(segment_path(&path.join("wal"), 1)).unwrap();
    let wal_alias = path.join("wal-alias");
    junction(&wal_alias, &path.join("wal"));
    if cfg!(windows) {
        assert_windows_wal_process_err(
            recover_directory(&wal_alias, &lock),
            "recover_directory(&wal_alias, &lock)",
        );
    } else {
        recover_directory(&wal_alias, &lock).expect("non-Windows WAL alias recovery");
    }
    assert_eq!(
        fs::read(segment_path(&path.join("wal"), 1)).unwrap(),
        wal_bytes
    );
    let replacement_path = path.join("replacement-lock");
    let replacement = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&replacement_path)
        .unwrap();
    assert_ne!(
        super::super::fence_identity::coordination_identity(&replacement).unwrap(),
        identity
    );
    drop(lock);
    fs::remove_file(path.join("LOCK")).unwrap();
    fs::rename(&replacement_path, path.join("LOCK")).unwrap();
    assert_windows_wal_process_err(
        LocalFlockSequencer::acquire(&path),
        "LocalFlockSequencer::acquire(&path)",
    );
    assert_eq!(fs::read(path.join("BINDING")).unwrap(), binding);
    assert_eq!(
        fs::read(segment_path(&path.join("wal"), 1)).unwrap(),
        wal_bytes
    );
    drop(replacement);
    fs::remove_dir_all(path).unwrap();
    for damage in 0..3 {
        let path = root();
        let lease_path = path.join("LEASE");
        let lease = EpochFencedSequencer::acquire(&lease_path, scope().wire, 0, 100).unwrap();
        assert_windows_wal_process_err(
            LocalFlockSequencer::acquire(&path),
            "LocalFlockSequencer::acquire(&path)",
        );
        assert_windows_wal_process_err(
            EpochFencedSequencer::acquire(&path.join("OTHER"), scope().wire, 101, 200),
            "EpochFencedSequencer::acquire(&path.join(\"OTHER\"), scope().wire, 101, 20",
        );
        let mut writer = AnchoredWriter::create_genesis(
            &path.join("wal"),
            scope(),
            [0; 32],
            WalFence::Fenced(&lease, 1),
        )
        .unwrap();
        writer
            .commit(&frame(1), [1; 32], WalFence::Fenced(&lease, 1))
            .unwrap();
        drop(writer);
        let original = fs::read(segment_path(&path.join("wal"), 1)).unwrap();
        drop(lease);
        let mut bytes = fs::read(&lease_path).unwrap();
        match damage {
            0 => {
                fs::remove_file(&lease_path).unwrap();
            }
            1 => {
                fs::write(&lease_path, []).unwrap();
            }
            _ => {
                bytes[16..24].fill(0);
                fs::write(&lease_path, &bytes).unwrap();
            }
        }
        assert_windows_wal_process_err(
            EpochFencedSequencer::acquire(&lease_path, scope().wire, 101, 200),
            "EpochFencedSequencer::acquire(&lease_path, scope().wire, 101, 200)",
        );
        assert_eq!(
            fs::read(segment_path(&path.join("wal"), 1)).unwrap(),
            original
        );
        fs::remove_dir_all(path).unwrap();
    }
}
#[test]
fn namespace_failures_rotation_and_corrupt_recovery_fail_closed() {
    for phase in 0..4 {
        let path = root();
        let lock = LocalFlockSequencer::acquire(&path).unwrap();
        assert_windows_wal_process_err(
            AnchoredWriter::create_with_io(
                &path.join("wal"),
                scope(),
                [0; 32],
                WalFence::Local(&lock),
                &mut |at| {
                    if at == phase {
                        Err(io::Error::other("injected namespace failure"))
                    } else {
                        Ok(())
                    }
                },
            ),
            "AnchoredWriter::create_with_io( &path.join(\"wal\"), scope(), [0; 32], Wal",
        );
        let recovered = recover(&path, &lock);
        if phase < 2 {
            assert_windows_wal_process_err(recovered, "recovered");
        } else {
            assert_eq!(recovered.unwrap().last_tick(), 0);
        }
        assert!(!path.join("ack").exists());
        drop(lock);
        fs::remove_dir_all(path).unwrap();
    }
    let path = root();
    let lock = LocalFlockSequencer::acquire(&path).unwrap();
    let mut writer =
        AnchoredWriter::create_genesis(&path.join("wal"), scope(), [0; 32], WalFence::Local(&lock))
            .unwrap();
    for tick in 1..=8 {
        writer
            .commit(
                &WalFrame {
                    payload: vec![tick as u8; command_wal::MAX_PAYLOAD],
                    ..frame(tick)
                },
                [tick as u8; 32],
                WalFence::Local(&lock),
            )
            .unwrap();
    }
    assert_eq!(writer.header.index, 2);
    drop(writer);
    assert_eq!(recover(&path, &lock).unwrap().last_tick(), 8);
    let segment = segment_path(&path.join("wal"), 2);
    let length = fs::metadata(&segment).unwrap().len();
    OpenOptions::new()
        .append(true)
        .open(&segment)
        .unwrap()
        .write_all(&frame(9).encode().unwrap()[..31])
        .unwrap();
    assert_eq!(recover(&path, &lock).unwrap().last_tick(), 8);
    assert_eq!(fs::metadata(&segment).unwrap().len(), length);
    let original = fs::read(&segment).unwrap();
    let mut bad = original.clone();
    bad[PREFIX_LEN as usize + 12] ^= 1;
    fs::write(&segment, &bad).unwrap();
    assert_windows_wal_process_err(recover(&path, &lock), "recover(&path, &lock)");
    assert_eq!(fs::read(&segment).unwrap(), bad);
    fs::write(&segment, &original).unwrap();
    fs::remove_file(&segment).unwrap();
    assert_windows_wal_process_err(recover(&path, &lock), "recover(&path, &lock)");
    drop(lock);
    fs::remove_dir_all(path).unwrap();
}

#[allow(dead_code)]
fn assert_windows_wal_process_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected Windows WAL process lock rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
pub(in super::super) struct Fixture {
    pub(in super::super) root: PathBuf,
    pub(in super::super) lock: LocalFlockSequencer,
    pub(in super::super) scope: WalScope,
}
pub(in super::super) fn temporary_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "o7-anchor-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}
impl Fixture {
    pub(in super::super) fn new() -> Self {
        let root = temporary_root();
        let lock = LocalFlockSequencer::acquire(&root).unwrap();
        Self {
            root,
            lock,
            scope: WalScope::new("world", "genesis").unwrap(),
        }
    }
    pub(in super::super) fn path(&self) -> PathBuf {
        self.root.join("wal")
    }
    pub(in super::super) fn writer(&self) -> io::Result<AnchoredWriter> {
        AnchoredWriter::create_genesis(
            &self.path(),
            self.scope,
            [1; 32],
            WalFence::Local(&self.lock),
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}
pub(in super::super) fn frame(tick: u64) -> WalFrame {
    WalFrame {
        epoch: 1,
        tick,
        payload: vec![9; 100],
    }
}
#[test]
fn anchored_order_same_fd_single_sync_and_lock() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let original = fs::read(segment_path(&f.path(), 1)).unwrap();
    assert!(LocalFlockSequencer::acquire(&f.path()).is_err());
    assert!(!f.path().join("LOCK").exists() && !f.path().join("BINDING").exists());
    assert_eq!(fs::read(segment_path(&f.path(), 1)).unwrap(), original);
    let foreign = LocalFlockSequencer::acquire(&f.root.join("foreign")).unwrap();
    let mut syncs = 0;
    assert!(
        writer
            .commit_with_io(
                &frame(1),
                [2; 32],
                WalFence::Local(&foreign),
                |file| {
                    syncs += 1;
                    file.sync_data()
                },
                &mut |_| Ok(())
            )
            .is_err()
    );
    assert_eq!(syncs, 0);
    let path = segment_path(&f.path(), 1);
    let inode = writer.file.metadata().unwrap().ino();
    let mut stages = Vec::new();
    writer
        .commit_with_io(
            &frame(1),
            [2; 32],
            WalFence::Local(&f.lock),
            |file| {
                assert_eq!(file.metadata()?.ino(), inode);
                assert!(LocalFlockSequencer::acquire(&f.root).is_err());
                syncs += 1;
                file.sync_data()
            },
            &mut |stage| {
                stages.push(stage);
                let (_, guard) = read_prefix(&mut open_regular(&path, false)?, f.scope, 1)?;
                assert_eq!(guard.tick, if stage == 4 { 0 } else { 1 });
                assert_eq!(
                    fs::metadata(&path)?.len(),
                    PREFIX_LEN + frame(1).encode()?.len() as u64
                );
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(stages, [4, 5, 6]);
    assert_eq!(syncs, 1);
    assert_eq!(writer.last_tick(), 1);
    assert!(!writer.is_poisoned());
    assert!(f.writer().is_err());
}
#[test]
fn anchored_create_and_append_faults_never_publish_writer_or_ack() {
    for fail in 0..4 {
        let f = Fixture::new();
        let mut stages = Vec::new();
        assert!(
            AnchoredWriter::create_with_io(
                &f.path(),
                f.scope,
                [1; 32],
                WalFence::Local(&f.lock),
                &mut |stage| {
                    stages.push(stage);
                    if stage == fail {
                        Err(io::Error::other("injected namespace failure"))
                    } else {
                        Ok(())
                    }
                }
            )
            .is_err()
        );
        assert_eq!(stages, (0..=fail).collect::<Vec<_>>());
        assert!(f.writer().is_err());
        assert_eq!(
            fs::metadata(segment_path(&f.path(), 1)).unwrap().len(),
            PREFIX_LEN
        );
    }
    for fail in 4..=7 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let result = writer.commit_with_io(
            &frame(1),
            [2; 32],
            WalFence::Local(&f.lock),
            |file| {
                if fail == 7 {
                    Err(io::Error::other("sync failed"))
                } else {
                    file.sync_data()
                }
            },
            &mut |stage| {
                if stage == fail {
                    Err(io::Error::other("body/guard/sync boundary"))
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err());
        assert!(writer.is_poisoned());
        assert_eq!(writer.last_tick(), 0);
        let before = fs::read(segment_path(&f.path(), 1)).unwrap();
        assert!(
            writer
                .commit(&frame(1), [2; 32], WalFence::Local(&f.lock))
                .is_err()
        );
        assert_eq!(before, fs::read(segment_path(&f.path(), 1)).unwrap());
    }
}
#[test]
fn anchored_rotation_inventory_precedes_body_and_faults_poison() {
    for fail in 0..=4 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let full = WalFrame {
            epoch: 1,
            tick: 1,
            payload: vec![1; command_wal::MAX_PAYLOAD],
        };
        for tick in 1..=7 {
            writer
                .commit(
                    &WalFrame {
                        tick,
                        ..full.clone()
                    },
                    [tick as u8; 32],
                    WalFence::Local(&f.lock),
                )
                .unwrap();
        }
        let old_seal = writer.guard.seal(writer.header);
        let mut stages = Vec::new();
        let result = writer.commit_with_io(
            &WalFrame { tick: 8, ..full },
            [8; 32],
            WalFence::Local(&f.lock),
            |file| file.sync_data(),
            &mut |stage| {
                stages.push(stage);
                if stage < 4 {
                    assert_eq!(fs::metadata(segment_path(&f.path(), 2))?.len(), PREFIX_LEN);
                }
                if stage == 3 {
                    assert_eq!(read_inventory(&f.path(), f.scope)?.active, 2);
                }
                if stage == fail && fail < 4 {
                    Err(io::Error::other("rotation fault"))
                } else {
                    Ok(())
                }
            },
        );
        if fail < 4 {
            assert!(result.is_err());
            assert!(writer.is_poisoned());
            assert_eq!(stages, (0..=fail).collect::<Vec<_>>());
        } else {
            result.unwrap();
            assert_eq!(stages, [0, 1, 2, 3, 4, 5, 6]);
            assert_eq!(writer.header.previous_seal, old_seal);
            assert_eq!(writer.header.base_tick, 7);
            assert_eq!(writer.last_tick(), 8);
        }
    }
}
#[test]
fn anchored_missing_replaced_corrupt_names_and_epoch_are_rejected_before_write() {
    use std::os::unix::fs::symlink;
    for damage in 0..5 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let path = segment_path(&f.path(), 1);
        match damage {
            0 => fs::remove_file(f.path().join("INVENTORY")).unwrap(),
            1 => fs::write(f.path().join("INVENTORY"), [0; INVENTORY_LEN]).unwrap(),
            2 => {
                fs::rename(&path, f.path().join("saved")).unwrap();
                symlink(f.path().join("saved"), &path).unwrap();
            }
            3 => {
                fs::rename(&path, f.path().join("saved")).unwrap();
                fs::copy(f.path().join("saved"), &path).unwrap();
            }
            _ => {
                writer
                    .file
                    .seek(SeekFrom::Start(HEADER_LEN as u64))
                    .unwrap();
                writer.file.write_all(&[0; GUARD_LEN]).unwrap();
            }
        }
        let len = writer.file.metadata().unwrap().len();
        assert!(
            writer
                .commit(&frame(1), [2; 32], WalFence::Local(&f.lock))
                .is_err()
        );
        assert!(writer.is_poisoned());
        assert_eq!(writer.file.metadata().unwrap().len(), len);
    }
    let root = temporary_root();
    fs::create_dir_all(&root).unwrap();
    let scope = WalScope::new("world", "genesis").unwrap();
    let directory = root.join("wal");
    let lease = root.join("LEASE");
    let old = EpochFencedSequencer::acquire(&lease, scope.wire, 0, 10).unwrap();
    let mut writer =
        AnchoredWriter::create_genesis(&directory, scope, [1; 32], WalFence::Fenced(&old, 1))
            .unwrap();
    let new = EpochFencedSequencer::acquire(&lease, scope.wire, 11, 20).unwrap();
    assert!(
        writer
            .commit(&frame(1), [2; 32], WalFence::Fenced(&old, 11))
            .is_err()
    );
    assert_eq!(writer.file.metadata().unwrap().len(), PREFIX_LEN);
    writer
        .commit(
            &WalFrame {
                epoch: 2,
                ..frame(1)
            },
            [2; 32],
            WalFence::Fenced(&new, 12),
        )
        .unwrap();
    fs::remove_dir_all(root).unwrap();
}

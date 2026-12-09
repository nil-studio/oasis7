use super::super::anchored_writer::{
    read_inventory, segment_path,
    tests::{Fixture, frame},
};
use super::*;
use oasis7_proto::memory_budget::MemoryBudget;
use std::fs;

fn work() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 256,
        frames: 8,
        bytes: 32 << 20,
    }
}

#[test]
fn checkpoint_seal_preserves_acked_original_and_same_tip_is_idempotent() {
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let first = frame(1);
    writer
        .commit(&first, [2; 32], WalFence::Local(&f.lock))
        .unwrap();
    let first_path = segment_path(&f.path(), 1);
    let active_path = segment_path(&f.path(), 2);
    let original = fs::read(&first_path).unwrap();
    for (tick, ledger) in [(0, [1; 32]), (1, [3; 32]), (2, [2; 32])] {
        assert!(
            writer
                .seal_at_checkpoint(tick, ledger, &mut work(), WalFence::Local(&f.lock))
                .is_err()
        );
    }
    let mut short = AnchorRecoveryWork { bytes: 1, ..work() };
    assert!(
        writer
            .seal_at_checkpoint(1, [2; 32], &mut short, WalFence::Local(&f.lock))
            .is_err()
    );
    assert!(!active_path.exists());
    assert!(!writer.is_poisoned());
    assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 1);
    assert_eq!(short.metadata_ops, 256);

    for _ in 0..2 {
        assert_eq!(
            writer
                .seal_at_checkpoint(1, [2; 32], &mut work(), WalFence::Local(&f.lock))
                .unwrap(),
            1
        );
        assert_eq!(writer.last_tick(), 1);
        assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 2);
        assert_eq!(fs::read(&first_path).unwrap(), original);
        assert_eq!(fs::metadata(&active_path).unwrap().len(), PREFIX_LEN);
    }
    assert!(!segment_path(&f.path(), 3).exists());
    let actual = writer
        .open_sealed_segment(
            1,
            &MemoryBudget::new(1 << 20, 0).unwrap(),
            &mut work(),
            WalFence::Local(&f.lock),
            |parent, frame| {
                assert_eq!(parent, [1; 32]);
                assert_eq!(frame, &first);
                Ok([2; 32])
            },
        )
        .unwrap();
    assert_eq!(
        actual.info().byte_digest,
        *blake3::hash(&original).as_bytes()
    );
    writer
        .commit(&frame(2), [3; 32], WalFence::Local(&f.lock))
        .unwrap();
    assert!(
        writer
            .seal_at_checkpoint(1, [2; 32], &mut work(), WalFence::Local(&f.lock))
            .is_err()
    );
    assert_eq!(writer.last_tick(), 2);
}

#[test]
fn failed_checkpoint_publication_recovers_the_original_tip() {
    for phase in 0..=3 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let first = frame(1);
        writer
            .commit(&first, [2; 32], WalFence::Local(&f.lock))
            .unwrap();
        let first_path = segment_path(&f.path(), 1);
        let original = fs::read(&first_path).unwrap();
        assert!(
            writer
                .seal_checkpoint_with_io(
                    1,
                    [2; 32],
                    &mut work(),
                    WalFence::Local(&f.lock),
                    &mut |observed| {
                        if observed == phase {
                            Err(io::Error::other("checkpoint publication fault"))
                        } else {
                            Ok(())
                        }
                    }
                )
                .is_err()
        );
        assert!(writer.is_poisoned());
        drop(writer);

        let mut restored = 0;
        let mut writer = AnchoredWriter::recover_genesis_paid(
            &f.path(),
            f.scope,
            [1; 32],
            &MemoryBudget::new(1 << 20, 0).unwrap(),
            &mut work(),
            WalFence::Local(&f.lock),
            |record| {
                assert_eq!(record, &first);
                restored += 1;
                Ok([2; 32])
            },
        )
        .unwrap();
        assert_eq!(restored, 1);
        assert_eq!(writer.last_tick(), 1);
        assert_eq!(fs::read(first_path).unwrap(), original);
        assert_eq!(
            writer
                .seal_at_checkpoint(1, [2; 32], &mut work(), WalFence::Local(&f.lock))
                .unwrap(),
            1
        );
        assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 2);
    }
}

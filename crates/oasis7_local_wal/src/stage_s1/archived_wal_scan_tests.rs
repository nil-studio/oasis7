use super::super::anchored_writer::{
    WalFence,
    tests::{Fixture, frame},
};
use super::*;

fn work() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 256,
        frames: 16,
        bytes: 4 << 20,
    }
}

fn replay(parent: [u8; 32], frame: &WalFrame) -> io::Result<[u8; 32]> {
    Ok(hash(&parent, &frame.payload))
}

struct Fragments<'a>(&'a [u8]);

impl Read for Fragments<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let length = output.len().min(17);
        self.0.read(&mut output[..length])
    }
}

#[test]
fn physical_archived_segment_replays_original_frames_only_after_full_verification() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let start = [1; 32];
    let frames = [frame(1), frame(2)];
    let mut end = start;
    for frame in &frames {
        end = replay(end, frame).unwrap();
        writer
            .commit(frame, end, WalFence::Local(&fixture.lock))
            .unwrap();
    }
    writer
        .seal_at_checkpoint(2, end, &mut work(), WalFence::Local(&fixture.lock))
        .unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut sealed = writer
        .open_sealed_segment(
            1,
            &memory,
            &mut work(),
            WalFence::Local(&fixture.lock),
            replay,
        )
        .unwrap();
    let info = sealed.info();
    let descriptor = ArchivedWalSegment {
        segment_index: info.segment_index,
        first_tick: info.first_tick,
        last_tick: info.last_tick,
        byte_len: info.byte_len,
        byte_digest: info.byte_digest,
        previous_ledger: info.previous_ledger,
    };
    let mut original = Vec::new();
    sealed.read_to_end(&mut original).unwrap();
    let mut count = 0;
    assert_eq!(
        scan_archived_wal_segment(
            &mut Fragments(&original),
            fixture.scope,
            descriptor,
            &memory,
            &mut work(),
            |parent, frame| {
                assert_eq!(frame, &frames[count]);
                count += 1;
                replay(parent, frame)
            }
        )
        .unwrap(),
        end
    );
    assert_eq!(count, 2);
    assert_eq!(memory.used(), 0);

    let mut short = AnchorRecoveryWork { bytes: 1, ..work() };
    let mut unread = original.as_slice();
    assert!(
        scan_archived_wal_segment(
            &mut unread,
            fixture.scope,
            descriptor,
            &memory,
            &mut short,
            |_, _| panic!("unpaid callback")
        )
        .is_err()
    );
    assert_eq!(unread.len(), original.len());
    let wrong_base = ArchivedWalSegment {
        previous_ledger: [0; 32],
        ..descriptor
    };
    assert!(
        scan_archived_wal_segment(
            &mut original.as_slice(),
            fixture.scope,
            wrong_base,
            &memory,
            &mut work(),
            |_, _| panic!("foreign replay base")
        )
        .is_err()
    );

    let wrong_digest = ArchivedWalSegment {
        byte_digest: [0; 32],
        ..descriptor
    };
    let mut visited = 0;
    assert!(
        scan_archived_wal_segment(
            &mut original.as_slice(),
            fixture.scope,
            wrong_digest,
            &memory,
            &mut work(),
            |parent, frame| {
                visited += 1;
                replay(parent, frame)
            }
        )
        .is_err()
    );
    assert_eq!(visited, 2);
    assert!(
        scan_archived_wal_segment(
            &mut &original[..original.len() - 1],
            fixture.scope,
            descriptor,
            &memory,
            &mut work(),
            replay
        )
        .is_err()
    );
    let mut extended = original.clone();
    extended.push(0);
    assert!(
        scan_archived_wal_segment(
            &mut extended.as_slice(),
            fixture.scope,
            descriptor,
            &memory,
            &mut work(),
            replay
        )
        .is_err()
    );
    *original.last_mut().unwrap() ^= 1;
    assert!(
        scan_archived_wal_segment(
            &mut original.as_slice(),
            fixture.scope,
            descriptor,
            &memory,
            &mut work(),
            replay
        )
        .is_err()
    );
    assert_eq!(memory.used(), 0);
    assert!(!writer.is_poisoned());
}

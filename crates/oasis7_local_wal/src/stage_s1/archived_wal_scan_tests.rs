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
    assert_archived_wal_scan_err(
        &scan_archived_wal_segment(
            &mut unread,
            fixture.scope,
            descriptor,
            &memory,
            &mut short,
            |_, _| panic!("unpaid callback"),
        ),
        "scan_archived_wal_segment( &mut unread, fixture.scope, descriptor, &m...",
    );
    assert_eq!(unread.len(), original.len());
    let wrong_base = ArchivedWalSegment {
        previous_ledger: [0; 32],
        ..descriptor
    };
    assert_archived_wal_scan_err(
        &scan_archived_wal_segment(
            &mut original.as_slice(),
            fixture.scope,
            wrong_base,
            &memory,
            &mut work(),
            |_, _| panic!("foreign replay base"),
        ),
        "scan_archived_wal_segment( &mut original.as_slice(), fixture.scope, w...",
    );

    let wrong_digest = ArchivedWalSegment {
        byte_digest: [0; 32],
        ..descriptor
    };
    let mut visited = 0;
    assert_archived_wal_scan_err(
        &scan_archived_wal_segment(
            &mut original.as_slice(),
            fixture.scope,
            wrong_digest,
            &memory,
            &mut work(),
            |parent, frame| {
                visited += 1;
                replay(parent, frame)
            },
        ),
        "scan_archived_wal_segment( &mut original.as_slice(), fixture.scope, w...",
    );
    assert_eq!(visited, 2);
    assert_archived_wal_scan_err(
        &scan_archived_wal_segment(
            &mut &original[..original.len() - 1],
            fixture.scope,
            descriptor,
            &memory,
            &mut work(),
            replay,
        ),
        "scan_archived_wal_segment( &mut &original[..original.len() - 1], fixt...",
    );
    let mut extended = original.clone();
    extended.push(0);
    assert_archived_wal_scan_err(
        &scan_archived_wal_segment(
            &mut extended.as_slice(),
            fixture.scope,
            descriptor,
            &memory,
            &mut work(),
            replay,
        ),
        "scan_archived_wal_segment( &mut extended.as_slice(), fixture.scope, d...",
    );
    *original.last_mut().unwrap() ^= 1;
    assert_archived_wal_scan_err(
        &scan_archived_wal_segment(
            &mut original.as_slice(),
            fixture.scope,
            descriptor,
            &memory,
            &mut work(),
            replay,
        ),
        "scan_archived_wal_segment( &mut original.as_slice(), fixture.scope, d...",
    );
    assert_eq!(memory.used(), 0);
    assert!(!writer.is_poisoned());
}

#[test]
fn linked_archive_rejects_a_different_physical_predecessor_before_the_visitor() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut ledger = [1; 32];
    let mut link = ArchivedWalLink::default();
    for index in 1..=2 {
        let frame = frame(index);
        ledger = replay(ledger, &frame).unwrap();
        writer
            .commit(&frame, ledger, WalFence::Local(&fixture.lock))
            .unwrap();
        writer
            .seal_at_checkpoint(index, ledger, &mut work(), WalFence::Local(&fixture.lock))
            .unwrap();
        let mut sealed = writer
            .open_sealed_segment(
                index,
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
        for foreign in [
            ArchivedWalLink {
                epoch: link.epoch + 1,
                ..link
            },
            ArchivedWalLink {
                seal: *blake3::hash(&link.seal).as_bytes(),
                ..link
            },
        ] {
            assert_archived_wal_scan_err(
                &scan_archived_wal_segment_linked(
                    &mut original.as_slice(),
                    fixture.scope,
                    descriptor,
                    foreign,
                    &memory,
                    &mut work(),
                    |_, _| panic!("foreign archive link reached the visitor"),
                ),
                "scan_archived_wal_segment_linked( &mut original.as_slice(), fixture.s...",
            );
        }
        let (verified_ledger, next_link) = scan_archived_wal_segment_linked(
            &mut original.as_slice(),
            fixture.scope,
            descriptor,
            link,
            &memory,
            &mut work(),
            replay,
        )
        .unwrap();
        assert_eq!(verified_ledger, ledger);
        assert_eq!(next_link.epoch, frame.epoch);
        assert_ne!(next_link.seal, link.seal);
        link = next_link;
    }
    assert_eq!(memory.used(), 0);
}

fn assert_archived_wal_scan_err<T, E: std::fmt::Debug>(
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

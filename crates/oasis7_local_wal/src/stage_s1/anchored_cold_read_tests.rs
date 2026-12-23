use super::super::anchored_writer::tests::{Fixture, frame};
use super::super::archive_inventory::RetiredArchivePrefix;
use super::*;
use std::{fs, io::Write};
fn work() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 256,
        frames: 100,
        bytes: 1 << 20,
    }
}
fn committed(f: &Fixture) -> AnchoredWriter {
    let mut writer = f.writer().unwrap();
    let frame = frame(1);
    writer
        .commit(
            &frame,
            *blake3::hash(&frame.payload).as_bytes(),
            WalFence::Local(&f.lock),
        )
        .unwrap();
    writer
}
#[test]
fn cold_scan_preserves_exact_disk_and_pays_physical_frame_until_callback_returns() {
    let f = Fixture::new();
    let mut writer = committed(&f);
    let path = segment_path(&f.path(), 1);
    let before = fs::read(&path).unwrap();
    let inventory = fs::read(f.path().join("INVENTORY")).unwrap();
    let memory = MemoryBudget::new(100, 0).unwrap();
    let mut seen = 0;
    writer
        .scan_committed(&memory, &mut work(), WalFence::Local(&f.lock), |got| {
            seen += 1;
            assert_eq!(got, &frame(1));
            assert_eq!(memory.used(), 100);
            Ok(*blake3::hash(&got.payload).as_bytes())
        })
        .unwrap();
    assert_eq!(seen, 1);
    assert_eq!(memory.used(), 0);
    assert_eq!(fs::read(path).unwrap(), before);
    assert_eq!(fs::read(f.path().join("INVENTORY")).unwrap(), inventory);
}
#[test]
fn short_frame_memory_stops_before_visit_and_leaves_disk_untouched() {
    let f = Fixture::new();
    let mut writer = committed(&f);
    let before = fs::read(segment_path(&f.path(), 1)).unwrap();
    let memory = MemoryBudget::new(99, 0).unwrap();
    let mut seen = 0;
    assert_anchored_cold_read_err(
        &writer.scan_committed(&memory, &mut work(), WalFence::Local(&f.lock), |_| {
            seen += 1;
            Ok([0; 32])
        }),
        "writer .scan_committed(&memory, &mut work(), WalFence::Local(&f.lock)...",
    );
    assert_eq!(seen, 0);
    assert_eq!(memory.used(), 0);
    assert_eq!(fs::read(segment_path(&f.path(), 1)).unwrap(), before);
}
#[test]
fn cold_scan_rejects_wrong_ledger_endpoint_and_poisoned_owner() {
    let f = Fixture::new();
    let mut writer = committed(&f);
    let memory = MemoryBudget::new(100, 0).unwrap();
    assert_anchored_cold_read_err(
        &writer.scan_committed(&memory, &mut work(), WalFence::Local(&f.lock), |_| {
            Ok([3; 32])
        }),
        "writer .scan_committed(&memory, &mut work(), WalFence::Local(&f.lock)...",
    );
    assert!(writer.is_poisoned());
    assert_eq!(memory.used(), 0);
    let mut calls = 0;
    assert_anchored_cold_read_err(
        &writer.scan_committed(&memory, &mut work(), WalFence::Local(&f.lock), |_| {
            calls += 1;
            Ok([3; 32])
        }),
        "writer .scan_committed(&memory, &mut work(), WalFence::Local(&f.lock)...",
    );
    assert_eq!(calls, 0);
}
#[test]
fn cold_scan_never_repairs_uncommitted_tail_or_torn_guard() {
    for tail in [true, false] {
        let f = Fixture::new();
        let mut writer = committed(&f);
        let path = segment_path(&f.path(), 1);
        if tail {
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(&[9])
                .unwrap();
        } else {
            let mut bytes = fs::read(&path).unwrap();
            bytes[HEADER_LEN + 20] ^= 1;
            fs::write(&path, bytes).unwrap();
        }
        let before = fs::read(&path).unwrap();
        let memory = MemoryBudget::new(100, 0).unwrap();
        assert_anchored_cold_read_err(
            &writer.scan_committed(&memory, &mut work(), WalFence::Local(&f.lock), |got| {
                Ok(*blake3::hash(&got.payload).as_bytes())
            }),
            "writer .scan_committed(&memory, &mut work(), WalFence::Local(&f.lock)...",
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(writer.is_poisoned());
    }
}
#[test]
fn cold_scan_uses_continuous_work_and_rejects_foreign_fence() {
    let f = Fixture::new();
    let mut writer = committed(&f);
    let memory = MemoryBudget::new(100, 0).unwrap();
    let foreign =
        super::super::sequencer::LocalFlockSequencer::acquire(&f.root.join("foreign")).unwrap();
    let mut calls = 0;
    assert_anchored_cold_read_err(
        &writer.scan_committed(&memory, &mut work(), WalFence::Local(&foreign), |_| {
            calls += 1;
            Ok([0; 32])
        }),
        "writer .scan_committed(&memory, &mut work(), WalFence::Local(&foreign...",
    );
    // Use an independent live writer: a foreign-fence failure may already
    // poison the first owner and must not manufacture a work-exhaustion pass.
    let fresh = Fixture::new();
    let mut live = committed(&fresh);
    let mut budget = work();
    budget.frames = 0;
    let error = live
        .scan_committed(&memory, &mut budget, WalFence::Local(&fresh.lock), |_| {
            calls += 1;
            Ok([0; 32])
        })
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "WAL recovery work exhausted");
    assert!(!live.is_poisoned());
    assert_eq!(calls, 0);
    assert_eq!(memory.used(), 0);
}

#[test]
fn current_fence_can_scan_genesis_and_recovered_prior_epoch() {
    use crate::stage_s1::sequencer::EpochFencedSequencer;

    let f = Fixture::new();
    let root = f.root.join("fenced");
    fs::create_dir(&root).unwrap();
    let path = root.join("wal");
    let lease_path = root.join("LEASE");
    let old = EpochFencedSequencer::acquire(&lease_path, f.scope.wire, 0, 10).unwrap();
    let initial_ledger = [1; 32];
    let mut writer =
        AnchoredWriter::create_genesis(&path, f.scope, initial_ledger, WalFence::Fenced(&old, 1))
            .unwrap();
    let memory = MemoryBudget::new(100, 0).unwrap();
    writer
        .scan_committed(&memory, &mut work(), WalFence::Fenced(&old, 1), |_| {
            panic!("genesis has no committed frames")
        })
        .unwrap();

    let committed = frame(1);
    let ledger = *blake3::hash(&committed.payload).as_bytes();
    writer
        .commit(&committed, ledger, WalFence::Fenced(&old, 2))
        .unwrap();
    drop(writer);

    let new = EpochFencedSequencer::acquire(&lease_path, f.scope.wire, 11, 20).unwrap();
    let mut writer = AnchoredWriter::recover_genesis(
        &path,
        f.scope,
        initial_ledger,
        &mut work(),
        WalFence::Fenced(&new, 12),
        |frame| Ok(*blake3::hash(&frame.payload).as_bytes()),
    )
    .unwrap();
    let mut seen = 0;
    writer
        .scan_committed_linked(
            &memory,
            &mut work(),
            WalFence::Fenced(&new, 12),
            |frame, parent| {
                assert_eq!(frame, &committed);
                assert_eq!(parent, initial_ledger);
                seen += 1;
                Ok(*blake3::hash(&frame.payload).as_bytes())
            },
        )
        .unwrap();
    assert_eq!(seen, 1);
    assert_eq!(memory.used(), 0);
}

#[test]
fn linked_cold_scan_pays_the_current_fence_and_both_live_endpoint_checks() {
    let f = Fixture::new();
    let mut writer = committed(&f);
    let memory = MemoryBudget::new(100, 0).unwrap();
    let fence = WalFence::Local(&f.lock);
    let mut exact = work();
    writer
        .scan_committed_linked(&memory, &mut exact, fence, |frame, _| {
            Ok(*blake3::hash(&frame.payload).as_bytes())
        })
        .unwrap();
    let charged = work().bytes - exact.bytes;
    let mut short = work();
    short.bytes = charged - 1;
    let result =
        writer.scan_committed_linked(&memory, &mut short, WalFence::Local(&f.lock), |frame, _| {
            Ok(*blake3::hash(&frame.payload).as_bytes())
        });
    assert_anchored_cold_read_err(&result, "result");
    assert!(!writer.is_poisoned());
    assert_eq!(memory.used(), 0);
    let mut exact = work();
    exact.bytes = charged;
    writer
        .scan_committed_linked(&memory, &mut exact, WalFence::Local(&f.lock), |frame, _| {
            Ok(*blake3::hash(&frame.payload).as_bytes())
        })
        .unwrap();
    assert_eq!(exact.bytes, 0);
}

#[test]
fn archive_suffix_reads_real_committed_frames_without_replaying_the_older_prefix() {
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let memory = MemoryBudget::new(100, 0).unwrap();
    let mut ledger = [1; 32];
    let mut ledgers = vec![ledger];
    let mut earlier = None;
    for tick in 1..=4 {
        let frame = frame(tick);
        ledger = hash(&ledger, &frame.payload);
        ledgers.push(ledger);
        writer
            .commit(&frame, ledger, WalFence::Local(&f.lock))
            .unwrap();
        if tick < 4 {
            writer
                .seal_at_checkpoint(tick, ledger, &mut work(), WalFence::Local(&f.lock))
                .unwrap();
        }
        if tick == 1 {
            earlier = Some(
                writer
                    .open_sealed_segment(
                        1,
                        &memory,
                        &mut work(),
                        WalFence::Local(&f.lock),
                        |parent, frame| Ok(hash(&parent, &frame.payload)),
                    )
                    .unwrap()
                    .prepare_archive_inventory([8; 32], [9; 32], &mut work())
                    .unwrap(),
            );
        }
    }
    let current = writer
        .open_sealed_segment(
            2,
            &memory,
            &mut work(),
            WalFence::Local(&f.lock),
            |parent, frame| Ok(hash(&parent, &frame.payload)),
        )
        .unwrap()
        .prepare_archive_inventory([10; 32], [11; 32], &mut work())
        .unwrap();
    let named = f.path().join("INVENTORY");
    let inventory_bytes = fs::read(&named).unwrap();
    let older = segment_path(&f.path(), 1);
    fs::write(&older, b"physically unusable older prefix").unwrap();
    let live = segment_path(&f.path(), 4);
    let live_bytes = fs::read(&live).unwrap();

    let stale = writer
        .scan_after_archive_boundary(
            &earlier.unwrap(),
            &memory,
            &mut work(),
            WalFence::Local(&f.lock),
            |_, _| panic!("stale archive proposal reached the visitor"),
        )
        .unwrap_err();
    assert_eq!(stale.kind(), io::ErrorKind::InvalidInput);
    assert!(!writer.is_poisoned());

    let mut short = work();
    short.frames = 0;
    assert_anchored_cold_read_err(
        &writer.scan_after_archive_boundary(
            &current,
            &memory,
            &mut short,
            WalFence::Local(&f.lock),
            |_, _| panic!("unpaid frame reached the visitor"),
        ),
        "writer .scan_after_archive_boundary( &current, &memory, &mut short, W...",
    );
    assert!(!writer.is_poisoned());

    let mut seen = Vec::new();
    writer
        .scan_after_archive_boundary(
            &current,
            &memory,
            &mut work(),
            WalFence::Local(&f.lock),
            |got, parent| {
                assert_eq!(memory.used(), 100);
                assert_eq!(parent, ledgers[got.tick as usize - 1]);
                assert_eq!(got, &frame(got.tick));
                seen.push(got.tick);
                Ok(hash(&parent, &got.payload))
            },
        )
        .unwrap();
    assert_eq!(seen, [3, 4]);
    assert_eq!(memory.used(), 0);
    assert_eq!(fs::read(&named).unwrap(), inventory_bytes);
    assert_eq!(fs::read(&live).unwrap(), live_bytes);
    assert_eq!(
        fs::read(&older).unwrap(),
        b"physically unusable older prefix"
    );

    let retired = segment_path(&f.path(), 2);
    fs::remove_file(&retired).unwrap();
    let mut first = open_regular(&segment_path(&f.path(), 3), false).unwrap();
    let (first, _) = read_prefix(&mut first, f.scope, 3).unwrap();
    let wrong_ledger = ArchiveInventoryV2::for_sealed_segment(
        f.scope,
        writer.header,
        RetiredArchivePrefix {
            segment: 2,
            tick: first.base_tick,
            epoch: first.base_epoch,
            ledger: [99; 32],
            seal: first.previous_seal,
        },
        current.archive_manifest_digest(),
        current.latest_checkpoint_cid(),
        &mut work(),
    )
    .unwrap();
    assert_eq!(
        writer
            .scan_after_retired_archive_boundary(
                &wrong_ledger,
                &memory,
                &mut work(),
                WalFence::Local(&f.lock),
                |_, _| panic!("wrong checkpoint ledger reached the visitor"),
            )
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(!writer.is_poisoned());

    let current = ArchiveInventoryV2::decode(current.encode(), f.scope).unwrap();
    seen.clear();
    writer
        .scan_after_retired_archive_boundary(
            &current,
            &memory,
            &mut work(),
            WalFence::Local(&f.lock),
            |got, parent| {
                assert_eq!(memory.used(), 100);
                assert_eq!(parent, ledgers[got.tick as usize - 1]);
                assert_eq!(got, &frame(got.tick));
                seen.push(got.tick);
                Ok(hash(&parent, &got.payload))
            },
        )
        .unwrap();
    assert_eq!(seen, [3, 4]);
    assert_eq!(memory.used(), 0);
    assert!(!retired.exists());
    assert_eq!(fs::read(&named).unwrap(), inventory_bytes);
    assert_eq!(fs::read(&live).unwrap(), live_bytes);

    let foreign_active = ArchiveInventoryV2::for_sealed_segment(
        f.scope,
        Header {
            base_ledger: [99; 32],
            ..writer.header
        },
        RetiredArchivePrefix {
            segment: 2,
            tick: first.base_tick,
            epoch: first.base_epoch,
            ledger: first.base_ledger,
            seal: first.previous_seal,
        },
        current.archive_manifest_digest(),
        current.latest_checkpoint_cid(),
        &mut work(),
    )
    .unwrap();
    writer
        .seal_at_checkpoint(4, ledgers[4], &mut work(), WalFence::Local(&f.lock))
        .unwrap();
    let fifth = frame(5);
    ledgers.push(hash(&ledgers[4], &fifth.payload));
    writer
        .commit(&fifth, ledgers[5], WalFence::Local(&f.lock))
        .unwrap();
    assert_eq!(
        writer
            .scan_after_retired_archive_boundary(
                &foreign_active,
                &memory,
                &mut work(),
                WalFence::Local(&f.lock),
                |_, _| panic!("foreign historical active header reached the visitor"),
            )
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(!writer.is_poisoned());
    seen.clear();
    writer
        .scan_after_retired_archive_boundary(
            &current,
            &memory,
            &mut work(),
            WalFence::Local(&f.lock),
            |got, parent| {
                assert_eq!(parent, ledgers[got.tick as usize - 1]);
                assert_eq!(got, &frame(got.tick));
                seen.push(got.tick);
                Ok(hash(&parent, &got.payload))
            },
        )
        .unwrap();
    assert_eq!(seen, [3, 4, 5]);
    assert_eq!(memory.used(), 0);
}

fn assert_anchored_cold_read_err<T, E: std::fmt::Debug>(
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
